use axum::{
    extract::{Json, Path, State},
    response::IntoResponse,
    Extension,
};
use serde_json::{json, Value};
use sqlx::Row;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::error::{ApiResult, AppError};
use crate::features;
use crate::AppState;

/// GET /api/v1/industries — list all available industries with their templates
pub async fn list_industries(State(state): State<AppState>) -> ApiResult<impl IntoResponse> {
    let rows = sqlx::query(
        "SELECT id::text, slug, name, description, icon, sort_order FROM template_categories WHERE is_active = true ORDER BY sort_order"
    )
    .fetch_all(&state.db)
    .await?;

    let mut industries = Vec::new();
    for row in rows {
        let slug: String = row.try_get("slug").unwrap_or_default();
        let id_text: String = row.try_get("id").unwrap_or_default();
        let name: String = row.try_get("name").unwrap_or_default();
        let description: Option<String> = row.try_get("description").ok();
        let icon: Option<String> = row.try_get("icon").ok();
        let sort_order: i32 = row.try_get("sort_order").unwrap_or(0);

        let template_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM workflow_templates WHERE category = $1 AND is_public = true",
        )
        .bind(&slug)
        .fetch_one(&state.db)
        .await
        .unwrap_or(0);

        industries.push(json!({
            "id": id_text,
            "slug": slug,
            "name": name,
            "description": description,
            "icon": icon,
            "sort_order": sort_order,
            "template_count": template_count
        }));
    }

    Ok(Json(json!({"industries": industries})))
}

/// GET /api/v1/accounts/industry — get current account's active industry + all linked industries
/// Now returns all industries the account has, plus the "primary" one
pub async fn get_account_industry(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    // Get primary (legacy) industry slug from accounts table
    let primary_slug: String = sqlx::query_scalar(
        "SELECT COALESCE(industry_slug, 'site-flipping') FROM accounts WHERE id = $1",
    )
    .bind(aid)
    .fetch_one(&state.db)
    .await
    .unwrap_or_default();

    // Get all industries this account has dashboards for
    let industry_rows = sqlx::query(
        r#"SELECT ti.industry_slug, tc.name as industry_name, tc.description as industry_description,
                  tc.icon, ti.dashboard_id, ti.is_active
           FROM account_industries ti
           LEFT JOIN template_categories tc ON tc.slug = ti.industry_slug
           WHERE ti.tenant_id = $1
           ORDER BY ti.created_at"#,
    )
    .bind(aid)
    .fetch_all(&state.db)
    .await?;

    let mut industries = Vec::new();
    for row in industry_rows {
        let slug: String = row.try_get("industry_slug").unwrap_or_default();
        let name: String = row
            .try_get("industry_name")
            .unwrap_or_else(|_| slug.clone());
        let desc: Option<String> = row.try_get("industry_description").ok();
        let icon: Option<String> = row.try_get("icon").ok();
        let dashboard_id: Option<Uuid> = row.try_get("dashboard_id").ok();
        let is_active: bool = row.try_get("is_active").unwrap_or(true);

        industries.push(json!({
            "industry_slug": slug,
            "industry_name": name,
            "industry_description": desc,
            "icon": icon,
            "dashboard_id": dashboard_id.map(|id| id.to_string()),
            "is_active": is_active,
            "is_primary": slug == primary_slug
        }));
    }

    Ok(Json(json!({
        "primary_industry": primary_slug,
        "industries": industries
    })))
}

/// PUT /api/v1/accounts/industry — set or add account's industry (multi-industry)
/// Now supports setting primary industry OR adding a new industry dashboard
pub async fn set_account_industry(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let industry_slug = req
        .get("industry_slug")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::Validation("industry_slug is required".to_string()))?;

    // Whether to set as primary (default true) or just add as secondary dashboard
    let set_as_primary = req
        .get("set_as_primary")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    // Validate industry exists
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM template_categories WHERE slug = $1 AND is_active = true)",
    )
    .bind(industry_slug)
    .fetch_one(&state.db)
    .await
    .unwrap_or(false);

    if !exists {
        return Err(AppError::NotFound(format!(
            "Industry '{}' not found",
            industry_slug
        )));
    }

    // Check plan limits for multi-industry
    let is_new = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM account_industries WHERE tenant_id = $1 AND industry_slug = $2",
    )
    .bind(aid)
    .bind(industry_slug)
    .fetch_one(&state.db)
    .await
    .unwrap_or(0)
        == 0;

    // A SINGLE-INDUSTRY plan must still be able to CHANGE its industry. Measured live 2026-10-22:
    // a workspace is seeded with `site-flipping`, which fills the only slot a free plan allows, so
    // choosing ANY other industry answered 402 "Industries limit reached (1/1). Upgrade to increase
    // your limit." — while the dashboard picker's own promise is "choose your industry from the
    // picker and this dashboard fills in". Every free customer was stuck in a vertical they never
    // chose; the only escape the product offered was upgrading.
    //
    // So: when the plan's limit is exactly 1, the account already holds exactly one OTHER active
    // industry, and this call is a primary choice, it is a SWITCH — the previous row is retired
    // exactly the way `remove_account_industry` retires one (is_active = false; its dashboard and
    // KPI rows are kept, so switching back re-activates them) and the new industry takes the slot.
    // The count of ACTIVE industries therefore never exceeds the plan's limit either way.
    //
    // The gate is evaluated on the OTHER active rows, not on `is_new`: switching BACK to an
    // already-retired industry has is_new == false, and gating on is_new alone left both rows
    // active on a one-industry plan (measured live on the first cut of this fix).
    let active_others: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM account_industries \
         WHERE tenant_id = $1 AND is_active = true AND industry_slug <> $2",
    )
    .bind(aid)
    .bind(industry_slug)
    .fetch_one(&state.db)
    .await
    .unwrap_or(0);

    let single_slot = if set_as_primary && active_others == 1 {
        match features::resolve_plan_id(&state.db, aid).await? {
            Some(pid) => {
                features::resolve_limit(&state.db, pid, "max_industries").await? == Some(1)
            }
            None => false,
        }
    } else {
        false
    };

    if single_slot {
        sqlx::query(
            "UPDATE account_industries SET is_active = false, updated_at = NOW() \
             WHERE tenant_id = $1 AND industry_slug <> $2",
        )
        .bind(aid)
        .bind(industry_slug)
        .execute(&state.db)
        .await?;
    }

    if is_new && !single_slot {
        features::enforce_feature_limit(&state.db, aid, "max_industries", "Industries").await?;
    }

    // Apply the industry: seed/reuse the dashboard, seed its widgets, link the
    // account and (when primary) set `accounts.industry_slug`. The ONE writer for
    // this tail, shared with the onboarding answer processor.
    let dashboard_id = apply_industry(&state, aid, industry_slug, set_as_primary).await?;

    Ok(Json(json!({
        "industry_slug": industry_slug,
        "dashboard_id": dashboard_id.to_string(),
        "is_primary": set_as_primary,
        "message": format!("Industry '{}' dashboard is ready", industry_slug)
    })))
}

