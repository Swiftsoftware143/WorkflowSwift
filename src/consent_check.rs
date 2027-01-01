//! ConsentLayer SHADOW two-check wiring (kanban t_279c1e69).
//!
//! Every WorkflowSwift workflow send step (a Notify step on `email` or `sms`) asks the shared
//! consent service (`POST {CONSENT_LAYER_URL}/v1/contact-checks`) TWICE per message, from the ONE
//! place a Notify message is sent (`crate::notify::deliver` — the in-process engine and the n8n
//! mirror's `POST /api/v1/notify/dispatch` both go through it):
//!
//!   * **queue** — before the send is queued for a recipient (for every recipient, before any
//!     send is prepared);
//!   * **send** — again immediately before the message is handed to the provider.
//!
//! The answer is recorded in `consent_check_log` and in the log line.
//!
//! The rules, taken straight from the card:
//!
//! * `allowed: true` → send.
//! * `allowed: false` with `must_block: true` → STOP the step, even in shadow (a suppression — an
//!   opt-out, a hard bounce, a complaint — always stops the message). The step is not retried.
//! * `allowed: false` with `must_block: false` (shadow stage) → LOG AND CONTINUE. Shadow means the
//!   answer is recorded, not enforced.
//! * any error, timeout or unreadable reply → FAIL CLOSED: do not send. The check is one POST
//!   with no retry loop — a retry is a new decision, and a denied decision is never retried.
//! * the decision's TTL is 60 seconds (`valid_until`). No sender reuses a decision after it: the
//!   only decisions used are the two fresh answers this message asked for, so a stale (>60 s)
//!   answer is re-checked at the second point.
//!
//! The credential is a `system_integration` ConsentLayer credential for source system
//! `workflowswift`; it lives in the WorkflowSwift environment (`CONSENT_LAYER_URL`,
//! `CONSENT_LAYER_TOKEN`, optional `CONSENT_LAYER_TIMEOUT_MS`), never in code. WorkflowSwift is a
//! relay source system — it cannot vouch for consent (`can_grant` false) — so nothing here ever
//! records a consent or suppression event; the check only asks. Every check from every workspace
//! is recorded against the mapped consent tenant (`workflowswift:<account uuid>`) until
//! per-workspace mapping (one credential per workspace) lands.

use sqlx::PgPool;
use uuid::Uuid;

pub const ENV_URL: &str = "CONSENT_LAYER_URL";
pub const ENV_TOKEN: &str = "CONSENT_LAYER_TOKEN";
pub const ENV_TIMEOUT_MS: &str = "CONSENT_LAYER_TIMEOUT_MS";

/// The service answers within a second or two; a sender waiting longer than this has already
/// failed closed, so the whole call is bounded.
const DEFAULT_TIMEOUT_MS: u64 = 2_000;

/// The service's decision is valid for 60 seconds (`valid_until`). A decision older than this is
/// never reused — the sender asks again.
pub const DECISION_TTL_SECONDS: i64 = 60;

/// A workflow notification goes to the account's own people, about something the account chose to
/// send — the consent service's `service` purpose.
pub const PURPOSE_WORKFLOW_NOTIFY: &str = "service";

/// Which of the two checks this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Point {
    /// Before the send is queued for a recipient.
    Queue,
    /// Immediately before the message is handed to the provider.
    Send,
}

impl Point {
    pub fn as_str(&self) -> &'static str {
        match self {
            Point::Queue => "queue",
            Point::Send => "send",
        }
    }
}

/// What the service answered, in the sender's terms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Allowed,
    Denied,
    /// The check could not be made (unconfigured, unreachable, timed out, non-2xx, unreadable).
    /// Always a NO for the sender — fail closed.
    Error,
}

impl Outcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            Outcome::Allowed => "allowed",
            Outcome::Denied => "denied",
            Outcome::Error => "error",
        }
    }
}

pub struct CheckRequest<'a> {
    /// The workspace this row is logged under.
    pub tenant_id: Uuid,
    pub channel: &'a str,         // "email" | "sms"
    pub purpose: &'a str,         // ConsentLayer purpose vocabulary
    pub identifier_kind: &'a str, // "email" | "phone"
    pub identifier: &'a str,
    pub workflow_id: Option<Uuid>,
    pub step_index: Option<i32>,
    pub campaign_ref: Option<&'a str>,
    pub workflow_ref: Option<&'a str>,
    pub correlation_key: &'a str,
    pub point: Point,
}

