//! Notify delivery — the ONE place a Notify step's outbound message is actually sent
//! (kanban t_d3ff37ef).
//!
//! Both doors into a Notify step's send go through here:
//!
//! * the **n8n mirror**, whose generated graph POSTs `POST /api/v1/notify/dispatch`
//!   (`handlers::notify_handler`), and
//! * the **in-process engine** (`execution::walk`'s `notify` arm).
//!
//! Keeping one implementation is what makes the two agree, and it is where the card's two
//! non-negotiable rules live:
//!
//! 1. **The account's own people ONLY.** An `email` step reaches the account's own users and its
//!    billing contact; an `sms` step reaches those same people's `users.phone`. A step whose
//!    stored config still names a free-text address or number is REFUSED — never sent. This
//!    product must never become an open outbound relay on its own sending domain.
//! 2. **FAIL-CLOSED.** A channel with no configured sender is refused, at the write path and
//!    again here, so nothing is ever offered that cannot be delivered.
//!
//! Plus the throttle: a per-account hourly cap so a runaway workflow cannot mail-bomb. A
//! throttled send is RECORDED (`notify_send_attempts.status = 'throttled'`) and reported as such
//! — never a silent `completed`.

use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::error::AppError;
use crate::state::AppState;

/// Reach every active person on the account.
pub const SCOPE_ALL_USERS: &str = "all_users";
/// Reach the account's billing contact (its admin user).
pub const SCOPE_BILLING_CONTACT: &str = "billing_contact";
/// Reach ONE named person on the account — `recipient_user_id` names them.
pub const SCOPE_USER: &str = "user";

/// Every recipient scope the console offers and the write path accepts. ONE list: the picker
/// renders exactly this, and `resolve_recipients` has an arm for each.
pub const NOTIFY_SCOPES: &[&str] = &[SCOPE_ALL_USERS, SCOPE_BILLING_CONTACT, SCOPE_USER];

/// Install-wide fallback cap when neither the account's plan nor the Limits setting names one.
pub const DEFAULT_NOTIFY_PER_HOUR: i64 = 200;

/// Which sender-backed channels this install can actually deliver on right now. Computed from
/// `admin_settings.email` / `admin_settings.sms` — the SAME predicate the write path gates on, so
/// the console can only ever offer a channel that will really send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotifySenders {
    pub email: bool,
    pub sms: bool,
}

impl NotifySenders {
    pub fn available(&self, channel: &str) -> bool {
        match channel {
            "webhook" => true,
            "email" => self.email,
            "sms" => self.sms,
            _ => false,
        }
    }

    /// The channels to OFFER — exactly the ones that can be delivered. `webhook` is always
    /// available (it is an outbound call to a URL the tenant owns and needs no provider).
    pub fn offered(&self) -> Vec<&'static str> {
        let mut out = vec!["webhook"];
        if self.email {
            out.push("email");
        }
        if self.sms {
            out.push("sms");
        }
        out
    }
}

/// Read both sender configurations once per request.
pub async fn load_senders(state: &AppState) -> NotifySenders {
    let email = crate::email::is_configured(state).await;
    let sms = crate::sms::is_configured(state).await;
    NotifySenders { email, sms }
}

/// One resolved destination — always a person who belongs to the account the workflow belongs to.
#[derive(Debug, Clone)]
pub struct Recipient {
    pub user_id: Uuid,
    pub name: String,
    pub email: String,
    pub phone: String,
    pub billing_contact: bool,
}

impl Recipient {
    /// The address this channel writes to, or empty when this person has none on file.
    fn address(&self, channel: &str) -> String {
        match channel {
            "email" => self.email.clone(),
            "sms" => self.phone.clone(),
            _ => String::new(),
        }
    }
}

