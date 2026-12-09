//! The extension's collected-data door (kanban t_1012c99a).
//!
//! DIRECTION (David 2026-12-09): the extension PULLS data and PUSHES rows; a workflow never runs
//! the extension and never waits on a browser. This module is the store + engine half of that
//! split:
//!
//!   * `POST /bridge/research`  — the collector (extension or any key-bearing client) pushes a
//!     collected item. It lands in `research_items` (deduped by per-tenant key), then the
//!     `research.item.collected` event fires and every workflow bound to that event runs
//!     immediately — with the extension closed, nothing breaks and nothing queues.
//!   * `GET  /bridge/research`  — list this account's collected items (the dashboard reads it).
//!   * `POST /bridge/collect`   — the "Collect now" button: enqueue a `collect` task the extension
//!     picks up on its next poll. A queue cap stops one account from flooding its own queue, and
//!     the reply reports the extension's honest online/offline state — a state that affects ONLY
//!     collection, never a workflow run.
//!
//! Presence: the extension's ~30s poll of `GET /bridge/commands` and its one-shot `GET
//! /bridge/status` both stamp `accounts.extension_last_seen_at` (see [`crate::handlers::
//! bridge_handler`]); this module reads that column to decide connected vs offline.

use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::IntoResponse,
    Extension,
};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::error::{ApiResult, AppError};
use crate::models::workflow::Workflow;
use crate::AppState;

/// A page dump must not blow the row: refuse a payload larger than this (256 KiB).
const RESEARCH_PAYLOAD_MAX_BYTES: usize = 256 * 1024;

/// Per-tenant cap on *pending/delivered* `collect` tasks, so one account cannot flood its own
/// queue with thousands of "open this page" commands the extension will never get to.
const COLLECT_QUEUE_CAP: i64 = 100;

/// The extension is "connected" while its last heartbeat is within this window. It polls every
/// ~30s; five minutes is a generous, honest bound.
const EXTENSION_ONLINE_WINDOW_MINUTES: i64 = 5;

/// The event name the corrected direction specifies. A workflow bound to this event sets
/// `trigger_type = 'event'` and `trigger_config.event = 'research.item.collected'`.
pub const RESEARCH_COLLECTED_EVENT: &str = "research.item.collected";

/// Whether the extension is connected (heartbeat within [`EXTENSION_ONLINE_WINDOW_MINUTES`]) and,
/// when it has ever been seen, when.
async fn extension_presence(
    db: &PgPool,
    aid: Uuid,
) -> Result<(bool, Option<DateTime<Utc>>), sqlx::Error> {
    let last_seen: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT extension_last_seen_at FROM accounts WHERE id = $1")
            .bind(aid)
            .fetch_optional(db)
            .await?
            .flatten();
    let online = last_seen
        .map(|t| {
            Utc::now().signed_duration_since(t) < Duration::minutes(EXTENSION_ONLINE_WINDOW_MINUTES)
        })
        .unwrap_or(false);
    Ok((online, last_seen))
}

/// Request body of `POST /bridge/research`.
#[derive(Debug, Clone, Deserialize)]
pub struct ResearchPush {
    /// Where the item came from: "extension", a marketplace slug, etc. Defaults to "extension".
    #[serde(default)]
    pub source: Option<String>,
    pub url: Option<String>,
    /// Optional capture timestamp; defaults to NOW().
    pub captured_at: Option<String>,
    /// The collected data. Free-form object.
    #[serde(default)]
    pub payload: Option<Value>,
    /// Per-tenant dedupe key; a duplicate key skips the insert (and does NOT re-fire the event).
    pub dedupe_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
struct ResearchItem {
    id: Uuid,
    #[sqlx(rename = "tenant_id")]
    aid: Uuid,
    source: String,
    url: Option<String>,
    captured_at: DateTime<Utc>,
    payload: Value,
    dedupe_key: Option<String>,
    workflow_id: Option<Uuid>,
    created_at: DateTime<Utc>,
}

/// `POST /bridge/research` — push a collected item and fire the arrival event.
pub async fn push_research(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<ResearchPush>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let source = req
        .source
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("extension")
        .to_string();
    if source.len() > 64 {
        return Err(AppError::BadRequest(
            "source is too long (max 64 chars)".into(),
        ));
    }

    let payload = req
        .payload
        .clone()
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    let payload_bytes = serde_json::to_vec(&payload)
        .map_err(|e| AppError::BadRequest(format!("payload is not valid JSON: {e}")))?;
    if payload_bytes.len() > RESEARCH_PAYLOAD_MAX_BYTES {
        return Err(AppError::BadRequest(format!(
            "payload is too large ({} bytes; limit is {RESEARCH_PAYLOAD_MAX_BYTES} bytes)",
            payload_bytes.len()
        )));
    }

    let url = req.url.as_deref().map(str::trim).filter(|s| !s.is_empty());

    let captured_at = match req
        .captured_at
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(ts) => chrono::DateTime::parse_from_rfc3339(ts)
            .map(|d| d.with_timezone(&Utc))
            .map_err(|_| {
                AppError::BadRequest("captured_at must be an RFC 3339 timestamp".into())
            })?,
        None => Utc::now(),
    };