#[derive(Debug, Clone)]
pub struct CheckDecision {
    pub outcome: Outcome,
    pub allowed: bool,
    pub code: Option<String>,
    pub decision_id: Option<Uuid>,
    pub reason: Option<String>,
    pub enforcement_mode: Option<String>,
    pub must_block: bool,
    pub error: Option<String>,
    pub valid_until: Option<chrono::DateTime<chrono::Utc>>,
}

/// The ConsentLayer purpose for a WorkflowSwift send. Every Notify step reaches only the account's
/// own people and tells them about something the account chose to send, so it is `service`.
pub fn purpose_for_notify() -> &'static str {
    PURPOSE_WORKFLOW_NOTIFY
}

/// A correlation key that ties the two checks of one message together in the log without ever
/// putting an address in it. One key per (workspace, workflow, step, channel, recipient): the two
/// checks of one send share it, so the consent service numbers them `attempt` 1 and 2, and a step
/// that kept retrying a denied send against the same recipient would climb past the monitor's
/// threshold for ONE key (scripts/monitor.sql rule 5).
pub fn correlation_key(
    tenant_id: Uuid,
    workflow_id: Option<Uuid>,
    step_index: Option<i32>,
    channel: &str,
    identifier: &str,
) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(tenant_id.as_bytes());
    h.update(b"|");
    h.update(
        workflow_id
            .map(|w| w.to_string())
            .unwrap_or_default()
            .as_bytes(),
    );
    h.update(b"|");
    h.update(
        step_index
            .map(|s| s.to_string())
            .unwrap_or_default()
            .as_bytes(),
    );
    h.update(b"|");
    h.update(channel.trim().as_bytes());
    h.update(b"|");
    h.update(identifier.trim().to_ascii_lowercase().as_bytes());
    let digest = h.finalize();
    format!("workflowswift/{}", hex::encode(&digest[..12]))
}

pub fn service_url() -> Option<String> {
    let raw = std::env::var(ENV_URL).ok()?;
    let trimmed = raw.trim().trim_end_matches('/').to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

pub fn credential() -> Option<String> {
    let raw = std::env::var(ENV_TOKEN).ok()?;
    let trimmed = raw.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn timeout_ms() -> u64 {
    std::env::var(ENV_TIMEOUT_MS)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(DEFAULT_TIMEOUT_MS)
}

/// The answer's own `valid_until` is 60 s out; a decision older than that is never reused.
pub fn decision_is_fresh(decided_at: chrono::DateTime<chrono::Utc>) -> bool {
    chrono::Utc::now()
        .signed_duration_since(decided_at)
        .num_seconds()
        < DECISION_TTL_SECONDS
}

/// Does this decision stop the send?
///
/// Shadow stage: only `must_block: true` stops a denial (a suppression always stops). Any error
/// fails closed — the sender does not send a message it could not check.
pub fn blocks(decision: &CheckDecision) -> bool {
    match decision.outcome {
        Outcome::Allowed => false,
        Outcome::Denied => decision.must_block,
        Outcome::Error => true,
    }
}

fn error_decision(error: String) -> CheckDecision {
    CheckDecision {
        outcome: Outcome::Error,
        allowed: false,
        code: None,
        decision_id: None,
        reason: None,
        enforcement_mode: None,
        must_block: false,
        error: Some(error),
        valid_until: None,
    }
}

/// ONE POST, NO RETRY LOOP — a denial is a decision, a retry is a new decision. Errors are never
/// recorded as allowed.
pub async fn run_check(req: &CheckRequest<'_>) -> CheckDecision {
    let Some(base) = service_url() else {
        return error_decision(format!("consent layer not configured ({ENV_URL} unset)"));
    };
    let Some(token) = credential() else {
        return error_decision(format!("consent layer not configured ({ENV_TOKEN} unset)"));
    };

    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(timeout_ms()))
        .build()
    {
        Ok(c) => c,
        Err(e) => return error_decision(format!("failed to build http client: {e}")),
    };

    let mut body = serde_json::json!({
        "subject": {"identifier": {"kind": req.identifier_kind, "value": req.identifier.trim()}},
        "channel": req.channel,
        "purpose": req.purpose,
        "correlation_key": req.correlation_key,
    });
    if let Some(wf) = req.workflow_ref {
        if !wf.trim().is_empty() {
            body["workflow_ref"] = serde_json::json!(wf.trim());
        }
    }
    if let Some(campaign) = req.campaign_ref {
        if !campaign.trim().is_empty() {
            body["campaign_ref"] = serde_json::json!(campaign.trim());
        }
    }

    let resp = match client
        .post(format!("{base}/v1/contact-checks"))
        .bearer_auth(&token)
        .json(&body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return error_decision(format!("contact check failed: {e}")),
    };

    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();

    if !status.is_success() {
        let error = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| {
                let code = v.get("error")?.get("code")?.as_str()?.to_string();
                let message = v.get("error")?.get("message")?.as_str()?.to_string();
                Some(format!("HTTP {status}: {code} {message}"))
            })
            .unwrap_or_else(|| {
                let snippet: String = text.chars().take(200).collect();
                format!("HTTP {status}: {snippet}")
            });
        return error_decision(error);
    }

    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return error_decision("unreadable reply".to_string());
    };
    let Some(allowed) = v.get("allowed").and_then(|a| a.as_bool()) else {
        return error_decision("unreadable reply".to_string());
    };

    let decision_id = v
        .get("decision_id")
        .and_then(|d| d.as_str())
        .and_then(|s| Uuid::parse_str(s).ok());
    let code = v.get("code").and_then(|c| c.as_str()).map(str::to_string);
    let reason = v.get("reason").and_then(|r| r.as_str()).map(str::to_string);
    let enforcement_mode = v
        .get("enforcement_mode")
        .and_then(|m| m.as_str())
        .map(str::to_string);
    let must_block = v
        .get("must_block")
        .and_then(|m| m.as_bool())
        .unwrap_or(false);
    let valid_until = v
        .get("valid_until")
        .and_then(|u| u.as_str())
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&chrono::Utc));

    CheckDecision {
        outcome: if allowed {
            Outcome::Allowed
        } else {
            Outcome::Denied
        },
        allowed,
        code,
        decision_id,
        reason,
        enforcement_mode,
        must_block,
        error: None,
        valid_until,
    }
}

