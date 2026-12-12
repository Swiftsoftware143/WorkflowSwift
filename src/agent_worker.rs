//! The customer-agent worker pool (kanban t_748fe88e, PHASE 2).
//!
//! Phase 1 (`src/customer_agent.rs`, migration 167/168) shipped the DATA, ISOLATION and CLAIM
//! layer and a synchronous `/api/v1/agent/run`. This module is the runtime underneath it: ONE
//! background pool that pulls the queue of units a customer's agent has been asked to work
//! (`agent_work_units`, migration 168), takes a `work_claims` lease on each, runs the step under
//! THAT tenant's scope with the tenant's OWN BYOK provider key, writes the outcome to
//! `work_results` and releases the lease. It enforces the per-account cost gate before each run
//! and charges after (both live inside [`crate::customer_agent::execute`], so the worker and the
//! synchronous run cannot drift apart).
//!
//! ## The no-platform-path guarantee (item 2, by construction)
//!
//! The worker holds NO platform credential and has NO code path to the build lock or the deploy
//! path. Its entire outbound surface is [`crate::customer_agent::execute`] → the fixed
//! [`crate::ai_llm::AI_PROVIDERS`] BYOK vocabulary. The worker forks no subprocess and touches no
//! filesystem (the build lock is a shell script; the deploy is a script under a fleet path — both
//! would need to spawn a process or read/write a file), and it imports no build/deploy/platform/mcp
//! module. The `worker_has_no_build_lock_or_deploy_path` test reads this source and refuses to pass
//! if any such token ever lands here.

use std::time::Duration;

use uuid::Uuid;

use crate::customer_agent::{claim_unit, release_unit, DEFAULT_CLAIM_TTL_SECONDS};
use crate::error::AppError;
use crate::state::AppState;

/// At most this many units one tick picks up, oldest-first. Bounds the poll so a huge backlog
/// cannot occupy the worker for ever; the next tick resumes where this one left off.
const UNITS_PER_TICK: i64 = 10;

/// Spawn the worker on the current tokio runtime. Called once from `main`.
///
/// `AGENT_WORKER_DISABLED=1` turns it off for a process that must never settle production rows (a
/// read-only probe, the smoke harness's scratch boot). `AGENT_WORKER_INTERVAL_SECS` sets the poll
/// cadence (default 5 s).
pub fn spawn(state: AppState) {
    if std::env::var("AGENT_WORKER_DISABLED")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            v == "1" || v == "true" || v == "yes"
        })
        .unwrap_or(false)
    {
        tracing::info!(
            "customer-agent worker DISABLED (AGENT_WORKER_DISABLED) — queued units stay pending"
        );
        return;
    }

    let interval_secs = std::env::var("AGENT_WORKER_INTERVAL_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(5);

    tokio::spawn(async move {
        crate::db::service_scope(async move {
            tracing::info!(
                interval_secs,
                "customer-agent worker started — settles queued agent_work_units under each tenant's own scope"
            );

            loop {
                match tick(&state).await {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(settled = n, "customer-agent worker settled work units"),
                    Err(e) => tracing::error!(error = %e, "customer-agent worker tick failed"),
                }
                tokio::time::sleep(Duration::from_secs(interval_secs)).await;
            }
        })
        .await
    });
}

/// One pass: pull the oldest pending units (cross-tenant, service scope) and settle each under its
/// own tenant's scope. A unit whose claim is already held by another worker is left pending and
/// picked up again once that lease expires.
async fn tick(state: &AppState) -> Result<usize, AppError> {
    let units: Vec<(Uuid, Uuid, Uuid, String)> = sqlx::query_as(
        r#"SELECT id, tenant_id, agent_id, instruction
             FROM agent_work_units
            WHERE status = 'pending'
            ORDER BY created_at
            LIMIT $1"#,
    )
    .bind(UNITS_PER_TICK)
    .fetch_all(&state.db)
    .await?;

    let mut settled = 0usize;
    for (id, tenant, agent, instruction) in units {
        if process_unit(state, id, tenant, agent, &instruction).await? {
            settled += 1;
        }
    }
    Ok(settled)
}

