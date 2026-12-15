use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::IntoResponse,
    Extension,
};
use serde_json::json;
use sqlx::Row;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::billing::rails::{self, Rail};
use crate::error::{ApiResult, AppError};
use crate::features;
use crate::models::plan::*;
use crate::AppState;

// ── Retired (kanban t_141162e7): the plan -> affiliate-product sync ──
//
// `POST /api/v1/internal/sync-affiliate-plan` was deleted from FunnelSwift:
//   * its ONE WRITER contract requires the plan to exist in FunnelSwift's own `plans` table, which
//     a sibling app's plan_id (a uuid from another database) can never satisfy, and
//   * migration 070 forbids an affiliate product for a paid plan, so the only thing a sibling could
//     legitimately push is its own free row — which FunnelSwift already owns and seeds.
// The commissionable catalogue is FunnelSwift-owned. `notify_funnelswift_upgrade`
// (`POST /api/v1/internal/affiliate/upgrade-event`, x-internal-key) is the live cross-app call and
// is untouched.

pub async fn list_plans(State(state): State<AppState>) -> ApiResult<impl IntoResponse> {
    let plans = sqlx::query_as::<_, PlanTier>(
        "SELECT id, name, slug, description, price_monthly::text as price_monthly, price_yearly::text as price_yearly, features, checkout_url, is_active, sort_order, payment_provider, created_at FROM plan_tiers WHERE is_active = true ORDER BY sort_order ASC NULLS LAST",
    )
    .fetch_all(&state.db)
    .await?;

    // TWO RAILS AT THE TILL (ARCHITECTURE 4.17): the plan's own price IS the card price (list − 5%);
    // the list price PayPal pays is derived here, in one place, so the console can never word or
    // price it differently. Additive — every field the screen read before is unchanged.
    let priced: Vec<serde_json::Value> = plans
        .iter()
        .map(|p| {
            let mut v = serde_json::to_value(p).unwrap_or(json!({}));
            v["pricing"] = json!({
                "monthly": rail_pricing(p.price_monthly.as_deref().and_then(rails::decimal_cents)),
                "yearly": rail_pricing(p.price_yearly.as_deref().and_then(rails::decimal_cents)),
            });
            v["card_discount_copy"] = json!(rails::CARD_DISCOUNT_COPY);
            v
        })
        .collect();

    Ok(Json(json!({"plans": priced})))
}

/// The two prices a plan's term sells at, in integer cents: the card price (list − 5%) and the list
/// price PayPal pays. `null` when the term has no price, so a screen never invents a number.
fn rail_pricing(cents: Option<i64>) -> serde_json::Value {
    match cents {
        Some(c) if c > 0 => {
            let p = rails::prices_for(Rail::Card, c);
            json!({
                "card_cents": p.charged_cents,
                "list_cents": p.list_cents,
                "discount_cents": p.discount_cents,
            })
        }
        _ => serde_json::Value::Null,
    }
}

