//! Background worker for the research RECORDS pipeline (kanban t_a210cdb0).
//!
//! Two jobs, one janitor task:
//!
//!   * **Outbox settle** — claim `research_outbox` rows (atomic, status→processing) and run the
//!     `research.item.collected` workflow for each, marking the job done/failed. This is what
//!     makes `POST /bridge/research` answer 202 in the request: the record AND its job row commit
//!     together, and THIS worker (not the browser's request) advances the workflow.
//!   * **Retention** — archive expired `gov_contract` records (due_date passed), purge archived
//!     rows older than 180 days unless pinned, and drop logs older than 30 days. Never fatal: a
//!     janitor must not take the app down.

use std::time::Duration;

use serde_json::Value;
use sqlx::FromRow;
use uuid::Uuid;

use crate::error::AppError;
use crate::AppState;

/// How many pending outbox rows one tick claims.
const OUTBOX_CLAIM_BATCH: i64 = 50;

/// Run the retention pass every N ticks (at the default 5 s interval this is ~60 s).
const RETENTION_EVERY_TICKS: u64 = 12;

/// Days an archived (non-pinned) record survives before the purge.
const ARCHIVED_RETENTION_DAYS: i32 = 180;

/// Days execution/ingest logs survive.
const LOG_RETENTION_DAYS: i32 = 30;

/// `RESEARCH_WORKER_DISABLED=1` turns the worker off for a process that must never settle rows
/// (the smoke harness's scratch boot, a read-only probe).
pub fn spawn(state: AppState) {
    if std::env::var("RESEARCH_WORKER_DISABLED")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            v == "1" || v == "true" || v == "yes"
        })
        .unwrap_or(false)
    {
        tracing::info!("research worker DISABLED (RESEARCH_WORKER_DISABLED) — outbox stays pending, retention skipped");
        return;
    }

    let interval_secs = std::env::var("RESEARCH_WORKER_INTERVAL_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(5);

    tokio::spawn(async move {
        crate::db::service_scope(async move {
            tracing::info!(
                interval_secs,
                "research worker started — settles the research outbox and runs retention"
            );

            let mut ticks: u64 = 0;
            loop {
                match settle_outbox(&state).await {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(settled = n, "research worker settled outbox rows"),
                    Err(e) => tracing::error!(error = %e, "research worker outbox tick failed"),
                }

                ticks += 1;
                if ticks.is_multiple_of(RETENTION_EVERY_TICKS) {
                    match run_retention(&state).await {
                        Ok(stats) if stats.is_noop() => {}
                        Ok(stats) => tracing::info!(
                            archived = stats.archived,
                            purged = stats.purged,
                            logs = stats.logs,
                            "research worker retention pass"
                        ),
                        Err(e) => tracing::error!(error = %e, "research worker retention failed"),
                    }
                }

                tokio::time::sleep(Duration::from_secs(interval_secs)).await;
            }
        })
        .await
    });
}

#[derive(FromRow)]
struct OutboxClaim {
    id: Uuid,
    tenant_id: Uuid,
    research_item_id: Uuid,
    source: String,
}

#[derive(FromRow)]
struct ItemFields {
    source: String,
    url: Option<String>,
    payload: Value,
}

/// Claim up to [`OUTBOX_CLAIM_BATCH`] pending jobs (atomic) and settle each: load the record's
/// real payload, run the event-bound workflows, then stamp done (or failed with the reason).
async fn settle_outbox(state: &AppState) -> Result<usize, AppError> {
    // One statement atomically moves pending → processing, so two ticks (or a future second
    // worker) can never claim the same row.
    let claimed = sqlx::query_as::<_, OutboxClaim>(
        r#"
        UPDATE research_outbox
           SET status = 'processing', claimed_at = NOW(), attempts = attempts + 1
         WHERE id IN (
             SELECT id FROM research_outbox
              WHERE status = 'pending'
              ORDER BY created_at ASC
              LIMIT $1
         )
        RETURNING id, tenant_id, research_item_id, source
        "#,
    )
    .bind(OUTBOX_CLAIM_BATCH)
    .fetch_all(&state.db)
    .await
    .map_err(|e| AppError::Internal(format!("research outbox claim: {e}")))?;

    let mut settled = 0usize;
    for job in claimed {
        match settle_one(state, &job).await {
            Ok(()) => settled += 1,
            Err(e) => {
                tracing::warn!(error = %e, outbox = %job.id, "research outbox: settle failed");
                // Mark failed so a poisoned job never re-claims on every tick; a retry ladder
                // beyond the first attempt is deliberately out of scope for a janitor.
                let _ = sqlx::query(
                    "UPDATE research_outbox SET status = 'failed', last_error = $1, processed_at = NOW() WHERE id = $2",
                )
                .bind(format!("{e}"))
                .bind(job.id)
                .execute(&state.db)
                .await;
            }
        }
    }
    Ok(settled)
}

