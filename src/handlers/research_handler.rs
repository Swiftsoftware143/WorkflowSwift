//! The extension's collected-data door (kanban t_1012c99a → t_a210cdb0).
//!
//! DIRECTION (David 2026-12-09): the extension PULLS data and PUSHES rows; a workflow never runs
//! the extension and never waits on a browser. This module is the store + engine half of that
//! split:
//!
//!   * `POST /bridge/research`  — the collector pushes a RECORD. It lands in `research_items`
//!     (deduped by (tenant, record_type, external_ref_id)), a `research_outbox` job row lands in
//!     the SAME transaction, and the push answers **202** — the workflow runs later in the
//!     research worker, never in the browser's request. The row's PII-free summary is broadcast
//!     over SSE.
//!   * `GET  /bridge/research`  — list this account's ACTIVE records (archived/expired excluded).
//!   * `GET  /bridge/events`    — SSE: subscribe to this tenant's research arrivals (summary only).
//!   * `POST /bridge/collect`   — the \"Collect now\" button: enqueue a `collect` task the extension
//!     picks up on its next poll.
//!
//! Presence: the extension's ~30s poll of `GET /bridge/commands` and its one-shot `GET
//! /bridge/status` both stamp `accounts.extension_last_seen_at` (see [`crate::handlers::
//! bridge_handler`]); this module reads that column to decide connected vs offline.

use std::convert::Infallible;

use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::sse::{Event, KeepAlive, Sse},
    response::IntoResponse,
    Extension,
};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use tokio_stream::wrappers::errors::BroadcastStreamRecvError;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::error::{ApiResult, AppError};
use crate::models::workflow::Workflow;
use crate::AppState;

/// A full page dump must not blow the row: refuse a payload larger than this (2 MiB — the card's
/// \"body cap 2 MB\", held just under the app's own 2 MiB + 64 KiB request-body ceiling so the
/// envelope never trips the global limit before the handler can say so).
const RESEARCH_PAYLOAD_MAX_BYTES: usize = 2 * 1024 * 1024;

/// `indexable_meta` is meant to stay small and queryable (it is GIN-indexed): company, title,
/// naics, due_date, agency — not full text. Cap it so the index stays cheap.
const INDEXABLE_META_MAX_BYTES: usize = 64 * 1024;

/// Per-tenant cap on *pending/delivered* `collect` tasks, so one account cannot flood its own
/// queue with thousands of \"open this page\" commands the extension will never get to.
const COLLECT_QUEUE_CAP: i64 = 100;

/// The extension is \"connected\" while its last heartbeat is within this window. It polls every
/// ~30s; five minutes is a generous, honest bound.
const EXTENSION_ONLINE_WINDOW_MINUTES: i64 = 5;

/// The event name the corrected direction specifies. A workflow bound to this event sets
/// `trigger_type = 'event'` and `trigger_config.event = 'research.item.collected'`.
pub const RESEARCH_COLLECTED_EVENT: &str = "research.item.collected";

/// The record_type ENUM's legal labels (migrations/160). Never extend this list without a
/// matching migration of the enum type.
const RECORD_TYPES: &[&str] = &["contact_lead", "gov_contract", "generic_page"];

