//! Feature limits enforcement — reads limits from plan_tiers.
//!
//! Resolution order for a numeric limit (first hit wins):
//!   1. `plan_tiers.features` JSONB, the exact key (`max_templates`) and then the
//!      bare alias (`templates`) — this is what the admin Plans UI writes.
//!   2. the dedicated `plan_tiers` column (legacy: max_workflows / max_users).
//!   3. the `feature_limits` table (legacy per-plan overrides).
//!   4. not configured -> allow (backwards compatible).
//!
//! Value semantics: `-1`, a missing value, or the string `"unlimited"` means unlimited;
//! `0` means "not included in this plan"; anything else is a hard cap.
//!
//! Plan resolution: an active `account_plans` row, else `accounts.plan_id`, else the CHEAPEST
//! active tier by price (the free tier) — `resolve_plan_id`. Accounts with no plan must NOT be
//! unlimited — that made every gate in the product decorative.

use crate::error::AppError;
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// The canonical numeric limit keys the admin UI can set per plan.
pub const NUMERIC_LIMIT_KEYS: [&str; 15] = [
    "max_workflows",
    "max_templates",
    "max_instances",
    "max_users",
    "max_automations",
    "max_integrations",
    "max_api_keys",
    "max_clients",
    "max_portfolio",
    "max_tags",
    "max_industries",
    "max_plans",
    "max_credit_packages",
    "retention_days",
    // The account's hourly outbound Notify cap (kanban t_d3ff37ef). It has a dedicated
    // `plan_tiers` column AND is read by a live gate — `crate::notify::per_hour_cap`, which the
    // Notify dispatch route applies before every send.
    "max_notify_per_hour",
];

/// The canonical boolean (on/off) feature keys the admin UI can set per plan.
///
/// Exactly two documented classes live here (kanban t_413b4aab, asserted by
/// `boolean_keys_are_either_gated_or_documented_support_promises`):
///
///   1. GATED — a live gate in this crate reads the key:
///      * `n8n_deploy`  — the n8n deploy path (`can_deploy_n8n` is its dedicated mirror column);
///      * `api_access`  — API-key minting AND use (`has_api_access` is its mirror column).
///   2. SUPPORT PROMISES — no code path, because the promise is the support process:
///      * `priority_support`  — "Priority email and chat support";
///      * `dedicated_support` — "Dedicated account manager";
///      * `sla_guarantee`     — "Service level agreement guarantee".
///      These are kept deliberately: retiring them is a pricing/support-contract decision, not an
///      engineering one. They are named in docs/admin-guide.md section "Support-tier promises" so
///      the next "a flag no gate reads" census does not re-flag them.
///
/// RETIRED here by kanban t_1aa78926 (migration 074): `csv_export`, `webhook_export`,
/// `google_sheets` — all three ON for every plan including Free and honoured by no code path
/// (no CSV writer/store/download, no export contract, no Google credential or destination).
///
/// RETIRED here by kanban t_413b4aab (migration 075): `custom_branding`, `audit_logs`,
/// `custom_reports` — they sell a SOFTWARE capability that does not exist in this crate, so they
/// were advertised on paid tiers with nothing behind them:
///   * `custom_branding` — the `accounts` branding columns (logo_url / branding_name /
///     primary_color / accent_color) had no writer, no reader and no renderer, and this app has
///     no per-tenant public page to white-label; kanban t_731bf864 then DROPPED those columns
///     (plus the equally unused `custom_domain`) in migration 077, so the schema no longer
///     advertises the capability either. Re-adding the key requires the writer, the gate AND the
///     render surface first — see models/account.rs;
///   * `audit_logs` — the `audit_logs` table holds 0 rows and is written by nothing; its only
///     reader (`GET /dashboard/activity`) was deleted by kanban t_3a8ccd2a;
///   * `custom_reports` — no report table, handler, route or console surface.
/// Do not re-add any of them without the gate that honours them, plus the surface that delivers.
pub const BOOLEAN_FLAG_KEYS: [&str; 5] = [
    "n8n_deploy",
    "api_access",
    "priority_support",
    "dedicated_support",
    "sla_guarantee",
];

