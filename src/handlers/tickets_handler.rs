//! Tickets handler — real tenant-scoped support tickets.
//! Replaces the auto-generated stub (which targeted a non-existent table and
//! was not auth/tenant-scoped). Mirrors the leads handler pattern.
use crate::auth::models::Claims;
use crate::error::{ApiResult, AppError};
use crate::state::AppState;
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    Extension, Json,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::FromRow;
use uuid::Uuid;

#[derive(Debug, Serialize, FromRow)]
pub struct Ticket {
    pub id: Uuid,
    #[sqlx(rename = "tenant_id")]
    pub aid: Uuid,
    pub subject: String,
    pub description: Option<String>,
    pub status: Option<String>,
    pub priority: Option<String>,
    pub source: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    /// The tier a plan request asks for (cron 2026-10-20). `None` on an ordinary ticket.
    pub plan_slug: Option<String>,
    /// When the operator's resolve moved the workspace onto `plan_slug`. `None` = not applied yet.
    pub plan_applied_at: Option<chrono::DateTime<chrono::Utc>>,
    /// The operator's WRITTEN answer, shown to the customer on their own Tickets screen
    /// (2026-11-06). Before this the operator could only move `status`: a customer who asked
    /// "how do I connect X?" had their request marked resolved and was never told why or how.
    /// Empty string = not answered yet.
    pub reply: String,
    /// When that answer was written; `None` = no answer yet.
    pub replied_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Deserialize)]
pub struct ListQuery {
    pub status: Option<String>,
    #[serde(default)]
    pub page: i64,
    #[serde(default)]
    pub per_page: i64,
}

#[derive(Deserialize)]
pub struct CreateInput {
    pub subject: String,
    pub description: Option<String>,
    pub status: Option<String>,
    pub priority: Option<String>,
    pub source: Option<String>,
    /// The catalogue slug this request asks for. Optional: an ordinary ticket names no plan.
    pub plan_slug: Option<String>,
    /// The credit pack a `credit_pack_request` asks for (cron 2026-10-24). Optional everywhere else.
    pub credit_pack_id: Option<String>,
}

#[derive(Deserialize)]
pub struct UpdateInput {
    pub subject: Option<String>,
    pub description: Option<String>,
    pub status: Option<String>,
    pub priority: Option<String>,
}

/// Is this one of the two statuses that take a ticket OUT of the operator's open queue?
///
/// Same vocabulary the queue's own count uses (`open_count` is
/// `COUNT(*) FILTER (WHERE status NOT IN ('closed','resolved'))` in `list_all`), so the guard and
/// the queue can never disagree about what "still waiting on us" means.
fn closes_request(status: &str) -> bool {
    matches!(status.trim().to_lowercase().as_str(), "resolved" | "closed")
}

/// A CUSTOMER MAY NOT CLOSE THEIR OWN REQUEST (kanban t_d23f1330, 2026-11-18).
///
/// The plan arm of `admin_update_status` is operator-gated, but the STATUS write on the customer's
/// own door was not: measured live on the shipped binary, a customer `PUT
/// /api/v1/tickets/<own open plan request> {"status":"resolved"}` answered 200, the row turned
/// `resolved` with `plan_applied_at` NULL, and the workspace stayed on Free — the request left the
/// operator queue as "handled" with nothing applied and nobody told. `create` carried the same hole
/// one step earlier: a ticket filed with `"status":"resolved"` was born outside the queue.
///
/// The customer's own verb for cancelling is WITHDRAW (`delete` below, which the served console
/// already calls, and which removes the ask outright), so the refusal names that instead of quietly
/// taking the request off the operator's desk. Same guard, same sentence as IncentiveSwift d927ee24.
/// Checked BEFORE anything is written: a refusal leaves no row behind.
fn refuse_customer_close(claims: &Claims, status: Option<&str>) -> Result<(), AppError> {
    if claims.perm_is_super_admin.unwrap_or(false) {
        return Ok(());
    }
    if status.map(closes_request).unwrap_or(false) {
        return Err(AppError::Forbidden(
            "Only the team can mark a request resolved or closed. To cancel your request, withdraw it."
                .to_string(),
        ));
    }
    Ok(())
}

// Gate rule 5d / class 14 (kanban t_15a04e9d): the statement must be a COMPLETE compile-time
// literal, visible at the site. A `const` ident cannot be joined by `concat!`, but a `macro_rules!`
// that expands to a literal can — so the select list stays written ONCE here and every statement is
// still one literal at compile time.
macro_rules! cols {
    () => {
        "SELECT id, tenant_id, subject, description, status, priority, source, created_at, updated_at, plan_slug, plan_applied_at, reply, replied_at FROM tickets"
    };
}

const BY_ID: &str = concat!(cols!(), " WHERE id = $1");
const BY_ID_AID: &str = concat!(cols!(), " WHERE id = $1 AND tenant_id = $2");

pub async fn list(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Query(query): Query<ListQuery>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let limit = if query.per_page > 0 {
        query.per_page
    } else {
        50
    };
    let offset = if query.page > 0 {
        (query.page - 1) * limit
    } else {
        0
    };
    let rows = if query.status.is_some() {
        sqlx::query_as::<_, Ticket>("SELECT * FROM tickets WHERE tenant_id=$1 AND status=$2 ORDER BY created_at DESC LIMIT $3 OFFSET $4")
            .bind(aid).bind(&query.status).bind(limit).bind(offset)
            .fetch_all(&state.db).await?
    } else {
        sqlx::query_as::<_, Ticket>(
            "SELECT * FROM tickets WHERE tenant_id=$1 ORDER BY created_at DESC LIMIT $2 OFFSET $3",
        )
        .bind(aid)
        .bind(limit)
        .bind(offset)
        .fetch_all(&state.db)
        .await?
    };
    Ok(Json(json!({ "items": rows, "count": rows.len() })))
}