/// Apply an industry to an account: validate the slug, seed (or reuse) the industry
/// dashboard and its default widgets, upsert the `account_industries` link and, when
/// `set_as_primary`, set `accounts.industry_slug`. Returns the dashboard id.
///
/// This is the ONE writer for the industry-application tail. The picker
/// (`set_account_industry`) calls it after its plan-limit / switch logic, and the
/// onboarding answer processor calls it directly when the `industry` question is
/// answered, so a fresh account and a switching account cannot disagree about what
/// "applying an industry" means.
pub async fn apply_industry(
    state: &AppState,
    aid: Uuid,
    industry_slug: &str,
    set_as_primary: bool,
) -> ApiResult<Uuid> {
    // Validate industry exists
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM template_categories WHERE slug = $1 AND is_active = true)",
    )
    .bind(industry_slug)
    .fetch_one(&state.db)
    .await
    .unwrap_or(false);

    if !exists {
        return Err(AppError::NotFound(format!(
            "Industry '{}' not found",
            industry_slug
        )));
    }

    // Get the human-readable category name for this industry
    let industry_name: String =
        sqlx::query_scalar("SELECT name FROM template_categories WHERE slug = $1")
            .bind(industry_slug)
            .fetch_optional(&state.db)
            .await?
            .unwrap_or_else(|| industry_slug.to_string());

    // Dashboard name uses the human-readable category name, not the slug
    let dashboard_name = format!("{} Dashboard", industry_name);
    let dashboard_id = match sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM dashboards WHERE tenant_id = $1 AND name = $2 LIMIT 1",
    )
    .bind(aid)
    .bind(&dashboard_name)
    .fetch_optional(&state.db)
    .await?
    {
        Some(id) => id,
        None => {
            let id = Uuid::new_v4();
            sqlx::query(
                r#"INSERT INTO dashboards (id, tenant_id, name, description)
                   VALUES ($1, $2, $3, $4)"#,
            )
            .bind(id)
            .bind(aid)
            .bind(&dashboard_name)
            .bind(format!("Your {} dashboard", industry_name))
            .execute(&state.db)
            .await?;
            id
        }
    };

    // Idempotent: seeds a dashboard that already existed (whose first seed may have
    // failed) exactly as it seeds a freshly-created one.
    seed_default_widgets_internal(state, aid, dashboard_id, industry_slug).await;

    // Upsert into account_industries
    sqlx::query(
        r#"INSERT INTO account_industries (tenant_id, industry_slug, dashboard_id, is_active)
           VALUES ($1, $2, $3, true)
           ON CONFLICT (tenant_id, industry_slug)
           DO UPDATE SET dashboard_id = EXCLUDED.dashboard_id, is_active = true, updated_at = NOW()"#,
    )
    .bind(aid)
    .bind(industry_slug)
    .bind(dashboard_id)
    .execute(&state.db)
    .await?;

    // Set as primary industry if requested
    if set_as_primary {
        sqlx::query("UPDATE accounts SET industry_slug = $1 WHERE id = $2")
            .bind(industry_slug)
            .bind(aid)
            .execute(&state.db)
            .await?;
    }

    Ok(dashboard_id)
}