/// The helper every WorkflowSwift Notify sender calls: builds the check for one address at
/// `point` (Queue before the send is queued, Send immediately before the provider call).
pub async fn gate_notify(
    pool: &PgPool,
    tenant_id: Uuid,
    workflow_id: Option<Uuid>,
    step_index: Option<i32>,
    channel: &str,
    identifier: &str,
    point: Point,
) -> Option<String> {
    let kind = match channel {
        "sms" => "phone",
        _ => "email",
    };
    let key = correlation_key(tenant_id, workflow_id, step_index, channel, identifier);
    let workflow_ref = workflow_id.map(|w| {
        format!(
            "workflowswift:{w}/step:{}",
            step_index
                .map(|s| s.to_string())
                .unwrap_or_else(|| "?".into())
        )
    });
    let req = CheckRequest {
        tenant_id,
        channel,
        purpose: purpose_for_notify(),
        identifier_kind: kind,
        identifier,
        workflow_id,
        step_index,
        campaign_ref: None,
        workflow_ref: workflow_ref.as_deref(),
        correlation_key: &key,
        point,
    };
    gate(pool, &req).await
}

/// Run the check, record the answer in `consent_check_log`, and answer the refusal sentence ONLY
/// when the decision stops the send (see [`blocks`]). A failed log insert is a `tracing::warn!`
/// and never changes the send.
pub async fn gate(pool: &PgPool, req: &CheckRequest<'_>) -> Option<String> {
    let decision = run_check(req).await;
    let blocked = blocks(&decision);

    crate::db::tenant_scope(req.tenant_id, log_decision(pool, req, &decision, blocked)).await;

    tracing::info!(
        point = req.point.as_str(),
        channel = req.channel,
        purpose = req.purpose,
        outcome = decision.outcome.as_str(),
        decision_id = ?decision.decision_id,
        enforcement_mode = ?decision.enforcement_mode,
        must_block = decision.must_block,
        blocked,
        tenant_id = %req.tenant_id,
        workflow_id = ?req.workflow_id,
        step = ?req.step_index,
        "consent check"
    );

    if blocked {
        Some(
            decision
                .reason
                .clone()
                .or_else(|| decision.error.clone())
                .unwrap_or_else(|| format!("consent check withheld this {} message", req.channel)),
        )
    } else {
        None
    }
}

async fn log_decision(
    pool: &PgPool,
    req: &CheckRequest<'_>,
    decision: &CheckDecision,
    blocked: bool,
) {
    let result = sqlx::query(
        "INSERT INTO consent_check_log \
         (tenant_id, point, channel, purpose, identifier_kind, identifier, workflow_id, step_index, \
          campaign_ref, workflow_ref, correlation_key, outcome, allowed, decision_id, code, reason, \
          enforcement_mode, must_block, blocked, error) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20)",
    )
    .bind(req.tenant_id)
    .bind(req.point.as_str())
    .bind(req.channel)
    .bind(req.purpose)
    .bind(req.identifier_kind)
    .bind(req.identifier.trim())
    .bind(req.workflow_id)
    .bind(req.step_index)
    .bind(req.campaign_ref)
    .bind(req.workflow_ref)
    .bind(req.correlation_key)
    .bind(decision.outcome.as_str())
    .bind(decision.allowed)
    .bind(decision.decision_id)
    .bind(decision.code.as_deref())
    .bind(decision.reason.as_deref())
    .bind(decision.enforcement_mode.as_deref())
    .bind(decision.must_block)
    .bind(blocked)
    .bind(decision.error.as_deref())
    .execute(pool)
    .await;

    if let Err(e) = result {
        tracing::warn!(
            tenant_id = %req.tenant_id,
            "consent_check: failed to log decision: {e}"
        );
    }
}

