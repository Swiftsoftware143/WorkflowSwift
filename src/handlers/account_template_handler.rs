//! The template LIBRARY, the account's own editable copies, and the plan gate between them
//! (kanban t_e923a89b — David, 2026-12-08: "we'll need some automation templates put in the system.
//! They can be editable but they should pre-populate all of the accounts … the templates I should be
//! able to assign depending on their plan level").
//!
//! The rows are written by migration 144: `workflow_templates` is the library (aid IS NULL,
//! `min_tier_slug` says which plan tier a template needs), `account_templates` is one account's own
//! copy of a library entry (whole template incl. steps in one JSONB `definition`), and two triggers
//! call `provision_account_templates()` on account creation and on every plan set/change. This module
//! is the four doors over that data — screen (www-app/js/templates.js + www-admin/modules/admin.js),
//! API (here), MCP (src/mcp/tools.rs) and the guide line the screen itself renders.
//!
//! TWO RULES THIS MODULE MUST NOT BREAK:
//!
//! 1. **A copy is the customer's.** Every edit and every reset writes `account_templates` (and a
//!    history row in `account_template_versions`). Nothing here writes `workflow_templates`, so one
//!    account's edit can never reach the library or another account's copy.
//! 2. **The gate is server-side and it SPEAKS.** A template above the account's tier is listed (so
//!    the customer knows it exists) with `locked: true` and a sentence, and any attempt to install or
//!    reach a copy of it is refused with the same sentence and a 402 — never a silent empty list.
//!
//! A DOWNGRADE IS NOT A DELETE. When an account moves to a lower tier it keeps the copies it already
//! holds — those rows may contain the customer's own edits, and throwing them away to satisfy a plan
//! change would destroy customer data. They come back with `above_plan: true`, and installing one is
//! refused with the tier sentence until the account is back on a tier that allows it.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
    Extension, Json,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::error::{ApiResult, AppError};
use crate::models::template::TemplateStep;
use crate::AppState;

/// The rank a template needs when its `min_tier_slug` names no live plan tier. `i32::MAX` is the
/// fail-closed choice: an unrecognised tier grants nothing, and the operator screen renders it as
/// "unknown tier" so the typo is visible instead of silently gifting an enterprise template.
const UNKNOWN_RANK: i32 = i32::MAX;

#[derive(Debug, Clone, FromRow)]
struct AccountTemplateRow {
    id: Uuid,
    source_template_id: Option<Uuid>,
    library_key: Option<String>,
    name: String,
    description: Option<String>,
    category: String,
    tags: Value,
    icon: Option<String>,
    definition: Value,
    version: i32,
    is_edited: bool,
    installed_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    required_rank: i32,
    required_tier_name: Option<String>,
}

fn copy_json(row: &AccountTemplateRow, account_rank: i32) -> Value {
    json!({
        "id": row.id,
        "source_template_id": row.source_template_id,
        "library_key": row.library_key,
        "name": row.name,
        "description": row.description,
        "category": row.category,
        "tags": row.tags,
        "icon": row.icon,
        "definition": row.definition,
        "steps": row
            .definition
            .get("steps")
            .cloned()
            .unwrap_or_else(|| json!([])),
        "version": row.version,
        "is_edited": row.is_edited,
        "installed_at": row.installed_at,
        "updated_at": row.updated_at,
        "above_plan": row.required_rank > account_rank,
    })
}

/// The account's tier: slug, display name, rank. An account with no active plan is Free (rank 0) —
/// the same answer `provision_account_templates` gives, so the copy set and the gate always agree.
async fn account_tier(db: &PgPool, aid: Uuid) -> Result<(String, String, i32), AppError> {
    let row = sqlx::query(
        r#"SELECT COALESCE(pt.slug, 'free')  AS slug,
                  COALESCE(pt.name, 'Free')  AS name,
                  COALESCE(pt.sort_order, 0) AS rank
             FROM accounts a
             LEFT JOIN account_plans ap ON ap.tenant_id = a.id AND ap.status = 'active'
             LEFT JOIN plan_tiers  pt ON pt.id = ap.plan_id
            WHERE a.id = $1
            ORDER BY pt.sort_order DESC NULLS LAST
            LIMIT 1"#,
    )
    .bind(aid)
    .fetch_optional(db)
    .await?;

    let row = row.ok_or(AppError::Unauthorized)?;
    use sqlx::Row;
    let slug: String = row.try_get("slug").unwrap_or_else(|_| "free".to_string());
    let name: String = row.try_get("name").unwrap_or_else(|_| "Free".to_string());
    let rank: i32 = row.try_get("rank").unwrap_or(0);
    Ok((slug, name, rank))
}