/// DELETE /api/v1/accounts/industry/{slug} — remove an industry dashboard
pub async fn remove_account_industry(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(slug): Path<String>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    // Check if this is the primary industry — if so, can't remove, must switch primary first
    let primary: String = sqlx::query_scalar(
        "SELECT COALESCE(industry_slug, 'site-flipping') FROM accounts WHERE id = $1",
    )
    .bind(aid)
    .fetch_one(&state.db)
    .await
    .unwrap_or_default();

    if primary == slug {
        // Check if there are other industries — auto-switch primary if possible
        let other: Option<String> = sqlx::query_scalar(
            "SELECT industry_slug FROM account_industries 
             WHERE tenant_id = $1 AND industry_slug != $2 AND is_active = true 
             LIMIT 1",
        )
        .bind(aid)
        .bind(&slug)
        .fetch_optional(&state.db)
        .await?
        .flatten();

        if let Some(new_primary) = other {
            sqlx::query("UPDATE accounts SET industry_slug = $1 WHERE id = $2")
                .bind(&new_primary)
                .bind(aid)
                .execute(&state.db)
                .await?;
        } else {
            // Can't remove the last industry
            sqlx::query("UPDATE accounts SET industry_slug = 'site-flipping' WHERE id = $1")
                .bind(aid)
                .execute(&state.db)
                .await?;
        }
    }

    // Soft-deactivate (don't delete dashboards/data)
    sqlx::query(
        "UPDATE account_industries SET is_active = false, updated_at = NOW() WHERE tenant_id = $1 AND industry_slug = $2"
    )
    .bind(aid)
    .bind(&slug)
    .execute(&state.db)
    .await?;

    Ok(Json(
        json!({"message": format!("Industry '{}' dashboard removed", slug)}),
    ))
}

/// Auto-generates smart dashboard widgets for ANY industry based on its slug and name.
/// Instead of hardcoded per-industry lists, it generates relevant KPI widgets dynamically:
/// - Always: 1 revenue/volume counter, 1 pipeline/active counter, 1 completion/conversion counter
/// - Always: 1 recent activity feed
/// - Additional widgets based on industry type (sales-pipeline vs project-tracker vs service-scheduler)
/// All widgets accept data pushed via n8n, APIs, or browser automation through the standard endpoints.
pub async fn seed_default_widgets_internal(
    state: &AppState,
    _aid: Uuid,
    dashboard_id: Uuid,
    industry_slug: &str,
) {
    // IDEMPOTENT, because it is now called on every industry attach, not only when a dashboard is
    // first created (measured live 2026-10-27: 4 of 6 dashboards held ZERO widgets — three of them
    // paying tenants' — so a customer's first screen was empty forever, and the Builder's Data Card
    // step offered no widget to pick). The widget ids are fresh uuids, so `ON CONFLICT DO NOTHING`
    // could never dedupe them; the dashboard itself is the unit.
    let existing: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM dashboard_widgets WHERE dashboard_id = $1")
            .bind(dashboard_id)
            .fetch_one(&state.db)
            .await
            .unwrap_or(0);
    if existing > 0 {
        return;
    }

    let widgets = generate_industry_widgets(industry_slug);

    for (w_type, title, config, position) in widgets {
        // A discarded Result is how a failed seed stayed invisible: the dashboard simply came up
        // empty and nothing anywhere said so. Report it; the caller's screen no longer lies.
        if let Err(e) = sqlx::query(
            r#"INSERT INTO dashboard_widgets (id, dashboard_id, widget_type, title, config, position)
               VALUES ($1, $2, $3, $4, $5::jsonb, $6::jsonb)
               ON CONFLICT DO NOTHING"#,
        )
        .bind(Uuid::new_v4())
        .bind(dashboard_id)
        .bind(w_type)
        .bind(&title)
        .bind(&config)
        .bind(&position)
        .execute(&state.db)
        .await
        {
            tracing::error!(
                %dashboard_id,
                widget = %title,
                error = %e,
                "default dashboard widget was NOT seeded — the dashboard will render without it"
            );
        }
    }
}