/// Aliases accepted for a feature key — (features JSONB keys..., dedicated column).
fn aliases(key: &str) -> (&'static [&'static str], Option<&'static str>) {
    match key {
        "max_workflows" | "workflows" => (&["max_workflows", "workflows"], Some("max_workflows")),
        "max_users" | "users" | "team_members" => (&["max_users", "users"], Some("max_users")),
        "max_templates" | "templates" => (&["max_templates", "templates"], None),
        "max_instances" | "instances" => (&["max_instances", "instances"], None),
        "max_automations" | "automations" => (&["max_automations", "automations"], None),
        "max_integrations" | "integrations" => (&["max_integrations", "integrations"], None),
        "max_api_keys" | "api_keys" => (&["max_api_keys", "api_keys"], None),
        "max_clients" | "clients" => (&["max_clients", "clients"], None),
        "max_portfolio" | "portfolio" => (&["max_portfolio", "portfolio"], None),
        "max_tags" | "tags" => (&["max_tags", "tags"], None),
        "max_industries" | "industries" => (&["max_industries", "industries"], None),
        "max_plans" | "plans" => (&["max_plans", "plans"], None),
        "max_credit_packages" | "credit_packages" => {
            (&["max_credit_packages", "credit_packages"], None)
        }
        "max_notify_per_hour" | "notify_per_hour" => (
            &["max_notify_per_hour", "notify_per_hour"],
            Some("max_notify_per_hour"),
        ),
        "retention_days" => (&["retention_days"], Some("retention_days")),
        "n8n_deploy" => (&["n8n_deploy", "can_deploy_n8n"], Some("can_deploy_n8n")),
        "api_access" => (&["api_access", "has_api_access"], Some("has_api_access")),
        // Kept as support-CONTRACT promises, not code gates (kanban t_413b4aab). The three that
        // used to sit here — custom_branding, audit_logs, custom_reports — had no mechanism and
        // were retired in migrations/075_retire_unbacked_plan_flags.sql.
        "priority_support" => (&["priority_support"], None),
        "dedicated_support" => (&["dedicated_support"], None),
        "sla_guarantee" => (&["sla_guarantee"], None),
        other => (&[], other_column(other)),
    }
}

// `match` arms need 'static strings; this keeps the catch-all arm compile-time clean.
fn other_column(_key: &str) -> Option<&'static str> {
    None
}

/// The WHOLE statement that reads a dedicated `plan_tiers` column — at COMPILE time.
///
/// Gate rule 5d (class 14): a query must not be BUILT at run time. This used to be
/// `format!("SELECT {} FROM plan_tiers WHERE id = $1", col)`, so the text a request ran was decided
/// by a run-time string and no reader of this file could see it. Same fix as ADASwift b2362eb: the
/// match returns the complete literal.
///
/// The arm set is exactly the set `aliases()` can return a column for — its fallback,
/// `other_column()`, is always `None` — so a call site cannot reach the `_` arm. That invariant is
/// asserted by `every_reachable_column_has_a_literal_statement()` below.
fn tier_column_sql(col: &str) -> Option<&'static str> {
    match col {
        "max_workflows" => Some("SELECT max_workflows FROM plan_tiers WHERE id = $1"),
        "max_users" => Some("SELECT max_users FROM plan_tiers WHERE id = $1"),
        "retention_days" => Some("SELECT retention_days FROM plan_tiers WHERE id = $1"),
        "can_deploy_n8n" => Some("SELECT can_deploy_n8n FROM plan_tiers WHERE id = $1"),
        "has_api_access" => Some("SELECT has_api_access FROM plan_tiers WHERE id = $1"),
        "max_notify_per_hour" => Some("SELECT max_notify_per_hour FROM plan_tiers WHERE id = $1"),
        _ => None,
    }
}

/// Resolve the effective plan for an account. Never returns unlimited-by-omission:
/// a plan-less account falls back to the free tier.
///
/// The fallback is the CHEAPEST ACTIVE tier (`price_monthly`, then `name`), not "the first row by
/// `sort_order`" (kanban t_1fcaacb2). `sort_order` is a DISPLAY pin an operator drags in the admin
/// Plans tab — it carries no pricing meaning and every `plan_tiers` row was seeded with its own
/// value, so reading a PLAN GRANT off it meant a display edit could silently re-grant every
/// plan-less account a different tier's limits. Price is the property the fallback actually means:
/// the free tier is the plan that costs nothing. Measured live 2026-10-13 the two queries agree —
/// Free ($0.00, sort_order 0) — and the free tier is the only $0 active tier.
pub async fn resolve_plan_id(db: &PgPool, aid: Uuid) -> Result<Option<Uuid>, AppError> {
    if let Some(pid) = sqlx::query_scalar::<_, Option<Uuid>>(
        "SELECT plan_id FROM account_plans WHERE tenant_id = $1 AND status = 'active' \
         ORDER BY started_at DESC LIMIT 1",
    )
    .bind(aid)
    .fetch_optional(db)
    .await?
    .flatten()
    {
        return Ok(Some(pid));
    }

    if let Some(pid) =
        sqlx::query_scalar::<_, Option<Uuid>>("SELECT plan_id FROM accounts WHERE id = $1")
            .bind(aid)
            .fetch_optional(db)
            .await?
            .flatten()
    {
        return Ok(Some(pid));
    }

    Ok(sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM plan_tiers WHERE is_active = true \
         ORDER BY price_monthly ASC NULLS LAST, name ASC, created_at ASC LIMIT 1",
    )
    .fetch_optional(db)
    .await?)
}