/// File the paid tier a VISITOR PICKED on the public pricing page, at the moment they sign up.
///
/// The pricing cards carry `?plan=professional` into `/signup`, nginx carries that query through to
/// `/login?register=1&plan=professional`, and the register form posted `{name, email}` — so the pick
/// died at the door: the workspace started on Free and NOTHING in the operator's Plan requests queue
/// knew a paid tier had been asked for. A tier a visitor picked is a lead, not a preference.
///
/// The row is the SAME machine-readable `source='plan_request'` ticket the console's Plan & Billing
/// request button files (`POST /tickets` with `plan_slug`), which is what the operator's Plan
/// requests screen queries (`?source=plan_request`) and what its Resolve action switches the
/// workspace with. So a signup pick is workable, not a line in a log.
///
/// Best-effort by design: a free, unknown or retired slug files nothing and returns `None`; the
/// signup itself must never fail because of a preference. Called AFTER the account exists, so the
/// ticket always has an owner.
pub async fn file_signup_plan_request(
    state: &AppState,
    aid: Uuid,
    picked: &str,
) -> Result<Option<(String, String)>, AppError> {
    // The pool is all this function's queries need; the STATE is what the buyer's acknowledgement
    // needs (its mail goes out through the app's own sender). Bound once so the SQL below is
    // unchanged.
    let db = &state.db;
    let slug = picked.trim().to_ascii_lowercase();
    if slug.is_empty() || slug == "free" {
        return Ok(None);
    }
    let row: Option<(String, String, Option<f64>, Option<f64>)> = sqlx::query_as(
        "SELECT slug, name, price_monthly::float8, price_yearly::float8 FROM plan_tiers \
         WHERE slug = $1 AND is_active = true LIMIT 1",
    )
    .bind(&slug)
    .fetch_optional(db)
    .await?;
    // An unknown / retired slug is not a request an operator could ever honour.
    let Some((slug, name, monthly, yearly)) = row else {
        return Ok(None);
    };
    let monthly = monthly.unwrap_or(0.0);
    let yearly = yearly.unwrap_or(0.0);
    // A tier that costs NOTHING is not a request to buy — the signup already starts on it.
    if monthly <= 0.0 && yearly <= 0.0 {
        return Ok(None);
    }
    // One press is one request, keyed on the TIER: a workspace with a Professional ask open can
    // still ask for Enterprise, and no visitor's pick may become two rows in the operator's queue.
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM tickets WHERE tenant_id = $1 AND source = 'plan_request' AND plan_slug = $2 \
         AND lower(status) NOT IN ('closed','resolved','done') ORDER BY created_at DESC LIMIT 1",
    )
    .bind(aid)
    .bind(&slug)
    .fetch_optional(db)
    .await?;
    if existing.is_some() {
        return Ok(Some((slug, name)));
    }
    let price = if monthly > 0.0 {
        format!("${monthly:.0}/month")
    } else {
        format!("${yearly:.0}/year")
    };
    sqlx::query(
        "INSERT INTO tickets (id, tenant_id, subject, description, status, priority, source, plan_slug) \
         VALUES ($1,$2,$3,$4,'open','medium','plan_request',$5)",
    )
    .bind(Uuid::new_v4())
    .bind(aid)
    .bind(format!("Upgrade request: {name} plan"))
    .bind(format!(
        "Picked the {name} plan ({price}) on the pricing page at signup. Self-serve checkout is not \
         open yet, so the team has to switch this workspace onto the paid plan by hand."
    ))
    .bind(&slug)
    .execute(db)
    .await?;
    // ACKNOWLEDGE THE BUYER (2026-11-14). The Support screen's own request already mails the
    // customer a receipt; this door — the one the pricing cards lead to — filed the ticket and left
    // them with only the welcome mail. The operator is NOT mailed from here: it already gets the
    // "a customer arrived" alert for this same signup, and a second one for the plan ask is noise.
    // Best effort, so a mail failure never turns a recorded request into a failed signup.
    let _receipt = notify_plan_request_receipt_to_customer(
        state,
        aid,
        &format!("Upgrade request: {name} plan"),
    )
    .await;
    Ok(Some((slug, name)))
}

