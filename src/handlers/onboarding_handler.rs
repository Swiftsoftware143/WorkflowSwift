//! Onboarding questionnaire (kanban t_dbdeab02).
//!
//! Data-driven, never code: the questions live in `onboarding_questions` and are
//! admin-editable through the served admin console + the admin API + the MCP door. The
//! customer wizard (`GET /api/v1/onboarding/form`) serves the SAME rows, so an admin's
//! edit reaches the wizard with no deploy (a data change, not a rebuild).
//!
//! Industry is question one (`maps_to = 'industry_slug'`). Its answer calls
//! [`crate::handlers::industry_handler::apply_industry`] — the SAME writer the dashboard
//! picker uses — so choosing an industry seeds that industry's dashboard and template
//! set exactly once, in one place.
//!
//! Merge: `business.name` → `accounts.name` + `users.company`; the whole business
//! profile (`name`/`website`/`hours`/`booking_link`/`tone`) is stored under
//! `accounts.settings.business_profile` and surfaced as merge tokens whose names are the
//! question's `maps_to` value.

use axum::{
    extract::{Path, Query, State},
    response::IntoResponse,
    Extension, Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::handlers::admin_settings_handler::require_admin;
use crate::handlers::industry_handler::apply_industry;
use crate::{error::AppError, AppState};

const QUESTION_TYPES: &[&str] = &[
    "text",
    "url",
    "phone",
    "select",
    "multiselect",
    "toggle",
    "number",
];

fn is_empty_value(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.is_empty(),
        _ => false,
    }
}

fn aid_of(claims: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)
}

/// The single platform form (id, version). The migration seeds exactly one row.
async fn current_form(state: &AppState) -> Result<(Uuid, i32), AppError> {
    let row: Option<(Uuid, i32)> =
        sqlx::query_as("SELECT id, version FROM onboarding_forms ORDER BY created_at LIMIT 1")
            .fetch_optional(&state.db)
            .await?;
    row.ok_or_else(|| AppError::NotFound("No onboarding form configured".to_string()))
}

/// One active question as the payload the wizard / admin editor / MCP all read.
async fn question_payload(
    state: &AppState,
    form_id: Uuid,
    active_only: bool,
) -> Result<Vec<Value>, AppError> {
    let rows: Vec<(Uuid, String, String, Option<String>, String, Value, bool, i32, Option<Value>, Option<Value>, Option<String>, bool)> =
        sqlx::query_as(
            "SELECT id, key, label, help_text, type, options, required, sort_order, validation, conditional, maps_to, is_active
             FROM onboarding_questions
             WHERE form_id = $1 AND ($2 = false OR is_active = true)
             ORDER BY sort_order, created_at",
        )
        .bind(form_id)
        .bind(active_only)
        .fetch_all(&state.db)
        .await?;

    Ok(rows
        .into_iter()
        .map(
            |(
                id,
                key,
                label,
                help_text,
                type_,
                options,
                required,
                sort_order,
                validation,
                conditional,
                maps_to,
                is_active,
            )| {
                json!({
                    "id": id, "key": key, "label": label, "help_text": help_text,
                    "type": type_, "options": options, "required": required,
                    "sort_order": sort_order, "validation": validation,
                    "conditional": conditional, "maps_to": maps_to, "is_active": is_active,
                })
            },
        )
        .collect())
}

/// The account's stored answers as a key→value map (with the form version answered).
async fn stored_answers(state: &AppState, aid: Uuid) -> Result<Value, AppError> {
    let rows: Vec<(String, Value, i32)> = sqlx::query_as(
        "SELECT question_key, value, form_version FROM onboarding_answers WHERE tenant_id = $1",
    )
    .bind(aid)
    .fetch_all(&state.db)
    .await?;
    let mut map = serde_json::Map::new();
    for (k, v, _ver) in rows {
        map.insert(k, v);
    }
    Ok(Value::Object(map))
}

/// GET /api/v1/onboarding/form — the published (live) wizard definition.
pub async fn get_form(
    State(state): State<AppState>,
    Extension(_claims): Extension<Claims>,
) -> Result<impl IntoResponse, AppError> {
    let (form_id, version) = current_form(&state).await?;
    let questions = question_payload(&state, form_id, true).await?;
    Ok(Json(json!({
        "form": { "id": form_id, "version": version },
        "questions": questions,
    })))
}

