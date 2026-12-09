use axum::{
    extract::{Json, State},
    http::HeaderMap,
    response::IntoResponse,
};
use serde::Deserialize;

#[derive(Deserialize)]
pub struct AssignTagRequest {
    pub tenant_id: Uuid,
    pub entity_id: Uuid,
    pub entity_type: String,
    pub tag_id: Uuid,
}

#[derive(Deserialize)]
pub struct RemoveTagRequest {
    pub tenant_id: Uuid,
    pub entity_id: Uuid,
    pub entity_type: String,
    pub tag_id: Uuid,
}
use serde_json::json;
use sqlx::Row;
use uuid::Uuid;

use crate::error::{ApiResult, AppError};
use crate::AppState;
/// POST /api/v1/internal/dashboard-data-seed
/// Called by n8n on a schedule to generate dashboard data for all accounts.
/// Requires X-Internal-Key header matching the configured internal_sync_key.
pub async fn seed_dashboard_data(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<impl IntoResponse> {
    let key = headers
        .get("x-internal-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    // config.rs defaults INTERNAL_SYNC_KEY to "", and an unset key would then authenticate an
    // empty/absent x-internal-key header. Refuse when this server has no key configured.
    if state.config.internal_sync_key.is_empty() || key != state.config.internal_sync_key {
        return Err(AppError::Unauthorized);
    }

    // Get all active accounts with their primary industry
    let accounts = sqlx::query(
        r#"SELECT t.id, t.industry_slug
           FROM accounts t
           WHERE t.is_active = true"#,
    )
    .fetch_all(&state.db)
    .await?;

    let mut results = Vec::new();

    for row in &accounts {
        let aid: Uuid = row.try_get("id").unwrap_or_default();
        let industry_slug: String = row
            .try_get("industry_slug")
            .unwrap_or_else(|_| "site-flipping".to_string());

        // Get the metric keys for this account's dashboard widgets
        let metric_keys: Vec<String> = sqlx::query_scalar(
            r#"SELECT DISTINCT config->>'metric_key'
               FROM dashboard_widgets dw
               JOIN dashboards d ON d.id = dw.dashboard_id
               JOIN account_industries ti ON ti.dashboard_id = d.id
               WHERE ti.tenant_id = $1 AND ti.industry_slug = $2
               AND config->>'metric_key' IS NOT NULL"#,
        )
        .bind(aid)
        .bind(&industry_slug)
        .fetch_all(&state.db)
        .await
        .unwrap_or_default();

        for metric_key in &metric_keys {
            // Generate sample data based on metric key patterns
            let value = generate_sample_data(metric_key);

            sqlx::query(
                r#"INSERT INTO dashboard_data (id, dashboard_id, tenant_id, metric_key, metric_value)
                   SELECT $1, d.id, $2, $3, $4::jsonb
                   FROM dashboards d
                   JOIN account_industries ti ON ti.dashboard_id = d.id
                   WHERE ti.tenant_id = $2 AND ti.industry_slug = $5
                   ORDER BY d.created_at DESC
                   LIMIT 1"#,
            )
            .bind(Uuid::new_v4())
            .bind(aid)
            // canonical key space: an already-prefixed widget config key must not be stored as
            // n8n_n8n_<x> (that is what the old unconditional prefix here produced, see 056)
            .bind(crate::handlers::industry_handler::canonical_metric_key(
                metric_key,
            ))
            .bind(&value)
            .bind(&industry_slug)
            .execute(&state.db)
            .await
            .ok();

            results.push(json!({
                "aid": aid.to_string(),
                "metric_key": metric_key,
                "industry": &industry_slug
            }));
        }
    }

    Ok(Json(json!({
        "seeded": true,
        "accounts_processed": accounts.len(),
        "metrics_seeded": results.len(),
        "details": results
    })))
}

fn generate_sample_data(metric_key: &str) -> serde_json::Value {
    use rand::Rng;
    let mut rng = rand::thread_rng();

    // Generate realistic data based on metric key patterns
    if metric_key.contains("revenue")
        || metric_key.contains("sales")
        || metric_key.contains("funding")
        || metric_key.contains("billings")
        || metric_key.contains("awarded")
        || metric_key.contains("portfolio")
    {
        json!({"value": rng.gen_range(50000..500000), "currency": "USD"})
    } else if metric_key.contains("rate") || metric_key.contains("success") {
        json!({"value": rng.gen_range(15..85), "suffix": "%"})
    } else if metric_key.contains("trends") || metric_key.contains("chart") {
        json!({
            "points": (0..7).map(|i| json!({
                "label": format!("Day {}", i+1),
                "value": rng.gen_range(20..100)
            })).collect::<Vec<_>>()
        })
    } else if metric_key.contains("activity") || metric_key.contains("recent") {
        let actions = [
            "New deal closed",
            "Lead converted",
            "Email sent",
            "Task completed",
            "Milestone reached",
            "Contract signed",
            "Proposal submitted",
            "Follow-up scheduled",
        ];
        json!({
            "activities": (0..5).map(|_| json!({
                "action": actions[rng.gen_range(0..actions.len())],
                "timestamp": chrono::Utc::now().to_rfc3339()
            })).collect::<Vec<_>>()
        })
    } else if metric_key.contains("abandoned") {
        json!({"value": rng.gen_range(3..25)})
    } else if metric_key.contains("avg_order") || metric_key.contains("avg") {
        json!({"value": rng.gen_range(100..2000), "currency": "USD"})
    } else {
        // Default: simple count
        json!({"value": rng.gen_range(5..200)})
    }
}

/// POST /api/v1/internal/tags/assign — internal tag assignment, no JWT
pub async fn internal_assign_tag(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<AssignTagRequest>,
) -> ApiResult<impl IntoResponse> {
    let key = headers
        .get("x-internal-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    // config.rs defaults INTERNAL_SYNC_KEY to "", and an unset key would then authenticate an
    // empty/absent x-internal-key header. Refuse when this server has no key configured.
    if state.config.internal_sync_key.is_empty() || key != state.config.internal_sync_key {
        return Err(AppError::Unauthorized);
    }

    // REPOINT (card t_d31f646a): `entity_tags` exists in no database. This app's tag model is
    // `tags` (per-account, column `aid`) + `tag_assignments` (tag_id, entity_type, entity_id) —
    // the same pair the JWT route tag_handler::assign_tag writes. The EXISTS keeps the tenant
    // scoping the old statement carried: a tag_id owned by another tenant is not attachable.
    let assigned = sqlx::query(
        r#"INSERT INTO tag_assignments (id, tag_id, entity_type, entity_id)
           SELECT gen_random_uuid(), $4, $3, $2
           WHERE EXISTS (SELECT 1 FROM tags t WHERE t.id = $4 AND t.tenant_id = $1)
           ON CONFLICT (tag_id, entity_type, entity_id) DO NOTHING"#,
    )
    .bind(req.tenant_id)
    .bind(req.entity_id)
    .bind(&req.entity_type)
    .bind(req.tag_id)
    .execute(&state.db)
    .await
    .map_err(|e| AppError::Internal(format!("Tag assign DB error: {e}")))?
    .rows_affected();

    // Report what the statement actually did (card t_79d7d1d2). The statement is a no-op when the
    // tag is not this tenant's (the EXISTS guard) or when the assignment already exists
    // (ON CONFLICT DO NOTHING) — a bare {"status":"ok"} told the caller neither.
    Ok(Json(json!({"status": "ok", "assigned": assigned})))
}

/// POST /api/v1/internal/tags/delete — internal tag removal, no JWT
pub async fn internal_remove_tag(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<RemoveTagRequest>,
) -> ApiResult<impl IntoResponse> {
    let key = headers
        .get("x-internal-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    // config.rs defaults INTERNAL_SYNC_KEY to "", and an unset key would then authenticate an
    // empty/absent x-internal-key header. Refuse when this server has no key configured.
    if state.config.internal_sync_key.is_empty() || key != state.config.internal_sync_key {
        return Err(AppError::Unauthorized);
    }

    let deleted = sqlx::query(
        r#"DELETE FROM tag_assignments ta
           USING tags t
           WHERE ta.tag_id = $4 AND t.id = ta.tag_id AND t.tenant_id = $1
             AND ta.entity_id = $2 AND ta.entity_type = $3"#,
    )
    .bind(req.tenant_id)
    .bind(req.entity_id)
    .bind(&req.entity_type)
    .bind(req.tag_id)
    .execute(&state.db)
    .await
    .map_err(|e| AppError::Internal(format!("Tag remove DB error: {e}")))?
    .rows_affected();

    // Same honesty fix as internal_assign_tag (card t_79d7d1d2): 0 means the assignment was not
    // this tenant's (or was already gone), which {"status":"ok"} alone could not express.
    Ok(Json(json!({"status": "ok", "deleted": deleted})))
}