    let dedupe_key = req
        .dedupe_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(k) = dedupe_key {
        if k.len() > 255 {
            return Err(AppError::BadRequest(
                "dedupe_key is too long (max 255 chars)".into(),
            ));
        }
    }

    let id = Uuid::new_v4();
    // ON CONFLICT DO NOTHING: a repeat of the same dedupe_key is a no-op, so a re-push neither
    // duplicates the row nor re-fires the event. rows_affected() distinguishes the two.
    let res = sqlx::query(
        r#"INSERT INTO research_items
              (id, tenant_id, source, url, captured_at, payload, dedupe_key)
           VALUES ($1, $2, $3, $4, $5, $6::jsonb, $7)
           ON CONFLICT DO NOTHING"#,
    )
    .bind(id)
    .bind(aid)
    .bind(&source)
    .bind(url)
    .bind(captured_at)
    .bind(&payload)
    .bind(dedupe_key)
    .execute(&state.db)
    .await
    .map_err(|e| AppError::Internal(format!("insert research item: {e}")))?;

    if res.rows_affected() == 0 {
        // Deduped — the row already exists; do not re-fire the event.
        return Ok((
            StatusCode::OK,
            Json(json!({
                "inserted": false,
                "deduplicated": true,
                "message": "an item with this dedupe_key was already collected",
            })),
        ));
    }

    let item = sqlx::query_as::<_, ResearchItem>(
        "SELECT * FROM research_items WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(aid)
    .fetch_one(&state.db)
    .await
    .map_err(|e| AppError::Internal(format!("read back research item: {e}")))?;

    // The event fires only now that the row is committed to this tenant's view. The workflow
    // runs in-process; a step failure is the workflow's own outcome, not the push's.
    let triggered = fire_research_event(&state, aid, item.id, &source, &item.url, &payload).await;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "inserted": true,
            "item": {
                "id": item.id,
                "source": item.source,
                "url": item.url,
                "captured_at": item.captured_at,
                "dedupe_key": item.dedupe_key,
                "created_at": item.created_at,
            },
            "event": RESEARCH_COLLECTED_EVENT,
            "workflows_triggered": triggered,
        })),
    ))
}

/// `GET /bridge/research` — list this account's collected items, newest first.
pub async fn list_research_items(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let items = sqlx::query_as::<_, ResearchItem>(
        r#"SELECT * FROM research_items
           WHERE tenant_id = $1
           ORDER BY captured_at DESC, created_at DESC
           LIMIT 500"#,
    )
    .bind(aid)
    .fetch_all(&state.db)
    .await
    .map_err(|e| AppError::Internal(format!("list research items: {e}")))?;

    Ok(Json(json!({ "items": items, "count": items.len() })))
}