/// `GET /api/v1/public/plans` — the ANONYMOUS price list the marketing pricing page reads.
///
/// The page at `nginx/www/workflowswift/pricing.html` printed four hand-authored amounts, so an
/// operator changing a price in the console left the public page quoting a number this install no
/// longer charges, with nothing on the box able to see the drift — the defect FunnelSwift, ADASwift
/// and MissedCall each closed on their own pricing pages. This is the read that lets this page show
/// what the install actually sells; every card on it is matched to a plan by `slug`.
///
/// The INCLUDED LIMITS travel with the price (2026-11-07). They were hand-authored in the same page,
/// so raising a plan's workflow/user/tag allowance in the console left the public page advertising
/// the old allowance — the same drift as the prices, one field over. The numbers below are read from
/// the columns and `features` keys the enforcement paths actually consult
/// (`features::limit_alias` owns that vocabulary: `max_workflows`, `max_users`, `max_tags`,
/// `max_instances`, `max_api_keys`, `retention_days`); `-1` and the literal `"unlimited"` both mean
/// no cap and are reported as `"unlimited"` so a page never prints "-1 workflows".
///
/// Deliberately NARROW, and narrower than the authenticated `GET /api/v1/plans`: `slug`, `name`,
/// the two amounts, the limits a buyer is being sold, the ordering, and the operator's own
/// `payment_instructions`. No plan `id`, no `checkout_url`, no `payment_provider`, no raw feature
/// JSON — a visitor needs a price list and a way to pay, and the ids and checkout links are the
/// operator console's business. `is_active = false` rows never reach a member of the public.
pub async fn public_list_plans(State(state): State<AppState>) -> ApiResult<impl IntoResponse> {
    let rows = sqlx::query(
        "SELECT slug, name, price_monthly::text AS price_monthly, price_yearly::text AS price_yearly, \
         max_workflows, max_users, \
         (features->>'max_tags') AS max_tags, \
         (features->>'max_instances') AS max_instances, \
         (features->>'max_api_keys') AS max_api_keys, \
         COALESCE(features->>'retention_days', retention_days::text) AS retention_days, \
         (features->>'credits_monthly') AS credits_monthly \
         FROM plan_tiers WHERE is_active = true ORDER BY sort_order ASC NULLS LAST",
    )
    .fetch_all(&state.db)
    .await?;

    let plans: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            json!({
                "slug": r.try_get::<Option<String>, _>("slug").ok().flatten(),
                "name": r.try_get::<Option<String>, _>("name").ok().flatten(),
                "price_monthly": r.try_get::<Option<String>, _>("price_monthly").ok().flatten(),
                "price_yearly": r.try_get::<Option<String>, _>("price_yearly").ok().flatten(),
                "limits": {
                    "workflows": limit_value(r.try_get::<Option<i32>, _>("max_workflows").ok().flatten().map(|n| n.to_string())),
                    "users": limit_value(r.try_get::<Option<i32>, _>("max_users").ok().flatten().map(|n| n.to_string())),
                    "tags": limit_value(r.try_get::<Option<String>, _>("max_tags").ok().flatten()),
                    "instances": limit_value(r.try_get::<Option<String>, _>("max_instances").ok().flatten()),
                    "api_keys": limit_value(r.try_get::<Option<String>, _>("max_api_keys").ok().flatten()),
                    "retention_days": limit_value(r.try_get::<Option<String>, _>("retention_days").ok().flatten()),
                    "credits_monthly": limit_value(r.try_get::<Option<String>, _>("credits_monthly").ok().flatten()),
                },
            })
        })
        .collect();

    // HOW TO PAY (2026-11-18): the operator's own payment details, published here so a VISITOR on
    // the pricing page — not only a signed-in buyer on the Plan screen or a requester reading the
    // receipt mail — can see how this installation can actually take the money while no card
    // provider is configured. Empty or absent keeps the page exactly as it shipped.
    let payment_instructions = crate::billing_instructions::load(&state.db).await;

    Ok(Json(json!({
        "plans": plans,
        "total": plans.len(),
        "payment_instructions": payment_instructions,
    })))
}

/// One plan limit as the public page should print it: `null` when the plan does not declare it (so
/// the page says nothing rather than inventing a number), `"unlimited"` for `-1` / `"unlimited"`,
/// the number itself when it parses, and the raw string otherwise. Zero is a REAL limit (an operator
/// may sell a tier with no API keys), so it is printed, not dropped.
fn limit_value(raw: Option<String>) -> serde_json::Value {
    let Some(raw) = raw.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) else {
        return serde_json::Value::Null;
    };
    if raw.eq_ignore_ascii_case("unlimited") {
        return json!("unlimited");
    }
    match raw.parse::<i64>() {
        Ok(n) if n < 0 => json!("unlimited"),
        Ok(n) => json!(n),
        Err(_) => json!(raw),
    }
}