/// Both spellings a console may use for "the customer is asking to change plan": the operator
/// queue labels it `plan_request`, the served console files it as `plan_request` too, and older
/// builds sent `billing` for the same intent.
fn is_plan_request(source: &str) -> bool {
    matches!(source, "plan_request" | "billing")
}
pub async fn create(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(b): Json<CreateInput>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    if b.subject.trim().is_empty() {
        return Err(AppError::Validation("subject is required".into()));
    }
    // A ticket cannot be BORN outside the operator's queue (kanban t_d23f1330). The status is the
    // caller's, so without this a customer filed a plan request with `"status":"resolved"` and it
    // never appeared in the queue at all — `list_all`'s `open_count` only counts rows whose status
    // is neither `resolved` nor `closed`. Refused here, before the INSERT (`closes_request`).
    refuse_customer_close(&claims, b.status.as_deref())?;
    let id = Uuid::new_v4();
    let status = b.status.clone().unwrap_or_else(|| "open".to_string());
    let priority = b.priority.clone().unwrap_or_else(|| "medium".to_string());
    let source = b.source.clone().unwrap_or_else(|| "manual".to_string());
    // kanban t_zz-tickets — `tickets.description` is `text NOT NULL DEFAULT ''`, and this INSERT
    // names the column explicitly, so binding the Option straight through sent SQL NULL and the
    // column DEFAULT never applied: a ticket created WITHOUT a description — the console's own form
    // skips blank inputs, and `subject` is the only required field — answered
    // `500 {"code":500,"error":true,"message":"Database error"}` (measured live 2026-10-14; the same
    // body WITH a description answered 201). Bind the column's own default instead of NULL.
    let description = b.description.clone().unwrap_or_default();
    // The tier a plan request ASKS FOR travels with the row (cron 2026-10-20). Before this it lived
    // only as words inside `subject` ("Upgrade request: Professional plan"), so the operator's
    // resolve had nothing machine-readable to move the workspace onto and the customer stayed on the
    // free plan while being told the request was handled (measured live). Validated here against the
    // ACTIVE catalogue, so a typo or a retired tier is a 400 at filing time rather than a request no
    // operator can match to a plan.
    let plan_slug = b
        .plan_slug
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);
    if let Some(slug) = plan_slug.as_deref() {
        let known: Option<String> =
            sqlx::query_scalar("SELECT name FROM plan_tiers WHERE slug = $1 AND is_active = true")
                .bind(slug)
                .fetch_optional(&state.db)
                .await?;
        if known.is_none() {
            return Err(AppError::Validation(format!(
                "No active plan with slug '{slug}'"
            )));
        }
    }
    // A plan request must carry the tier it asks FOR, machine-readable: the operator's resolve
    // moves the workspace onto `plan_slug` and nothing else can. The console sent only the words
    // ("Plan request — Professional ($49/mo)") until 2026-10-21, so every request filed from it
    // resolved to no plan at all — measured live on the shipped binary: filed twice, resolved as
    // the operator, `GET /auth/me` still answered "Free" and the only active `account_plans` row
    // was `free`, while the customer had been mailed that the plan was set up. Derive the tier
    // from the subject against the ACTIVE catalogue when the caller omits it, so a cached console
    // cannot file a request that can never be honoured; and refuse when nothing can be named,
    // because a plan request with no plan is a dead row in the operator's queue.
    let plan_slug = if plan_slug.is_none() && is_plan_request(&source) {
        sqlx::query_scalar::<_, String>(
            "SELECT slug FROM plan_tiers WHERE is_active = true AND $1 ILIKE '%' || name || '%' \
             ORDER BY length(name) DESC LIMIT 1",
        )
        .bind(&b.subject)
        .fetch_optional(&state.db)
        .await?
    } else {
        plan_slug
    };
    if is_plan_request(&source) && plan_slug.is_none() {
        return Err(AppError::Validation(
            "A plan request must name the plan it asks for".into(),
        ));
    }
    // A second press on the same plan is not a second request (fleet-wide, 2026-10-21 — the same
    // rule IncentiveSwift's `plan_requests` and MissedCall's upgrade ask already carry). Measured
    // live on the shipped binary: two POSTs one after the other wrote TWO open `plan_request`
    // tickets and queued two receipts, so the operator's queue read as two customers asking once.
    // Keyed on the TIER, so a workspace with a Professional ask open can still ask for Enterprise,
    // and ordinary support tickets are never deduped (a question may legitimately repeat).
    if is_plan_request(&source) {
        if let Some(slug) = plan_slug.as_deref() {
            let existing: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM tickets WHERE tenant_id = $1 AND source = $2 AND plan_slug = $3 \
                 AND lower(status) NOT IN ('closed','resolved','done') \
                 ORDER BY created_at DESC LIMIT 1",
            )
            .bind(aid)
            .bind(&source)
            .bind(slug)
            .fetch_optional(&state.db)
            .await?;
            if let Some(existing_id) = existing {
                let row = sqlx::query_as::<_, Ticket>(BY_ID)
                    .bind(existing_id)
                    .fetch_one(&state.db)
                    .await?;
                // `acknowledged: false` because nothing new was mailed: the receipt went out with
                // the FIRST press, and a second mail for the same ask is exactly the noise this
                // guard exists to stop.
                return Ok((
                    StatusCode::OK,
                    Json(json!({ "item": row, "acknowledged": false, "already_open": true })),
                ));
            }
        }
    }
    // ── Credit-pack request ───────────────────────────────────────────────────────────────
    // The Credits screen offers four packs with real prices and, until this, no way to obtain one:
    // the only purchase route is super-admin-only AND scoped to the caller's own account, while a
    // deployed workflow's balance gate refuses at zero credits — measured live on a fresh Free
    // workspace: `POST /credits/deduct` answered 400 "Insufficient credits. Need 2, have 0."
    // A pack request is a TICKET, the same shape a plan upgrade already uses: nothing is charged
    // here, the operator sees it in the Plan requests queue, and the same resolve that applies a
    // plan applies the pack's credits (`admin_update_status`).
    let credit_pack_id = if source == "credit_pack_request" {
        let raw = b
            .credit_pack_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AppError::Validation("A credit pack request must name the pack it asks for".into())
            })?;
        let pack_id = Uuid::parse_str(raw)
            .map_err(|_| AppError::Validation("Invalid credit_pack_id".into()))?;
        // Validated against the ACTIVE catalogue, so a retired pack is refused at filing time
        // instead of sitting in the queue as a row no operator can fulfil.
        let known: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM credit_packages WHERE id = $1 AND is_active = true")
                .bind(pack_id)
                .fetch_optional(&state.db)
                .await?;
        if known.is_none() {
            return Err(AppError::Validation(
                "No active credit pack with that id".into(),
            ));
        }
        // One open ask per pack — the same rule plan requests carry, and keyed on the PACK so a
        // workspace asking for the Growth Pack is not swallowed by an open Starter request.
        let existing: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM tickets WHERE tenant_id = $1 AND source = 'credit_pack_request' \
             AND credit_pack_id = $2 AND lower(status) NOT IN ('closed','resolved','done') \
             ORDER BY created_at DESC LIMIT 1",
        )
        .bind(aid)
        .bind(pack_id)
        .fetch_optional(&state.db)
        .await?;
        if let Some(existing_id) = existing {
            let row = sqlx::query_as::<_, Ticket>(BY_ID)
                .bind(existing_id)
                .fetch_one(&state.db)
                .await?;
            return Ok((
                StatusCode::OK,
                Json(json!({ "item": row, "acknowledged": false, "already_open": true })),
            ));
        }
        Some(pack_id)
    } else {
        None
    };
    sqlx::query("INSERT INTO tickets (id, tenant_id, subject, description, status, priority, source, plan_slug, credit_pack_id) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)")
        .bind(id).bind(aid).bind(&b.subject).bind(&description).bind(&status).bind(&priority).bind(&source)
        .bind(plan_slug.as_deref())
        .bind(credit_pack_id)
        .execute(&state.db).await?;
    let row = sqlx::query_as::<_, Ticket>(BY_ID)
        .bind(id)
        .fetch_one(&state.db)
        .await?;
    // A PLAN REQUEST is the console's way to buy while checkout is closed (cron 2026-10-20): the row
    // was written and the customer's inbox stayed empty until an operator happened to answer. The
    // receipt goes out here, best-effort, and `acknowledged` reports whether it was actually queued
    // so the console can only promise a mail that exists. Both spellings are accepted because the
    // served console files `source:'billing'` while the operator queue labels the same intent
    // `plan_request` — the customer's intent is identical and neither may be silent.
    let acknowledged = if is_plan_request(&source) {
        notify_customer_of_plan_request(&state, &row).await
    } else {
        // An ORDINARY help request (2026-11-09): the plan arm above only ever covered a request to
        // buy, so "I cannot sign in" or "my runs are blank" wrote a row and told nobody. One alert
        // per filed ticket; the plan arm is exclusive, so this can never double-mail.
        let workspace: String = sqlx::query_scalar(
            "SELECT COALESCE(NULLIF(btrim(name), ''), 'A workspace') FROM accounts WHERE id = $1",
        )
        .bind(aid)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| "A workspace".to_string());
        let reply_to: String =
            sqlx::query_scalar("SELECT COALESCE(email, '') FROM users WHERE id::text = $1")
                .bind(&claims.sub)
                .fetch_optional(&state.db)
                .await
                .ok()
                .flatten()
                .unwrap_or_default();
        let _notified = crate::email::send_support_request_operator_alert(
            &state,
            &workspace,
            &reply_to,
            &b.subject,
            &description,
        )
        .await;
        // ACKNOWLEDGE THE CUSTOMER (2026-11-16). The plan arm above only covers a request to buy;
        // an ordinary help request ("I cannot sign in", "my runs are blank") was written to the
        // queue and acknowledged to nobody — the person who wrote in could not tell whether their
        // message had reached anyone. Same writer shape as the plan receipt, and exclusive with it,
        // so one filed ticket can never produce two receipts. Best effort: the row is the record.
        notify_support_request_receipt(&state, aid, &b.subject).await
    };
    Ok((
        StatusCode::CREATED,
        Json(json!({ "item": row, "acknowledged": acknowledged })),
    ))
}

/// The receipt a customer gets the moment their plan request is filed (cron 2026-10-20).
///
/// Filed from the console's Plans section as a real ticket (`source='plan_request'`). While checkout
/// is closed that request IS the buying path, so an unanswered one is a lost sale. Sends to the
/// workspace's OWN owner through `email::send_email` — the funnel that carries per-account branding
/// and withholds reserved/harness domains, so a probe records the attempt without a message leaving
/// the box. Best-effort: the row is the record the operator works from.
async fn notify_customer_of_plan_request(state: &AppState, ticket: &Ticket) -> bool {
    notify_plan_request_receipt(state, ticket.aid, &ticket.subject).await
}

/// The receipt itself, keyed on (workspace, subject) instead of a whole ticket row.
///
/// Extracted 2026-11-05 for `checkout_handler::record_refused_upgrade`: a press on Upgrade with no
/// payment provider files the identical `source='plan_request'` row, and until now only the Support
/// screen's own request path mailed the customer — the buyer who pressed the Upgrade button got a
/// ticket and silence (the defect ADASwift 6539342 and FunnelSwift 6c645b2 closed the same day).
/// Best-effort, exactly as before: a mail failure must never turn a recorded request into an error,
/// and a reserved/harness address is withheld by `email::send_email` while still recording the try.
pub(crate) async fn notify_plan_request_receipt(
    state: &AppState,
    aid: Uuid,
    subject: &str,
) -> bool {
    let owner: Option<(String, String)> = sqlx::query_as(
        "SELECT name, email FROM users WHERE tenant_id = $1 AND is_active ORDER BY (role IN ('owner','company_admin')) DESC, sort_order NULLS LAST, created_at ASC LIMIT 1",
    )
    .bind(aid)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let Some((_name, email)) = owner else {
        tracing::warn!(%aid, "plan request: the workspace has no active user to acknowledge");
        return false;
    };
    // The OTHER half of this event (2026-11-09): tell the operator who can actually move the row.
    // Deliberately fired BEFORE the customer's receipt and independent of its outcome — the operator
    // must hear about an ask even when the workspace's own mail server is what is broken. Best
    // effort, and silent when no operator address is configured.
    let _operator_alerted =
        crate::email::send_plan_request_operator_alert(state, aid, subject, &email).await;
    notify_plan_request_receipt_to_customer(state, aid, subject).await
}

