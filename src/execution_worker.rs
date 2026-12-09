//! The execution worker: the thing that can finally ADVANCE a waiting step.
//!
//! Until this module existed, a workflow whose step 2 was a `delay`/`wait` stopped
//! there forever. The engine (`src/execution.rs`) finishes the walk, leaves the
//! step `pending` with `due_date` set, marks the instance `pending` with
//! `completed_at = NULL` — and nothing in the process ever looked at it again
//! (`workflow_trigger_queue` from migration 039 was referenced by no code at all;
//! `main.rs` spawned no background task). Kanban t_1ff4b916.
//!
//! This module is deliberately thin: it owns the TIMER, not the execution. When a
//! delay comes due it claims the row and calls `execution::resume_instance`, so
//! every step still runs through the one engine (no second executor, and no second
//! credit charge — billing happens once, at trigger time).
//!
//! FAIR EXECUTION (kanban t_7d012d78 item 2) — the worker advances steps CONCURRENTLY
//! but bounded, so one account cannot occupy every worker slot and a stuck step cannot
//! pin the whole queue:
//!   * the claim is round-robin across tenants (oldest-due tenant first), at most
//!     [`MAX_IN_FLIGHT_PER_TENANT`] steps per tenant per tick, and uses
//!     `FOR UPDATE SKIP LOCKED` so two workers (the container plus a scratch boot) never
//!     double-advance a step;
//!   * each claimed step runs in its own scoped task, behind a per-tenant semaphore
//!     (so tenant A saturating its own cap cannot delay tenant B's step), inside a hard
//!     per-step timeout, with a panic guard — a panicking step marks only itself failed,
//!     never the worker loop.
//!
//! DLQ (item 3) — a step whose resume keeps failing is retried on the fleet ladder and
//! then dead-lettered with its error visible, never left `pending` forever.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use uuid::Uuid;

use crate::error::AppError;
use crate::execution::{resume_instance, AdvanceRequest, Decision};
use crate::state::AppState;

/// At most this many of ONE tenant's steps advance concurrently. Beyond it the tenant's own
/// backlog queues, but a second tenant's step still runs immediately — one account cannot
/// occupy every worker slot.
const MAX_IN_FLIGHT_PER_TENANT: usize = 2;
/// How many distinct tenants one tick visits (oldest-due first). Bounds the claim's spread.
const TENANTS_PER_TICK: i64 = 10;
/// Hard per-step budget: a step that overruns is a failed attempt, never a pinned worker.
const STEP_TIMEOUT_SECS: u64 = 60;
/// Retry ladder for a step whose resume keeps failing (matches the outbound fleet ladder §5).
const RETRY_SECONDS: [i64; 5] = [60, 300, 1800, 7200, 21600];
/// After the last attempt the step is dead-lettered, never left `pending` forever.
const MAX_ATTEMPTS: i32 = 5;
/// A claim left `in_progress` longer than this (a crashed worker's orphan) is reset on boot.
const STALE_CLAIM_SECS: i64 = 2 * STEP_TIMEOUT_SECS as i64;

/// Per-tenant fair-share semaphores. One `Semaphore` per tenant, `MAX_IN_FLIGHT_PER_TENANT`
/// permits, minted lazily. A `Mutex<HashMap>` (not `DashMap`) keeps the dependency surface at
/// zero; the map is touched once per claim, never on a hot path.
#[derive(Default)]
struct Fairness {
    slots: Mutex<HashMap<Uuid, Arc<tokio::sync::Semaphore>>>,
}

impl Fairness {
    fn for_tenant(&self, tenant: Uuid) -> Arc<tokio::sync::Semaphore> {
        let mut slots = self.slots.lock().expect("fairness lock poisoned");
        slots
            .entry(tenant)
            .or_insert_with(|| Arc::new(tokio::sync::Semaphore::new(MAX_IN_FLIGHT_PER_TENANT)))
            .clone()
    }
}

/// Spawn the worker on the current tokio runtime. Called once from `main`.
///
/// `EXEC_WORKER_DISABLED=1` turns it off for a process that must never settle
/// production rows (a read-only probe, the smoke harness's scratch boot).
pub fn spawn(state: AppState) {
    if std::env::var("EXEC_WORKER_DISABLED")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            v == "1" || v == "true" || v == "yes"
        })
        .unwrap_or(false)
    {
        tracing::info!(
            "execution worker DISABLED (EXEC_WORKER_DISABLED) — waiting steps stay pending"
        );
        return;
    }

    let interval_secs = std::env::var("EXEC_WORKER_INTERVAL_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(5);

    tokio::spawn(async move {
        crate::db::service_scope(async move {
            // Recover claims orphaned by a previous crash before the loop starts, so a step is
            // never left `in_progress` forever (the silent stall item 3 forbids).
            recover_stale_claims(&state).await;

            tracing::info!(
                interval_secs,
                "execution worker started — delay/wait steps advance on their due_date, fair-shared per tenant"
            );

            let fairness = Arc::new(Fairness::default());

            loop {
                match tick(&state, &fairness).await {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(advanced = n, "execution worker settled due steps"),
                    Err(e) => tracing::error!(error = %e, "execution worker tick failed"),
                }
                tokio::time::sleep(Duration::from_secs(interval_secs)).await;
            }
        })
        .await
    });
}