/// Generates smart widgets for ANY industry based on its slug.
/// Pattern-based, not hardcoded per industry — new industries automatically get relevant KPIs.
fn generate_industry_widgets(
    industry_slug: &str,
) -> Vec<(&'static str, String, serde_json::Value, serde_json::Value)> {
    let mut widgets: Vec<(&'static str, String, serde_json::Value, serde_json::Value)> = Vec::new();

    // Extract base type from slug to determine KPI patterns
    let is_sales_pipeline = industry_slug.contains("lead")
        || industry_slug.contains("sales")
        || industry_slug.contains("recruit")
        || industry_slug.contains("agency");
    let is_project_tracker = industry_slug.contains("construction")
        || industry_slug.contains("development")
        || industry_slug.contains("flipping")
        || industry_slug.contains("publishing")
        || industry_slug.contains("education")
        || industry_slug.contains("training");
    let is_service_scheduler = industry_slug.contains("service")
        || industry_slug.contains("healthcare")
        || industry_slug.contains("wellness")
        || industry_slug.contains("professional");
    let is_ecommerce = industry_slug.contains("ecommerce") || industry_slug.contains("retail");
    let is_grant_funding = industry_slug.contains("grant") || industry_slug.contains("funding");
    let is_govcon = industry_slug.contains("government") || industry_slug.contains("contracting");

    // Helper: build metric_key
    let mk = |suffix: &str| -> String { format!("{}_{}", industry_slug, suffix) };

    // Row 0: Top-level stat counters (always present, industry-specific labels)
    if is_sales_pipeline {
        widgets.push((
            "stat-counter",
            "Active Leads".to_string(),
            mk_config(
                &mk("active_leads"),
                "Leads / candidates in pipeline",
                None,
                None,
            ),
            pos(0, 0, 2, 1),
        ));
        widgets.push((
            "stat-counter",
            "Conversion Rate".to_string(),
            mk_config(&mk("conversion_rate"), "Lead to close %", Some("%"), None),
            pos(0, 2, 2, 1),
        ));
        widgets.push((
            "revenue-card",
            "Revenue".to_string(),
            mk_config(&mk("revenue"), "Total closed deals", None, Some("USD")),
            pos(0, 4, 3, 1),
        ));
    } else if is_project_tracker {
        widgets.push((
            "stat-counter",
            "Active Projects".to_string(),
            mk_config(
                &mk("active_projects"),
                "In development / in progress",
                None,
                None,
            ),
            pos(0, 0, 2, 1),
        ));
        widgets.push((
            "stat-counter",
            "Completed".to_string(),
            mk_config(&mk("completed_count"), "Completed this period", None, None),
            pos(0, 2, 2, 1),
        ));
        widgets.push((
            "revenue-card",
            "Revenue".to_string(),
            mk_config(&mk("revenue"), "Total projects / sales", None, Some("USD")),
            pos(0, 4, 3, 1),
        ));
    } else if is_service_scheduler {
        widgets.push((
            "stat-counter",
            "Active Clients".to_string(),
            mk_config(
                &mk("active_clients"),
                "Current clients / patients",
                None,
                None,
            ),
            pos(0, 0, 2, 1),
        ));
        widgets.push((
            "stat-counter",
            "Appointments".to_string(),
            mk_config(&mk("appointments"), "Scheduled this week", None, None),
            pos(0, 2, 2, 1),
        ));
        widgets.push((
            "revenue-card",
            "Billings".to_string(),
            mk_config(&mk("billings"), "Invoiced / collected", None, Some("USD")),
            pos(0, 4, 3, 1),
        ));
    } else if is_ecommerce {
        widgets.push((
            "stat-counter",
            "Active Orders".to_string(),
            mk_config(&mk("active_orders"), "Orders in fulfillment", None, None),
            pos(0, 0, 2, 1),
        ));
        widgets.push((
            "stat-counter",
            "Products".to_string(),
            mk_config(&mk("products"), "Active listings / inventory", None, None),
            pos(0, 2, 2, 1),
        ));
        widgets.push((
            "revenue-card",
            "Sales".to_string(),
            mk_config(&mk("sales"), "Total revenue", None, Some("USD")),
            pos(0, 4, 3, 1),
        ));
    } else if is_grant_funding {
        widgets.push((
            "stat-counter",
            "Active Grants".to_string(),
            mk_config(&mk("active_grants"), "In progress / pending", None, None),
            pos(0, 0, 2, 1),
        ));
        widgets.push((
            "stat-counter",
            "Success Rate".to_string(),
            mk_config(&mk("success_rate"), "Awarded %", Some("%"), None),
            pos(0, 2, 2, 1),
        ));
        widgets.push((
            "revenue-card",
            "Funding".to_string(),
            mk_config(&mk("funding"), "Total awarded", None, Some("USD")),
            pos(0, 4, 3, 1),
        ));
    } else if is_govcon {
        widgets.push((
            "stat-counter",
            "Open Solicitations".to_string(),
            mk_config(
                &mk("solicitations"),
                "Matching your NAICS codes",
                None,
                None,
            ),
            pos(0, 0, 2, 1),
        ));
        widgets.push((
            "stat-counter",
            "Bids Submitted".to_string(),
            mk_config(&mk("bids_submitted"), "This quarter", None, None),
            pos(0, 2, 2, 1),
        ));
        widgets.push((
            "revenue-card",
            "Awarded Value".to_string(),
            mk_config(&mk("awarded"), "Total contract value", None, Some("USD")),
            pos(0, 4, 3, 1),
        ));
    } else {
        // Generic fallback — works for ANY industry not explicitly matched
        widgets.push((
            "stat-counter",
            "Active Items".to_string(),
            mk_config(&mk("active_items"), "Currently active", None, None),
            pos(0, 0, 2, 1),
        ));
        widgets.push((
            "stat-counter",
            "Completed".to_string(),
            mk_config(&mk("completed"), "Completed this period", None, None),
            pos(0, 2, 2, 1),
        ));
        widgets.push((
            "revenue-card",
            "Revenue".to_string(),
            mk_config(&mk("revenue"), "Total", None, Some("USD")),
            pos(0, 4, 3, 1),
        ));
    }

    // Row 1: Industry-specific secondary widgets
    if is_sales_pipeline {
        widgets.push((
            "stat-counter",
            "Follow-ups Due".to_string(),
            mk_config(&mk("followups_due"), "Tasks needing attention", None, None),
            pos(1, 0, 3, 1),
        ));
        widgets.push((
            "stat-counter",
            "Warm Outreach".to_string(),
            mk_config(
                &mk("warm_outreach"),
                "Emails / calls sent today",
                None,
                None,
            ),
            pos(1, 3, 4, 1),
        ));
    } else if is_project_tracker {
        widgets.push((
            "stat-counter",
            "Milestones Due".to_string(),
            mk_config(&mk("milestones_due"), "Upcoming deadlines", None, None),
            pos(1, 0, 3, 1),
        ));
        widgets.push((
            "connection-status",
            "Integrations".to_string(),
            mk_config(&mk("integrations"), "API connections status", None, None),
            pos(1, 3, 4, 1),
        ));
    } else if is_ecommerce {
        widgets.push((
            "stat-counter",
            "Abandoned Carts".to_string(),
            mk_config(&mk("abandoned_carts"), "Recovery opportunities", None, None),
            pos(1, 0, 3, 1),
        ));
        widgets.push((
            "stat-counter",
            "Avg Order Value".to_string(),
            mk_config(&mk("avg_order"), "Per transaction", None, Some("$")),
            pos(1, 3, 4, 1),
        ));
    } else if is_grant_funding {
        widgets.push((
            "stat-counter",
            "Applications Due".to_string(),
            mk_config(&mk("applications_due"), "Deadlines this month", None, None),
            pos(1, 0, 3, 1),
        ));
        widgets.push((
            "stat-counter",
            "Donors / Funders".to_string(),
            mk_config(&mk("donors"), "Active relationships", None, None),
            pos(1, 3, 4, 1),
        ));
    } else {
        // Generic secondary
        widgets.push((
            "stat-counter",
            "Pending Tasks".to_string(),
            mk_config(&mk("pending_tasks"), "Needing action", None, None),
            pos(1, 0, 3, 1),
        ));
        widgets.push((
            "stat-counter",
            "Today's Activity".to_string(),
            mk_config(&mk("today_activity"), "Actions taken today", None, None),
            pos(1, 3, 4, 1),
        ));
    }

    // Row 2: Activity feed (always present)
    widgets.push((
        "activity-feed",
        "Recent Activity".to_string(),
        mk_config(
            &mk("recent_activity"),
            "Latest events and updates",
            None,
            None,
        ),
        pos(2, 0, 7, 2),
    ));

    // Row 3: Chart widget for trends (always present)
    widgets.push((
        "chart-trend",
        "Trends".to_string(),
        mk_config(&mk("trends"), "Performance over time", None, None),
        pos(4, 0, 7, 2),
    ));

    widgets
}

fn mk_config(
    metric_key: &str,
    subtitle: &str,
    suffix: Option<&str>,
    currency: Option<&str>,
) -> Value {
    let mut m = serde_json::Map::new();
    m.insert("metric_key".to_string(), json!(metric_key));
    m.insert("subtitle".to_string(), json!(subtitle));
    if let Some(s) = suffix {
        m.insert("suffix".to_string(), json!(s));
    }
    if let Some(c) = currency {
        m.insert("currency".to_string(), json!(c));
    }
    Value::Object(m)
}

fn pos(row: i32, col: i32, width: i32, height: i32) -> Value {
    json!({"row": row, "col": col, "width": width, "height": height})
}

/// The single key space dashboard series live in: exactly one `n8n_` prefix.
///
/// Every writer (push-widget-data, push-dashboard-data, the internal n8n seeder) must store under
/// this key and every reader must look it up, otherwise a push is written under a key nobody
/// reads. `trim_start_matches` drops every leading repetition, so the legacy `n8n_n8n_<x>` form
/// (written by the old unconditional prefix; see migration 056) collapses to `n8n_<x>`.
pub fn canonical_metric_key(metric_key: &str) -> String {
    format!("n8n_{}", metric_key.trim_start_matches("n8n_"))
}

/// Keys a widget's series may live under, in descending preference. The first entry is the
/// canonical key; the second is the legacy `n8n_` + raw-config-key form, which only differs when
/// the widget's `config.metric_key` was already prefixed and is kept so rows stored before the
/// migration (and by an old binary during a deploy window) still resolve. The read takes the
/// newest row across the candidates, so a fresh canonical push always wins over a stale legacy row.
pub fn metric_key_candidates(metric_key: &str) -> Vec<String> {
    let canonical = canonical_metric_key(metric_key);
    let legacy = format!("n8n_{}", metric_key);
    if legacy == canonical {
        vec![canonical]
    } else {
        vec![canonical, legacy]
    }
}

/// Latest stored series for one widget, or `None` when it genuinely has never been pushed to.
/// A failing query is returned as an error — never flattened into `None` — so a broken lookup can
/// no longer masquerade as an empty widget.
pub async fn latest_widget_metric(
    db: &sqlx::PgPool,
    aid: Uuid,
    lookup_keys: &[String],
) -> Result<Option<Value>, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT metric_value FROM dashboard_data
           WHERE tenant_id = $1 AND metric_key = ANY($2::text[])
           ORDER BY recorded_at DESC LIMIT 1"#,
    )
    .bind(aid)
    .bind(lookup_keys)
    .fetch_optional(db)
    .await
}