/// The CUSTOMER half alone (2026-11-14). The signup door already mails the operator a "a customer
/// arrived" alert, so re-using the whole `notify_plan_request_receipt` there would mail the operator
/// twice for one signup — the exact noise the operator alert discipline exists to prevent. This is
/// the acknowledgement the buyer needs and nothing else: "we have your request for <plan>".
///
/// Measured live before this: a signup asking for `professional` filed the `plan_request` ticket and
/// left the buyer with only the welcome mail, while the Support screen's own request mailed them a
/// receipt. Same ask, two doors, one acknowledgement.
pub(crate) async fn notify_plan_request_receipt_to_customer(
    state: &AppState,
    aid: Uuid,
    subject: &str,
) -> bool {
    // OPERATOR SELF-REQUEST (2026-11-18). When the filer IS the platform operator
    // (`perm_is_super_admin` or an operator role), the receipt would mail the operator's own inbox
    // about a request their own account filed. The ticket row still lands in the queue; only the
    // receipt is withheld — the same rule as the operator-alert arm above.
    if crate::email::account_is_platform_admin(state, aid).await {
        tracing::info!(aid = %aid, "operator self-request: receipt suppressed");
        return false;
    }
    let owner: Option<(String, String)> = sqlx::query_as(
        "SELECT name, email FROM users WHERE tenant_id = $1 AND is_active ORDER BY (role IN ('owner','company_admin')) DESC, sort_order NULLS LAST, created_at ASC LIMIT 1",
    )
    .bind(aid)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let Some((name, email)) = owner else {
        tracing::warn!(%aid, "plan request: the workspace has no active user to acknowledge");
        return false;
    };
    let vars = json!({
        "name": name,
        "ticket_subject": subject,
        // HOW TO PAY (2026-11-16). This template answers a request to BUY — `payment_providers` is
        // empty on this install, so a plan request IS the buying path, and until these words existed
        // the receipt said "a person will reply" and never where to send the money. Empty when the
        // operator has written none, which leaves the mail byte-for-byte as it was.
        "payment_instructions": crate::billing_instructions::load(&state.db)
            .await
            .unwrap_or_default(),
        "app_url": "https://app.workflowswift.com",
    });
    match crate::email::send_email(state, Some(aid), &email, "plan_request_receipt", &vars).await {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!(%aid, "plan-request receipt to {email} failed: {e}");
            false
        }
    }
}

/// Tell the CUSTOMER that an ORDINARY help request was received (2026-11-16).
///
/// The plan receipt above answers "I want to buy"; this one answers "help me". Same writer shape —
/// the workspace's owner row is read from `users` and the mail goes through `email::send_email`, the
/// one funnel carrying per-account branding, the editable template and the reserved-address gate —
/// so a probe address is recorded `withheld` and no message is attempted.
///
/// Returns whether the mail was QUEUED, which is what the route reports as `acknowledged`: the
/// console must never promise an acknowledgement that did not happen. Best effort by construction —
/// the ticket row is the record, and a mail failure must never fail a filed request.
pub(crate) async fn notify_support_request_receipt(
    state: &AppState,
    aid: Uuid,
    subject: &str,
) -> bool {
    // OPERATOR SELF-REQUEST (2026-11-18). Same rule as the plan receipt above: a support request
    // filed by the platform operator's own workspace must not mail the operator a receipt for
    // talking to themselves. The ticket row still lands in the queue; only the receipt is withheld.
    if crate::email::account_is_platform_admin(state, aid).await {
        tracing::info!(aid = %aid, "operator self-request: receipt suppressed");
        return false;
    }
    let owner: Option<(String, String)> = sqlx::query_as(
        "SELECT name, email FROM users WHERE tenant_id = $1 AND is_active ORDER BY (role IN ('owner','company_admin')) DESC, sort_order NULLS LAST, created_at ASC LIMIT 1",
    )
    .bind(aid)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let Some((name, email)) = owner else {
        tracing::warn!(%aid, "support receipt: the workspace has no active user to acknowledge");
        return false;
    };
    let vars = json!({
        "name": name,
        "ticket_subject": subject,
        "app_url": "https://app.workflowswift.com",
    });
    match crate::email::send_email(state, Some(aid), &email, "support_request_receipt", &vars).await
    {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!(%aid, "support receipt to {email} failed: {e}");
            false
        }
    }
}

pub async fn get(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let row = sqlx::query_as::<_, Ticket>(BY_ID_AID)
        .bind(id)
        .bind(aid)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("Ticket not found".into()))?;
    Ok(Json(json!({ "item": row })))
}

pub async fn update(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(b): Json<UpdateInput>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let cur = sqlx::query_as::<_, Ticket>(BY_ID_AID)
        .bind(id)
        .bind(aid)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("Ticket not found".into()))?;
    // THE WRITE THAT CLOSED THE REQUEST (kanban t_d23f1330): see `refuse_customer_close`. After the
    // scoped read (so a stranger still gets the same 404) and BEFORE the UPDATE.
    refuse_customer_close(&claims, b.status.as_deref())?;
    sqlx::query("UPDATE tickets SET subject=COALESCE($2,subject), description=COALESCE($3,description), status=COALESCE($4,status), priority=COALESCE($5,priority), updated_at=NOW() WHERE id=$1 AND tenant_id=$6")
        .bind(id)
        .bind(b.subject.as_ref().unwrap_or(&cur.subject))
        .bind(b.description.as_ref().or(cur.description.as_ref()))
        .bind(b.status.as_ref().or(cur.status.as_ref()))
        .bind(b.priority.as_ref().or(cur.priority.as_ref()))
        .bind(aid)
        .execute(&state.db).await?;
    let row = sqlx::query_as::<_, Ticket>(BY_ID)
        .bind(id)
        .fetch_one(&state.db)
        .await?;
    Ok(Json(json!({ "item": row })))
}

pub async fn delete(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let r = sqlx::query("DELETE FROM tickets WHERE id=$1 AND tenant_id=$2")
        .bind(id)
        .bind(aid)
        .execute(&state.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound("Ticket not found".into()));
    }
    Ok(Json(json!({ "deleted": true })))
}