pub async fn create_plan(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    features::enforce_feature_limit(&state.db, aid, "max_plans", "Plans").await?;
    if !claims.perm_is_super_admin.unwrap_or(false) {
        return Err(AppError::Forbidden(
            "Only the super admin can create plans".to_string(),
        ));
    }

    let name = req
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let slug = req
        .get("slug")
        .and_then(|v| v.as_str())
        .unwrap_or(&name.to_lowercase().replace(' ', "-"))
        .to_string();
    let description = req.get("description").and_then(|v| v.as_str());
    let price_monthly: Option<String> = req.get("price_monthly").and_then(|v| {
        v.as_str()
            .map(|s| s.to_string())
            .or_else(|| v.as_f64().map(|n| n.to_string()))
    });
    let price_yearly: Option<String> = req.get("price_yearly").and_then(|v| {
        v.as_str()
            .map(|s| s.to_string())
            .or_else(|| v.as_f64().map(|n| n.to_string()))
    });
    let features = req.get("features");

    if name.is_empty() {
        return Err(AppError::Validation("Plan name is required".to_string()));
    }

    let payment_provider = req
        .get("payment_provider")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    // The tier's own hosted payment page (2026-10-24). This is the SECOND plan-create door (the
    // console's is `admin_settings_handler::admin_create_plan`); both write the same column so a
    // tier created here is sellable-by-link too. Blank means "no link".
    let checkout_url = req
        .get("checkout_url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    // NOTE: `plan_tiers.price_monthly/price_yearly` are NUMERIC(10,2) and sqlx has no
    // String/f64 decode for numeric at all, so EVERY read of this struct must cast the
    // column (`price_monthly::text`) — an INSERT/UPDATE ... RETURNING list must therefore
    // name its columns instead of using `RETURNING *` (kanban t_3d0c5623).
    let plan = sqlx::query_as::<_, PlanTier>(
        r#"INSERT INTO plan_tiers (id, name, slug, description, price_monthly, price_yearly, features, payment_provider, checkout_url)
           VALUES ($1, $2, $3, $4, $5::numeric, $6::numeric, $7::jsonb, $8, $9)
           RETURNING id, name, slug, description, price_monthly::text as price_monthly, price_yearly::text as price_yearly, features, checkout_url, is_active, sort_order, payment_provider, created_at"#,
    )
    .bind(Uuid::new_v4())
    .bind(&name)
    .bind(&slug)
    .bind(description)
    .bind(price_monthly)
    .bind(price_yearly)
    .bind(features)
    .bind(&payment_provider)
    .bind(checkout_url)
    .fetch_one(&state.db)
    .await?;

    Ok((StatusCode::CREATED, Json(json!({"plan": plan}))))
}

// ── Removed: the six unmounted legacy plan handlers (kanban t_647203c7) ──
//
// `delete_plan`, `admin_list_all_plans`, `admin_update_plan`, `admin_get_plan`,
// `admin_update_plan_features` and the equally unreachable `update_plan` used to live here.
// Not one of them was reachable: `grep -rn 'plan_handler::' src/` resolves only `list_plans`,
// `create_plan` and `get_plan_capabilities` (routes.rs:157,161); all six had 0 references
// anywhere in the crate, and the linker had already dropped their string literals from the
// shipped binary (`grep -a -o 'Only admins can view plans' target/release/workflowswift-api`
// -> 0, while every reachable marker is present).
//
// They were the ONLY statements in the crate that authorized on the role LITERAL
// `role == "admin"` / `"agency_admin"`, and production has no `role='admin'` row (t_2255fdea
// measured that and decided to leave it un-normalised). Dead source is a latch: mounting one
// later — the obvious temptation, since `admin_list_all_plans` reads like the console's plan
// list — would have made that literal load-bearing again and 403'd the owner, because the
// platform admin is `perm_is_super_admin`, not `role='admin'`. Deleting them makes the
// t_2255fdea decision self-enforcing: `role='admin'` now has zero readers in the crate.
//
// The live admin plan CRUD the served console calls is `admin_settings_handler::*`
// (routes.rs:696-702, gated on `perm_is_super_admin`). The mounted trio stays below.

/// GET /api/v1/plans/capabilities — get what industries the user's plan supports
pub async fn get_plan_capabilities(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    // Resolve the account's plan through the app's ONE resolver, so this display surface and the
    // entitlement path (`features::enforce_plan_flag`) can never disagree about which tier an
    // account is on. They did disagree: this function used to hand-roll the active-row lookup and,
    // when an account had NO `account_plans` row, it hard-coded the `free` tier — while
    // `features::resolve_plan_id` consults `accounts.plan_id` first and only then falls back to
    // the first active tier. Measured live on a probe account (t_3914ee20): no row,
    // `accounts.plan_id = professional`, this endpoint answered `free` while the api_access gate
    // answered `professional`.
    let resolved = features::resolve_plan_id(&state.db, aid).await?;
    let plan_id: Uuid = resolved.unwrap_or(Uuid::nil());

    // `plan_tiers.features` is NULLABLE with DEFAULT '{}'::jsonb, so the missing value is the
    // table's OWN default (kanban t_4a499b90); a bare `features::text` would fail the row decode
    // (`decoding column 2: unexpected null`) for a row that lost its default.
    let plan_info: Option<(String, String, String)> = sqlx::query_as(
        "SELECT slug, name, COALESCE(features, '{}'::jsonb)::text FROM plan_tiers WHERE id = $1",
    )
    .bind(plan_id)
    .fetch_optional(&state.db)
    .await?;

    let (plan_slug, plan_name, _plan_features) =
        plan_info.unwrap_or_else(|| ("free".to_string(), "Free".to_string(), "{}".to_string()));

    // Get max industries from feature_limits
    let max_industries: i32 = sqlx::query_scalar(
        "SELECT limit_value FROM feature_limits WHERE plan_id = $1 AND feature_key = 'max_industries'"
    )
    .bind(plan_id)
    .fetch_optional(&state.db)
    .await?
    .flatten()
    .unwrap_or(1);

    // Get which industries this plan supports
    let industry_rows = sqlx::query(
        r#"SELECT tc.slug, tc.name, tc.icon, tc.description
           FROM plan_capabilities pc
           JOIN template_categories tc ON tc.slug = pc.industry_slug
           WHERE pc.plan_id = $1 AND pc.is_active = true AND tc.is_active = true
           ORDER BY tc.sort_order"#,
    )
    .bind(plan_id)
    .fetch_all(&state.db)
    .await?;

    let mut supported_industries = Vec::new();
    for row in industry_rows {
        let slug: String = row.try_get("slug").unwrap_or_default();
        let name: String = row.try_get("name").unwrap_or_default();
        let icon: Option<String> = row.try_get("icon").ok();
        let desc: Option<String> = row.try_get("description").ok();
        supported_industries.push(json!({
            "slug": slug,
            "name": name,
            "icon": icon,
            "description": desc
        }));
    }

    // Get current usage count
    let current_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM account_industries WHERE tenant_id = $1 AND is_active = true",
    )
    .bind(aid)
    .fetch_one(&state.db)
    .await
    .unwrap_or(0);

    // Whether the account HOLDS a plan, or is only bounded by the install's fallback tier
    // (2026-10-28). `plan_slug`/`plan_name` above name the tier the GATES enforce, which for a
    // plan-less account is the cheapest active one — true of the limits, and a false statement
    // about what the customer bought. The Plan & Billing console used the name alone to badge a
    // tile "Current plan", so it labelled a level nobody chose. Same two arms as
    // `features::resolve_plan_id`, so the label and the enforcement cannot disagree.
    let plan_assigned = features::plan_assigned(&state.db, aid).await;

    Ok(Json(json!({
        "plan_id": plan_id.to_string(),
        "plan_slug": plan_slug,
        "plan_name": plan_name,
        "plan_assigned": plan_assigned,
        "max_industries": max_industries,
        "current_industries": current_count,
        "industries_remaining": if max_industries == -1 { -1 } else { (max_industries as i64) - current_count },
        "supported_industries": supported_industries
    })))
}