/// Does this account HOLD a plan, or is it merely bounded by one? (2026-10-28)
///
/// [`resolve_plan_id`] has three arms: an active `account_plans` row, then `accounts.plan_id`,
/// then the install's cheapest active tier as a FALLBACK. The first two are plans a customer (or an
/// operator) actually put this account on; the third is only the level the write gates enforce when
/// nobody has. The Plan & Billing screen could not tell them apart, so it badged the Free tile
/// "Current plan" and headed the page "Your plan — Free" for a workspace that never chose anything.
/// Measured live 2026-10-28: 7 of this install's 12 accounts are in exactly that state.
///
/// This answers the distinction for DISPLAY, off the same two arms `resolve_plan_id` prefers, so a
/// label read here can never disagree with the plan the entitlement path enforces. It is not a
/// second resolver and must not grow into one — it answers one yes/no question.
///
/// A database error degrades to `true`: the caller paints "the plan you hold", which is the old
/// behaviour, and an unreadable row can never make a genuinely-subscribed workspace look plan-less.
pub async fn plan_assigned(db: &PgPool, aid: Uuid) -> bool {
    let from_subscription = sqlx::query_scalar::<_, Option<Uuid>>(
        "SELECT plan_id FROM account_plans WHERE tenant_id = $1 AND status = 'active' \
         ORDER BY started_at DESC LIMIT 1",
    )
    .bind(aid)
    .fetch_optional(db)
    .await;

    match from_subscription {
        Ok(Some(Some(_))) => true,
        Ok(_) => {
            let from_account =
                sqlx::query_scalar::<_, Option<Uuid>>("SELECT plan_id FROM accounts WHERE id = $1")
                    .bind(aid)
                    .fetch_optional(db)
                    .await;
            match from_account {
                Ok(row) => row.flatten().is_some(),
                Err(_) => true,
            }
        }
        Err(_) => true,
    }
}

/// Resolve a numeric limit for a plan. `None` = not configured (allow).
pub async fn resolve_limit(
    db: &PgPool,
    pid: Uuid,
    feature_key: &str,
) -> Result<Option<i64>, AppError> {
    let (json_keys, column) = aliases(feature_key);

    // 1. features JSONB (admin-set), exact key first then bare alias.
    for k in json_keys {
        let raw: Option<serde_json::Value> =
            sqlx::query_scalar("SELECT features -> $2 FROM plan_tiers WHERE id = $1")
                .bind(pid)
                .bind(k)
                .fetch_optional(db)
                .await?
                .flatten();
        if let Some(v) = raw {
            if let Some(n) = v.as_i64() {
                return Ok(Some(n));
            }
            if let Some(s) = v.as_str() {
                if s.eq_ignore_ascii_case("unlimited") {
                    return Ok(Some(-1));
                }
                if let Ok(n) = s.trim().parse::<i64>() {
                    return Ok(Some(n));
                }
            }
        }
    }

    // 2. dedicated column (legacy).
    if let Some(col) = column {
        if let Some(sql) = tier_column_sql(col) {
            let v: Option<i32> = sqlx::query_scalar(sql)
                .bind(pid)
                .fetch_optional(db)
                .await?
                .flatten();
            if let Some(n) = v {
                return Ok(Some(n as i64));
            }
        }
    }

    // 3. legacy feature_limits table.
    let fl: Option<i32> = sqlx::query_scalar(
        "SELECT limit_value FROM feature_limits WHERE plan_id = $1 AND feature_key = $2",
    )
    .bind(pid)
    .bind(feature_key)
    .fetch_optional(db)
    .await?
    .flatten();
    if let Some(n) = fl {
        return Ok(Some(n as i64));
    }

    // 3b. legacy feature_limits under the bare alias.
    for k in json_keys {
        let fl: Option<i32> = sqlx::query_scalar(
            "SELECT limit_value FROM feature_limits WHERE plan_id = $1 AND feature_key = $2",
        )
        .bind(pid)
        .bind(k)
        .fetch_optional(db)
        .await?
        .flatten();
        if let Some(n) = fl {
            return Ok(Some(n as i64));
        }
    }

    Ok(None)
}