/// GET /api/v1/onboarding/answers — this account's answers + merge tokens.
pub async fn get_answers(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> Result<impl IntoResponse, AppError> {
    let aid = aid_of(&claims)?;
    let answers = stored_answers(&state, aid).await?;
    let industry: Option<String> =
        sqlx::query_scalar("SELECT industry_slug FROM accounts WHERE id = $1")
            .bind(aid)
            .fetch_optional(&state.db)
            .await?
            .flatten();

    let mut merge = serde_json::Map::new();
    if let Some(slug) = &industry {
        merge.insert("industry_slug".to_string(), json!(slug));
    }
    if let Some(obj) = answers.as_object() {
        for (k, v) in obj {
            merge.insert(k.clone(), v.clone());
        }
    }

    Ok(Json(json!({
        "answers": answers,
        "industry_slug": industry,
        "merge_tokens": merge,
    })))
}

/// GET /api/v1/onboarding/status — does this account still need onboarding?
///
/// Drives the SPA's routing: `needs_onboarding` is true while the account has no
/// industry OR any required question is unanswered, which is the persistent
/// "choose your industry" prompt for the two accounts with an empty `industry_slug`.
pub async fn onboarding_status(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> Result<impl IntoResponse, AppError> {
    let aid = aid_of(&claims)?;
    let (form_id, _version) = current_form(&state).await?;
    let questions = question_payload(&state, form_id, true).await?;
    let answers = stored_answers(&state, aid).await?;
    let industry: Option<String> =
        sqlx::query_scalar("SELECT industry_slug FROM accounts WHERE id = $1")
            .bind(aid)
            .fetch_optional(&state.db)
            .await?
            .flatten();

    let has_industry = industry.is_some();
    let mut required_missing: Vec<String> = Vec::new();
    for q in &questions {
        let required = q.get("required").and_then(|v| v.as_bool()).unwrap_or(false);
        if !required {
            continue;
        }
        let key = q.get("key").and_then(|v| v.as_str()).unwrap_or_default();
        let maps_to = q
            .get("maps_to")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        // The industry question is satisfied by the account's own column, not by an
        // answer row — identified by maps_to, not a hardcoded key, so an admin can
        // rename the question without breaking the prompt.
        if maps_to == "industry_slug" {
            if !has_industry {
                required_missing.push(key.to_string());
            }
            continue;
        }
        let answered = answers
            .get(key)
            .map(|v| !is_empty_value(v))
            .unwrap_or(false);
        if !answered {
            required_missing.push(key.to_string());
        }
    }

    Ok(Json(json!({
        "needs_onboarding": !has_industry || !required_missing.is_empty(),
        "has_industry": has_industry,
        "required_missing": required_missing,
    })))
}

#[derive(Deserialize)]
pub struct SubmitAnswersRequest {
    pub answers: serde_json::Map<String, Value>,
}

/// POST /api/v1/onboarding/answers — save the wizard's answers.
///
/// Upserts every provided answer (keyed by `(aid, question_key)`, stamped with the form
/// version) — never rewriting a key that was not sent, so a later form change never
/// alters an existing account's stored answers. When the `industry` answer is present it
/// applies that industry (dashboard + templates) via the shared writer.
pub async fn submit_answers(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<SubmitAnswersRequest>,
) -> Result<impl IntoResponse, AppError> {
    let aid = aid_of(&claims)?;
    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;
    let (form_id, version) = current_form(&state).await?;
    let questions = question_payload(&state, form_id, true).await?;

    // Question key → (label, maps_to, type, required).
    let mut by_key: std::collections::HashMap<String, (String, Option<String>, String, bool)> =
        std::collections::HashMap::new();
    for q in &questions {
        let key = q
            .get("key")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let label = q
            .get("label")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let maps_to = q
            .get("maps_to")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let type_ = q
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("text")
            .to_string();
        let required = q.get("required").and_then(|v| v.as_bool()).unwrap_or(false);
        by_key.insert(key, (label, maps_to, type_, required));
    }

    let mut applied_industry: Option<String> = None;
    let mut business_name: Option<String> = None;
    let mut business_profile = serde_json::Map::new();

    for (key, value) in &req.answers {
        let Some((label, maps_to, type_, _required)) = by_key.get(key) else {
            continue; // an answer for a question that no longer exists is ignored, not stored
        };
        // Light format validation for `url` questions.
        if type_ == "url" {
            if let Some(s) = value.as_str() {
                if !s.trim().is_empty() && !s.contains("://") {
                    return Err(AppError::Validation(format!(
                        "`{}` must be a valid URL (include http:// or https://)",
                        key
                    )));
                }
            }
        }

        sqlx::query(
            "INSERT INTO onboarding_answers (id, tenant_id, question_key, question_label, value, form_version)
             VALUES ($1, $2, $3, $4, $5, $6)
             ON CONFLICT (tenant_id, question_key)
             DO UPDATE SET value = EXCLUDED.value, question_label = EXCLUDED.question_label,
                           form_version = EXCLUDED.form_version, updated_at = NOW()",
        )
        .bind(Uuid::new_v4())
        .bind(aid)
        .bind(key)
        .bind(label)
        .bind(value)
        .bind(version)
        .execute(&state.db)
        .await
        .map_err(|e| {
            eprintln!("onboarding answer insert failed for {key}: {e}");
            e
        })?;

        // Collect the mergeable facts.
        match maps_to.as_deref() {
            Some("industry_slug") => {
                if let Some(slug) = value.as_str() {
                    if !slug.trim().is_empty() {
                        applied_industry = Some(slug.to_string());
                    }
                }
            }
            Some("business.name") => {
                if let Some(s) = value.as_str() {
                    if !s.trim().is_empty() {
                        business_name = Some(s.trim().to_string());
                        business_profile.insert("name".to_string(), json!(s.trim()));
                    }
                }
            }
            Some("business.website") => {
                business_profile.insert("website".to_string(), value.clone());
            }
            Some("business.hours") => {
                business_profile.insert("hours".to_string(), value.clone());
            }
            Some("business.booking_link") => {
                business_profile.insert("booking_link".to_string(), value.clone());
            }
            Some("business.tone") => {
                business_profile.insert("tone".to_string(), value.clone());
            }
            _ => {}
        }
    }

    // Apply the industry (seeds dashboard + widgets + templates link + primary).
    if let Some(slug) = &applied_industry {
        apply_industry(&state, aid, slug, true).await?;
    }

    // Merge the business profile into the account.
    if !business_profile.is_empty() {
        sqlx::query(
            "UPDATE accounts SET settings = settings || jsonb_build_object('business_profile', $2::jsonb), updated_at = NOW() WHERE id = $1",
        )
        .bind(aid)
        .bind(Value::Object(business_profile.clone()))
        .execute(&state.db)
        .await?;
    }
    if let Some(name) = &business_name {
        sqlx::query("UPDATE accounts SET name = $1, updated_at = NOW() WHERE id = $2")
            .bind(name)
            .bind(aid)
            .execute(&state.db)
            .await?;
        sqlx::query("UPDATE users SET company = $1, updated_at = NOW() WHERE id = $2")
            .bind(name)
            .bind(user_id)
            .execute(&state.db)
            .await?;
    }

    // Recompute completion against the merged state.
    let answers = stored_answers(&state, aid).await?;
    let industry: Option<String> =
        sqlx::query_scalar("SELECT industry_slug FROM accounts WHERE id = $1")
            .bind(aid)
            .fetch_optional(&state.db)
            .await?
            .flatten();
    let has_industry = industry.is_some();
    let mut required_missing: Vec<String> = Vec::new();
    for q in &questions {
        let required = q.get("required").and_then(|v| v.as_bool()).unwrap_or(false);
        if !required {
            continue;
        }
        let key = q.get("key").and_then(|v| v.as_str()).unwrap_or_default();
        let maps_to = q
            .get("maps_to")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if maps_to == "industry_slug" {
            if !has_industry {
                required_missing.push(key.to_string());
            }
        } else if !answers
            .get(key)
            .map(|v| !is_empty_value(v))
            .unwrap_or(false)
        {
            required_missing.push(key.to_string());
        }
    }

    Ok(Json(json!({
        "status": "saved",
        "applied_industry": applied_industry,
        "completed": required_missing.is_empty(),
        "required_missing": required_missing,
    })))
}

// ── Admin: form + question CRUD (require_admin) ──────────────────────────────────────

/// GET /api/v1/admin/onboarding — the draft form + questions for the admin editor.
pub async fn admin_get_form(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    let (form_id, version) = current_form(&state).await?;
    let row: Option<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT name, status, published_at::text FROM onboarding_forms WHERE id = $1",
    )
    .bind(form_id)
    .fetch_optional(&state.db)
    .await?;
    let questions = question_payload(&state, form_id, false).await?;
    let (name, status, published_at) =
        row.unwrap_or_else(|| ("Customer onboarding".to_string(), "draft".to_string(), None));
    Ok(Json(json!({
        "form": { "id": form_id, "name": name, "version": version, "status": status, "published_at": published_at },
        "questions": questions,
    })))
}

#[derive(Deserialize)]
pub struct UpsertQuestionRequest {
    pub key: Option<String>,
    pub label: Option<String>,
    pub help_text: Option<String>,
    #[serde(rename = "type")]
    pub type_: Option<String>,
    pub options: Option<Value>,
    pub required: Option<bool>,
    pub sort_order: Option<i32>,
    pub validation: Option<Value>,
    pub conditional: Option<Value>,
    pub maps_to: Option<String>,
    pub is_active: Option<bool>,
}

fn valid_type(t: &str) -> bool {
    QUESTION_TYPES.contains(&t)
}

/// POST /api/v1/admin/onboarding/questions — create a question.
pub async fn admin_create_question(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<UpsertQuestionRequest>,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    let (form_id, _version) = current_form(&state).await?;
    let key = req
        .key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::Validation("key is required".to_string()))?;
    let label = req
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::Validation("label is required".to_string()))?;
    let type_ = req.type_.clone().unwrap_or_else(|| "text".to_string());
    if !valid_type(&type_) {
        return Err(AppError::Validation(format!("unknown type `{type_}`")));
    }
    let next_order: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(sort_order), 0) + 1 FROM onboarding_questions WHERE form_id = $1",
    )
    .bind(form_id)
    .fetch_one(&state.db)
    .await?;

    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO onboarding_questions
            (id, form_id, key, label, help_text, type, options, required, sort_order, validation, conditional, maps_to, is_active)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)",
    )
    .bind(id)
    .bind(form_id)
    .bind(key)
    .bind(label)
    .bind(req.help_text.as_deref())
    .bind(&type_)
    .bind(req.options.clone().unwrap_or_else(|| json!([])))
    .bind(req.required.unwrap_or(false))
    .bind(req.sort_order.unwrap_or(next_order))
    .bind(req.validation.clone())
    .bind(req.conditional.clone())
    .bind(req.maps_to.as_deref())
    .bind(req.is_active.unwrap_or(true))
    .execute(&state.db)
    .await
    .map_err(|e| match e {
        sqlx::Error::Database(db) if db.is_unique_violation() => {
            AppError::Conflict(format!("a question with key `{key}` already exists"))
        }
        other => AppError::Database(other),
    })?;

    Ok(Json(json!({ "id": id, "status": "created" })))
}