/// The account's OWN number for a widget metric — the fallback used when no pushed series exists.
///
/// `dashboard_data` is written by an n8n push and by a workflow run's data-card step, so an
/// account whose workflows have never carried a data-card step has NO row at all, and every tile
/// read "Awaiting data…" even where the app could answer the question from its own tables.
/// Measured live 2026-10-22: 6 accounts, 42 widgets, `dashboard_data` held
/// 0 rows, while one account owned 33 completed instances and its "Completed" tile still said
/// "Awaiting data…" — the dashboard showed a placeholder to a customer with real activity.
///
/// Only metrics whose meaning the app's own columns define are answered here. Anything else — and
/// any query error — returns `None`, so the tile keeps its honest empty state instead of showing a
/// fabricated 0 (the failure mode the `loadStats` comment in the shell guards against).
async fn live_widget_value(
    db: &sqlx::PgPool,
    aid: Uuid,
    metric_key: &str,
) -> Option<serde_json::Value> {
    let key = metric_key.trim().to_ascii_lowercase();
    if key.is_empty() {
        return None;
    }
    // "Active projects — in development / in progress": an instance that has not reached a
    // terminal state.
    if key.ends_with("_active_projects") {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM workflow_instances \
             WHERE tenant_id = $1 AND COALESCE(is_active, true) \
               AND status NOT IN ('completed', 'failed', 'cancelled')",
        )
        .bind(aid)
        .fetch_one(db)
        .await
        .ok()?;
        return Some(json!(n));
    }
    if key.ends_with("_completed_count") {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM workflow_instances WHERE tenant_id = $1 AND status = 'completed'",
        )
        .bind(aid)
        .fetch_one(db)
        .await
        .ok()?;
        return Some(json!(n));
    }
    if key.ends_with("_integrations") {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM integration_targets \
             WHERE tenant_id = $1 AND COALESCE(is_active, true)",
        )
        .bind(aid)
        .fetch_one(db)
        .await
        .ok()?;
        return Some(json!(n));
    }
    // "Milestones Due — Upcoming deadlines": an uncompleted step that carries a due date and is
    // due within the next 7 days. Overdue steps are counted too — a deadline that has already
    // slipped is the one that needs attention most, and a tile reading 0 while steps sit overdue
    // would be a comfortable lie. This app has no milestones table: the substrate is
    // `workflow_instance_steps.due_date`, written for `delay`/`wait` steps when a run reaches them.
    // Steps of an instance that has already finished are not upcoming work, so the join keeps the
    // same liveness rule as the active-projects arm.
    if key.ends_with("_milestones_due") {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM workflow_instance_steps s \
             JOIN workflow_instances i ON i.id = s.instance_id \
             WHERE i.tenant_id = $1 AND COALESCE(i.is_active, true) \
               AND i.status NOT IN ('completed', 'failed', 'cancelled') \
               AND COALESCE(s.is_active, true) \
               AND s.completed_at IS NULL \
               AND s.status NOT IN ('completed', 'skipped') \
               AND s.due_date IS NOT NULL \
               AND s.due_date <= NOW() + INTERVAL '7 days'",
        )
        .bind(aid)
        .fetch_one(db)
        .await
        .ok()?;
        return Some(json!(n));
    }
    if key.ends_with("_revenue") {
        // `paid_at` is the structural fact that the invoice was paid; the status vocabulary is
        // not asserted here. SUM over no rows is NULL, and no paid invoice genuinely means 0.
        let total: Option<f64> = sqlx::query_scalar(
            "SELECT SUM(amount)::float8 FROM invoices WHERE tenant_id = $1 AND paid_at IS NOT NULL",
        )
        .bind(aid)
        .fetch_one(db)
        .await
        .ok()?;
        return Some(json!(total.unwrap_or(0.0)));
    }
    None
}