/// Parse a plan price stored as a string (e.g. "29.00" or "$29") into f64.
fn parse_plan_price(price: &Option<String>) -> f64 {
    price
        .as_deref()
        .map(|v| {
            v.chars()
                .filter(|c| c.is_ascii_digit() || *c == '.')
                .collect::<String>()
        })
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.0)
}

/// The plan an account is ACTUALLY on: the newest active `account_plans` row, else the plan column
/// on the account itself — the same two arms `features::resolve_plan_id` prefers.
///
/// Deliberately NOT `resolve_plan_id`: its THIRD arm is the install's cheapest active tier, which is
/// only the level the write gates enforce for a workspace nobody placed anywhere — not a plan the
/// customer holds. So a hand-move of a plan-less workspace IS a change (mail it), while a hand-move
/// onto the tier a workspace already holds is not (stay silent). Callers read this BEFORE the swap,
/// so it can never see the result of its own write and report a no-op.
pub(crate) async fn assigned_plan_id(db: &sqlx::PgPool, aid: Uuid) -> Option<Uuid> {
    let from_subscription: Option<Option<Uuid>> = sqlx::query_scalar(
        "SELECT plan_id FROM account_plans WHERE tenant_id = $1 AND status = 'active' \
         ORDER BY started_at DESC LIMIT 1",
    )
    .bind(aid)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    if let Some(pid) = from_subscription.flatten() {
        return Some(pid);
    }
    let from_account: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT plan_id FROM accounts WHERE id = $1")
            .bind(aid)
            .fetch_optional(db)
            .await
            .ok()
            .flatten();
    from_account.flatten()
}