/// Is this limit key the SEAT count a plan sells? Seats get the refusal that names the plan which
/// lifts them (see [`seat_refusal`]); every other limit keeps the generic sentence.
fn is_seat_key(key: &str) -> bool {
    matches!(key, "max_users" | "users" | "team_members")
}

/// The cheapest ACTIVE tier that allows MORE than `current` seats, as `(name, seats, monthly price)`.
///
/// `seats` is `-1` for a tier that sells unlimited seats — that IS more than any cap, so such a tier
/// can lift the refusal. `None` means NO active tier lifts it: that is a dead end the refusal must
/// say out loud instead of telling the customer to "upgrade" to something that does not exist.
///
/// Ported from FunnelSwift's `cheapest_plan_with_more_seats` (measured there 2026-11-05 and
/// 2026-11-18: every plan capped seats at 1, so the generic "Upgrade to increase your limit" pointed
/// at a plan that could not deliver). This app's ladder is Free 2 / Starter 10 / Professional 25 /
/// Enterprise unlimited, so the answer exists — the refusal just never named it.
pub async fn cheapest_plan_with_more_seats(
    db: &PgPool,
    current: i64,
) -> Result<Option<(String, i64, f64)>, AppError> {
    let tiers = sqlx::query_as::<_, (Uuid, String, f64)>(
        "SELECT id, name, COALESCE(price_monthly, 0)::float8 FROM plan_tiers \
          WHERE is_active = true ORDER BY COALESCE(price_monthly, 0) ASC, name ASC",
    )
    .fetch_all(db)
    .await?;
    for (id, name, price) in tiers {
        // The SAME resolver the gate just used, per tier — a tier whose seat count lives in the
        // features JSONB and one that uses the legacy column are read identically here.
        let Some(limit) = resolve_limit(db, id, "max_users").await? else {
            continue;
        };
        if limit < 0 || limit > current {
            return Ok(Some((name, limit, price)));
        }
    }
    Ok(None)
}

/// The sentence that turns a seat ceiling into a next step.
///
/// Measured 2026-11-18: a Free workspace (2 seats = owner + 1 invitee) that invited a second
/// colleague was told "Team members limit reached (2/2). Upgrade to increase your limit." — no plan
/// name, no seat count, no price, while Starter (10 seats, $29.00/month) sat on the catalogue. The
/// Team screen shows this sentence verbatim, and upgrades here are switched on by hand from Plan &
/// Billing, so "upgrade" has to name what to request.
async fn seat_refusal(db: &PgPool, current: i64) -> String {
    match cheapest_plan_with_more_seats(db, current).await {
        Ok(Some((name, seats, price))) => {
            let seats_label = if seats < 0 {
                "unlimited team seats".to_string()
            } else {
                format!("{seats} team seats")
            };
            if price > 0.0 {
                format!(
                    "{name} (${price:.2}/month) includes {seats_label} — open Plan & Billing and request that plan."
                )
            } else {
                format!("The {name} plan includes {seats_label} — open Plan & Billing to switch to it.")
            }
        }
        // No plan sells a bigger seat allowance: telling the customer to "upgrade" would point at
        // a screen that cannot help. Say what is true and give them a human path.
        _ => "No plan here includes more seats yet — send us a message from Support and we will raise your allowance."
            .to_string(),
    }
}

/// Enforce a numeric limit for the account's plan.
pub async fn enforce_feature_limit(
    db: &PgPool,
    aid: Uuid,
    feature_key: &str,
    label: &str,
) -> Result<(), AppError> {
    let Some(pid) = resolve_plan_id(db, aid).await? else {
        return Ok(());
    };
    let Some(limit) = resolve_limit(db, pid, feature_key).await? else {
        return Ok(());
    };
    if limit < 0 {
        return Ok(());
    }
    if limit == 0 {
        let tail = if is_seat_key(feature_key) {
            seat_refusal(db, limit).await
        } else {
            "Upgrade to enable it.".to_string()
        };
        return Err(AppError::UpgradeRequired(format!(
            "{} is not included in your current plan. {}",
            label, tail
        )));
    }
    let usage = count_usage(db, aid, feature_key).await?;
    if usage >= limit {
        // Same rule for the ceiling: name the plan that lifts it (and its seat count and price),
        // or say plainly that no plan does.
        let tail = if is_seat_key(feature_key) {
            seat_refusal(db, limit).await
        } else {
            "Upgrade to increase your limit.".to_string()
        };
        return Err(AppError::UpgradeRequired(format!(
            "{} limit reached ({}/{}). {}",
            label, usage, limit, tail
        )));
    }
    Ok(())
}