/// Default per-tenant research storage cap in MiB, when neither `RESEARCH_STORAGE_CAP_MB` nor a
/// plan's `plan_tiers.features->>'research_storage_mb'` overrides it. A capacity gate, never
/// per-message metering: one number for the whole tenant, checked against the sum of stored bytes.
const DEFAULT_RESEARCH_STORAGE_CAP_MB: u64 = 512;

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
    /// Where the item came from: \"extension\", a marketplace slug, etc. Defaults to \"extension\".
    #[serde(default)]
    pub source: Option<String>,
    pub url: Option<String>,
    /// Optional capture timestamp; defaults to NOW().
    pub captured_at: Option<String>,
    /// The collected data. Free-form object (the full page text / lead fields / contract body).
    #[serde(default)]
    pub payload: Option<Value>,
    /// Legacy per-tenant dedupe key. Accepted as an alias for `external_ref_id`.
    pub dedupe_key: Option<String>,
    /// The blueprint's typed record: `contact_lead | gov_contract | generic_page`.
    pub record_type: Option<String>,
    /// Origin host. When absent, derived from `url`.
    pub source_domain: Option<String>,
    /// The blueprint's canonical dedupe key: UNIQUE (tenant, record_type, external_ref_id).
    pub external_ref_id: Option<String>,
    /// Small queryable summary (company/title/naics/due_date/agency) — GIN-indexed, NOT full text.
    #[serde(default)]
    pub indexable_meta: Option<Value>,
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
    record_type: String,
    source_domain: Option<String>,
    external_ref_id: Option<String>,
    indexable_meta: Value,
    archived_at: Option<DateTime<Utc>>,
    pinned: bool,
    workflow_id: Option<Uuid>,
    created_at: DateTime<Utc>,
}

