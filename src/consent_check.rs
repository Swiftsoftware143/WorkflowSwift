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
//! The credentials are per-account `system_integration` ConsentLayer credentials for source system
//! `workflowswift`, one per consent tenant `workflowswift:<account uuid>`. They live in the
//! WorkflowSwift environment: `CONSENT_LAYER_URL`, `CONSENT_LAYER_TENANTS` (a JSON map account
//! uuid → `{token, consent_tenant_id, credential_id}`), optional `CONSENT_LAYER_TIMEOUT_MS` —
//! never in code. WorkflowSwift is a relay source system — it cannot vouch for consent
//! (`can_grant` false) — so it never records a GRANT.
//!
//! * **A check uses the account's OWN credential** ([`credential_for`]): the decision, and the
//!   suppressions it is judged against, belong to that account's consent tenant and to no other.
//! * **The app-wide do-not-mail list pushes with the platform tenant's credential.** This app
//!   mails as itself, so its local opt-out list is ONE list (`compliance::PLATFORM_TENANT`,
//!   `00000000-0000-0000-0000-000000000001`), and its consent tenant
//!   (`workflowswift:00000000-…-000000000001`) is the one that holds the opt-outs backfilled from
//!   the old platform tenant. `push_suppression` posts under that tenant so the pushed record
//!   sits where the app-wide list already lives.
//! * **An account with no entry (`CONSENT_LAYER_TENANTS` has no row for it)** uses the platform
//!   tenant's credential and logs a WARN naming the account — never another customer's
//!   credential, never the retired single SwiftSoftware token. With neither entry present the
//!   check records an error decision and the send fails closed.
//! * **A completed-send report** (`POST /v1/send-reports`, see [`report_send`]) goes back with
//!   the same account credential that made the Send-point decision it reports on.

use sqlx::PgPool;
use std::collections::HashMap;
use uuid::Uuid;

pub const ENV_URL: &str = "CONSENT_LAYER_URL";
pub const ENV_TENANTS: &str = "CONSENT_LAYER_TENANTS";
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

/// One account's ConsentLayer credential, from `CONSENT_LAYER_TENANTS`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TenantCredential {
    pub token: String,
    pub consent_tenant_id: String,
    pub credential_id: String,
}