/// Effective value of a boolean plan flag. `true` when the plan does not configure it.
pub async fn plan_flag(db: &PgPool, aid: Uuid, feature_key: &str) -> Result<bool, AppError> {
    let Some(pid) = resolve_plan_id(db, aid).await? else {
        return Ok(true);
    };
    Ok(resolve_tier_flag(db, pid, feature_key)
        .await?
        .unwrap_or(true))
}

/// Resolve a boolean flag on ONE TIER, in this module's own order: `features` JSONB (the exact
/// registry key, then the bare alias), then the dedicated legacy column, then `feature_limits`.
/// `None` means the tier configures nothing and the CALLER applies the absence rule -- `plan_flag`
/// reads that as `true`, an enforcement path that needs "explicitly off" can read it as `None`.
///
/// This is the same resolution `plan_flag` enforces, exposed so a DISPLAY surface can report what
/// the gate will actually do instead of echoing one of the two stores it reads. It had to be:
/// `admin_list_plans` printed the dedicated `has_api_access` column while the gate read
/// `features->>'api_access'`, so the admin panel said "no API access" for Professional and
/// Enterprise on a plan the gate let mint keys (kanban t_d08c1146).
pub async fn resolve_tier_flag(
    db: &PgPool,
    pid: Uuid,
    feature_key: &str,
) -> Result<Option<bool>, AppError> {
    let (json_keys, column) = aliases(feature_key);

    for k in json_keys {
        let raw: Option<serde_json::Value> =
            sqlx::query_scalar("SELECT features -> $2 FROM plan_tiers WHERE id = $1")
                .bind(pid)
                .bind(k)
                .fetch_optional(db)
                .await?
                .flatten();
        if let Some(v) = raw {
            if v.is_null() {
                continue;
            }
            if let Some(b) = v.as_bool() {
                return Ok(Some(b));
            }
            if let Some(s) = v.as_str() {
                match s.trim().to_ascii_lowercase().as_str() {
                    "true" | "yes" | "on" | "1" | "enabled" => return Ok(Some(true)),
                    "false" | "no" | "off" | "0" | "disabled" => return Ok(Some(false)),
                    _ => continue,
                }
            }
            if let Some(n) = v.as_i64() {
                return Ok(Some(n != 0));
            }
        }
    }

    if let Some(col) = column {
        if let Some(sql) = tier_column_sql(col) {
            let v: Option<bool> = sqlx::query_scalar(sql)
                .bind(pid)
                .fetch_optional(db)
                .await?
                .flatten();
            if let Some(b) = v {
                return Ok(Some(b));
            }
        }
    }

    // A feature_limits row of 0 disables it; anything else (or absent) allows.
    let fl: Option<i32> = sqlx::query_scalar(
        "SELECT limit_value FROM feature_limits WHERE plan_id = $1 AND feature_key = $2",
    )
    .bind(pid)
    .bind(feature_key)
    .fetch_optional(db)
    .await?
    .flatten();
    if let Some(n) = fl {
        return Ok(Some(n != 0));
    }

    // The tier configures nothing: the caller applies the absence rule.
    Ok(None)
}

/// Enforce an on/off plan flag: off -> 402 UpgradeRequired.
pub async fn enforce_plan_flag(
    db: &PgPool,
    aid: Uuid,
    feature_key: &str,
    label: &str,
) -> Result<(), AppError> {
    if plan_flag(db, aid, feature_key).await? {
        Ok(())
    } else {
        Err(AppError::UpgradeRequired(format!(
            "{} is not included in your current plan. Upgrade to enable it.",
            label
        )))
    }
}