/// GET /api/v1/dashboard/widgets — return widgets + current data for specified industry dashboard
/// Now accepts optional ?industry query param for multi-industry support
/// Defaults to the primary industry dashboard
pub async fn get_dashboard_widgets(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    // Determine which industry dashboard to load
    let industry_slug = match params.get("industry") {
        Some(slug) => {
            // Verify account actually has this industry
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM account_industries WHERE tenant_id = $1 AND industry_slug = $2 AND is_active = true)"
            )
            .bind(aid)
            .bind(slug)
            .fetch_one(&state.db)
            .await
            .unwrap_or(false);

            if !exists {
                return Err(AppError::NotFound(format!(
                    "Industry '{}' not found for this account",
                    slug
                )));
            }
            slug.clone()
        }
        None => sqlx::query_scalar(
            "SELECT COALESCE(industry_slug, 'site-flipping') FROM accounts WHERE id = $1",
        )
        .bind(aid)
        .fetch_one(&state.db)
        .await
        .unwrap_or_default(),
    };

    // Use human-readable category name for dashboard name, matching template categories
    let industry_name: String =
        sqlx::query_scalar("SELECT name FROM template_categories WHERE slug = $1")
            .bind(&industry_slug)
            .fetch_optional(&state.db)
            .await?
            .unwrap_or_else(|| industry_slug.clone());

    let dashboard_name = format!("{} Dashboard", industry_name);

    let dashboard_id: Uuid = match sqlx::query_scalar(
        "SELECT id FROM dashboards WHERE tenant_id = $1 AND name = $2 LIMIT 1",
    )
    .bind(aid)
    .bind(&dashboard_name)
    .fetch_optional(&state.db)
    .await?
    {
        Some(id) => id,
        None => {
            let id = Uuid::new_v4();
            sqlx::query(
                r#"INSERT INTO dashboards (id, tenant_id, name, description)
                   VALUES ($1, $2, $3, $4)"#,
            )
            .bind(id)
            .bind(aid)
            .bind(&dashboard_name)
            .bind(format!("Your {} dashboard", industry_name))
            .execute(&state.db)
            .await?;
            seed_default_widgets_internal(&state, aid, id, &industry_slug).await;

            // Also ensure account_industries record exists
            sqlx::query(
                r#"INSERT INTO account_industries (tenant_id, industry_slug, dashboard_id)
                   VALUES ($1, $2, $3)
                   ON CONFLICT (tenant_id, industry_slug) DO UPDATE SET dashboard_id = EXCLUDED.dashboard_id"#
            )
            .bind(aid)
            .bind(&industry_slug)
            .bind(id)
            .execute(&state.db)
            .await?;

            id
        }
    };

    // Same self-heal as `set_account_industry`: an existing dashboard with no widgets gets them here,
    // so opening the industry's dashboard fills it instead of showing an empty page for ever.
    seed_default_widgets_internal(&state, aid, dashboard_id, &industry_slug).await;

    // Get widgets with manual row access
    let widget_rows = sqlx::query(
        r#"SELECT id::text as id_text, widget_type, title, config, position::text as pos_text
           FROM dashboard_widgets WHERE dashboard_id = $1
           ORDER BY (position->>'row')::int, (position->>'col')::int"#,
    )
    .bind(dashboard_id)
    .fetch_all(&state.db)
    .await?;

    let mut widget_list = Vec::new();
    for row in widget_rows {
        let id_text: String = row.try_get("id_text").unwrap_or_default();
        let widget_type: String = row.try_get("widget_type").unwrap_or_default();
        let title: String = row.try_get("title").unwrap_or_default();
        let config: serde_json::Value = row.try_get("config").unwrap_or(json!({}));
        let pos_text: String = row.try_get("pos_text").unwrap_or_default();

        let metric_key = config
            .get("metric_key")
            .and_then(|c| c.as_str())
            .unwrap_or("");

        // Fetch latest data for this widget's metric_key. The key is normalised to the canonical
        // n8n_ form (a config key that is ALREADY prefixed used to be looked up as n8n_n8n_<x>,
        // which no push ever wrote), and a failing query is surfaced instead of being flattened
        // into "this widget has no data".
        let lookup_keys = metric_key_candidates(metric_key);
        let data: Option<serde_json::Value> =
            latest_widget_metric(&state.db, aid, &lookup_keys)
                .await
                .map_err(|e| {
                    tracing::error!(
                        error = %e,
                        %aid,
                        metric_keys = ?lookup_keys,
                        "dashboard widget series lookup failed — returning an error instead of rendering the widget as empty"
                    );
                    AppError::Database(e)
                })?;

        // No pushed series for this metric yet → answer from the account's own rows where the
        // metric's meaning is defined (NOT a fabricated zero: a metric we cannot answer stays
        // None and keeps its empty state).
        let data = match data {
            Some(v) => Some(v),
            None => live_widget_value(&state.db, aid, metric_key).await,
        };

        let position: serde_json::Value = if pos_text.is_empty() {
            json!({})
        } else {
            serde_json::from_str(&pos_text).unwrap_or(json!({}))
        };

        widget_list.push(json!({
            "id": id_text,
            "widget_type": widget_type,
            "title": title,
            "config": config,
            "position": position,
            "data": data.unwrap_or(json!(null))
        }));
    }

    let industry_name: String =
        sqlx::query_scalar("SELECT name FROM template_categories WHERE slug = $1")
            .bind(&industry_slug)
            .fetch_optional(&state.db)
            .await?
            .unwrap_or_else(|| industry_slug.clone());

    Ok(Json(json!({
        "dashboard_id": dashboard_id.to_string(),
        "industry_slug": industry_slug,
        "industry_name": industry_name,
        "widgets": widget_list
    })))
}