/// `POST /bridge/collect` — the "Collect now" button. Enqueue a `collect` task the extension picks
/// up on its next poll; report the extension's honest online/offline state. Offline affects ONLY
/// this collection request — a workflow never waits on the browser.
pub async fn collect_now(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<Value>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let url = req
        .get("url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::BadRequest("url is required".into()))?;

    // A "harmless" collect opens the page and returns its title; refuse anything that is not a
    // plain http(s) URL so the extension is never asked to fetch a non-web scheme.
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err(AppError::BadRequest(
            "url must be an http:// or https:// address".into(),
        ));
    }

    // Queue cap: pending + delivered (not yet acknowledged) collect tasks.
    let queued: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM extension_commands
           WHERE tenant_id = $1 AND command = 'collect' AND status IN ('pending', 'delivered')"#,
    )
    .bind(aid)
    .fetch_one(&state.db)
    .await
    .map_err(|e| AppError::Internal(format!("count collect queue: {e}")))?;

    if queued >= COLLECT_QUEUE_CAP {
        return Err(AppError::BadRequest(format!(
            "the collect queue is full ({queued} tasks). The extension will pick them up on its \
             next poll; wait for it to catch up before asking for more."
        )));
    }

    let command_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO extension_commands (id, tenant_id, command, payload, status)
           VALUES ($1, $2, 'collect', $3::jsonb, 'pending')"#,
    )
    .bind(command_id)
    .bind(aid)
    .bind(json!({ "url": url }))
    .execute(&state.db)
    .await
    .map_err(|e| AppError::Internal(format!("enqueue collect task: {e}")))?;

    let (online, last_seen) = extension_presence(&state.db, aid)
        .await
        .map_err(|e| AppError::Internal(format!("read extension presence: {e}")))?;

    Ok(Json(json!({
        "queued": true,
        "command_id": command_id,
        "extension": {
            "status": if online { "connected" } else { "offline" },
            "last_seen_at": last_seen,
            "note": if online {
                "the extension will open the page on its next poll"
            } else {
                "the extension is offline — the task is queued and will run when it reconnects; workflows are unaffected"
            },
        },
    })))
}

/// Fire the `research.item.collected` event: run every active workflow of THIS tenant whose trigger
/// is bound to the event (and, when the workflow names one, this item's source). Returns the number
/// of workflows started. A failing workflow step is that workflow's own outcome and never fails the
/// push — the row is already stored.
async fn fire_research_event(
    state: &AppState,
    aid: Uuid,
    item_id: Uuid,
    source: &str,
    url: &Option<String>,
    payload: &Value,
) -> usize {
    let workflows: Vec<Workflow> = match sqlx::query_as::<_, Workflow>(
        r#"SELECT * FROM workflows
           WHERE tenant_id = $1
             AND is_active = true
             AND trigger_type = 'event'
             AND trigger_config->>'event' = $2
             AND (
                 COALESCE(trigger_config->>'source', '') = ''
                 OR trigger_config->>'source' = $3
             )
           ORDER BY created_at ASC"#,
    )
    .bind(aid)
    .bind(RESEARCH_COLLECTED_EVENT)
    .bind(source)
    .fetch_all(&state.db)
    .await
    {
        Ok(w) => w,
        Err(e) => {
            tracing::warn!(error = ?e, "research event: workflow lookup failed");
            return 0;
        }
    };

    let mut triggered = 0usize;
    for wf in workflows {
        let client_id = match crate::execution::find_or_create_system_client(
            &state.db, aid, "research",
        )
        .await
        {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!(error = ?e, workflow = %wf.id, "research event: system client failed");
                continue;
            }
        };
        let instance_id = match crate::execution::create_instance(
            &state.db, wf.id, aid, client_id, &wf.name, "running",
        )
        .await
        {
            Ok(i) => i,
            Err(e) => {
                tracing::warn!(error = ?e, workflow = %wf.id, "research event: create instance failed");
                continue;
            }
        };

        let context = json!({
            "event": RESEARCH_COLLECTED_EVENT,
            "source": source,
            "url": url,
            "research_item_id": item_id.to_string(),
            "captured_at": Utc::now().to_rfc3339(),
        });
        let ctx = crate::execution::StepContext {
            source: source.to_string(),
            campaign_slug: RESEARCH_COLLECTED_EVENT.to_string(),
            contact: json!({}),
            data: Some(payload.clone()),
            source_entry_id: Some(item_id.to_string()),
            context,
        };

        match crate::execution::execute_steps(state, aid, wf.id, instance_id, &ctx).await {
            Ok(outcome) => {
                tracing::info!(
                    workflow = %wf.id,
                    instance = %instance_id,
                    status = %outcome.status,
                    steps = outcome.steps.len(),
                    "research.item.collected: workflow ran"
                );
                triggered += 1;
            }
            Err(e) => {
                tracing::warn!(error = ?e, workflow = %wf.id, "research event: execute_steps failed");
            }
        }
    }

    triggered
}