/// Resolve a Notify step's destination set, ENFORCING the account's-own-people rule.
///
/// A step that still carries the retired free-text `recipient` (an address or number the step
/// itself names) is REFUSED here — that is the negative case the card requires: nothing is sent,
/// the failure is named.
pub async fn resolve_recipients(
    pool: &PgPool,
    aid: Uuid,
    channel: &str,
    config: &Value,
) -> Result<Vec<Recipient>, String> {
    let scope = config
        .get("recipient_scope")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();

    if scope.is_empty() {
        let legacy = config
            .get("recipient")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if !legacy.is_empty() {
            return Err(format!(
                "Notify step names the free-text destination '{legacy}'. A {channel} step may \
                 only reach the account's own people — pick a recipient (all account users, the \
                 billing contact, or one named account user)."
            ));
        }
        return Err(
            "Notify step names no recipient. Pick one of the account's own people (all account \
             users, the billing contact, or one named account user)."
                .to_string(),
        );
    }

    if !NOTIFY_SCOPES.contains(&scope.as_str()) {
        return Err(format!(
            "unknown recipient scope '{scope}'. Valid scopes: {}",
            NOTIFY_SCOPES.join(", ")
        ));
    }

    // Every query below is scoped to `aid`: the only people a step may reach are the account's.
    let rows: Vec<(Uuid, String, String, Option<String>, String)> = match scope.as_str() {
        SCOPE_USER => {
            let raw = config
                .get("recipient_user_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let user_id = Uuid::parse_str(raw).map_err(|_| {
                "recipient_scope is 'user' but recipient_user_id is not a user".to_string()
            })?;
            sqlx::query_as(
                "SELECT id, name, email, phone, role FROM users \
                 WHERE tenant_id = $1 AND id = $2 AND is_active = true",
            )
            .bind(aid)
            .bind(user_id)
            .fetch_all(pool)
            .await
            .map_err(|e| format!("could not resolve the named account user: {e}"))?
        }
        SCOPE_BILLING_CONTACT => {
            // The account's billing contact is its admin user. A second query covers the case
            // where the account has no company_admin row: the oldest active person on it.
            let admin: Vec<(Uuid, String, String, Option<String>, String)> = sqlx::query_as(
                "SELECT id, name, email, phone, role FROM users \
                 WHERE tenant_id = $1 AND is_active = true AND role = 'company_admin' \
                 ORDER BY created_at LIMIT 1",
            )
            .bind(aid)
            .fetch_all(pool)
            .await
            .map_err(|e| format!("could not resolve the account's billing contact: {e}"))?;
            if !admin.is_empty() {
                admin
            } else {
                sqlx::query_as(
                    "SELECT id, name, email, phone, role FROM users \
                     WHERE tenant_id = $1 AND is_active = true ORDER BY created_at LIMIT 1",
                )
                .bind(aid)
                .fetch_all(pool)
                .await
                .map_err(|e| format!("could not resolve the account's billing contact: {e}"))?
            }
        }
        // SCOPE_ALL_USERS
        _ => sqlx::query_as(
            "SELECT id, name, email, phone, role FROM users \
             WHERE tenant_id = $1 AND is_active = true ORDER BY created_at",
        )
        .bind(aid)
        .fetch_all(pool)
        .await
        .map_err(|e| format!("could not resolve the account's people: {e}"))?,
    };

    let mut out: Vec<Recipient> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for (id, name, email, phone, role) in rows {
        let r = Recipient {
            user_id: id,
            name,
            email: email.trim().to_lowercase(),
            phone: phone.unwrap_or_default(),
            billing_contact: role == "company_admin",
        };
        let addr = r.address(channel);
        if addr.is_empty() {
            continue;
        }
        if channel == "sms" {
            if let Err(e) = crate::sms::normalize_phone(&addr) {
                return Err(format!(
                    "'{}' has a phone number this product cannot dial: {e} — fix it on the \
                     account's user record.",
                    if r.name.is_empty() { &r.email } else { &r.name }
                ));
            }
        }
        if seen.contains(&addr) {
            continue;
        }
        seen.push(addr);
        out.push(r);
    }

    if out.is_empty() {
        return Err(match channel {
            "sms" => "none of the account's people has a phone number on file — add one to the \
                      account's user records first"
                .to_string(),
            _ => "the account has no active user to reach".to_string(),
        });
    }
    Ok(out)
}