// `GET /api/v1/dashboard/data/{metric_key}` used to be handled here (removed in kanban t_0fffb921).
//
// It was the second raw reader of `dashboard_data`: it bound the path segment straight into
// `metric_key = $2`, so it could only ever find a key that no writer stores (every writer stores the
// canonical `n8n_` form via `canonical_metric_key`), and it answered `{"data": null}` for a widget
// that plainly had data.
//
// It was DELETED rather than canonicalised because it had no caller anywhere — the SPA defined
// `getDashboardMetric` and never called it, and nothing in this repo, the served shells, the n8n
// templates or the feature spec references the path — and because the read it offered is already
// served, per widget, by `get_dashboard_widgets` above (each widget carries its own latest
// `data`, resolved through `latest_widget_metric`). Keeping a second reader of the same table with
// its own key rule is exactly the drift that produced this class of defect; the single canonical
// reader is `latest_widget_metric`, used by the widgets endpoint and by the executor's data-card step.

/// Create a dashboard row for `aid` and return its id — the ONE auto-create path in this handler.
///
/// Both arms of `push_widget_data` used to write this as
/// `let _ = sqlx::query(…).execute(&state.db);`. `execute` returns a future and nothing awaited
/// it, so the INSERT never ran at all; the caller still got a freshly minted (phantom) id, and the
/// very next statement — the `dashboard_data` INSERT — died on
/// `dashboard_data_dashboard_id_fkey` (23503) and surfaced as `500 {"message":"Database error"}`
/// with nothing in the response to explain it. Measured live 2026-10-02: a fresh tenant with no
/// `dashboards` row got 500 on its FIRST widget push — i.e. the response-card arm of every
/// generated n8n workflow — and a BEFORE-leg audit trigger on `dashboards` counted **0** executions
/// of the auto-create, proving the statement never ran (kanban t_a9be6a86).
///
/// The `?` here fixes both halves of the acceptance: the insert is awaited (so it really happens)
/// and its error is propagated (so a genuine failure is logged and answered as itself, instead of
/// being blamed on the next statement's foreign key).
async fn create_dashboard(
    state: &AppState,
    aid: Uuid,
    name: &str,
    description: &str,
) -> ApiResult<Uuid> {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO dashboards (id, tenant_id, name, description) VALUES ($1, $2, $3, $4)",
    )
    .bind(id)
    .bind(aid)
    .bind(name)
    .bind(description)
    .execute(&state.db)
    .await?;
    Ok(id)
}