// ── The OPERATOR's cross-tenant queue (2026-10-19) ────────────────────────────────────────────────
// The customer console files a plan request as a real ticket (`source='plan_request'`, the
// `requestPlan` button on the served console's Plans section). `list` above is TENANT-SCOPED
// (`WHERE aid = $1`), and the operator's own Support > Tickets panel calls exactly that route — so a
// request filed by a customer landed in that customer's workspace and was invisible to the operator
// unless he impersonated the workspace first. Measured live 2026-10-19: a customer filed "Plan
// request — Starter ($29/mo)" (201), and a super-admin session answered `GET /api/v1/tickets` 200
// without that row while `GET /api/v1/admin/tickets` was 404.
//
// These two handlers are the missing surface: they read across tenants and are gated on the SAME
// flag the admin middleware enforces (`users.perm_is_super_admin`), checked in the handler as well so
// the rule does not depend on where the router happens to mount them. Read is one page of every
// workspace's tickets newest-first, with the workspace NAME joined in so a row is attributable
// without a second lookup; the write sets the STATUS only (that is the whole operator decision here —
// "picked this up" / "done"), and never edits a customer's own words.
#[derive(Debug, Serialize, FromRow)]
pub struct AdminTicket {
    pub id: Uuid,
    /// NULL for a message filed from the contact page: that visitor has no workspace (migration
    /// 101), and an inner assumption of a workspace would hide the row from the operator.
    #[sqlx(rename = "tenant_id")]
    pub aid: Option<Uuid>,
    /// The address the visitor typed on the contact page; '' on every workspace ticket.
    #[sqlx(default)]
    pub requested_by: String,
    pub account_name: Option<String>,
    pub subject: String,
    pub description: Option<String>,
    pub status: Option<String>,
    pub priority: Option<String>,
    pub source: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    /// The tier this request asks for (cron 2026-10-20); `None` on an ordinary ticket.
    pub plan_slug: Option<String>,
    /// The tier's display name (joined from `plan_tiers`), so the operator row names the plan rather
    /// than printing a slug.
    pub plan_name: Option<String>,
    /// When the resolve moved the workspace onto that tier; `None` = still waiting.
    pub plan_applied_at: Option<chrono::DateTime<chrono::Utc>>,
    /// The harness marker of the workspace that filed this (`accounts.probe_harness`), e.g.
    /// `auto-example.invalid`. Empty for a real customer. Without it the operator's queue cannot
    /// tell a revenue-shaped "Upgrade request" from a test run, and the probe rows read as
    /// customers waiting on an answer (measured 2026-10-20: both open requests in the queue were
    /// harness rows). Exposed, never filtered server-side: hiding a row here would make the queue
    /// lie in the other direction.
    pub account_probe: Option<String>,
    /// The operator's written answer, so the queue shows what the customer has already been told
    /// instead of inviting a second, different reply (2026-11-06).
    pub reply: String,
    /// When that answer was written; `None` = still unanswered.
    pub replied_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Deserialize)]
pub struct AdminListQuery {
    pub status: Option<String>,
    pub source: Option<String>,
    #[serde(default)]
    pub page: i64,
    #[serde(default)]
    pub per_page: i64,
}

#[derive(Debug, Deserialize)]
pub struct AdminStatusInput {
    pub status: String,
    /// The sentence the CUSTOMER reads on their own Tickets screen. Optional: a plain status move
    /// (plan resolve, credit grant) carries no answer, and an empty string is treated as "no answer".
    #[serde(default)]
    pub reply: Option<String>,
}

fn require_super_admin(claims: &Claims) -> Result<(), AppError> {
    // A plain platform-admin VA seat (`role = 'admin'`) must see the queue too, not only the
    // `perm_is_super_admin` flag: David or one of his VAs reads plan requests, so accepting the
    // role aligns this door with the rest of the app (src/auth/handlers.rs treats `admin` and
    // `super_admin` alike).
    if claims.perm_is_super_admin.unwrap_or(false) || claims.role == "admin" {
        Ok(())
    } else {
        Err(AppError::Forbidden(
            "Only the platform operator can read every workspace's tickets".to_string(),
        ))
    }
}

/// The canonical three-state value the operator queue reads for a plan request
/// (2026-11-27). One-directional and total: `open` and anything unrecognised read `open` so
/// nothing hides from the queue, `pending`/`in_progress`/`contacted` mean a person has spoken to
/// the customer, and the finished values read `closed`.
fn queue_status_of(stored: Option<&str>) -> &'static str {
    match stored {
        Some(s) => match s.trim().to_lowercase().as_str() {
            "pending" | "in_progress" | "contacted" => "contacted",
            "closed" | "resolved" | "done" | "solved" | "declined" | "withdrawn" => "closed",
            _ => "open",
        },
        None => "open",
    }
}

/// `GET /api/v1/admin/tickets` — every workspace's support tickets, newest first.
///
/// Optional `status` / `source` filters (`source=plan_request` is the upgrade queue), and the
/// console's own paging (`page`, `per_page`, capped at 200). Returns `{items, count}` — the same
/// envelope `list` answers, so one console renderer serves both.
pub async fn list_all(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Query(q): Query<AdminListQuery>,
) -> ApiResult<impl IntoResponse> {
    require_super_admin(&claims)?;
    let limit = if q.per_page > 0 {
        q.per_page.min(200)
    } else {
        50
    };
    let offset = if q.page > 1 { (q.page - 1) * limit } else { 0 };
    let rows = sqlx::query_as::<_, AdminTicket>(
        "SELECT t.id, t.tenant_id, COALESCE(a.name, 'Website visitor') AS account_name, t.subject, t.description, t.status, t.priority, t.source, t.created_at, t.updated_at, t.plan_slug, COALESCE(pt.name, t.plan_slug) AS plan_name, t.plan_applied_at, COALESCE(a.probe_harness, '') AS account_probe, t.reply, t.replied_at, COALESCE(t.requested_by, '') AS requested_by FROM tickets t LEFT JOIN accounts a ON a.id = t.tenant_id LEFT JOIN plan_tiers pt ON pt.slug = t.plan_slug WHERE ($1::text IS NULL OR t.status = $1) AND ($2::text IS NULL OR t.source = $2) ORDER BY t.created_at DESC LIMIT $3 OFFSET $4",
    )
    .bind(q.status.as_deref())
    .bind(q.source.as_deref())
    .bind(limit)
    .bind(offset)
    .fetch_all(&state.db)
    .await?;

    // THE REAL SIZE OF THE QUEUE (2026-11-07). `count` used to be `rows.len()`, i.e. the PAGE
    // length: a console that paged 200 of 400 was told `count: 200`, and a badge built on it would
    // stop at the page cap. Two numbers, both from the database and both honouring the same
    // filters as the page: `count` is every matching ticket, `open_count` is the ones still waiting
    // on an operator (`closed`/`resolved` are the two terminal states `admin_update_status`
    // accepts). A caller that only wants the page still reads `items`.
    let (count, open_count): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COUNT(*) FILTER (WHERE status NOT IN ('closed', 'resolved')) \
           FROM tickets t \
          WHERE ($1::text IS NULL OR t.status = $1) AND ($2::text IS NULL OR t.source = $2)",
    )
    .bind(q.status.as_deref())
    .bind(q.source.as_deref())
    .fetch_one(&state.db)
    .await?;

    // Add the canonical `queue_status` to each row (2026-11-27). The raw `status` is kept so the
    // console and existing callers still see the stored vocabulary; the operator queue renders the
    // three-state value on top of it.
    let items: Vec<serde_json::Value> = rows
        .iter()
        .map(|row| {
            let mut v = serde_json::to_value(row).unwrap_or(serde_json::Value::Null);
            if let serde_json::Value::Object(map) = &mut v {
                map.insert(
                    "queue_status".to_string(),
                    serde_json::Value::String(queue_status_of(row.status.as_deref()).to_string()),
                );
            }
            v
        })
        .collect();

    Ok(Json(json!({
        "items": items,
        "count": count,
        "open_count": open_count,
    })))
}