/// PUT /api/v1/admin/onboarding/questions/{id} — update a question.
pub async fn admin_update_question(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<UpsertQuestionRequest>,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    let (form_id, _version) = current_form(&state).await?;
    let existing: Option<(Uuid,)> =
        sqlx::query_as("SELECT id FROM onboarding_questions WHERE id = $1 AND form_id = $2")
            .bind(id)
            .bind(form_id)
            .fetch_optional(&state.db)
            .await?;
    if existing.is_none() {
        return Err(AppError::NotFound("question not found".to_string()));
    }
    if let Some(t) = req.type_.as_deref() {
        if !valid_type(t) {
            return Err(AppError::Validation(format!("unknown type `{t}`")));
        }
    }

    sqlx::query(
        "UPDATE onboarding_questions SET
            key = COALESCE($3, key),
            label = COALESCE($4, label),
            help_text = COALESCE($5, help_text),
            type = COALESCE($6, type),
            options = COALESCE($7, options),
            required = COALESCE($8, required),
            sort_order = COALESCE($9, sort_order),
            validation = COALESCE($10, validation),
            conditional = COALESCE($11, conditional),
            maps_to = COALESCE($12, maps_to),
            is_active = COALESCE($13, is_active),
            updated_at = NOW()
         WHERE id = $1 AND form_id = $2",
    )
    .bind(id)
    .bind(form_id)
    .bind(req.key.as_deref())
    .bind(req.label.as_deref())
    .bind(req.help_text.as_deref())
    .bind(req.type_.as_deref())
    .bind(req.options.as_ref())
    .bind(req.required)
    .bind(req.sort_order)
    .bind(req.validation.as_ref())
    .bind(req.conditional.as_ref())
    .bind(req.maps_to.as_deref())
    .bind(req.is_active)
    .execute(&state.db)
    .await?;

    Ok(Json(json!({ "id": id, "status": "updated" })))
}