/// The hourly cap for one account: its plan's `max_notify_per_hour`, else the install-wide
/// `admin_settings.limits.notify_per_hour`, else [`DEFAULT_NOTIFY_PER_HOUR`]. `-1` means unlimited.
pub async fn per_hour_cap(pool: &PgPool, aid: Uuid) -> i64 {
    let plan: Option<i64> = sqlx::query_scalar(
        "SELECT t.max_notify_per_hour FROM account_plans p \
         JOIN plan_tiers t ON t.id = p.plan_id \
         WHERE p.tenant_id = $1 AND p.is_active = true AND p.status = 'active' \
         ORDER BY p.created_at DESC LIMIT 1",
    )
    .bind(aid)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    if let Some(v) = plan {
        return v;
    }

    // `limits` is a GLOBAL row (tenant_id IS NULL) — read in SERVICE scope.
    let global: Option<String> = crate::db::global_setting(pool, "limits")
        .await
        .and_then(|v| {
            v.get("notify_per_hour")
                .and_then(|x| x.as_str())
                .map(str::to_string)
        });
    if let Some(v) = global.as_deref().and_then(|s| s.parse::<i64>().ok()) {
        return v;
    }

    DEFAULT_NOTIFY_PER_HOUR
}

/// Sends this account has made in the current rolling hour. Only `sent` rows count: a refusal or
/// a throttle must not consume the account's own budget.
pub async fn sends_last_hour(pool: &PgPool, aid: Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM notify_send_attempts \
         WHERE tenant_id = $1 AND status = 'sent' AND created_at > now() - interval '1 hour'",
    )
    .bind(aid)
    .fetch_one(pool)
    .await
    .unwrap_or(0)
}

/// One row of `notify_send_attempts` — the audit trail AND the throttle counter, in one shape.
pub struct Attempt<'a> {
    pub aid: Uuid,
    pub workflow_id: Option<Uuid>,
    pub step_index: Option<i32>,
    pub channel: &'a str,
    pub recipient: &'a str,
    /// `sent` | `failed` | `refused` | `throttled` | `suppressed` | `consent_blocked` — the SAME
    /// vocabulary `NotifyOutcome` reports.
    pub status: &'a str,
    pub detail: &'a str,
}

/// Record one dispatch attempt. Every outcome of every Notify send lands here — this table is
/// both the audit trail and the throttle counter, which is why a throttled or refused send can
/// never be reported as a silent `completed`.
pub async fn record_attempt(pool: &PgPool, a: Attempt<'_>) {
    let _ = record_attempt_id(pool, a).await;
}

/// The same insert, answering the new row's id — the completed-send report (ConsentLayer
/// `POST /v1/send-reports`) keys its `idempotency_key` off this row, one stable key per send.
pub async fn record_attempt_id(pool: &PgPool, a: Attempt<'_>) -> Option<Uuid> {
    sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO notify_send_attempts \
         (tenant_id, workflow_id, step_index, channel, recipient, status, detail) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id",
    )
    .bind(a.aid)
    .bind(a.workflow_id)
    .bind(a.step_index)
    .bind(a.channel)
    .bind(a.recipient)
    .bind(a.status)
    .bind(a.detail)
    .fetch_one(pool)
    .await
    .ok()
}

/// The outcome of one `deliver` call. `status` is the SAME vocabulary `notify_send_attempts`
/// stores, so the record and the report cannot drift.
#[derive(Debug, Clone)]
pub struct NotifyOutcome {
    pub status: String,
    pub channel: String,
    pub detail: String,
    pub recipients: Vec<Value>,
}

impl NotifyOutcome {
    pub fn is_sent(&self) -> bool {
        self.status == "sent"
    }

    /// The step-result JSON both doors embed, so the console and the run log read the same shape.
    pub fn to_step_json(&self, step_index: usize) -> Value {
        let mut v = json!({
            "step": step_index,
            "type": "notify",
            "status": self.status,
            "channel": self.channel,
            "detail": self.detail,
            "recipients": self.recipients,
        });
        // A consent-blocked step puts the reason where the run log's `error_message` reads it
        // (`step_error_text` looks at `reason`), so the operator sees why the send stopped.
        if self.status == "consent_blocked" {
            v["reason"] = json!(self.detail);
            v["consent_blocked"] = json!(true);
        }
        v
    }
}