async fn settle_one(state: &AppState, job: &OutboxClaim) -> Result<(), AppError> {
    let item = sqlx::query_as::<_, ItemFields>(
        "SELECT source, url, payload FROM research_items WHERE id = $1 AND tenant_id = $2",
    )
    .bind(job.research_item_id)
    .bind(job.tenant_id)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| AppError::Internal(format!("research outbox item load: {e}")))?;

    // The record was purged before the job settled — drop the job, nothing to run.
    let Some(item) = item else {
        sqlx::query("DELETE FROM research_outbox WHERE id = $1")
            .bind(job.id)
            .execute(&state.db)
            .await
            .map_err(|e| AppError::Internal(format!("research outbox purge: {e}")))?;
        return Ok(());
    };

    crate::handlers::research_handler::fire_research_event(
        state,
        job.tenant_id,
        job.research_item_id,
        &item.source,
        &item.url,
        &item.payload,
    )
    .await;

    sqlx::query("UPDATE research_outbox SET status = 'done', processed_at = NOW() WHERE id = $1")
        .bind(job.id)
        .execute(&state.db)
        .await
        .map_err(|e| AppError::Internal(format!("research outbox done: {e}")))?;

    Ok(())
}

struct RetentionStats {
    archived: u64,
    purged: u64,
    logs: u64,
}

impl RetentionStats {
    fn is_noop(&self) -> bool {
        self.archived == 0 && self.purged == 0 && self.logs == 0
    }
}

/// Archive expired gov_contracts, purge archived rows past retention, and drop old logs.
async fn run_retention(state: &AppState) -> Result<RetentionStats, AppError> {
    // 1. Archive: a gov_contract whose due_date has passed leaves the active view. The regex
    //    guard means the ::date cast only ever sees an ISO date prefix, so a malformed due_date
    //    is skipped, never a 500.
    let archived = sqlx::query(
        r#"
        UPDATE research_items
           SET archived_at = NOW()
         WHERE archived_at IS NULL
           AND record_type = 'gov_contract'
           AND indexable_meta->>'due_date' IS NOT NULL
           AND indexable_meta->>'due_date' ~ '^\d{4}-\d{2}-\d{2}'
           AND (indexable_meta->>'due_date')::date < CURRENT_DATE
        "#,
    )
    .execute(&state.db)
    .await
    .map_err(|e| AppError::Internal(format!("research retention archive: {e}")))?
    .rows_affected();

    // 2. Purge archived rows older than the retention window, unless pinned. ON DELETE CASCADE
    //    removes the row's outbox jobs too.
    let purged = sqlx::query(
        r#"
        DELETE FROM research_items
         WHERE archived_at IS NOT NULL
           AND pinned = false
           AND archived_at < NOW() - make_interval(days => $1)
        "#,
    )
    .bind(ARCHIVED_RETENTION_DAYS)
    .execute(&state.db)
    .await
    .map_err(|e| AppError::Internal(format!("research retention purge: {e}")))?
    .rows_affected();

    // 3. Logs: 30 days.
    let exec_logs = sqlx::query(
        "DELETE FROM workflow_execution_logs WHERE created_at < NOW() - make_interval(days => $1)",
    )
    .bind(LOG_RETENTION_DAYS)
    .execute(&state.db)
    .await
    .map_err(|e| AppError::Internal(format!("research retention exec logs: {e}")))?
    .rows_affected();

    let ingest_logs = sqlx::query(
        "DELETE FROM extension_ingest_log WHERE created_at < NOW() - make_interval(days => $1)",
    )
    .bind(LOG_RETENTION_DAYS)
    .execute(&state.db)
    .await
    .map_err(|e| AppError::Internal(format!("research retention ingest logs: {e}")))?
    .rows_affected();

    Ok(RetentionStats {
        archived,
        purged,
        logs: exec_logs + ingest_logs,
    })
}