async fn load_copy(db: &PgPool, aid: Uuid, id: Uuid) -> Result<AccountTemplateRow, AppError> {
    sqlx::query_as::<_, AccountTemplateRow>(
        r#"SELECT c.id, c.source_template_id, c.library_key, c.name, c.description, c.category,
                  c.tags, c.icon, c.definition, c.version, c.is_edited, c.installed_at, c.updated_at,
                  COALESCE(mt.sort_order, 2147483647) AS required_rank,
                  mt.name AS required_tier_name
             FROM account_templates c
             LEFT JOIN workflow_templates t ON t.id = c.source_template_id
             LEFT JOIN plan_tiers mt ON mt.slug = t.min_tier_slug
            WHERE c.id = $1 AND c.tenant_id = $2"#,
    )
    .bind(id)
    .bind(aid)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| {
        AppError::NotFound("That template is not in this account's library.".to_string())
    })
}

/// The one sentence every door uses when a template needs a bigger plan.
fn tier_sentence(template: &str, tier_name: Option<&str>, account_plan: &str) -> String {
    let needed = tier_name.unwrap_or("a higher plan");
    format!(
        "{template} is a {needed} template. This account is on the {account_plan} plan — upgrade to {needed} to use it."
    )
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// CUSTOMER DOORS
// ─────────────────────────────────────────────────────────────────────────────────────────────

/// GET /api/v1/template-library — the WHOLE library, with the plan gate spoken aloud.
///
/// A template above the account's tier is not hidden: it is listed with `locked: true` and
/// `lock_reason` carrying the same sentence the install door refuses with. David's rule is that a
/// lower-tier account must be REFUSED with a sentence, not merely shown nothing.
pub async fn list_template_library(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let (plan_slug, plan_name, plan_rank) = account_tier(&state.db, aid).await?;

    let rows = sqlx::query_as::<_, (Uuid, String, Option<String>, Value, Option<String>, String, Option<String>, i32, i64, Option<Uuid>, Option<bool>, Option<i32>)>(
        r#"SELECT t.id, t.name, t.description, COALESCE(t.tags, '[]'::jsonb), t.icon,
                  t.min_tier_slug, pt.name AS tier_name,
                  COALESCE(pt.sort_order, 2147483647) AS required_rank,
                  (SELECT count(*) FROM workflow_template_steps s WHERE s.template_id = t.id) AS steps,
                  c.id AS my_template_id,
                  c.is_edited AS my_edited,
                  c.version AS my_version
             FROM workflow_templates t
             LEFT JOIN plan_tiers pt ON pt.slug = t.min_tier_slug
             LEFT JOIN account_templates c ON c.tenant_id = $1 AND c.source_template_id = t.id
            WHERE t.tenant_id IS NULL AND t.is_public = true AND COALESCE(t.is_active, true)
            ORDER BY COALESCE(pt.sort_order, 2147483647), t.sort_order, t.name"#,
    )
    .bind(aid)
    .fetch_all(&state.db)
    .await?;

    let mut items: Vec<Value> = Vec::with_capacity(rows.len());
    let mut granted = 0usize;
    for r in &rows {
        let locked = r.7 > plan_rank;
        let reason = if locked {
            Some(tier_sentence(&r.1, r.6.as_deref(), &plan_name))
        } else {
            None
        };
        if !locked {
            granted += 1;
        }
        items.push(json!({
            "id": r.0,
            "name": r.1,
            "description": r.2,
            "tags": r.3,
            "icon": r.4,
            "min_tier_slug": r.5,
            "min_tier_name": r.6,
            "required_rank": r.7,
            "steps_count": r.8,
            "locked": locked,
            "lock_reason": reason,
            "my_template_id": r.9,
            "my_edited": r.10,
            "my_version": r.11,
        }));
    }

    Ok(Json(json!({
        "plan": { "slug": plan_slug, "name": plan_name, "rank": plan_rank },
        "allowed_count": granted,
        "count": items.len(),
        "templates": items,
        "guide": "Every template your plan allows is already in your account as your own editable copy. Locked ones are listed so you can see what a bigger plan adds; the reason is given on each row."
    })))
}

/// GET /api/v1/account-templates — the account's own editable copies.
pub async fn list_account_templates(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let (plan_slug, plan_name, plan_rank) = account_tier(&state.db, aid).await?;

    let rows = sqlx::query_as::<_, AccountTemplateRow>(
        r#"SELECT c.id, c.source_template_id, c.library_key, c.name, c.description, c.category,
                  c.tags, c.icon, c.definition, c.version, c.is_edited, c.installed_at, c.updated_at,
                  COALESCE(mt.sort_order, 2147483647) AS required_rank,
                  mt.name AS required_tier_name
             FROM account_templates c
             LEFT JOIN workflow_templates t ON t.id = c.source_template_id
             LEFT JOIN plan_tiers mt ON mt.slug = t.min_tier_slug
            WHERE c.tenant_id = $1
            ORDER BY COALESCE(mt.sort_order, 2147483647), c.name"#,
    )
    .bind(aid)
    .fetch_all(&state.db)
    .await?;

    let templates: Vec<Value> = rows.iter().map(|r| copy_json(r, plan_rank)).collect();

    Ok(Json(json!({
        "plan": { "slug": plan_slug, "name": plan_name, "rank": plan_rank },
        "count": templates.len(),
        "templates": templates,
        "guide": "These are your own copies. Edit them freely — the shared library and every other account stay exactly as they are. A copy marked above your plan came from a bigger plan; it stays yours to read, and using it again needs that plan."
    })))
}

/// GET /api/v1/account-templates/{id} — one copy.
pub async fn get_account_template(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let (_, _, plan_rank) = account_tier(&state.db, aid).await?;
    let row = load_copy(&state.db, aid, id).await?;
    Ok(Json(copy_json(&row, plan_rank)))
}

#[derive(Debug, Deserialize)]
pub struct UpdateCopyRequest {
    pub name: Option<String>,
    pub description: Option<String>,
    pub definition: Option<Value>,
}

/// Step shapes are checked here, not at install time, so a customer learns about a bad step while
/// they are editing instead of when they press Install. The vocabulary is the engine's own
/// (`crate::execution::is_executable_step_type`) — the same list the Builder's picker offers.
fn normalise_definition(raw: &Value) -> Result<Value, AppError> {
    let steps = raw.get("steps").and_then(|v| v.as_array()).ok_or_else(|| {
        AppError::Validation(
            "A template needs a list of steps — send {\"steps\": [ … ]}.".to_string(),
        )
    })?;
    if steps.is_empty() {
        return Err(AppError::Validation(
            "A template with no steps cannot be installed. Add at least one step.".to_string(),
        ));
    }
    if steps.len() > 50 {
        return Err(AppError::Validation(
            "A template may hold at most 50 steps.".to_string(),
        ));
    }

    let mut parsed: Vec<TemplateStep> = Vec::with_capacity(steps.len());
    for (index, step) in steps.iter().enumerate() {
        let step_type = step
            .get("step_type")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AppError::Validation(format!("Step {} needs a step_type.", index + 1))
            })?;
        if !crate::execution::is_executable_step_type(step_type) {
            return Err(AppError::Validation(format!(
                "Step {} uses step type '{}', which this app cannot run. Valid step types are: {}",
                index + 1,
                step_type,
                crate::execution::executable_step_type_list()
            )));
        }
        let name = step
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| AppError::Validation(format!("Step {} needs a name.", index + 1)))?;
        if name.chars().count() > 255 {
            return Err(AppError::Validation(format!(
                "Step {}'s name is longer than 255 characters.",
                index + 1
            )));
        }
        let config = match step.get("config") {
            None | Some(Value::Null) => None,
            Some(v @ Value::Object(_)) => Some(v.clone()),
            Some(_) => {
                return Err(AppError::Validation(format!(
                    "Step {}'s config must be an object, or left out.",
                    index + 1
                )))
            }
        };
        parsed.push(TemplateStep {
            step_type: step_type.to_string(),
            name: name.to_string(),
            description: step
                .get("description")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            sort_order: step
                .get("sort_order")
                .and_then(|v| v.as_i64())
                .unwrap_or(index as i64) as i32,
            config,
        });
    }

    // Store the steps in the order they are meant to run and renumber from zero, so the sheet the
    // customer sees, the order stored, and the order install copies can never disagree.
    parsed.sort_by_key(|s| s.sort_order);
    let ordered: Vec<Value> = parsed
        .iter()
        .enumerate()
        .map(|(index, step)| {
            json!({
                "step_type": step.step_type,
                "name": step.name,
                "description": step.description,
                "sort_order": index,
                "config": step.config,
            })
        })
        .collect();

    Ok(json!({ "schema_version": 1, "steps": ordered }))
}