/// One pass: settle due `delay`/`wait` steps, fair-shared across tenants.
async fn tick(state: &AppState, fairness: &Arc<Fairness>) -> Result<usize, AppError> {
    // A SUSPENDED ACCOUNT'S QUEUE STOPS (kanban t_7f53bd68). `accounts.is_active` is the
    // operator's suspension switch (`PUT /api/v1/admin/accounts/{id}/active`); the credential
    // paths refuse a suspended account 401, and this join is the same rule for work that was
    // already queued — otherwise a delay step due hours after the suspension would still send
    // the customer's mail. The row is left pending (not failed): reactivate the account and the
    // queue resumes where it was.
    let tenants: Vec<Uuid> = sqlx::query_scalar::<_, Uuid>(
        r#"SELECT i.tenant_id
             FROM workflow_instance_steps s
             JOIN workflow_instances i ON i.id = s.instance_id
             JOIN accounts a ON a.id = i.tenant_id
            WHERE s.status = 'pending'
              AND s.step_type IN ('delay', 'wait')
              AND s.due_date IS NOT NULL
              AND s.due_date <= NOW()
              AND i.status NOT IN ('completed', 'failed')
              AND a.is_active
            GROUP BY i.tenant_id
            ORDER BY MIN(s.due_date) ASC
            LIMIT $1"#,
    )
    .bind(TENANTS_PER_TICK)
    .fetch_all(&state.db)
    .await?;

    let mut claimed = 0usize;
    for tenant in tenants {
        claimed += claim_and_spawn_for_tenant(state, fairness, tenant).await?;
    }
    Ok(claimed)
}