/// `POST /bridge/research` — push a record, write the outbox job in the SAME transaction, answer
/// 202, and broadcast the PII-free summary over SSE. The workflow runs later in the worker.
pub async fn push_research(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<ResearchPush>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    // Per-tenant ingest ceiling (kanban t_a210cdb0): a runaway collector is throttled here, not
    // out of the tenant's whole console budget.
    if state
        .research_ingest_limiters
        .for_account(&claims.aid)
        .check()
        .is_err()
    {
        return Err(AppError::TooManyRequests(
            "research ingest rate limit exceeded — slow the collector down".into(),
        ));
    }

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

    let record_type = match req
        .record_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(rt) if RECORD_TYPES.contains(&rt) => rt.to_string(),
        Some(_) => {
            return Err(AppError::BadRequest(format!(
                "record_type must be one of {RECORD_TYPES:?}"
            )))
        }
        None => "generic_page".to_string(),
    };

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

    let indexable_meta = req
        .indexable_meta
        .clone()
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    if !indexable_meta.is_object() {
        return Err(AppError::BadRequest(
            "indexable_meta must be a JSON object".into(),
        ));
    }
    let meta_bytes = serde_json::to_vec(&indexable_meta)
        .map_err(|e| AppError::BadRequest(format!("indexable_meta is not valid JSON: {e}")))?;
    if meta_bytes.len() > INDEXABLE_META_MAX_BYTES {
        return Err(AppError::BadRequest(format!(
            "indexable_meta is too large ({} bytes; limit is {INDEXABLE_META_MAX_BYTES} bytes)",
            meta_bytes.len()
        )));
    }

    let url = req.url.as_deref().map(str::trim).filter(|s| !s.is_empty());

    let source_domain = req
        .source_domain
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| url.and_then(domain_of));
    if let Some(d) = &source_domain {
        if d.len() > 253 {
            return Err(AppError::BadRequest(
                "source_domain is too long (max 253 chars)".into(),
            ));
        }
    }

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

    // Canonical dedupe key: the blueprint's `external_ref_id`, with the legacy `dedupe_key` as an
    // alias so the already-shipped extension keeps working. A NULL key is never deduped.
    let external_ref_id = req
        .external_ref_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| dedupe_key.map(str::to_string));
    if let Some(r) = &external_ref_id {
        if r.len() > 255 {
            return Err(AppError::BadRequest(
                "external_ref_id is too long (max 255 chars)".into(),
            ));
        }
    }

    // Storage capacity gate: the tenant's total research bytes, against its plan cap (or the
    // default). Checked BEFORE the insert so a full tenant is refused cleanly.
    let cap = research_storage_cap_bytes(&state, aid).await;
    let used = research_storage_used(&state, aid).await?;
    let incoming = payload_bytes.len() as u64 + meta_bytes.len() as u64;
    if used.saturating_add(incoming) > cap {
        return Err(AppError::PayloadTooLarge(format!(
            "research storage cap reached ({used} of {cap} bytes used; this record would add {incoming} bytes)"
        )));
    }

    let id = Uuid::new_v4();

    // The PII-free summary broadcast over SSE: ids + indexable_meta, never the payload.
    let summary = json!({
        "id": id,
        "record_type": record_type,
        "source_domain": source_domain,
        "external_ref_id": external_ref_id,
        "captured_at": captured_at,
        "meta": indexable_meta,
    });

    let mut tx = state
        .db
        .begin()
        .await
        .map_err(|e| AppError::Internal(format!("begin research tx: {e}")))?;

    // ON CONFLICT DO NOTHING on the partial unique index: a repeat of the same
    // (tenant, record_type, external_ref_id) is a no-op, so a re-push neither duplicates the row
    // nor re-fires the event. rows_affected() distinguishes the two.
    let inserted = if external_ref_id.is_some() {
        sqlx::query(
            r#"INSERT INTO research_items
                  (id, tenant_id, source, url, captured_at, payload, dedupe_key, record_type, source_domain, external_ref_id, indexable_meta)
               VALUES ($1, $2, $3, $4, $5, $6::jsonb, $7, $8::research_record_type, $9, $10, $11::jsonb)
               ON CONFLICT (tenant_id, record_type, external_ref_id) WHERE external_ref_id IS NOT NULL DO NOTHING"#,
        )
        .bind(id)
        .bind(aid)
        .bind(&source)
        .bind(url)
        .bind(captured_at)
        .bind(&payload)
        .bind(dedupe_key)
        .bind(&record_type)
        .bind(source_domain.clone())
        .bind(external_ref_id.clone())
        .bind(&indexable_meta)
        .execute(&mut *tx)
        .await
    } else {
        sqlx::query(
            r#"INSERT INTO research_items
                  (id, tenant_id, source, url, captured_at, payload, dedupe_key, record_type, source_domain, external_ref_id, indexable_meta)
               VALUES ($1, $2, $3, $4, $5, $6::jsonb, $7, $8::research_record_type, $9, $10, $11::jsonb)"#,
        )
        .bind(id)
        .bind(aid)
        .bind(&source)
        .bind(url)
        .bind(captured_at)
        .bind(&payload)
        .bind(dedupe_key)
        .bind(&record_type)
        .bind(source_domain.clone())
        .bind(external_ref_id.clone())
        .bind(&indexable_meta)
        .execute(&mut *tx)
        .await
    }
    .map_err(|e| AppError::Internal(format!("insert research item: {e}")))?;

    if inserted.rows_affected() == 0 {
        tx.rollback()
            .await
            .map_err(|e| AppError::Internal(format!("rollback research tx: {e}")))?;
        return Ok((
            StatusCode::OK,
            Json(json!({
                "inserted": false,
                "deduplicated": true,
                "message": "a record with this external_ref_id was already collected",
            })),
        ));
    }

    // Transactional outbox: the job row commits in the SAME transaction as the record, so a
    // committed record can never be lost to the workflow engine.
    sqlx::query(
        r#"INSERT INTO research_outbox (tenant_id, research_item_id, source, summary)
           VALUES ($1, $2, $3, $4::jsonb)"#,
    )
    .bind(aid)
    .bind(id)
    .bind(&source)
    .bind(&summary)
    .execute(&mut *tx)
    .await
    .map_err(|e| AppError::Internal(format!("insert research outbox: {e}")))?;

    tx.commit()
        .await
        .map_err(|e| AppError::Internal(format!("commit research tx: {e}")))?;

    // Broadcast AFTER commit, so a subscriber never sees a row that rolled back.
    state.research_events.publish(aid, summary);

    Ok((
        StatusCode::ACCEPTED,
        Json(json!({
            "inserted": true,
            "accepted": true,
            "item": {
                "id": id,
                "record_type": record_type,
                "source_domain": source_domain,
                "external_ref_id": external_ref_id,
                "source": source,
                "url": url,
                "captured_at": captured_at,
            },
            "event": RESEARCH_COLLECTED_EVENT,
            "note": "queued; the bound workflow runs in the background",
        })),
    ))
}