/// DELETE /api/v1/admin/onboarding/questions/{id} — remove a question.
pub async fn admin_delete_question(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    let (form_id, _version) = current_form(&state).await?;
    let res = sqlx::query("DELETE FROM onboarding_questions WHERE id = $1 AND form_id = $2")
        .bind(id)
        .bind(form_id)
        .execute(&state.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("question not found".to_string()));
    }
    Ok(Json(json!({ "status": "deleted" })))
}

#[derive(Deserialize)]
pub struct ReorderRequest {
    pub order: Vec<String>,
}

/// POST /api/v1/admin/onboarding/reorder — set sort_order from an ordered key list.
pub async fn admin_reorder_questions(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<ReorderRequest>,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    let (form_id, _version) = current_form(&state).await?;
    for (idx, key) in req.order.iter().enumerate() {
        sqlx::query("UPDATE onboarding_questions SET sort_order = $1, updated_at = NOW() WHERE form_id = $2 AND key = $3")
            .bind(idx as i32 + 1)
            .bind(form_id)
            .bind(key)
            .execute(&state.db)
            .await?;
    }
    Ok(Json(
        json!({ "status": "reordered", "count": req.order.len() }),
    ))
}

/// POST /api/v1/admin/onboarding/publish — explicit publish: bump the version and stamp it.
pub async fn admin_publish_form(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    let (form_id, version) = current_form(&state).await?;
    let new_version = version + 1;
    sqlx::query("UPDATE onboarding_forms SET version = $2, status = 'published', published_at = NOW(), updated_at = NOW() WHERE id = $1")
        .bind(form_id)
        .bind(new_version)
        .execute(&state.db)
        .await?;
    Ok(Json(
        json!({ "status": "published", "version": new_version }),
    ))
}