/// POST /api/v1/dashboard/push-widget-data — push data for a specific widget
/// This is the universal endpoint used by n8n workflows, external API calls,
/// and browser automation scripts to push KPI data to the dashboard.
///
/// Accepts: { metric_key: string, value: number|object|array }
/// The metric_key must match a widget's config.metric_key for the data to display.
/// Data sources:
/// - n8n workflow results (POST from webhook node)
/// - External APIs (Stripe, Flippa, Google, etc. via n8n HTTP node)
/// - Browser automation (Playwright/Puppeteer scraping results)
/// Now accepts optional `industry_slug` to route data to the right dashboard
pub async fn push_widget_data(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let metric_key = req
        .get("metric_key")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::Validation("metric_key required".to_string()))?;
    // Store under the canonical key, whatever form the caller sent: the read path (and every
    // reader) looks up exactly this key, so a caller that passes a widget's config.metric_key
    // verbatim — n8n, or the SPA's own "populate sample data" button — updates that widget
    // instead of writing a row nobody ever reads.
    let metric_key: String = canonical_metric_key(metric_key);
    let metric_value = req
        .get("value")
        .ok_or_else(|| AppError::Validation("value required".to_string()))?;

    // If industry_slug specified, find that dashboard; otherwise use primary
    let dashboard_id: Uuid =
        if let Some(industry_slug) = req.get("industry_slug").and_then(|v| v.as_str()) {
            // Look up the human-readable category name for dashboard name matching
            let industry_name: String =
                sqlx::query_scalar("SELECT name FROM template_categories WHERE slug = $1")
                    .bind(industry_slug)
                    .fetch_optional(&state.db)
                    .await?
                    .unwrap_or_else(|| industry_slug.to_string());

            let name = format!("{} Dashboard", industry_name);
            match sqlx::query_scalar(
                "SELECT id FROM dashboards WHERE tenant_id = $1 AND name = $2 LIMIT 1",
            )
            .bind(aid)
            .bind(&name)
            .fetch_optional(&state.db)
            .await?
            {
                Some(id) => id,
                // Auto-create if it doesn't exist
                None => {
                    let description = format!("Your {} dashboard", industry_name);
                    create_dashboard(&state, aid, &name, &description).await?
                }
            }
        } else {
            match sqlx::query_scalar(
                "SELECT id FROM dashboards WHERE tenant_id = $1 ORDER BY created_at DESC LIMIT 1",
            )
            .bind(aid)
            .fetch_optional(&state.db)
            .await?
            {
                Some(id) => id,
                None => create_dashboard(&state, aid, "Default", "Auto-created").await?,
            }
        };

    let data_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO dashboard_data (id, dashboard_id, tenant_id, metric_key, metric_value)
           VALUES ($1, $2, $3, $4, $5::jsonb)"#,
    )
    .bind(data_id)
    .bind(dashboard_id)
    .bind(aid)
    .bind(&metric_key)
    .bind(metric_value)
    .execute(&state.db)
    .await?;

    Ok(Json(json!({
        "stored": true,
        "data_id": data_id.to_string(),
        "metric_key": metric_key
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_metric_key_is_idempotent_and_collapses_the_legacy_double_prefix() {
        assert_eq!(
            canonical_metric_key("site-flipping_trends"),
            "n8n_site-flipping_trends"
        );
        assert_eq!(
            canonical_metric_key("n8n_site-flipping_trends"),
            "n8n_site-flipping_trends",
            "an already-prefixed config key must survive unchanged, not become n8n_n8n_"
        );
        assert_eq!(
            canonical_metric_key("n8n_n8n_site-flipping_trends"),
            "n8n_site-flipping_trends"
        );
        assert_eq!(canonical_metric_key("n8n_n8n_n8n_x"), "n8n_x");
    }

    #[test]
    fn lookup_candidates_cover_the_canonical_and_the_legacy_key_form() {
        assert_eq!(
            metric_key_candidates("site-flipping_trends"),
            vec!["n8n_site-flipping_trends"],
            "a bare config key has exactly one form"
        );
        assert_eq!(
            metric_key_candidates("n8n_site-flipping_trends"),
            vec!["n8n_site-flipping_trends", "n8n_n8n_site-flipping_trends"],
            "a prefixed config key keeps the legacy double-prefixed form readable"
        );
    }

    /// Executed, not asserted on paper: a lazy pool pointed at a closed port makes every query
    /// fail, so the same call the handler makes is run both ways. The control leg is the exact
    /// pre-fix shape (`.ok().flatten()`), which answered `None` — an empty widget — for a query
    /// that never ran.
    #[tokio::test]
    async fn a_failing_series_lookup_is_an_error_not_an_empty_widget() {
        let db = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(500))
            .connect_lazy("postgres://probe:probe@127.0.0.1:1/none")
            .expect("lazy pool");
        let aid = Uuid::nil();
        let keys = metric_key_candidates("site-flipping_trends");

        let out = latest_widget_metric(&db, aid, &keys).await;
        assert!(
            out.is_err(),
            "a query that cannot run must be an error, got {out:?}"
        );

        // control: the pre-fix read returns Ok(None) for the very same failing query
        let swallowed: Option<Value> = sqlx::query_scalar(
            r#"SELECT metric_value FROM dashboard_data
               WHERE tenant_id = $1 AND metric_key = $2
               ORDER BY recorded_at DESC LIMIT 1"#,
        )
        .bind(aid)
        .bind(format!("n8n_{}", "site-flipping_trends"))
        .fetch_optional(&db)
        .await
        .ok()
        .flatten();
        assert_eq!(swallowed, None, "the pre-fix shape hid the failure");
    }
}