pub async fn get_usage_json(db: &PgPool, aid: Uuid) -> serde_json::Value {
    let workflows = count_usage(db, aid, "max_workflows").await.unwrap_or(0);
    let users = count_usage(db, aid, "max_users").await.unwrap_or(0);
    let templates = count_usage(db, aid, "max_templates").await.unwrap_or(0);
    let automations = count_usage(db, aid, "max_automations").await.unwrap_or(0);
    let integrations = count_usage(db, aid, "max_integrations").await.unwrap_or(0);
    let api_keys = count_usage(db, aid, "max_api_keys").await.unwrap_or(0);
    let clients = count_usage(db, aid, "max_clients").await.unwrap_or(0);
    let instances = count_usage(db, aid, "max_instances").await.unwrap_or(0);
    let tags = count_usage(db, aid, "max_tags").await.unwrap_or(0);
    let industries = count_usage(db, aid, "max_industries").await.unwrap_or(0);
    // The PLAN beside the counts (card: the usage screen showed bare counts, so a customer on the
    // free tier could not tell "1 workflow" from "1 of 3", and this is the one app where a run
    // SPENDS a credit — the first time a customer learned their balance was a refusal. The other
    // fleet apps publish exactly this contract under their own names: FunnelSwift `limits`,
    // MissedCall `allowances` + `credits`, ADASwift `plan`. Everything here DEGRADES: a plan or a
    // limit that cannot be read is `null`/absent, never a 500, because this is a display surface.
    // `limits` is resolved through the SAME `resolve_limit` the write gates enforce, so the number
    // printed beside a counter can never disagree with the number that refuses a write. `-1` means
    // unlimited, the fleet's convention.
    // Resolved ONCE: the plan block and every ceiling below must describe the same tier, and
    // re-resolving per key meant eleven extra round-trips on a screen that is opened often.
    let pid = resolve_plan_id(db, aid).await.ok().flatten();
    let plan = usage_plan_block(db, aid, pid).await;
    let mut limits = serde_json::Map::new();
    if let Some(pid) = pid {
        for key in USAGE_LIMIT_KEYS {
            if let Ok(Some(v)) = resolve_limit(db, pid, key).await {
                let bare = key.strip_prefix("max_").unwrap_or(key);
                limits.insert(bare.to_string(), serde_json::json!(v));
            }
        }
    }
    let credits: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount), 0) FROM credit_transactions WHERE tenant_id = $1",
    )
    .bind(aid)
    .fetch_one(db)
    .await
    .unwrap_or(0);
    serde_json::json!({
        "workflows": workflows,
        "users": users,
        "templates": templates,
        "instances": instances,
        "automations": automations,
        "integrations": integrations,
        "api_keys": api_keys,
        "clients": clients,
        "tags": tags,
        "industries": industries,
        "plan": plan,
        "limits": limits,
        "credits": credits
    })
}

/// The counters whose ceiling a customer can actually hit, in the order the usage screen reads
/// them. Each key is a `features` JSONB key on `plan_tiers` (see `aliases`), so `limits` is the
/// gate's own number, not a second copy of it.
const USAGE_LIMIT_KEYS: [&str; 10] = [
    "max_workflows",
    "max_users",
    "max_templates",
    "max_instances",
    "max_automations",
    "max_integrations",
    "max_api_keys",
    "max_clients",
    "max_tags",
    "max_industries",
];

/// `{name, slug, price_monthly, billing_cycle, credits_monthly, assigned}` for the tier
/// [`resolve_plan_id`] resolves, or `null` when no tier can be read. `assigned` is the same
/// distinction the Plan & Billing screen makes: `true` when the account HOLDS the plan (an active
/// `account_plans` row or `accounts.plan_id`), `false` when it is merely bounded by the install's
/// cheapest tier — a fallback must never be painted as a choice the customer made.
async fn usage_plan_block(db: &PgPool, aid: Uuid, pid: Option<Uuid>) -> serde_json::Value {
    let Some(pid) = pid else {
        return serde_json::Value::Null;
    };
    let held: bool = sqlx::query_scalar::<_, Option<bool>>(
        "SELECT EXISTS(SELECT 1 FROM account_plans WHERE tenant_id = $1 AND status = 'active' \
                        AND plan_id = $2) OR (SELECT plan_id FROM accounts WHERE id = $1) = $2",
    )
    .bind(aid)
    .bind(pid)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .unwrap_or(None)
    .unwrap_or(false);
    // `billing_cycle` is NOT a stored column anywhere in this schema (verified: no relation on the
    // WorkflowSwift database carries it; checkout takes it as a request parameter and writes only
    // the invoice). So it is DERIVED from the term the subscription row actually records — a year
    // or more between `started_at` and `expires_at` is a yearly term — and stays `null` for a
    // workspace with no active `account_plans` row (the cheapest-tier fallback), because nothing
    // was bought and there is no term to name.
    let row: Option<(String, String, Option<f64>, Option<String>)> = sqlx::query_as(
        "SELECT t.name, t.slug, t.price_monthly::float8, \
                (SELECT CASE WHEN s.expires_at IS NOT NULL \
                                  AND s.expires_at - s.started_at >= interval '300 days' \
                             THEN 'yearly' ELSE 'monthly' END \
                   FROM account_plans s \
                  WHERE s.tenant_id = $2 AND s.plan_id = t.id AND s.status = 'active' \
                  ORDER BY s.started_at DESC LIMIT 1) \
           FROM plan_tiers t WHERE t.id = $1",
    )
    .bind(pid)
    .bind(aid)
    .fetch_optional(db)
    .await
    .ok()
    .flatten();
    let credits_monthly: Option<i64> = sqlx::query_scalar::<_, Option<String>>(
        "SELECT features ->> 'credits_monthly' FROM plan_tiers WHERE id = $1",
    )
    .bind(pid)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .flatten()
    .and_then(|v| v.trim().parse::<i64>().ok());
    match row {
        Some((name, slug, price_monthly, billing_cycle)) => serde_json::json!({
            "name": name,
            "slug": slug,
            "price_monthly": price_monthly,
            "billing_cycle": billing_cycle,
            "credits_monthly": credits_monthly,
            "assigned": held,
        }),
        None => serde_json::Value::Null,
    }
}