/// `PUT /api/v1/admin/tickets/{id}` — move ANY workspace's ticket to a new status.
///
/// The customer's own route (`update` above) is pinned to `aid`, which is why an operator could not
/// even mark a plan request as handled without impersonating the tenant. Status only: the subject and
/// description belong to the person who wrote them.
pub async fn admin_update_status(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(b): Json<AdminStatusInput>,
) -> ApiResult<impl IntoResponse> {
    require_super_admin(&claims)?;
    let status = b.status.trim().to_lowercase();
    if !matches!(
        status.as_str(),
        "open" | "pending" | "closed" | "resolved" | "contacted"
    ) {
        return Err(AppError::Validation(
            "status must be one of: open, pending, closed, resolved, contacted".to_string(),
        ));
    }
    // The operator queue speaks the canonical three states (open → contacted → closed); this app
    // stores `contacted` under its own `pending` vocabulary, so the customer's own Tickets screen
    // keeps its existing meaning. Raw stored values pass through unchanged for compatibility.
    let status = match status.as_str() {
        "contacted" => "pending".to_string(),
        other => other.to_string(),
    };
    // The status BEFORE this call (2026-10-19). The customer is told only when something actually
    // moved: a console that re-sends the value it already shows, or an operator double-clicking
    // "Mark handled", must not mail the same person twice about the same non-event.
    let prior: Option<(
        String,
        Option<Uuid>,
        Option<String>,
        bool,
        Option<Uuid>,
        bool,
    )> = sqlx::query_as(
        "SELECT status, tenant_id, plan_slug, (plan_applied_at IS NOT NULL), credit_pack_id, \
         (credits_applied_at IS NOT NULL) FROM tickets WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some((
        prior_status,
        ticket_aid,
        requested_plan,
        already_applied,
        ticket_credit_pack,
        credits_already_applied,
    )) = prior
    else {
        return Err(AppError::NotFound("Ticket not found".into()));
    };
    // A message filed from the contact page has NO workspace. It can carry no plan and no credit
    // pack, so the arms below never run for it; the nil id exists only so those binds keep their
    // type. The reply notice is what must still reach the visitor (see `notify_customer`).
    let public_visitor = ticket_aid.is_none();
    let ticket_aid = ticket_aid.unwrap_or_else(Uuid::nil);
    let changed = prior_status != status;
    // ── The operator's WRITTEN ANSWER (2026-11-06) ─────────────────────────────────────────
    // Status alone told the customer *that* something happened, never *what* was decided: a
    // support question could only be marked resolved. `reply` is the sentence they read on their
    // own Tickets screen. An absent or blank value writes nothing, so every existing caller
    // (plan resolve, credit grant, a double-clicked "Mark handled") behaves exactly as before.
    let reply_text: Option<String> = b
        .reply
        .as_deref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let reply_saved = reply_text.is_some();
    if let Some(r) = reply_text.as_deref() {
        if r.chars().count() > 4000 {
            return Err(AppError::Validation(
                "reply must be 4000 characters or fewer".to_string(),
            ));
        }
    }
    let updated = if let Some(r) = reply_text.as_deref() {
        sqlx::query(
            "UPDATE tickets SET status = $2, reply = $3, replied_at = NOW(), updated_at = NOW() WHERE id = $1",
        )
        .bind(id)
        .bind(&status)
        .bind(r)
        .execute(&state.db)
        .await?
    } else {
        sqlx::query("UPDATE tickets SET status = $2, updated_at = NOW() WHERE id = $1")
            .bind(id)
            .bind(&status)
            .execute(&state.db)
            .await?
    };
    if updated.rows_affected() == 0 {
        return Err(AppError::NotFound("Ticket not found".into()));
    }
    // MOVE THE WORKSPACE ONTO THE PLAN IT ASKED FOR (cron 2026-10-20). Before this the operator's
    // "Resolved" changed one word on the row and the customer was mailed "handled" while the
    // workspace stayed on the free plan — measured live on the shipped binary: filed a Professional
    // request, resolved it as a super-admin, `GET /auth/me` still answered plan_name "Free" and the
    // only active `account_plans` row was `free`. The switch is deliberately the SAME shape the
    // platform's "assign plan" route uses (`admin_assign_plan`): supersede every active row, insert
    // the new one, one transaction — `features::resolve_plan_id` reads the newest ACTIVE row first,
    // so two live plans can never be ambiguous. Idempotent through `plan_applied_at`: a second
    // resolve, or a following "closed", never supersedes the same tier twice.
    let mut plan_applied = false;
    let mut applied_plan_name: Option<String> = None;
    if changed && matches!(status.as_str(), "resolved" | "closed") && !already_applied {
        if let Some(slug) = requested_plan.as_deref() {
            // The requested tier's PRICE travels with it (2026-11-19): the move below is REFUSED
            // when the workspace already holds a dearer plan, and tiers are compared on the
            // catalogue price every tier carries (`price_monthly` — the ladder the tiers are
            // ordered on). Same guard as ADASwift 7128abe / IncentiveSwift b2b9d004.
            let plan: Option<(Uuid, Option<String>, f64)> = sqlx::query_as(
                "SELECT id, name, COALESCE(price_monthly, 0)::float8 FROM plan_tiers \
                  WHERE slug = $1 AND is_active = true",
            )
            .bind(slug)
            .fetch_optional(&state.db)
            .await?;
            match plan {
                Some((plan_id, plan_name, requested_price)) => {
                    // The workspace's CURRENT tier: slug and catalogue price together, newest
                    // ACTIVE row first — the same row `features::resolve_plan_id` reads.
                    let current: Option<(String, f64)> = sqlx::query_as(
                        "SELECT pt.slug, COALESCE(pt.price_monthly, 0)::float8 \
                           FROM account_plans ap JOIN plan_tiers pt ON pt.id = ap.plan_id \
                          WHERE ap.tenant_id = $1 AND ap.status = 'active' \
                          ORDER BY ap.started_at DESC, ap.created_at DESC LIMIT 1",
                    )
                    .bind(ticket_aid)
                    .fetch_optional(&state.db)
                    .await?;
                    let current_slug = current.as_ref().map(|(s, _)| s.clone());
                    let current_price = current.as_ref().map(|(_, p)| *p).unwrap_or(0.0);
                    if current_slug.is_some()
                        && current_slug.as_deref() != Some(slug)
                        && current_price > requested_price + 0.001
                    {
                        // CLOSING A REQUEST IS NOT THE SAME AS APPLYING IT (2026-11-19). The queue
                        // keeps stale asks, so an older request for a cheaper tier can sit beside a
                        // workspace that has since been put on a dearer one. Honouring that row
                        // would silently DOWNGRADE a paying customer because an operator cleared a
                        // queue, and re-grant that cheaper plan's welcome credits. A strictly
                        // cheaper ask is answered with the plan left where it is and
                        // `plan_applied_at` still NULL, so the row stays visibly unapplied. An
                        // equal-price ask still goes through (that is a side switch).
                        tracing::info!(
                            ticket = %id,
                            account = %ticket_aid,
                            held = %current_slug.as_deref().unwrap_or_default(),
                            asked = %slug,
                            "Plan request resolved: the workspace already holds a dearer plan - no downgrade applied"
                        );
                    } else {
                        let mut tx = state.db.begin().await?;
                        sqlx::query(
                            "UPDATE account_plans SET status = 'superseded', is_active = false, expires_at = NOW() \
                             WHERE tenant_id = $1 AND status = 'active'",
                        )
                        .bind(ticket_aid)
                        .execute(&mut *tx)
                        .await?;
                        sqlx::query(
                            "INSERT INTO account_plans (tenant_id, plan_id, status, started_at) \
                             VALUES ($1, $2, 'active', NOW())",
                        )
                        .bind(ticket_aid)
                        .bind(plan_id)
                        .execute(&mut *tx)
                        .await?;
                        // The customer's requested plan is seated — fund it, or the workspace it was
                        // just moved onto still cannot run a single workflow (kanban t_b0774174).
                        crate::handlers::credit_handler::grant_plan_welcome_credits(
                            &mut tx, ticket_aid, plan_id,
                        )
                        .await?;
                        sqlx::query("UPDATE tickets SET plan_applied_at = NOW() WHERE id = $1")
                            .bind(id)
                            .execute(&mut *tx)
                            .await?;
                        tx.commit().await?;
                        // THE CUSTOMER IS TOLD BY THIS RESOLVE'S OWN NOTICE (kanban t_e12d2e73), so
                        // this path is deliberately NOT wired to `plan_handler::notify_plan_change`:
                        // `notify_customer` below sends the `ticket_update` mail, and
                        // `email::ticket_update_wording` states "your workspace is now on the <plan>
                        // plan … this change charged you nothing" whenever a plan was applied. A second
                        // "plan changed" mail here would announce the same click twice.
                        plan_applied = true;
                        applied_plan_name = plan_name;
                        tracing::info!(
                            ticket = %id,
                            account = %ticket_aid,
                            plan = %slug,
                            "Plan request resolved — the workspace was moved onto the requested plan"
                        );
                    }
                }
                None => {
                    tracing::warn!(
                        ticket = %id,
                        plan = %slug,
                        "Plan request names a tier that is no longer active — status only, nothing switched"
                    );
                }
            }
        }
    }
    // ── Apply the pack a credit request names ──────────────────────────────────────────────
    // Same transactional shape as the plan switch above and idempotent the same way: the row
    // records `credits_applied_at`, so a second resolve (or a later "closed") never grants twice.
    // A `grant` transaction, not `purchase`: no money moved through the app — the operator made
    // the arrangement by hand, exactly like a plan switch. The ticket id is the reference, which
    // makes the ledger line traceable back to the ask.
    let mut credits_applied: Option<i32> = None;
    let mut credits_balance: Option<i64> = None;
    if changed && matches!(status.as_str(), "resolved" | "closed") && !credits_already_applied {
        if let Some(pack_id) = ticket_credit_pack {
            let pack: Option<(String, i32)> = sqlx::query_as(
                "SELECT name, credits FROM credit_packages WHERE id = $1 AND is_active = true",
            )
            .bind(pack_id)
            .fetch_optional(&state.db)
            .await?;
            match pack {
                Some((name, credits)) if credits > 0 => {
                    let mut tx = state.db.begin().await?;
                    sqlx::query(
                        "INSERT INTO credit_transactions (id, tenant_id, amount, transaction_type, description, reference_id) \
                         VALUES ($1, $2, $3, 'grant', $4, $5)",
                    )
                    .bind(Uuid::new_v4())
                    .bind(ticket_aid)
                    .bind(credits)
                    .bind(format!(
                        "Credit pack applied: {name} ({credits} credits) — request {id}"
                    ))
                    .bind(id.to_string())
                    .execute(&mut *tx)
                    .await?;
                    sqlx::query("UPDATE tickets SET credits_applied_at = NOW() WHERE id = $1")
                        .bind(id)
                        .execute(&mut *tx)
                        .await?;
                    tx.commit().await?;
                    credits_applied = Some(credits);
                    credits_balance = sqlx::query_scalar(
                        "SELECT COALESCE(SUM(amount), 0) FROM credit_transactions WHERE tenant_id = $1",
                    )
                    .bind(ticket_aid)
                    .fetch_one(&state.db)
                    .await
                    .ok();
                    tracing::info!(
                        ticket = %id,
                        account = %ticket_aid,
                        credits,
                        "Credit pack request resolved — the credits were added to the workspace"
                    );
                }
                Some(_) => tracing::warn!(
                    ticket = %id,
                    "Credit pack declares no credits — status only, nothing granted"
                ),
                None => tracing::warn!(
                    ticket = %id,
                    "Credit request names a pack that is no longer active — status only, nothing granted"
                ),
            }
        }
    }
    // Re-read through the SAME joined select the list uses, so the console repaints an attributable
    // row (account name included) rather than a bare ticket.
    let row = sqlx::query_as::<_, AdminTicket>(
        "SELECT t.id, t.tenant_id, COALESCE(a.name, 'Website visitor') AS account_name, t.subject, t.description, t.status, t.priority, t.source, t.created_at, t.updated_at, t.plan_slug, COALESCE(pt.name, t.plan_slug) AS plan_name, t.plan_applied_at, COALESCE(a.probe_harness, '') AS account_probe, t.reply, t.replied_at, COALESCE(t.requested_by, '') AS requested_by FROM tickets t LEFT JOIN accounts a ON a.id = t.tenant_id LEFT JOIN plan_tiers pt ON pt.slug = t.plan_slug WHERE t.id = $1",
    )
    .bind(id)
    .fetch_one(&state.db)
    .await?;
    if changed || reply_saved {
        // The plan the workspace was ACTUALLY moved onto, when this resolve applied one: the
        // notice then states it instead of hedging about what a plan request might mean.
        //
        // An ANSWER on its own is news too (2026-11-06): the console files status + reply in one
        // call, but correcting the sentence on an already-resolved ticket must still reach the
        // person who asked. The answer travels in `vars.reply` (see `notify_customer`).
        notify_customer(
            &state,
            &row,
            &status,
            applied_plan_name.as_deref(),
            reply_text.as_deref(),
        )
        .await;
    }
    Ok(Json(json!({
        "item": row,
        "plan_applied": plan_applied,
        "plan_name": applied_plan_name,
        // `None` when this ticket was not a credit request: the console then says nothing about credits.
        "credits_applied": credits_applied,
        "credits_balance": credits_balance,
        // True only when this call actually stored an answer, so the console can say the customer
        // will read it instead of a vague "saved".
        "reply_saved": reply_text.is_some(),
    })))
}