/// PUT /api/v1/account-templates/{id} — edit THIS account's copy (never the library).
pub async fn update_account_template(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateCopyRequest>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let (_, plan_name, plan_rank) = account_tier(&state.db, aid).await?;
    let current = load_copy(&state.db, aid, id).await?;

    if current.required_rank > plan_rank {
        return Err(AppError::UpgradeRequired(tier_sentence(
            &current.name,
            current.required_tier_name.as_deref(),
            &plan_name,
        )));
    }

    let name = match req.name {
        Some(ref raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.chars().count() > 255 {
                return Err(AppError::Validation(
                    "A template name must be between 1 and 255 characters.".to_string(),
                ));
            }
            trimmed.to_string()
        }
        None => current.name.clone(),
    };
    let description = req.description.or(current.description.clone());
    let definition = match req.definition {
        Some(ref raw) => normalise_definition(raw)?,
        None => current.definition.clone(),
    };

    let mut tx = state.db.begin().await?;
    let updated = sqlx::query_as::<_, AccountTemplateRow>(
        r#"UPDATE account_templates c
              SET name = $3, description = $4, definition = $5,
                  schema_version = 1, version = c.version + 1,
                  is_edited = true, updated_at = now()
            WHERE c.id = $1 AND c.tenant_id = $2
        RETURNING c.id, c.source_template_id, c.library_key, c.name, c.description, c.category,
                  c.tags, c.icon, c.definition, c.version, c.is_edited, c.installed_at, c.updated_at,
                  COALESCE((SELECT mt.sort_order FROM workflow_templates t
                              LEFT JOIN plan_tiers mt ON mt.slug = t.min_tier_slug
                             WHERE t.id = c.source_template_id), 2147483647) AS required_rank,
                  (SELECT mt.name FROM workflow_templates t
                     LEFT JOIN plan_tiers mt ON mt.slug = t.min_tier_slug
                    WHERE t.id = c.source_template_id) AS required_tier_name"#,
    )
    .bind(id)
    .bind(aid)
    .bind(&name)
    .bind(&description)
    .bind(&definition)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        AppError::NotFound("That template is not in this account's library.".to_string())
    })?;

    sqlx::query(
        r#"INSERT INTO account_template_versions
               (account_template_id, version, name, description, definition, saved_by)
           VALUES ($1, $2, $3, $4, $5, $6)
           ON CONFLICT (account_template_id, version) DO NOTHING"#,
    )
    .bind(updated.id)
    .bind(updated.version)
    .bind(&updated.name)
    .bind(&updated.description)
    .bind(&updated.definition)
    .bind(claims.sub.clone())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(Json(json!({
        "template": copy_json(&updated, plan_rank),
        "message": format!("Saved your copy of {}. The shared library and every other account are unchanged.", updated.name)
    })))
}