// ── the console read: GET /api/v1/notify/consent-checks ─────────────────────────────────────────

#[derive(Debug, serde::Serialize, sqlx::FromRow)]
pub struct ConsentCheckRow {
    pub id: Uuid,
    pub point: String,
    pub channel: String,
    pub purpose: String,
    pub identifier: String,
    pub workflow_id: Option<Uuid>,
    pub step_index: Option<i32>,
    pub campaign_ref: Option<String>,
    pub outcome: String,
    pub allowed: bool,
    pub decision_id: Option<Uuid>,
    pub code: Option<String>,
    pub reason: Option<String>,
    pub enforcement_mode: Option<String>,
    pub must_block: bool,
    pub blocked: bool,
    pub error: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

/// `GET /api/v1/notify/consent-checks` — the newest ConsentLayer answers for this workspace,
/// newest first (500 at most). Session-scoped to the caller's own account.
pub async fn list_checks(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
    axum::Extension(claims): axum::Extension<crate::auth::models::Claims>,
) -> crate::error::ApiResult<axum::response::Response> {
    use axum::response::IntoResponse as _;
    let tenant_id =
        Uuid::parse_str(&claims.aid).map_err(|_| crate::error::AppError::Unauthorized)?;
    let rows = sqlx::query_as::<_, ConsentCheckRow>(
        "SELECT id, point, channel, purpose, identifier, workflow_id, step_index, campaign_ref, \
                outcome, allowed, decision_id, code, reason, enforcement_mode, must_block, blocked, \
                error, created_at \
           FROM consent_check_log WHERE tenant_id = $1 \
          ORDER BY created_at DESC LIMIT 500",
    )
    .bind(tenant_id)
    .fetch_all(&state.db)
    .await?;
    Ok(axum::Json(serde_json::json!({ "checks": rows })).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decision_of(outcome: Outcome, must_block: bool) -> CheckDecision {
        CheckDecision {
            outcome,
            allowed: outcome == Outcome::Allowed,
            code: None,
            decision_id: None,
            reason: None,
            enforcement_mode: None,
            must_block,
            error: None,
            valid_until: None,
        }
    }

    #[test]
    fn allowed_never_blocks() {
        assert!(!blocks(&decision_of(Outcome::Allowed, false)));
        assert!(!blocks(&decision_of(Outcome::Allowed, true)));
    }

    #[test]
    fn shadow_denial_logs_and_continues_unless_must_block() {
        assert!(!blocks(&decision_of(Outcome::Denied, false)));
        assert!(blocks(&decision_of(Outcome::Denied, true)));
    }

    #[test]
    fn error_fails_closed() {
        assert!(blocks(&decision_of(Outcome::Error, false)));
        assert!(blocks(&decision_of(Outcome::Error, true)));
    }

    #[test]
    fn correlation_key_is_stable_across_the_two_points_and_has_no_address() {
        let t = Uuid::from_u128(42);
        let w = Uuid::from_u128(7);
        let a = correlation_key(t, Some(w), Some(1), "email", "Probe@Example.invalid");
        let b = correlation_key(t, Some(w), Some(1), "email", "probe@example.invalid");
        assert_eq!(a, b, "the same message's two checks share one key");
        assert!(a.starts_with("workflowswift/"));
        assert!(!a.contains('@'), "no address in the key");
        assert_ne!(
            a,
            correlation_key(t, Some(w), Some(2), "email", "probe@example.invalid")
        );
        assert_ne!(
            a,
            correlation_key(t, Some(w), Some(1), "sms", "probe@example.invalid")
        );
    }

    #[test]
    fn a_decision_is_fresh_only_within_its_ttl() {
        let now = chrono::Utc::now();
        assert!(decision_is_fresh(now - chrono::Duration::seconds(30)));
        assert!(!decision_is_fresh(now - chrono::Duration::seconds(61)));
    }

    #[test]
    fn notify_purpose_is_service() {
        assert_eq!(purpose_for_notify(), "service");
    }
}