/// GET /api/v1/admin/onboarding/answers — read answers (one account via ?account=, or all).
pub async fn admin_get_answers(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Query(q): Query<Value>,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    let rows: Vec<(Uuid, String, String, Value, i32, String)> = match q.get("account").and_then(|v| v.as_str()) {
        Some(aid_str) => {
            let aid = Uuid::parse_str(aid_str)
                .map_err(|_| AppError::Validation("account is not a uuid".to_string()))?;
            sqlx::query_as(
                "SELECT a.tenant_id, a.question_key, a.question_label, a.value, a.form_version, a.answered_at::text
                 FROM onboarding_answers a
                 WHERE a.tenant_id = $1
                 ORDER BY a.question_key",
            )
            .bind(aid)
            .fetch_all(&state.db)
            .await?
        }
        None => {
            sqlx::query_as(
                "SELECT a.tenant_id, a.question_key, a.question_label, a.value, a.form_version, a.answered_at::text
                 FROM onboarding_answers a
                 ORDER BY a.tenant_id, a.question_key",
            )
            .fetch_all(&state.db)
            .await?
        }
    };

    let items: Vec<Value> = rows
        .into_iter()
        .map(|(aid, key, label, value, ver, at)| {
            json!({ "aid": aid, "question_key": key, "question_label": label, "value": value, "form_version": ver, "answered_at": at })
        })
        .collect();
    Ok(Json(json!({ "answers": items, "count": items.len() })))
}