/// A message from someone who is NOT signed in — the served contact page's form.
#[derive(Debug, Deserialize)]
pub struct PublicTicketInput {
    #[serde(default)]
    pub name: String,
    pub email: String,
    pub subject: String,
    #[serde(default)]
    pub description: String,
}

/// At most this many messages from one address within an hour.
const PUBLIC_HOURLY_LIMIT: i64 = 3;

/// `POST /api/v1/public/support-request` — file a help request from the contact page.
///
/// WHY THIS EXISTS (measured 2026-11-06 on dns.google and cloudflare-dns.com): every support
/// address this product printed lived on a domain publishing **MX = 0**, and nothing on this host
/// listens on port 25, so a locked-out customer's "write to support@…" message BOUNCED. This arm
/// files the same kind of ticket the signed-in arm writes, attached to no workspace (migration 101)
/// and filed by no user, so it lands in the operator queue the team already answers.
///
/// Deliberately narrow: no workspace is created, nothing is mailed at filing time, no plan moves.
pub async fn create_public(
    State(state): State<AppState>,
    Json(body): Json<PublicTicketInput>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let email = body.email.trim().to_lowercase();
    let at = email.find('@').unwrap_or(0);
    if at == 0
        || at == email.len() - 1
        || email.len() > 254
        || email.chars().any(|c| c.is_whitespace() || c.is_control())
        || !email[at + 1..].contains('.')
    {
        return Err(AppError::BadRequest(
            "Enter an email address we can reply to.".to_string(),
        ));
    }
    let subject: String = body
        .subject
        .trim()
        .chars()
        .take(200)
        .collect::<String>()
        .trim()
        .to_string();
    if subject.is_empty() {
        return Err(AppError::BadRequest(
            "Give your message a short subject so the team knows what it is about.".to_string(),
        ));
    }
    let message: String = body
        .description
        .trim()
        .chars()
        .take(4000)
        .collect::<String>()
        .trim()
        .to_string();
    if message.is_empty() {
        return Err(AppError::BadRequest(
            "Write your message so the team knows what you need.".to_string(),
        ));
    }
    let name: String = body.name.trim().chars().take(120).collect();
    let description = if name.trim().is_empty() {
        message
    } else {
        format!("{} wrote:\n\n{}", name.trim(), message)
    };

    let recent: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM tickets WHERE lower(requested_by) = $1 AND created_at > now() - interval '1 hour'",
    )
    .bind(&email)
    .fetch_one(&state.db)
    .await?;
    if recent >= PUBLIC_HOURLY_LIMIT {
        return Ok((
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "status": 429,
                "error": "You have sent us several messages in the last hour. Please wait a little, or reply to the email we already have from you.",
                "retry_after_seconds": 3600
            })),
        ));
    }

    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM tickets WHERE tenant_id IS NULL AND lower(requested_by) = $1 \
           AND lower(subject) = lower($2) AND status IN ('open','in_progress') \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(&email)
    .bind(&subject)
    .fetch_optional(&state.db)
    .await?;
    if let Some(id) = existing {
        return Ok((
            StatusCode::OK,
            Json(json!({
                "id": id,
                "status": "existing",
                "message": "We already have your message with that subject — the team will reply to the address you gave."
            })),
        ));
    }

    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO tickets (id, tenant_id, subject, description, status, priority, source, requested_by) \
         VALUES ($1, NULL, $2, $3, 'open', 'medium', 'contact_form', $4)",
    )
    .bind(id)
    .bind(&subject)
    .bind(&description)
    .bind(&email)
    .execute(&state.db)
    .await?;

    // TELL THE OPERATOR (2026-11-09). The row above is the record; this is the notification. Until it
    // existed a locked-out customer's only way back in was a console nobody had been told to open.
    // Best effort: the row is already written, so a mail failure is logged and the 201 kept.
    let notified = crate::email::send_support_request_operator_alert(
        &state,
        name.trim(),
        &email,
        &subject,
        &description,
    )
    .await;
    tracing::info!(ticket = %id, operator_notified = notified, "public support request filed");

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": id,
            "status": "open",
            "message": "Your message is with our team. We will reply to the address you gave."
        })),
    ))
}