/// Settle ONE unit: claim → run (gate + recall + one BYOK call + record, inside `execute`) →
/// write the durable result → mark the unit → release the claim. The whole sequence runs under
/// `tenant_scope`, so even though this is a service process it can only ever touch THIS tenant's
/// rows — the claim, the memory, the limits and the result are all invisible to every other tenant
/// by RLS, not just by the SQL's own `tenant_id` predicate.
async fn process_unit(
    state: &AppState,
    id: Uuid,
    tenant: Uuid,
    agent: Uuid,
    instruction: &str,
) -> Result<bool, AppError> {
    let unit = id.to_string();
    crate::db::tenant_scope(tenant, async {
        // 1. Take the lease. A live claim (another worker, or a tick that ran ahead) is refused —
        //    the unit is left pending and retried after the lease expires.
        let held = claim_unit(&state.db, tenant, agent, &unit, DEFAULT_CLAIM_TTL_SECONDS).await?;
        if !held {
            tracing::debug!(unit = %unit, "another live claim holds this unit; leaving it pending");
            return Ok(false);
        }

        // 2. Run the step. `execute` enforces the cost gate first (skipping a killed/capped
        //    account) and charges a completed run after; it resolves the tenant's OWN BYOK key and
        //    recalls ONLY this tenant's memories.
        let outcome =
            crate::customer_agent::execute(&state.db, tenant, instruction, Some(agent), None, None)
                .await?;

        // 3. Write the durable result (tenant-scoped), whatever the outcome.
        sqlx::query(
            "INSERT INTO work_results (tenant_id, agent_id, unit, result) VALUES ($1, $2, $3, $4)",
        )
        .bind(tenant)
        .bind(agent)
        .bind(&unit)
        .bind(&outcome)
        .execute(&state.db)
        .await?;

        // 4. Settle the unit: an errored run is 'failed'; a completed OR skipped run is 'completed'
        //    (skipped is a settled answer — the account is killed/capped or has no key — not a
        //    reason to retry forever).
        let status = if outcome.get("status").and_then(|s| s.as_str()) == Some("error") {
            "failed"
        } else {
            "completed"
        };
        let error = outcome
            .get("reason")
            .and_then(|r| r.as_str())
            .filter(|r| !r.is_empty());
        sqlx::query(
            "UPDATE agent_work_units SET status = $2, error = $3, updated_at = NOW() WHERE id = $1",
        )
        .bind(id)
        .bind(status)
        .bind(error)
        .execute(&state.db)
        .await?;

        // 5. Release the lease — the unit is done either way.
        release_unit(&state.db, tenant, agent, &unit).await?;

        Ok(true)
    })
    .await
}

#[cfg(test)]
mod tests {
    /// Everything before the `#[cfg(test)]` marker — the guarantee is about PRODUCTION code, not
    /// the test's own assertions (which necessarily name the tokens they forbid).
    fn non_test_source(raw: &'static str) -> &'static str {
        raw.split("#[cfg(test)]").next().unwrap_or(raw)
    }

    /// PHASE 2 item 2 — the worker holds NO platform credential and has NO code path to the build
    /// lock or the deploy path. Reaching either requires spawning a process or touching the
    /// filesystem (the build lock is a shell script; the deploy is a script under a fleet path),
    /// or a `crate::` dependency on a deploy/mcp/platform module. This test reads the worker and
    /// the runtime SOURCE and refuses to pass if any such token ever appears — the guarantee is a
    /// fact about the code, not a runtime claim.
    #[test]
    fn worker_has_no_build_lock_or_deploy_path() {
        for (name, raw) in [
            ("agent_worker.rs", include_str!("agent_worker.rs")),
            ("customer_agent.rs", include_str!("customer_agent.rs")),
        ] {
            let src = non_test_source(raw);
            for forbidden in [
                "std::process",
                "Command::new",
                "std::fs",
                "/opt/swift",
                "crate::deploy",
                "crate::mcp",
                "crate::platform",
            ] {
                assert!(
                    !src.contains(forbidden),
                    "{name} must never reference '{forbidden}' — the customer agent has no path to the build lock or deploy system",
                );
            }
        }
    }

    /// The worker's outbound run is the fixed BYOK provider vocabulary, reached only through the
    /// shared `customer_agent::execute` (gate + recall + BYOK resolution + record). The worker must
    /// not call the raw single-shot generator itself, so the worker and the synchronous run can
    /// never drift apart on gate/usage semantics.
    #[test]
    fn worker_runs_through_the_shared_customer_agent_execute() {
        let src = non_test_source(include_str!("agent_worker.rs"));
        assert!(
            src.contains("customer_agent::execute"),
            "the worker must run steps through the shared BYOK execute path"
        );
        assert!(
            !src.contains("ai_llm::generate"),
            "the worker must not call the raw generator directly — go through customer_agent::execute"
        );
    }
}