/// POST /api/v1/account-templates/{id}/reset — start again from the library version.
pub async fn reset_account_template(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let (_, plan_name, plan_rank) = account_tier(&state.db, aid).await?;
    let current = load_copy(&state.db, aid, id).await?;

    if current.required_rank > plan_rank {
        return Err(AppError::UpgradeRequired(tier_sentence(
            &current.name,
            current.required_tier_name.as_deref(),
            &plan_name,
        )));
    }
    let Some(source) = current.source_template_id else {
        return Err(AppError::Validation(
            "This template is no longer in the shared library, so there is nothing to reset it to."
                .to_string(),
        ));
    };

    let mut tx = state.db.begin().await?;
    let updated = sqlx::query_as::<_, AccountTemplateRow>(
        r#"UPDATE account_templates c
              SET name = t.name,
                  description = t.description,
                  category = COALESCE(NULLIF(t.category, ''), 'general'),
                  tags = COALESCE(t.tags, '[]'::jsonb),
                  icon = t.icon,
                  definition = jsonb_build_object(
                      'schema_version', 1,
                      'steps', COALESCE((
                          SELECT jsonb_agg(jsonb_build_object(
                                     'step_type', s.step_type, 'name', s.name,
                                     'description', s.description, 'sort_order', s.sort_order,
                                     'config', s.config) ORDER BY s.sort_order)
                            FROM workflow_template_steps s WHERE s.template_id = t.id), '[]'::jsonb)),
                  schema_version = 1,
                  version = c.version + 1,
                  is_edited = false,
                  updated_at = now()
             FROM workflow_templates t
            WHERE c.id = $1 AND c.tenant_id = $2 AND t.id = $3
        RETURNING c.id, c.source_template_id, c.library_key, c.name, c.description, c.category,
                  c.tags, c.icon, c.definition, c.version, c.is_edited, c.installed_at, c.updated_at,
                  COALESCE((SELECT mt.sort_order FROM workflow_templates t2
                              LEFT JOIN plan_tiers mt ON mt.slug = t2.min_tier_slug
                             WHERE t2.id = c.source_template_id), 2147483647) AS required_rank,
                  (SELECT mt.name FROM workflow_templates t3
                     LEFT JOIN plan_tiers mt ON mt.slug = t3.min_tier_slug
                    WHERE t3.id = c.source_template_id) AS required_tier_name"#,
    )
    .bind(id)
    .bind(aid)
    .bind(source)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        AppError::NotFound("That template is not in this account's library.".to_string())
    })?;

    sqlx::query(
        r#"INSERT INTO account_template_versions
               (account_template_id, version, name, description, definition, saved_by)
           VALUES ($1, $2, $3, $4, $5, $6)
           ON CONFLICT (account_template_id, version) DO NOTHING"#,
    )
    .bind(updated.id)
    .bind(updated.version)
    .bind(&updated.name)
    .bind(&updated.description)
    .bind(&updated.definition)
    .bind(format!("{} (reset to library)", claims.sub))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(Json(json!({
        "template": copy_json(&updated, plan_rank),
        "message": format!("Reset {} to the library version.", updated.name)
    })))
}