/// Send a Notify step's message over `email` or `sms`, to the account's own people only.
///
/// The caller has usually already checked `senders.available(channel)`; this re-checks, because
/// fail-closed is the whole point and a route is not a reason to relax it.
pub async fn deliver(
    state: &AppState,
    aid: Uuid,
    workflow_id: Option<Uuid>,
    step_index: Option<i32>,
    channel: &str,
    config: &Value,
) -> NotifyOutcome {
    let refused = |detail: String| NotifyOutcome {
        status: "refused".to_string(),
        channel: channel.to_string(),
        detail,
        recipients: vec![],
    };

    if !matches!(channel, "email" | "sms") {
        return refused(format!(
            "notify channel '{channel}' is not a deliverable email/SMS channel"
        ));
    }

    let senders = load_senders(state).await;
    if !senders.available(channel) {
        return refused(format!(
            "no {channel} sender is configured on this install (Admin > Settings > {})",
            if channel == "sms" { "SMS" } else { "Email" }
        ));
    }

    let recipients = match resolve_recipients(&state.db, aid, channel, config).await {
        Ok(r) => r,
        Err(e) => {
            record_attempt(
                &state.db,
                Attempt {
                    aid,
                    workflow_id,
                    step_index,
                    channel,
                    recipient: "",
                    status: "refused",
                    detail: &e,
                },
            )
            .await;
            return refused(e);
        }
    };

    // ── Throttle ────────────────────────────────────────────────────────────────────────────
    let cap = per_hour_cap(&state.db, aid).await;
    if cap != -1 {
        let used = sends_last_hour(&state.db, aid).await;
        if used >= cap {
            let detail = format!(
                "account hourly Notify cap reached ({used}/{cap} in the last hour) — nothing was \
                 sent"
            );
            record_attempt(
                &state.db,
                Attempt {
                    aid,
                    workflow_id,
                    step_index,
                    channel,
                    recipient: "",
                    status: "throttled",
                    detail: &detail,
                },
            )
            .await;
            return NotifyOutcome {
                status: "throttled".to_string(),
                channel: channel.to_string(),
                detail,
                recipients: vec![],
            };
        }
    }

    // ── ConsentLayer check 1 of 2 — BEFORE QUEUEING (kanban t_279c1e69) ─────────────────────
    //
    // Ask the shared consent service BEFORE this step queues a send for ANY recipient. Nothing
    // has been prepared or sent yet at this point, so a block here stops the whole step with
    // nothing queued and nothing sent.
    //
    //   * must_block (a suppression: an opt-out, a hard bounce, a complaint) → STOP the step;
    //   * shadow-stage denial (must_block: false) → the gate logs it and the send continues;
    //   * any error/timeout → the gate fails CLOSED (treated as a block — no send).
    //
    // The step is NOT retried after a block: the caller records the outcome and stops the run.
    for r in &recipients {
        let addr = r.address(channel);
        if let Some(reason) = crate::consent_check::gate_notify(
            &state.db,
            aid,
            workflow_id,
            step_index,
            channel,
            &addr,
            crate::consent_check::Point::Queue,
        )
        .await
        .block
        {
            let detail = format!("ConsentLayer withheld this {channel} send: {reason}");
            record_attempt(
                &state.db,
                Attempt {
                    aid,
                    workflow_id,
                    step_index,
                    channel,
                    recipient: &addr,
                    status: "consent_blocked",
                    detail: &detail,
                },
            )
            .await;
            tracing::info!(
                aid = %aid,
                workflow_id = ?workflow_id,
                step = step_index,
                reason = %reason,
                point = "queue",
                "consent check stopped the notify step — nothing was queued or sent"
            );
            return NotifyOutcome {
                status: "consent_blocked".to_string(),
                channel: channel.to_string(),
                detail,
                recipients: vec![json!({
                    "user_id": r.user_id.to_string(),
                    "name": r.name,
                    "to": addr,
                    "billing_contact": r.billing_contact,
                    "status": "consent_blocked",
                    "detail": reason,
                })],
            };
        }
    }

    // ── Send, one record per recipient ──────────────────────────────────────────────────────
    let message = config.get("message").and_then(|v| v.as_str()).unwrap_or("");
    let subject = config
        .get("subject")
        .and_then(|v| v.as_str())
        .unwrap_or("WorkflowSwift notification");

    let mut results: Vec<Value> = Vec::new();
    let mut failures = 0usize;
    let mut suppressed = 0usize;
    let mut first_error = String::new();
    let mut consent_blocked: Option<String> = None;
    for r in &recipients {
        let addr = r.address(channel);

        // A NUMBER THAT CAN NEVER RECEIVE A TEXT IS NOT HANDED TO THE PROVIDER (2026-11-22).
        // `813-555-0101` is in the NANP's reserved fiction block: no carrier will ever deliver to
        // it, so the send is a guaranteed failure charged against the same account that carries
        // real customers' texts. The mail arm below has withheld unreachable addresses since
        // 2026-10-09; this is the same decision for the number, taken BEFORE the sender is asked
        // for a credential and recorded as `suppressed` rather than `failed` — nothing was
        // attempted, so it is not something the graph should retry. Parity with XrideDispatch
        // commit 2ede6cb, where the hole was measured live.
        if channel == "sms" {
            if let Some(reason) = crate::security::probe_addr::undeliverable_number(&addr) {
                suppressed += 1;
                let detail = format!("{}{reason}", crate::sms::SUPPRESSED_PREFIX);
                record_attempt(
                    &state.db,
                    Attempt {
                        aid,
                        workflow_id,
                        step_index,
                        channel,
                        recipient: &addr,
                        status: "suppressed",
                        detail: &detail,
                    },
                )
                .await;
                tracing::info!(
                    aid = %aid,
                    workflow_id = ?workflow_id,
                    step = step_index,
                    reason = %reason,
                    "text withheld: the number cannot receive one, so nothing was sent"
                );
                results.push(json!({
                    "user_id": r.user_id.to_string(),
                    "name": r.name,
                    "to": addr,
                    "billing_contact": r.billing_contact,
                    "status": "suppressed",
                    "detail": detail,
                }));
                continue;
            }
        }

        // ── ConsentLayer check 2 of 2 — IMMEDIATELY BEFORE SENDING (kanban t_279c1e69) ──────
        //
        // The answer from the queue check is only good for 60 seconds (`valid_until` is 60 s out),
        // so it is never reused: the sender asks again here, right before the provider call. A
        // must_block (a suppression, or anything the service decided since the queue check) or
        // any error/timeout STOPS the send — fail closed — and the step ends `consent_blocked`;
        // it is not retried.
        let send_gate = crate::consent_check::gate_notify(
            &state.db,
            aid,
            workflow_id,
            step_index,
            channel,
            &addr,
            crate::consent_check::Point::Send,
        )
        .await;
        // The Send-point decision id is what the completed-send report is keyed by (card
        // t_03e01a00 addendum). None when the check could not run — and then the gate blocks
        // (fail closed) and nothing is sent, so there is nothing to report.
        let send_decision_id = send_gate.decision_id;
        if let Some(reason) = send_gate.block {
            let detail = format!("ConsentLayer withheld this {channel} send: {reason}");
            record_attempt(
                &state.db,
                Attempt {
                    aid,
                    workflow_id,
                    step_index,
                    channel,
                    recipient: &addr,
                    status: "consent_blocked",
                    detail: &detail,
                },
            )
            .await;
            results.push(json!({
                "user_id": r.user_id.to_string(),
                "name": r.name,
                "to": addr,
                "billing_contact": r.billing_contact,
                "status": "consent_blocked",
                "detail": reason,
            }));
            tracing::info!(
                aid = %aid,
                workflow_id = ?workflow_id,
                step = step_index,
                reason = %reason,
                point = "send",
                "consent check stopped the notify send — the provider was not called"
            );
            consent_blocked = Some(reason);
            break;
        }

        let sent = if channel == "email" {
            // AN OPT-OUT IS A REFUSAL, NOT A DELIVERY (2026-11-20). `email::send_email` answers
            // `Ok` for a recipient who asked not to be mailed — the gate keeps the message off the
            // wire, which is not a failure the graph should retry — but recording that as `sent`
            // would tell the operator and the run log that a message was delivered when it was
            // deliberately stopped (the same class as the suppressed receipt that read as sent).
            if let crate::compliance::Verdict::Refuse(reason) = crate::compliance::gate(
                &state.db,
                &addr,
                crate::compliance::class_for("workflow_notify"),
            )
            .await
            {
                suppressed += 1;
                record_attempt(
                    &state.db,
                    Attempt {
                        aid,
                        workflow_id,
                        step_index,
                        channel,
                        recipient: &addr,
                        status: "suppressed",
                        detail: &reason,
                    },
                )
                .await;
                results.push(json!({
                    "user_id": r.user_id.to_string(),
                    "name": r.name,
                    "to": addr,
                    "billing_contact": r.billing_contact,
                    "status": "suppressed",
                    "detail": reason,
                }));
                continue;
            }
            let vars = json!({
                "name": r.name,
                "email": r.email,
                "message": message,
                "subject": subject,
                "app_url": "https://app.workflowswift.com",
            });
            crate::email::send_email(state, Some(aid), &addr, "workflow_notify", &vars).await
        } else {
            let body = if message.is_empty() {
                "WorkflowSwift notification".to_string()
            } else {
                message.to_string()
            };
            crate::sms::send_sms(state, &addr, &body).await
        };

        let (status, detail) = match sent {
            Ok(()) => ("sent".to_string(), String::new()),
            Err(e) => {
                failures += 1;
                if first_error.is_empty() {
                    first_error = e.clone();
                }
                ("failed".to_string(), e)
            }
        };
        let attempt_id = record_attempt_id(
            &state.db,
            Attempt {
                aid,
                workflow_id,
                step_index,
                channel,
                recipient: &addr,
                status: &status,
                detail: &detail,
            },
        )
        .await;
        // Completed-send report (ConsentLayer `POST /v1/send-reports`, card t_03e01a00 addendum):
        // ONLY once the provider accepted the message. A withheld, failed or skipped send is never
        // reported. Best-effort and spawned — a failed report never delays or fails the send.
        if status == "sent" {
            if let Some(decision_id) = send_decision_id {
                // A fleet-harness / reserved address is withheld inside `email::send_email` and
                // answers Ok without any provider call — nothing was sent, so nothing is reported.
                let withheld_probe = channel == "email"
                    && crate::security::probe_addr::harness_domain(&addr).is_some();
                if !withheld_probe {
                    let key = match attempt_id {
                        Some(id) => format!("workflowswift:send:{id}"),
                        None => format!("workflowswift:send:{decision_id}"),
                    };
                    crate::consent_check::report_send_spawn(
                        state.db.clone(),
                        aid,
                        decision_id,
                        key,
                    );
                }
            }
        }
        results.push(json!({
            "user_id": r.user_id.to_string(),
            "name": r.name,
            "to": addr,
            "billing_contact": r.billing_contact,
            "status": status,
            "detail": detail,
        }));
    }

    // A send blocked by the consent check is its own outcome: the step STOPPED mid-send and the
    // remaining recipients were not attempted. It is never reported as `sent` or `failed` (the
    // run must not retry it) — the walk ends the run on `consent_blocked`.
    if let Some(reason) = consent_blocked {
        return NotifyOutcome {
            status: "consent_blocked".to_string(),
            channel: channel.to_string(),
            detail: format!("ConsentLayer withheld this {channel} send: {reason}"),
            recipients: results,
        };
    }

    let status = if failures > 0 {
        "failed"
    } else if suppressed > 0 && suppressed == results.len() {
        // Nobody was mailed: every recipient of this step has asked not to be. Calling that `sent`
        // is the misreport this arm exists to prevent, and calling it `refused` (a 4xx) would fail
        // an automation for doing the right thing — so it gets its own word.
        "suppressed"
    } else {
        "sent"
    };
    let detail = if failures > 0 {
        format!(
            "{failures} of {} {channel} sends failed: {first_error}",
            results.len()
        )
    } else if status == "suppressed" {
        // Two classes land here: an address that asked not to be mailed, and a number in the
        // NANP fiction block no carrier can reach (2026-11-22). One sentence covers both without
        // telling the operator a delivery happened.
        format!(
            "{suppressed} of {} {channel} recipients were withheld — nothing was sent (an address \
             that asked not to be mailed, or a number reserved for fiction that no carrier can \
             deliver to)",
            results.len()
        )
    } else if suppressed > 0 {
        format!(
            "{channel} sent to {} of the account's own people; {suppressed} were withheld",
            results.len() - suppressed
        )
    } else {
        format!(
            "{channel} sent to {} of the account's own people",
            results.len()
        )
    };
    NotifyOutcome {
        status: status.to_string(),
        channel: channel.to_string(),
        detail,
        recipients: results,
    }
}