/// Tell the customer their workspace now sits on a different plan (kanban t_e12d2e73).
///
/// WHY THIS EXISTS. Self-serve checkout needs a payment provider and this installation holds none,
/// so nearly every paid seat is given BY HAND from the operator console (`PUT
/// /api/v1/admin/accounts/{id}/plan`, and the Tenants/Usage plan pickers that call it). That switch
/// was silent: the tier changed and the customer's only clue was a screen whose allowances had
/// moved. A customer deserves the same confirmation a card payment sends — which plan they are on,
/// that nothing was charged, and where to see what it includes.
///
/// The mail goes through `email::send_email`, the app's one transactional funnel, so it inherits the
/// workspace's own branding and the fleet's reserved-address gate (a probe/harness recipient is
/// recorded `withheld` and never handed to a relay — no extra check needed here). Best effort by
/// design: the plan is already written, so a mail failure is logged and never fails the assignment.
///
/// Returns `(emailed, reason)` with reason `emailed` | `unchanged` | `no_recipient` | `mail_failed`,
/// so the operator's screen can say what happened instead of guessing.
pub(crate) async fn notify_plan_change(
    state: &AppState,
    aid: Uuid,
    plan_id: Uuid,
    previous_plan_id: Option<Uuid>,
) -> (bool, &'static str) {
    // A second save of the same plan must not mail the customer again.
    if previous_plan_id == Some(plan_id) {
        return (false, "unchanged");
    }
    let plan: Option<(String, String)> =
        sqlx::query_as("SELECT slug, name FROM plan_tiers WHERE id = $1")
            .bind(plan_id)
            .fetch_optional(&state.db)
            .await
            .unwrap_or(None);
    let Some((_slug, plan_name)) = plan else {
        // The caller already validated the tier; an unreadable name is not a mail we can send.
        return (false, "unchanged");
    };
    // The workspace's OWN owner is the person to tell: the tier change is about their allowances.
    // Same recipient rule the plan-request receipt uses (owner/company_admin first, then the oldest
    // active user), so one workspace never has two contradictory "who we email" answers.
    let who: Option<(String, String)> = sqlx::query_as(
        "SELECT email, COALESCE(NULLIF(name, ''), 'there') FROM users \
          WHERE tenant_id = $1 AND email <> '' AND is_active \
          ORDER BY (role IN ('owner','company_admin')) DESC, sort_order NULLS LAST, \
                   created_at ASC LIMIT 1",
    )
    .bind(aid)
    .fetch_optional(&state.db)
    .await
    .unwrap_or(None);
    let Some((email, name)) = who else {
        return (false, "no_recipient");
    };
    let to = email.trim();
    if to.is_empty() {
        return (false, "no_recipient");
    }
    let vars = json!({
        "name": name,
        "plan_name": plan_name,
        "email": to,
        "app_url": "https://app.workflowswift.com",
    });
    match crate::email::send_email(state, Some(aid), to, "plan_changed", &vars).await {
        Ok(()) => {
            tracing::info!(
                account = %aid, plan = %plan_name,
                "plan change: the customer was told"
            );
            (true, "emailed")
        }
        Err(e) => {
            tracing::warn!(
                account = %aid, plan = %plan_name, error = %e,
                "plan change: the customer could not be told"
            );
            (false, "mail_failed")
        }
    }
}

/// Fire-and-forget notification to FunnelSwift that a user upgraded to a paid plan,
/// so the referring affiliate is credited (permanent, no expiry).
pub(crate) async fn notify_funnelswift_upgrade(
    config: &crate::config::AppConfig,
    email: &str,
    plan_name: &str,
    plan_price: f64,
    event_id: &str,
    affiliate_id: Option<Uuid>,
) {
    if email.is_empty() || config.funnelswift_url.is_empty() {
        return;
    }
    let url = format!(
        "{}/api/v1/internal/affiliate/upgrade-event",
        config.funnelswift_url.trim_end_matches('/')
    );
    let key = config.internal_sync_key.clone();
    // INLINE ATTRIBUTION (CEO ruling 2026-12-15, bus 6065/6066): the money event carries the
    // affiliate id INSIDE the payload — the account's first-touch affiliate, the one affiliate per
    // software (David 2026-12-14). An organic account ships `affiliate_id: null`; the key is never
    // omitted (contract §"The money event").
    let payload = serde_json::json!({
        "source_app": "workflowswift",
        "email": email,
        "affiliate_id": affiliate_id.map(|u| u.to_string()),
        "plan_name": plan_name,
        "plan_price": plan_price,
        "event_id": event_id,
    });
    tokio::spawn(async move {
        let _ = reqwest::Client::new()
            .post(&url)
            .header("x-internal-key", key)
            .json(&payload)
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await;
    });
}