/// `GET /bridge/research` — list this account's ACTIVE records (archived/expired excluded),
/// newest first.
pub async fn list_research_items(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let items = sqlx::query_as::<_, ResearchItem>(
        r#"SELECT id, tenant_id, source, url, captured_at, payload, dedupe_key,
                  record_type::text AS record_type, source_domain, external_ref_id,
                  indexable_meta, archived_at, pinned, workflow_id, created_at
             FROM research_items
            WHERE tenant_id = $1
              AND archived_at IS NULL
            ORDER BY captured_at DESC, created_at DESC
            LIMIT 500"#,
    )
    .bind(aid)
    .fetch_all(&state.db)
    .await
    .map_err(|e| AppError::Internal(format!("list research items: {e}")))?;

    Ok(Json(json!({ "items": items, "count": items.len() })))
}

/// `GET /bridge/events` — SSE: stream this tenant's research arrivals (summary only, never the
/// payload). The dashboard subscribes and repaints without a reload.
pub async fn stream_research_events(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let rx = state.research_events.subscribe(aid);

    let stream = BroadcastStream::new(rx).map(|res| {
        let ev = match res {
            Ok(summary) => Event::default()
                .event(RESEARCH_COLLECTED_EVENT)
                .json_data(summary)
                .unwrap_or_else(|_| Event::default().event("error").data("{}")),
            Err(BroadcastStreamRecvError::Lagged(_)) => {
                Event::default().event("lagged").data("{\"dropped\":true}")
            }
        };
        Ok::<_, Infallible>(ev)
    });

    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

/// `POST /bridge/collect` — the \"Collect now\" button. Enqueue a `collect` task the extension picks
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

    // A \"harmless\" collect opens the page and returns its title; refuse anything that is not a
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

/// The host of a URL, without scheme/port/path/`www.` prefix. A tiny parser so this module does
/// not pull in a URL crate for one field.
fn domain_of(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let host_port = rest.split('/').next()?;
    let host = host_port.split(':').next()?.trim();
    if host.is_empty() {
        return None;
    }
    Some(host.trim_start_matches("www.").to_string())
}

/// The tenant's research storage cap in bytes: `plan_tiers.features->>'research_storage_mb'` via
/// the canonical plan resolver, else `RESEARCH_STORAGE_CAP_MB`, else the default. A capacity gate,
/// never per-message metering.
async fn research_storage_cap_bytes(state: &AppState, aid: Uuid) -> u64 {
    let default_mb: u64 = std::env::var("RESEARCH_STORAGE_CAP_MB")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(DEFAULT_RESEARCH_STORAGE_CAP_MB);

    let plan_mb = match crate::features::resolve_plan_id(&state.db, aid).await {
        Ok(Some(pid)) => sqlx::query_scalar::<_, String>(
            "SELECT COALESCE(features->>'research_storage_mb', '') FROM plan_tiers WHERE id = $1",
        )
        .bind(pid)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|v| *v > 0),
        _ => None,
    };

    plan_mb.unwrap_or(default_mb).saturating_mul(1024 * 1024)
}

/// The tenant's current research storage footprint (payload + indexable_meta bytes), in bytes.
async fn research_storage_used(state: &AppState, aid: Uuid) -> Result<u64, AppError> {
    let used: i64 = sqlx::query_scalar(
        r#"SELECT COALESCE(SUM(pg_column_size(payload) + pg_column_size(indexable_meta)), 0)::bigint
             FROM research_items WHERE tenant_id = $1"#,
    )
    .bind(aid)
    .fetch_one(&state.db)
    .await
    .map_err(|e| AppError::Internal(format!("research storage census: {e}")))?;
    Ok(used.max(0) as u64)
}

/// Fire the `research.item.collected` event: run every active workflow of THIS tenant whose trigger
/// is bound to the event (and, when the workflow names one, this item's source). Returns the number
/// of workflows started. A failing workflow step is that workflow's own outcome and never fails the
/// push — the row is already stored. Called by the research worker (never the request) so the push's
/// 202 is honest.
pub(crate) async fn fire_research_event(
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