async fn count_usage(db: &PgPool, aid: Uuid, feature_key: &str) -> Result<i64, AppError> {
    match feature_key {
        // A deleted workflow is SOFT-deleted (`delete_workflow` sets `is_active = false`), so it
        // must not keep consuming a plan seat: counting every row means `DELETE` frees nothing,
        // the count only ever grows, and an account at its limit can never create another
        // workflow. Evidenced live on the probe account: "Workflows limit reached (3/3)" while
        // it held 3 rows and only 2 active ones (kanban t_0e15946c). Same rule as `max_users`
        // below, which already excludes inactive rows.
        "max_workflows" | "workflows" => Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM workflows WHERE tenant_id = $1 AND is_active = true",
        )
        .bind(aid)
        .fetch_one(db)
        .await?),
        "max_templates" | "templates" => Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM workflow_templates WHERE tenant_id = $1",
        )
        .bind(aid)
        .fetch_one(db)
        .await?),
        "max_instances" | "instances" => Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM workflow_instances WHERE tenant_id = $1",
        )
        .bind(aid)
        .fetch_one(db)
        .await?),
        "max_users" | "users" | "team_members" => Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM users WHERE tenant_id = $1 AND is_active = true",
        )
        .bind(aid)
        .fetch_one(db)
        .await?),
        "max_automations" | "automations" => Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM automations WHERE tenant_id = $1",
        )
        .bind(aid)
        .fetch_one(db)
        .await?),
        "max_integrations" | "integrations" => Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM integration_targets WHERE tenant_id = $1",
        )
        .bind(aid)
        .fetch_one(db)
        .await?),
        "max_api_keys" | "api_keys" => Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM api_keys WHERE tenant_id = $1",
        )
        .bind(aid)
        .fetch_one(db)
        .await?),
        "max_clients" | "clients" => Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM clients WHERE tenant_id = $1 AND is_active = true",
        )
        .bind(aid)
        .fetch_one(db)
        .await?),
        "max_portfolio" | "portfolio" => Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM portfolio_companies WHERE tenant_id = $1",
        )
        .bind(aid)
        .fetch_one(db)
        .await?),
        "max_tags" | "tags" => Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM tags WHERE tenant_id = $1",
        )
        .bind(aid)
        .fetch_one(db)
        .await?),
        "max_industries" | "industries" => Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM account_industries WHERE tenant_id = $1 AND is_active = true",
        )
        .bind(aid)
        .fetch_one(db)
        .await?),
        _ => Ok(0),
    }
}

/// Backwards-compat alias
pub async fn check_feature_limit(
    db: &PgPool,
    aid: Uuid,
    feature_key: &str,
) -> Result<(), AppError> {
    enforce_feature_limit(db, aid, feature_key, feature_key).await
}