/// `POST /api/v1/public/support-answer` — read the team's answer to a message filed from the
/// contact page (2026-11-06).
///
/// WHY THIS EXISTS: a visitor who is not signed in has no Tickets screen. The answer an operator
/// writes would otherwise exist only on a row they can never load, and if the notice mail is lost
/// (spam folder, mistyped address, a locked-out customer who never sees it) the answer is gone for
/// them. The ticket id is an unguessable uuid and the address is the one they filed with, so the
/// pair is the credential; either one alone answers the same neutral 404, which keeps the route
/// from confirming that a ticket exists.
///
/// Narrow by construction: it reads ONE row, only when that row carries no workspace (a workspace
/// ticket is read by its own signed-in users through `/tickets/{id}`), and it returns the subject,
/// the status and the answer — never the description, never other visitors' rows, never a list.
#[derive(Debug, Deserialize)]
pub struct PublicAnswerInput {
    pub ticket_id: String,
    pub email: String,
}

pub async fn support_answer(
    State(state): State<AppState>,
    Json(body): Json<PublicAnswerInput>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let email = body.email.trim().to_lowercase();
    let id = Uuid::parse_str(body.ticket_id.trim()).map_err(|_| {
        AppError::NotFound("We have no message from you with that reference.".to_string())
    })?;
    let row: Option<(String, Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT subject, status, reply, replied_at::text FROM tickets \
          WHERE id = $1 AND tenant_id IS NULL AND lower(requested_by) = $2",
    )
    .bind(id)
    .bind(&email)
    .fetch_optional(&state.db)
    .await?;
    let Some((subject, status, reply, replied_at)) = row else {
        return Err(AppError::NotFound(
            "We have no message from that address with that reference. Check the reference and the \
             email address you filed with."
                .to_string(),
        ));
    };
    Ok((
        StatusCode::OK,
        Json(json!({
            "id": id,
            "subject": subject,
            "status": status,
            "reply": reply,
            "replied_at": replied_at,
        })),
    ))
}

/// Tell the person who filed the request that it moved (2026-10-19).
///
/// The operator's action is already committed when this runs, so it is best-effort by construction:
/// a mail that cannot go out is logged and never turns a successful status change into a 500. The
/// recipient is the workspace's OWN owner (the same pick `auth` uses for lifecycle mail), never a
/// free-text address — and `email::send_email` withholds reserved/harness domains, so a probe
/// workspace (`...@example.invalid`) records the attempt in `email_send_log` without any message
/// leaving the box.
async fn notify_customer(
    state: &AppState,
    ticket: &AdminTicket,
    status: &str,
    applied_plan: Option<&str>,
    reply: Option<&str>,
) {
    // ── A MESSAGE FROM THE CONTACT PAGE (2026-11-06) ─────────────────────────────────────────
    // This ticket belongs to no workspace and was filed by no user: the address to answer is the
    // one the visitor typed. Without this arm the operator's answer would be stored and the
    // visitor told nothing — the exact dead end the contact form exists to close. A reserved /
    // harness recipient is withheld by the send funnel itself, so a probe is never mailed.
    if ticket.aid.is_none() {
        let visitor = ticket.requested_by.trim().to_string();
        if visitor.is_empty() {
            return;
        }
        let vars = json!({
            "name": "there",
            "ticket_subject": ticket.subject,
            "status": status,
            "plan_name": applied_plan,
            // The operator's OWN words (2026-11-06). Without this the visitor received "your
            // request has been resolved" and nothing else, and there is no screen they can log
            // into to read the answer — so the answer WAS the missing half of the feature.
            "reply": reply,
            // The contact page's "check the answer" form posts the ticket id it was given.
            "ticket_id": ticket.id,
            "public_visitor": true,
            "app_url": "https://app.workflowswift.com",
        });
        if let Err(e) =
            crate::email::send_email(state, None, &visitor, "ticket_update", &vars).await
        {
            tracing::warn!(ticket = %ticket.id, "public ticket notice to {visitor} failed: {e}");
        }
        return;
    }
    let aid = ticket.aid.unwrap_or_else(Uuid::nil);
    let owner: Option<(String, String)> = sqlx::query_as(
        "SELECT name, email FROM users WHERE tenant_id = $1 AND is_active ORDER BY (role IN ('owner','company_admin')) DESC, sort_order NULLS LAST, created_at ASC LIMIT 1",
    )
    .bind(aid)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let Some((name, email)) = owner else {
        tracing::warn!(
            ticket = %ticket.id,
            aid = %aid,
            "ticket status change: the workspace has no active user to notify"
        );
        return;
    };
    let vars = json!({
        "name": name,
        "ticket_subject": ticket.subject,
        "status": status,
        // `None` renders as JSON null, which the template arm reads as "no plan moved".
        "plan_name": applied_plan,
        // The worker's written answer, so the person who asked reads it in the mail instead of
        // having to sign in to find out what was decided (2026-11-06).
        "reply": reply,
        "ticket_id": ticket.id,
        "public_visitor": false,
        "app_url": "https://app.workflowswift.com",
    });
    if let Err(e) = crate::email::send_email(state, Some(aid), &email, "ticket_update", &vars).await
    {
        tracing::warn!(
            ticket = %ticket.id,
            "ticket status notice to {email} failed: {e}"
        );
    }
}