/// POST /api/v1/account-templates/{id}/install — turn the copy into a workflow.
///
/// The steps come from the COPY, so what the customer saved is what runs. The guards are the ones
/// the library install already uses (executable step types, a Data Card first), so a copy can never
/// install a workflow the Builder would refuse.
pub async fn install_account_template(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let (_, plan_name, plan_rank) = account_tier(&state.db, aid).await?;
    let copy = load_copy(&state.db, aid, id).await?;

    if copy.required_rank > plan_rank {
        return Err(AppError::UpgradeRequired(tier_sentence(
            &copy.name,
            copy.required_tier_name.as_deref(),
            &plan_name,
        )));
    }

    crate::features::enforce_feature_limit(&state.db, aid, "max_workflows", "Workflows").await?;

    let steps: Vec<TemplateStep> = serde_json::from_value(
        copy.definition
            .get("steps")
            .cloned()
            .unwrap_or_else(|| json!([])),
    )
    .map_err(|_| {
        AppError::Validation(
            "This template's steps could not be read. Reset it from the library and try again."
                .to_string(),
        )
    })?;
    if steps.is_empty() {
        return Err(AppError::Validation(
            "This template has no steps. Add at least one before installing it.".to_string(),
        ));
    }
    let senders = crate::notify::load_senders(&state).await;
    crate::handlers::template_handler::assert_template_copy_steps_runnable(&senders, &steps)?;

    let workflow_id = Uuid::new_v4();
    let mut tx = state.db.begin().await?;
    sqlx::query(
        r#"INSERT INTO workflows (id, tenant_id, name, description, category, tags)
           VALUES ($1, $2, $3, $4, $5, $6)"#,
    )
    .bind(workflow_id)
    .bind(aid)
    .bind(&copy.name)
    .bind(&copy.description)
    .bind(&copy.category)
    .bind(&copy.tags)
    .execute(&mut *tx)
    .await?;

    for (index, step) in steps.iter().enumerate() {
        sqlx::query(
            r#"INSERT INTO workflow_steps
                   (id, workflow_id, step_type, name, description, sort_order, config)
               VALUES ($1, $2, $3, $4, $5, $6, $7)"#,
        )
        .bind(Uuid::new_v4())
        .bind(workflow_id)
        .bind(&step.step_type)
        .bind(&step.name)
        .bind(&step.description)
        .bind(index as i32)
        .bind(&step.config)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "workflow_id": workflow_id,
            "steps": steps.len(),
            "message": format!("Installed {} as a workflow. It runs the version you saved in this account.", copy.name)
        })),
    ))
}