/// Parse `CONSENT_LAYER_TENANTS`: a JSON object keyed by WorkflowSwift account uuid, each value
/// `{"token": "...", "consent_tenant_id": "...", "credential_id": "..."}`. Keys are lowercased;
/// an entry without a token is dropped (it could not authenticate).
fn parse_tenants(raw: &str) -> HashMap<String, TenantCredential> {
    let mut out = HashMap::new();
    let parsed: serde_json::Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(error = %e, "{ENV_TENANTS} is not valid JSON — no account credentials");
            return out;
        }
    };
    let Some(map) = parsed.as_object() else {
        return out;
    };
    for (tenant, v) in map {
        let token = v
            .get("token")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if token.is_empty() {
            continue;
        }
        out.insert(
            tenant.trim().to_lowercase(),
            TenantCredential {
                token,
                consent_tenant_id: v
                    .get("consent_tenant_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                credential_id: v
                    .get("credential_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string(),
            },
        );
    }
    out
}

fn tenants() -> HashMap<String, TenantCredential> {
    match std::env::var(ENV_TENANTS) {
        Ok(raw) => parse_tenants(&raw),
        Err(_) => HashMap::new(),
    }
}

/// Resolve `tenant_id` against a parsed map. Returns the credential and whether it is the
/// platform-tenant fallback (true = the account had no entry of its own).
fn resolve_credential(
    map: &HashMap<String, TenantCredential>,
    tenant_id: Uuid,
) -> Option<(TenantCredential, bool)> {
    let key = tenant_id.to_string().to_lowercase();
    if let Some(c) = map.get(&key) {
        return Some((c.clone(), false));
    }
    let platform_key = crate::compliance::PLATFORM_TENANT
        .to_string()
        .to_lowercase();
    map.get(&platform_key).cloned().map(|c| (c, true))
}

/// The credential WorkflowSwift presents for `tenant_id` — an account id for a check, the app's
/// platform tenant (`compliance::PLATFORM_TENANT`) for the app-wide do-not-mail list.
///
/// An account with no entry of its own falls back to the PLATFORM tenant's credential (the tenant
/// that owns the app's one do-not-mail list, `workflowswift:00000000-…-000000000001`) and says so
/// at WARN level naming the account. It never uses another account's credential and never the
/// retired single SwiftSoftware token. When neither entry is configured the caller records an
/// error decision and the send fails closed.
pub fn credential_for(tenant_id: Uuid) -> Option<TenantCredential> {
    let map = tenants();
    match resolve_credential(&map, tenant_id) {
        Some((cred, false)) => Some(cred),
        Some((cred, true)) => {
            tracing::warn!(
                tenant_id = %tenant_id,
                consent_tenant_id = %cred.consent_tenant_id,
                "account has no ConsentLayer credential of its own; using the platform tenant credential"
            );
            Some(cred)
        }
        None => None,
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
    let Some(cred) = credential_for(req.tenant_id) else {
        return error_decision(format!(
            "consent layer not configured: no credential for this account ({ENV_TENANTS})"
        ));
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
        .bearer_auth(&cred.token)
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
) -> GateOutcome {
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

/// What one check handed back to the sender: the refusal sentence ONLY when the decision stops the
/// send (see [`blocks`]) and the service's `decision_id` (None when the check could not run — there
/// is nothing to report then). `decision_id` is what the completed-send report keys off.
#[derive(Debug, Clone)]
pub struct GateOutcome {
    pub block: Option<String>,
    pub decision_id: Option<Uuid>,
}

/// Run the check, record the answer in `consent_check_log`, and answer the refusal sentence ONLY
/// when the decision stops the send (see [`blocks`]). A failed log insert is a `tracing::warn!`
/// and never changes the send.
pub async fn gate(pool: &PgPool, req: &CheckRequest<'_>) -> GateOutcome {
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

    let block = if blocked {
        Some(
            decision
                .reason
                .clone()
                .or_else(|| decision.error.clone())
                .unwrap_or_else(|| format!("consent check withheld this {} message", req.channel)),
        )
    } else {
        None
    };
    GateOutcome {
        block,
        decision_id: decision.decision_id,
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

// ── sender-side opt-out push: local suppression → ConsentLayer (card t_03e01a00) ────────────────

/// This app's ConsentLayer source system. A pushed event must name the same system its credential
/// speaks for (mismatch → 403); WorkflowSwift is a RELAY — it may push a suppression, never a grant.
pub const SOURCE_SYSTEM: &str = "workflowswift";

/// The local source value the Mailgun webhook writes through `compliance::suppress`. Those events
/// already reach ConsentLayer on the provider feed, so they are NOT pushed again (rule 6).
pub const PROVIDER_EVENT_SOURCE: &str = "provider_event";

/// At most 2 retries after the first attempt, only on 5xx / `retryable: true`.
const PUSH_MAX_RETRIES: u32 = 2;

/// One stable idempotency key per local suppression row: a replay of the same opt-out is the SAME
/// event (`replayed: true`); a fresh row after a lift is a new event. Never derived from the clock.
pub fn suppression_idempotency_key(address: &str, mail_class: &str, row_id: Uuid) -> String {
    format!(
        "{SOURCE_SYSTEM}:suppression:{}:{mail_class}:{row_id}",
        address.trim().to_ascii_lowercase()
    )
}

fn http_client() -> Option<reqwest::Client> {
    match reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(timeout_ms()))
        .build()
    {
        Ok(c) => Some(c),
        Err(e) => {
            tracing::warn!("consent layer http client could not be built: {e}");
            None
        }
    }
}

/// Is a non-2xx answer worth another try? Only 5xx, or a reply that says `retryable: true`.
fn retryable_status(status: reqwest::StatusCode, body: &str) -> bool {
    if status.is_server_error() {
        return true;
    }
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .map(|v| {
            v.pointer("/error/retryable")
                .and_then(|b| b.as_bool())
                .or_else(|| v.get("retryable").and_then(|b| b.as_bool()))
                .unwrap_or(false)
        })
        .unwrap_or(false)
}

/// Push ONE local email suppression (an opt-out the person made inside WorkflowSwift: the opt-out
/// page, the console do-not-mail list, a "remove me" reply) to ConsentLayer as a suppression
/// event, so any sender's next check blocks it. Purpose is this app's one send class (`service`).
///
/// Spawned by `compliance::suppress` AFTER the local row is committed — this never runs in the
/// request path and a failed push never fails the person's opt-out. Bounded (one POST with a 2 s
/// timeout, at most 2 retries with backoff on 5xx / `retryable: true`); a 4xx is a bug and logged.
///
/// Posted with the PLATFORM tenant's credential (`credential_for(PLATFORM_TENANT)`): the local
/// do-not-mail list is the app's ONE list under `compliance::PLATFORM_TENANT`, so its consent
/// tenant `workflowswift:00000000-…-000000000001` — the one that already holds the opt-outs
/// backfilled from the old platform tenant — is where the pushed event belongs. No URL or no
/// configured credential → skipped with a log.
pub async fn push_suppression(
    address: &str,
    mail_class: &str,
    row_id: Uuid,
    captured_at: chrono::DateTime<chrono::Utc>,
) {
    let address = address.trim().to_ascii_lowercase();
    let Some(base) = service_url() else {
        tracing::warn!(
            address = %address,
            "consent suppression push skipped: {ENV_URL} is not set"
        );
        return;
    };
    let Some(cred) = credential_for(crate::compliance::PLATFORM_TENANT) else {
        tracing::warn!(
            address = %address,
            "consent suppression push skipped: no credential for the platform tenant ({ENV_TENANTS})"
        );
        return;
    };
    let Some(client) = http_client() else {
        return;
    };

    let key = suppression_idempotency_key(&address, mail_class, row_id);
    let body = serde_json::json!({
        "subject": {"identifier": {"kind": "email", "value": address}},
        "event": {
            "channel": "email",
            "purpose": purpose_for_notify(),
            "action": "suppressed",
            "reason": "opt_out",
            "source": {"system": SOURCE_SYSTEM, "record_id": row_id.to_string()},
            "captured_at": captured_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            "actor": {"kind": "person", "reference": "notify_list_remove"},
            "note": "WorkflowSwift opt-out",
            "idempotency_key": key,
        }
    });
    let url = format!("{base}/v1/suppression-events");

    for attempt in 0..=PUSH_MAX_RETRIES {
        match client
            .post(&url)
            .bearer_auth(&cred.token)
            .json(&body)
            .send()
            .await
        {
            Ok(resp) => {
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                if status.is_success() {
                    tracing::info!(
                        address = %address,
                        idempotency_key = %key,
                        "consent suppression pushed"
                    );
                    return;
                }
                let snippet: String = text.chars().take(240).collect();
                let retryable = retryable_status(status, &text);
                if retryable && attempt < PUSH_MAX_RETRIES {
                    tokio::time::sleep(std::time::Duration::from_millis(
                        400 * (attempt as u64 + 1),
                    ))
                    .await;
                    continue;
                }
                if retryable {
                    tracing::warn!(
                        address = %address,
                        status = %status,
                        body = %snippet,
                        "consent suppression push failed after retries — the local opt-out still stands"
                    );
                } else {
                    tracing::warn!(
                        address = %address,
                        status = %status,
                        body = %snippet,
                        "consent suppression push refused (4xx) — sender bug, not retried"
                    );
                }
                return;
            }
            Err(e) => {
                if attempt < PUSH_MAX_RETRIES {
                    tokio::time::sleep(std::time::Duration::from_millis(
                        400 * (attempt as u64 + 1),
                    ))
                    .await;
                    continue;
                }
                tracing::warn!(
                    address = %address,
                    error = %e,
                    "consent suppression push failed — {ENV_URL} unreachable; the local opt-out still stands"
                );
                return;
            }
        }
    }
}

/// Spawn the push so it never sits in the opt-out request path (rule 2).
pub fn push_suppression_spawn(
    address: String,
    mail_class: String,
    row_id: Uuid,
    captured_at: chrono::DateTime<chrono::Utc>,
) {
    tokio::spawn(async move {
        push_suppression(&address, &mail_class, row_id, captured_at).await;
    });
}

/// Report ONE completed send on the Send-point decision (`POST /v1/send-reports`). Called ONLY
/// after the provider accepted the message (a withheld, failed or skipped send is never reported)
/// and always spawned: a failed report never fails, delays or retries the send. Reported with the
/// credential of the account whose Send-point decision is being reported (`tenant_id`).
pub async fn report_send(tenant_id: Uuid, decision_id: Uuid, idempotency_key: &str) {
    let Some(base) = service_url() else {
        tracing::warn!(
            decision_id = %decision_id,
            "consent send report skipped: {ENV_URL} is not set"
        );
        return;
    };
    let Some(cred) = credential_for(tenant_id) else {
        tracing::warn!(
            tenant_id = %tenant_id,
            decision_id = %decision_id,
            "consent send report skipped: no credential for this account ({ENV_TENANTS})"
        );
        return;
    };
    let Some(client) = http_client() else {
        return;
    };
    let body = serde_json::json!({
        "decision_id": decision_id,
        "idempotency_key": idempotency_key,
    });
    match client
        .post(format!("{base}/v1/send-reports"))
        .bearer_auth(&cred.token)
        .json(&body)
        .send()
        .await
    {
        Ok(resp) => {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            if status.is_success() {
                tracing::info!(
                    decision_id = %decision_id,
                    idempotency_key = %idempotency_key,
                    "consent send report recorded"
                );
            } else {
                let snippet: String = text.chars().take(240).collect();
                tracing::warn!(
                    decision_id = %decision_id,
                    status = %status,
                    body = %snippet,
                    "consent send report refused — the send already succeeded; not retried"
                );
            }
        }
        Err(e) => tracing::warn!(
            decision_id = %decision_id,
            error = %e,
            "consent send report failed — {ENV_URL} unreachable; the send already succeeded"
        ),
    }
}

/// Spawn the completed-send report so it never delays the send (best-effort).
pub fn report_send_spawn(tenant_id: Uuid, decision_id: Uuid, idempotency_key: String) {
    tokio::spawn(async move {
        report_send(tenant_id, decision_id, &idempotency_key).await;
    });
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

    #[test]
    fn suppression_key_is_stable_per_local_row_and_never_the_clock() {
        let row = Uuid::from_u128(99);
        let a = suppression_idempotency_key("Probe@Example.invalid", "notification", row);
        let b = suppression_idempotency_key("probe@example.invalid ", "notification", row);
        assert_eq!(a, b, "the same local row always yields the same key");
        assert!(a.starts_with("workflowswift:suppression:"));
        assert_ne!(
            a,
            suppression_idempotency_key(
                "probe@example.invalid",
                "notification",
                Uuid::from_u128(100)
            ),
            "a fresh row after a lift is a new event"
        );
    }

    fn map_of(entries: &[(&str, &str)]) -> HashMap<String, TenantCredential> {
        entries
            .iter()
            .map(|(t, tok)| {
                (
                    t.to_string(),
                    TenantCredential {
                        token: tok.to_string(),
                        consent_tenant_id: format!("ct-{t}"),
                        credential_id: format!("cred-{t}"),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn tenants_map_parses_entries_and_drops_ones_without_a_token() {
        let raw = r#"{
            "7EA4DBB5-B0FF-4843-AF59-9DD7464558CC": {"token":"t1","consent_tenant_id":"c1","credential_id":"k1"},
            "f9a64f84-1ac3-48b2-a0db-8f1a35da8756": {"token":"","consent_tenant_id":"c2","credential_id":"k2"}
        }"#;
        let m = parse_tenants(raw);
        assert_eq!(m.len(), 1);
        let c = &m["7ea4dbb5-b0ff-4843-af59-9dd7464558cc"];
        assert_eq!(c.token, "t1");
        assert_eq!(c.consent_tenant_id, "c1");
        assert_eq!(c.credential_id, "k1");
        assert!(parse_tenants("not json").is_empty());
    }

    #[test]
    fn an_account_uses_its_own_credential_never_another_accounts() {
        let x = "7ea4dbb5-b0ff-4843-af59-9dd7464558cc";
        let y = "f9a64f84-1ac3-48b2-a0db-8f1a35da8756";
        let m = map_of(&[(x, "tok-x"), (y, "tok-y")]);
        let (cx, fb) = resolve_credential(&m, x.parse::<Uuid>().unwrap()).unwrap();
        assert!(!fb);
        assert_eq!(cx.token, "tok-x");
        let (cy, fb) = resolve_credential(&m, y.parse::<Uuid>().unwrap()).unwrap();
        assert!(!fb);
        assert_eq!(cy.token, "tok-y");
    }

    #[test]
    fn an_account_with_no_entry_falls_back_to_the_platform_tenant_only() {
        let platform = crate::compliance::PLATFORM_TENANT.to_string();
        let x = "7ea4dbb5-b0ff-4843-af59-9dd7464558cc";
        let unmapped = "11111111-2222-3333-4444-555555555555";
        let m = map_of(&[(&platform, "tok-platform"), (x, "tok-x")]);
        // The platform tenant resolves directly, not as a fallback.
        let (cp, fb) = resolve_credential(&m, crate::compliance::PLATFORM_TENANT).unwrap();
        assert!(!fb);
        assert_eq!(cp.token, "tok-platform");
        // An unmapped account gets the platform tenant credential, marked as the fallback —
        // never account X's credential.
        let (cu, fb) = resolve_credential(&m, unmapped.parse::<Uuid>().unwrap()).unwrap();
        assert!(fb);
        assert_eq!(cu.token, "tok-platform");
        assert_ne!(cu.token, "tok-x");
        // With no platform entry at all there is no credential: the check fails closed.
        let only_x = map_of(&[(x, "tok-x")]);
        assert!(resolve_credential(&only_x, unmapped.parse::<Uuid>().unwrap()).is_none());
        assert!(resolve_credential(&HashMap::new(), x.parse::<Uuid>().unwrap()).is_none());
    }
}