/// The numeric limits currently configured for an account's plan (admin diagnostics).
pub async fn configured_limits(db: &PgPool, aid: Uuid) -> Result<serde_json::Value, AppError> {
    let Some(pid) = resolve_plan_id(db, aid).await? else {
        return Ok(serde_json::json!({}));
    };
    let mut out = serde_json::Map::new();
    for k in NUMERIC_LIMIT_KEYS {
        if let Some(v) = resolve_limit(db, pid, k).await? {
            out.insert(k.to_string(), serde_json::json!(v));
        }
    }
    for k in BOOLEAN_FLAG_KEYS {
        out.insert(
            k.to_string(),
            serde_json::json!(plan_flag(db, aid, k).await?),
        );
    }
    let row_exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM plan_tiers WHERE id = $1")
        .bind(pid)
        .fetch_optional(db)
        .await?;
    let mut value = serde_json::Value::Object(out);
    if row_exists.is_some() {
        let plan_name: Option<String> = sqlx::query("SELECT name FROM plan_tiers WHERE id = $1")
            .bind(pid)
            .fetch_optional(db)
            .await?
            .and_then(|r| r.try_get::<String, _>("name").ok());
        if let Some(obj) = value.as_object_mut() {
            obj.insert("_plan_id".into(), serde_json::json!(pid));
            obj.insert("_plan_name".into(), serde_json::json!(plan_name));
        }
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gate rule 5d (class 14) replaced `format!("SELECT {} FROM plan_tiers WHERE id = $1", col)`
    /// with a compile-time literal per column. That is only safe while EVERY column `aliases()` can
    /// return has an arm — this asserts the closed set, so a new dedicated column cannot silently
    /// lose its query (the old code would have built one; the new code would skip to the next
    /// resolution step).
    #[test]
    fn every_reachable_column_has_a_literal_statement() {
        let keys = NUMERIC_LIMIT_KEYS.iter().chain(BOOLEAN_FLAG_KEYS.iter());
        for &k in keys {
            let (_, col) = aliases(k);
            if let Some(c) = col {
                assert!(
                    tier_column_sql(c).is_some(),
                    "aliases({k}) returns dedicated column {c} with no compile-time statement"
                );
            }
        }
        // The bare aliases the admin Plans UI sends for the dedicated columns.
        for k in ["workflows", "users", "team_members"] {
            let (_, col) = aliases(k);
            assert!(col.is_some(), "expected {k} to map to a dedicated column");
            assert!(
                tier_column_sql(col.unwrap()).is_some(),
                "{k} lost its statement"
            );
        }
        // A key with NO dedicated column must fall through the resolution order, not query one.
        assert!(aliases("max_templates").1.is_none());
        assert!(tier_column_sql("max_templates").is_none());
    }

    /// The five statements are complete literals: table, column and the one bind, nothing assembled.
    #[test]
    fn statements_are_complete_literals() {
        for col in [
            "max_workflows",
            "max_users",
            "retention_days",
            "can_deploy_n8n",
            "has_api_access",
        ] {
            let sql = tier_column_sql(col).expect("column has a statement");
            assert!(sql.starts_with("SELECT "), "{col}: no SELECT prefix");
            assert!(
                sql.ends_with(" FROM plan_tiers WHERE id = $1"),
                "{col}: unexpected tail: {sql}"
            );
            assert!(
                sql.contains(col),
                "{col}: statement reads a different column: {sql}"
            );
        }
    }

    /// The boolean registry is exactly two documented classes (kanban t_413b4aab):
    ///
    ///   1. keys a live gate in this crate reads — `n8n_deploy` (the n8n deploy path) and
    ///      `api_access` (API-key mint AND use);
    ///   2. keys that are support-CONTRACT promises honoured by the support process, not by code —
    ///      `priority_support`, `dedicated_support`, `sla_guarantee`, named in
    ///      docs/admin-guide.md section "Support-tier promises".
    ///
    /// A key in NEITHER class is the defect this card exists to kill: a plan-editor toggle that
    /// sells a software capability no code path delivers (seven of them were retired in
    /// migrations 074 and 075). Adding one now fails here until it is either wired to a gate or
    /// explicitly documented as a support promise — so the "a flag no gate reads" census cannot
    /// silently grow again.
    #[test]
    fn boolean_keys_are_either_gated_or_documented_support_promises() {
        const GATED: [&str; 2] = ["n8n_deploy", "api_access"];
        const SUPPORT_PROMISES: [&str; 3] =
            ["priority_support", "dedicated_support", "sla_guarantee"];

        let mut expected: Vec<&str> = GATED
            .iter()
            .chain(SUPPORT_PROMISES.iter())
            .copied()
            .collect();
        expected.sort_unstable();
        let mut actual = BOOLEAN_FLAG_KEYS.to_vec();
        actual.sort_unstable();
        assert_eq!(
            actual, expected,
            "a boolean plan key arrived that is neither gated nor a documented support promise"
        );
    }
}