/// Claim up to [`MAX_IN_FLIGHT_PER_TENANT`] due steps for one tenant (atomic, SKIP LOCKED) and
/// spawn each into its own scoped task behind the tenant's fair-share semaphore.
async fn claim_and_spawn_for_tenant(
    state: &AppState,
    fairness: &Arc<Fairness>,
    tenant: Uuid,
) -> Result<usize, AppError> {
    // Atomic claim. `FOR UPDATE SKIP LOCKED` is the outbound.rs pattern: two workers (or two
    // ticks racing) never claim the same row — the one that locked it proceeds, the other skips.
    let mut tx = state.db.begin().await?;
    let due: Vec<(Uuid, Uuid)> = sqlx::query_as(
        r#"SELECT s.id, s.instance_id
             FROM workflow_instance_steps s
             JOIN workflow_instances i ON i.id = s.instance_id
            WHERE i.tenant_id = $1
              AND s.status = 'pending'
              AND s.step_type IN ('delay', 'wait')
              AND s.due_date IS NOT NULL
              AND s.due_date <= NOW()
              AND i.status NOT IN ('completed', 'failed')
            ORDER BY s.due_date ASC
            LIMIT $2
            FOR UPDATE OF s SKIP LOCKED"#,
    )
    .bind(tenant)
    .bind(MAX_IN_FLIGHT_PER_TENANT as i64)
    .fetch_all(&mut *tx)
    .await?;

    if due.is_empty() {
        tx.commit().await?;
        return Ok(0);
    }

    for (step_id, _) in &due {
        sqlx::query(
            "UPDATE workflow_instance_steps SET status = 'in_progress', started_at = NOW() WHERE id = $1",
        )
        .bind(step_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    let n = due.len();
    for (step_id, instance_id) in due {
        let state = state.clone();
        let fairness = fairness.clone();
        // spawn_scoped carries the SERVICE scope into the new task; a plain tokio::spawn would
        // start fail-closed and every tenant read/write would be refused by RLS.
        crate::db::spawn_scoped(async move {
            run_step(state, fairness, tenant, step_id, instance_id).await;
        });
    }
    Ok(n)
}

/// Execute one claimed step: acquire the tenant's fair-share slot, resume under a hard timeout
/// with a panic guard, then record success or route the failure through the retry ladder / DLQ.
async fn run_step(
    state: AppState,
    fairness: Arc<Fairness>,
    tenant: Uuid,
    step_id: Uuid,
    instance_id: Uuid,
) {
    // Fair-share: at most MAX_IN_FLIGHT_PER_TENANT of THIS tenant's steps run at once. A second
    // tenant's step has its own semaphore, so it is never queued behind a saturated neighbour.
    let sem = fairness.for_tenant(tenant);
    let _permit = sem
        .acquire()
        .await
        .expect("tenant semaphore is never closed");

    let advance = AdvanceRequest {
        step_instance_id: step_id,
        decision: Decision::Approve,
    };

    // Run the resume in a CHILD task and await it, so a panic in the engine surfaces here as a
    // `JoinError` and marks only this step failed — never the worker loop. The child re-enters
    // the SERVICE scope via `spawn_scoped` (a plain `tokio::spawn` would start fail-closed and
    // every tenant read/write would be refused by RLS). A hard timeout wraps the resume; an
    // overrunning step is a failed attempt, never a pinned worker.
    let state2 = state.clone();
    let handle = crate::db::spawn_scoped(async move {
        tokio::time::timeout(
            Duration::from_secs(STEP_TIMEOUT_SECS),
            resume_instance(&state2, instance_id, Some(advance), "worker"),
        )
        .await
    });

    let result: Result<crate::execution::ExecutionOutcome, String> = match handle.await {
        Ok(Ok(Ok(outcome))) => Ok(outcome),
        Ok(Ok(Err(e))) => Err(e.to_string()),
        Ok(Err(_elapsed)) => Err("step timed out".to_string()),
        Err(_join) => Err("step panicked".to_string()),
    };

    match result {
        Ok(outcome) => {
            // Success: clear the retry bookkeeping for this step.
            let _ = sqlx::query(
                "UPDATE workflow_instance_steps SET attempt_count = 0, last_error = NULL, started_at = NULL WHERE id = $1",
            )
            .bind(step_id)
            .execute(&state.db)
            .await;
            tracing::info!(
                instance_id = %instance_id,
                step_id = %step_id,
                instance_status = %outcome.status,
                pending_steps = outcome.pending_steps,
                failed_steps = outcome.failed_steps,
                "due step advanced"
            );
        }
        Err(reason) => record_failure(&state, instance_id, step_id, &reason).await,
    }
}

/// The retry ladder and the dead-letter. On each failure the attempt counter advances and the
/// step is rescheduled with backoff; after [`MAX_ATTEMPTS`] it is dead-lettered with its error
/// visible — and the instance is failed so the customer sees it, never a silent stall.
async fn record_failure(state: &AppState, instance_id: Uuid, step_id: Uuid, reason: &str) {
    let attempts: i32 =
        sqlx::query_scalar("SELECT attempt_count FROM workflow_instance_steps WHERE id = $1")
            .bind(step_id)
            .fetch_one(&state.db)
            .await
            .unwrap_or(0);

    let next = attempts + 1;
    if next >= MAX_ATTEMPTS {
        let _ = sqlx::query(
            "UPDATE workflow_instance_steps
                SET status = 'dead_letter', attempt_count = $2, last_error = $3,
                    completed_at = NOW(), started_at = NULL
              WHERE id = $1",
        )
        .bind(step_id)
        .bind(next)
        .bind(reason)
        .execute(&state.db)
        .await;

        // Fail the instance too, so the run surfaces as failed rather than a silent in_progress.
        let _ = sqlx::query(
            "UPDATE workflow_instances
                SET status = 'failed', error_text = $2, completed_at = NOW()
              WHERE id = $1 AND status NOT IN ('completed', 'failed')",
        )
        .bind(instance_id)
        .bind(reason)
        .execute(&state.db)
        .await;

        tracing::error!(
            instance_id = %instance_id,
            step_id = %step_id,
            attempts = next,
            error = %reason,
            "due step dead-lettered after the last attempt"
        );
    } else {
        let delay = RETRY_SECONDS[(attempts as usize).min(RETRY_SECONDS.len() - 1)];
        let _ = sqlx::query(
            "UPDATE workflow_instance_steps
                SET status = 'pending', attempt_count = $2, last_error = $3,
                    due_date = NOW() + ($4 * INTERVAL '1 second'), started_at = NULL
              WHERE id = $1",
        )
        .bind(step_id)
        .bind(next)
        .bind(reason)
        .bind(delay)
        .execute(&state.db)
        .await;

        tracing::warn!(
            instance_id = %instance_id,
            step_id = %step_id,
            attempts = next,
            retry_in_secs = delay,
            error = %reason,
            "due step failed to advance — retrying with backoff"
        );
    }
}

/// A claim left `in_progress` longer than the step budget is an orphan from a crashed worker;
/// reset it to `pending` so the next tick (or the next boot) retries it instead of stalling.
async fn recover_stale_claims(state: &AppState) {
    let res = sqlx::query(
        "UPDATE workflow_instance_steps
            SET status = 'pending', started_at = NULL
          WHERE status = 'in_progress'
            AND step_type IN ('delay', 'wait')
            AND started_at IS NOT NULL
            AND started_at < NOW() - ($1 * INTERVAL '1 second')",
    )
    .bind(STALE_CLAIM_SECS)
    .execute(&state.db)
    .await;

    match res {
        Ok(r) if r.rows_affected() > 0 => tracing::warn!(
            recovered = r.rows_affected(),
            "reset orphaned in_progress steps from a previous worker crash"
        ),
        Ok(_) => {}
        Err(e) => tracing::error!(error = %e, "stale-claim recovery failed"),
    }
}