/// Map an outcome to the HTTP answer the dispatch route gives. `throttled` is a 429 (the card:
/// "the route answers 429 past the cap"); a refusal is a 4xx, never a 2xx.
pub fn outcome_error(outcome: &NotifyOutcome) -> Option<AppError> {
    match outcome.status.as_str() {
        "sent" => None,
        // Nothing was attempted because the recipient asked not to be mailed. That is not an error
        // the graph should retry, and it is not a delivery either — the run log carries it.
        "suppressed" => None,
        // The consent check withheld the send (a must-block suppression, or the check could not
        // be made — fail closed). A 4xx so the mirror does not retry it; the step STOPPED.
        "consent_blocked" => Some(AppError::BadRequest(outcome.detail.clone())),
        "throttled" => Some(AppError::TooManyRequests(outcome.detail.clone())),
        "refused" => Some(AppError::BadRequest(outcome.detail.clone())),
        _ => Some(AppError::Upstream(outcome.detail.clone())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn senders_offer_only_what_can_be_delivered() {
        let none = NotifySenders {
            email: false,
            sms: false,
        };
        // `webhook` needs no provider and stays available; the other two must not be offered.
        assert_eq!(none.offered(), vec!["webhook"]);
        assert!(none.available("webhook"));
        assert!(!none.available("email"));
        assert!(!none.available("sms"));

        let both = NotifySenders {
            email: true,
            sms: true,
        };
        assert_eq!(both.offered(), vec!["webhook", "email", "sms"]);

        let email_only = NotifySenders {
            email: true,
            sms: false,
        };
        assert_eq!(email_only.offered(), vec!["webhook", "email"]);
        assert!(!email_only.available("sms"));

        // A channel nobody has a sender for (or a retired one) is never "available".
        assert!(!both.available("slack"));
        assert!(!both.available("carrier-pigeon"));
    }

    #[test]
    fn outcome_maps_throttle_to_429_and_refusal_to_4xx() {
        let mk = |status: &str, detail: &str| NotifyOutcome {
            status: status.to_string(),
            channel: "email".to_string(),
            detail: detail.to_string(),
            recipients: vec![],
        };
        assert!(outcome_error(&mk("sent", "")).is_none());
        assert!(matches!(
            outcome_error(&mk("throttled", "cap")),
            Some(AppError::TooManyRequests(_))
        ));
        assert!(matches!(
            outcome_error(&mk("refused", "stranger")),
            Some(AppError::BadRequest(_))
        ));
        assert!(matches!(
            outcome_error(&mk("failed", "smtp 554")),
            Some(AppError::Upstream(_))
        ));
    }

    #[test]
    fn scopes_are_the_three_the_console_offers() {
        assert_eq!(NOTIFY_SCOPES.len(), 3);
        assert!(NOTIFY_SCOPES.contains(&SCOPE_ALL_USERS));
        assert!(NOTIFY_SCOPES.contains(&SCOPE_BILLING_CONTACT));
        assert!(NOTIFY_SCOPES.contains(&SCOPE_USER));
    }
}