/// Resolve the account's email + plan, and notify FunnelSwift if it's a PAID upgrade.
/// Free-plan assignment is the initial attribution (handled at tag time), not an upgrade.
///
/// `event_id` is the STABLE idempotency key — the purchase's own `checkout_sessions.id` — so a
/// re-queued payment webhook carries the SAME id and FunnelSwift records exactly one commission.
pub(crate) async fn attribute_plan_upgrade(
    state: &AppState,
    aid: Uuid,
    plan_id: Uuid,
    event_id: Uuid,
) {
    let plan: Option<(String, Option<String>)> =
        sqlx::query_as("SELECT name, price_monthly::text FROM plan_tiers WHERE id = $1")
            .bind(plan_id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
    let Some((plan_name, price)) = plan else {
        return;
    };
    let plan_price = parse_plan_price(&price);
    if plan_price <= 0.0 {
        return;
    }
    let email: Option<String> =
        sqlx::query_scalar("SELECT email FROM users WHERE tenant_id = $1 LIMIT 1")
            .bind(aid)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
    let Some(email) = email else {
        return;
    };
    // The inline affiliate id is the ACCOUNT's first-touch affiliate (write-once, the one affiliate
    // per software — David 2026-12-14). An organic account has none, so `None` rides inline as null.
    let referred_by: Option<Uuid> =
        sqlx::query_scalar("SELECT referred_by_affiliate_id FROM accounts WHERE id = $1")
            .bind(aid)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
    notify_funnelswift_upgrade(
        &state.config,
        &email,
        &plan_name,
        plan_price,
        &event_id.to_string(),
        referred_by,
    )
    .await;
}

/// Signed `POST /api/internal/events/user-upgraded` — the BADGE flip (kanban t_4be108e8, the money
/// half's second arm).
///
/// Money and status travel on separate paths on purpose: the key-authenticated `upgrade-event`
/// (above) credits the commission ledger; this HMAC-signed event flips the affiliate's dashboard
/// badge Free → Upgraded. It is sent ONLY when the account actually carries an attribution — an
/// organic account has no badge to flip, and no affiliate id is ever invented. The signature uses
/// the SAME `AFFILIATE_HMAC_SECRET` as the provisioning receiver: `X-Timestamp` + `X-Signature:
/// sha256=<hex HMAC-SHA256(timestamp.body)>`.
pub(crate) async fn notify_funnelswift_user_upgraded(
    state: &AppState,
    account_id: Uuid,
    plan_id: Uuid,
) {
    let referred_by: Option<Uuid> =
        sqlx::query_scalar("SELECT referred_by_affiliate_id FROM accounts WHERE id = $1")
            .bind(account_id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
    let Some(affiliate_id) = referred_by else {
        // Organic account: no affiliate to flip a badge for.
        return;
    };

    let plan_slug: Option<String> = sqlx::query_scalar("SELECT slug FROM plan_tiers WHERE id = $1")
        .bind(plan_id)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten();
    let Some(new_plan_tier) = plan_slug.filter(|s| !s.trim().is_empty()) else {
        return;
    };

    let email: Option<String> =
        sqlx::query_scalar("SELECT email FROM users WHERE tenant_id = $1 LIMIT 1")
            .bind(account_id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
    let Some(email) = email else {
        return;
    };

    send_signed_user_upgraded(&state.config, &email, affiliate_id, &new_plan_tier).await;
}

/// Fire-and-forget signed delivery of the badge-flip event. An unset secret means the flagship can
/// verify nothing, so nothing is sent (the same "unconfigured" shape as the receiver's refusal) —
/// sending unsigned would be a forgery-shaped delivery.
async fn send_signed_user_upgraded(
    config: &crate::config::AppConfig,
    email: &str,
    affiliate_id: Uuid,
    new_plan_tier: &str,
) {
    if config.funnelswift_url.is_empty() || config.affiliate_hmac_secret.is_empty() {
        return;
    }
    let body = serde_json::to_string(&user_upgraded_body(email, affiliate_id, new_plan_tier))
        .unwrap_or_default();
    let timestamp = chrono::Utc::now().timestamp();
    let message = format!("{}.{}", timestamp, body);
    let signature = sign_hmac(&config.affiliate_hmac_secret, &message);

    let url = user_upgraded_url(&config.funnelswift_url);

    tokio::spawn(async move {
        let result = reqwest::Client::new()
            .post(&url)
            .header("X-Timestamp", timestamp.to_string())
            .header("X-Signature", signature)
            .header("Content-Type", "application/json")
            .body(body)
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await;
        match result {
            Ok(resp) if resp.status().is_success() => {
                tracing::info!(
                    status = resp.status().as_u16(),
                    "user-upgraded delivered to FunnelSwift"
                );
            }
            Ok(resp) => {
                tracing::warn!(
                    status = resp.status().as_u16(),
                    "user-upgraded refused by FunnelSwift"
                );
            }
            Err(e) => {
                tracing::warn!(error = %e, "user-upgraded could not be delivered to FunnelSwift");
            }
        }
    });
}

/// HMAC-SHA256 over `message`, returned in the receiver's exact envelope: `sha256=<hex>`. The
/// provisioning receiver verifies this same shape (constant-time), so the sender and receiver are
/// one scheme — the two halves can never drift.
fn sign_hmac(secret: &str, message: &str) -> String {
    use hmac::{Hmac, Mac};
    type HmacSha256 = Hmac<sha2::Sha256>;
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts a key of any length");
    mac.update(message.as_bytes());
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

/// The badge-flip event body — EXACTLY the four contract fields, nothing more (the flagship's
/// receiver keys on them; an extra field is harmless but a missing one drops the flip).
fn user_upgraded_body(email: &str, affiliate_id: Uuid, new_plan_tier: &str) -> serde_json::Value {
    json!({
        "email": email,
        "target_app_slug": "workflowswift",
        "affiliate_id": affiliate_id.to_string(),
        "new_plan_tier": new_plan_tier,
    })
}

/// The flagship endpoint for the badge flip. Trailing-slash tolerant so a misconfigured base URL
/// cannot produce a doubled `//`.
fn user_upgraded_url(base: &str) -> String {
    format!(
        "{}/api/internal/events/user-upgraded",
        base.trim_end_matches('/')
    )
}

#[cfg(test)]
mod user_upgraded_tests {
    use super::*;
    use crate::handlers::affiliate_provision::signature_matches;

    #[test]
    fn the_sender_signs_what_the_receiver_verifies() {
        let secret = "shared-affiliate-secret";
        let message = "1700000000.{\"email\":\"b@example.com\"}";
        let sig = sign_hmac(secret, message);
        assert!(sig.starts_with("sha256="));
        assert!(signature_matches(secret, message, &sig));
    }

    #[test]
    fn a_tampered_message_or_key_does_not_verify() {
        let secret = "shared-affiliate-secret";
        let message = "1700000000.{\"email\":\"b@example.com\"}";
        let sig = sign_hmac(secret, message);
        // A different key must not verify, and a different message must not verify.
        assert!(!signature_matches("other-secret", message, &sig));
        assert!(!signature_matches(
            secret,
            "1700000000.{\"email\":\"evil@example.com\"}",
            &sig
        ));
    }

    #[test]
    fn the_badge_event_body_carries_exactly_the_contract_fields() {
        let affiliate = Uuid::new_v4();
        let body = user_upgraded_body("buyer@example.com", affiliate, "pro");
        let obj = body.as_object().expect("body is an object");
        assert_eq!(
            obj.len(),
            4,
            "the body carries exactly the four contract fields"
        );
        assert_eq!(obj["email"], "buyer@example.com");
        assert_eq!(obj["target_app_slug"], "workflowswift");
        assert_eq!(obj["affiliate_id"], affiliate.to_string());
        assert_eq!(obj["new_plan_tier"], "pro");
    }

    #[test]
    fn the_badge_event_url_is_trailing_slash_tolerant() {
        assert_eq!(
            user_upgraded_url("http://localhost:8080"),
            "http://localhost:8080/api/internal/events/user-upgraded"
        );
        assert_eq!(
            user_upgraded_url("http://localhost:8080/"),
            "http://localhost:8080/api/internal/events/user-upgraded"
        );
    }
}