/// POST /api/v1/template-library/{id}/claim — take the library template into this account.
///
/// This is the door that SPEAKS the gate. Provisioning gives every account what its tier allows
/// automatically, so a customer never needs this to RECEIVE a template; it exists for the two cases
/// a person actually hits — an account whose plan just changed and wants the new templates without
/// waiting for a re-read, and the honest REFUSAL David asked for: pressing a template a bigger plan
/// includes answers 402 with the sentence naming the plan, not a hidden row or a silent no-op.
pub async fn claim_library_template(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(template_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let (_, plan_name, plan_rank) = account_tier(&state.db, aid).await?;

    let row = sqlx::query(
        r#"SELECT t.name, COALESCE(mt.sort_order, 2147483647) AS required_rank, mt.name AS tier_name
             FROM workflow_templates t
             LEFT JOIN plan_tiers mt ON mt.slug = t.min_tier_slug
            WHERE t.id = $1 AND t.tenant_id IS NULL AND COALESCE(t.is_active, true)"#,
    )
    .bind(template_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("That is not a library template.".to_string()))?;

    use sqlx::Row as _;
    let name: String = row.try_get("name").unwrap_or_default();
    let required: i32 = row.try_get("required_rank").unwrap_or(UNKNOWN_RANK);
    let tier_name: Option<String> = row.try_get("tier_name").ok().flatten();

    if required > plan_rank {
        return Err(AppError::UpgradeRequired(tier_sentence(
            &name,
            tier_name.as_deref(),
            &plan_name,
        )));
    }

    sqlx::query("SELECT provision_account_templates($1)")
        .bind(aid)
        .execute(&state.db)
        .await?;

    Ok(Json(json!({
        "template_id": template_id,
        "name": name,
        "message": format!("{name} is in your templates — open it to edit or install it.")
    })))
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// OPERATOR DOORS (super-admin, /api/v1/admin)
// ─────────────────────────────────────────────────────────────────────────────────────────────
fn require_admin(claims: &Claims) -> Result<(), AppError> {
    crate::handlers::admin_settings_handler::require_admin(claims)
}

/// GET /api/v1/admin/template-library — what the operator screen shows: the library with the tier
/// each template needs, and every account with how many templates it holds.
pub async fn admin_list_template_library(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let library = sqlx::query_as::<_, (Uuid, String, Option<String>, String, Option<String>, i32, i64, i64, i64, i32)>(
        r#"SELECT t.id, t.name, t.library_key, t.min_tier_slug,
                  pt.name AS tier_name,
                  COALESCE(pt.sort_order, 2147483647) AS rank,
                  (SELECT count(*) FROM workflow_template_steps s WHERE s.template_id = t.id) AS steps,
                  (SELECT count(*) FROM account_templates c WHERE c.source_template_id = t.id) AS installed,
                  (SELECT count(*) FROM account_templates c WHERE c.source_template_id = t.id AND c.is_edited) AS edited,
                  t.version
             FROM workflow_templates t
             LEFT JOIN plan_tiers pt ON pt.slug = t.min_tier_slug
            WHERE t.tenant_id IS NULL
            ORDER BY COALESCE(pt.sort_order, 2147483647), t.sort_order, t.name"#,
    )
    .fetch_all(&state.db)
    .await?;

    let accounts =
        sqlx::query_as::<_, (Uuid, String, String, Option<String>, Option<String>, i64)>(
            r#"SELECT a.id, a.name, a.account_slug,
                  pt.slug, pt.name,
                  (SELECT count(*) FROM account_templates c WHERE c.tenant_id = a.id) AS templates
             FROM accounts a
             LEFT JOIN account_plans ap ON ap.tenant_id = a.id AND ap.status = 'active'
             LEFT JOIN plan_tiers pt ON pt.id = ap.plan_id
            ORDER BY a.name"#,
        )
        .fetch_all(&state.db)
        .await?;

    let tiers = sqlx::query_as::<_, (String, String, i32)>(
        "SELECT slug, name, sort_order FROM plan_tiers WHERE is_active = true ORDER BY sort_order",
    )
    .fetch_all(&state.db)
    .await?;

    let library_json: Vec<Value> = library
        .iter()
        .map(|r| {
            json!({
                "id": r.0,
                "name": r.1,
                "library_key": r.2,
                "min_tier_slug": r.3,
                "tier_name": r.4,
                "rank": r.5,
                "steps": r.6,
                "installed_count": r.7,
                "edited_count": r.8,
                "version": r.9,
                "tier_known": r.5 != UNKNOWN_RANK,
            })
        })
        .collect();

    let accounts_json: Vec<Value> = accounts
        .iter()
        .map(|r| {
            json!({
                "id": r.0,
                "name": r.1,
                "account_slug": r.2,
                "plan_slug": r.3.clone().unwrap_or_else(|| "free".to_string()),
                "plan_name": r.4.clone().unwrap_or_else(|| "Free".to_string()),
                "template_count": r.5,
            })
        })
        .collect();

    let tiers_json: Vec<Value> = tiers
        .iter()
        .map(|t| json!({ "slug": t.0, "name": t.1, "sort_order": t.2 }))
        .collect();

    Ok(Json(json!({
        "library": library_json,
        "accounts": accounts_json,
        "tiers": tiers_json,
        "guide": "Templates are records: changing a tier here changes who is offered and given it from now on, and re-running an account adds what it is missing without touching a single edit."
    })))
}

#[derive(Debug, Deserialize)]
pub struct SetTierRequest {
    pub min_tier_slug: String,
}

/// PUT /api/v1/admin/template-library/{id} — which plan tier a library template needs.
///
/// After the tier changes, every account is re-provisioned in the same call, so lowering a tier
/// hands the template to the accounts that now qualify WITHOUT anyone having to wait for a plan
/// change. Raising a tier never removes a copy (a copy may hold the customer's edits) — those copies
/// simply come back as `above_plan` until the account moves up.
pub async fn admin_set_template_tier(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<SetTierRequest>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let slug = req.min_tier_slug.trim().to_lowercase();
    let known: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM plan_tiers WHERE lower(slug) = $1 AND is_active = true)",
    )
    .bind(&slug)
    .fetch_one(&state.db)
    .await?;
    if !known {
        return Err(AppError::Validation(format!(
            "'{slug}' is not one of this platform's plan tiers. Pick one of the tiers this platform sells."
        )));
    }

    let updated: Option<String> = sqlx::query_scalar(
        "UPDATE workflow_templates SET min_tier_slug = $2 WHERE id = $1 AND tenant_id IS NULL RETURNING name",
    )
    .bind(id)
    .bind(&slug)
    .fetch_optional(&state.db)
    .await?;
    let Some(name) = updated else {
        return Err(AppError::NotFound(
            "That is not a library template.".to_string(),
        ));
    };

    let granted: Option<i64> = sqlx::query_scalar(
        "SELECT COALESCE(SUM(provision_account_templates(id)), 0) FROM accounts",
    )
    .fetch_one(&state.db)
    .await?;

    Ok(Json(json!({
        "id": id,
        "name": name,
        "min_tier_slug": slug,
        "copies_added": granted.unwrap_or(0),
        "message": format!("{name} now needs the {slug} plan. {} account copies were added; no existing copy was changed.", granted.unwrap_or(0))
    })))
}

/// POST /api/v1/admin/accounts/{aid}/template-library/provision — give one account whatever its
/// current plan allows and it does not yet hold.
pub async fn admin_provision_account_templates(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(aid): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;
    let exists: Option<String> = sqlx::query_scalar("SELECT name FROM accounts WHERE id = $1")
        .bind(aid)
        .fetch_optional(&state.db)
        .await?;
    let Some(account_name) = exists else {
        return Err(AppError::NotFound("No such account.".to_string()));
    };
    let added: i64 = sqlx::query_scalar("SELECT provision_account_templates($1)")
        .bind(aid)
        .fetch_one(&state.db)
        .await?;
    Ok(Json(json!({
        "account": account_name,
        "copies_added": added,
        "message": format!("{account_name} received {added} template(s) it did not have.")
    })))
}
