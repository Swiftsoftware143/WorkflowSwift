//! Leads handler — workflow inputs. Tenant-scoped real CRUD (lead captured -> workflow runs on it).
use crate::auth::models::Claims;
use crate::error::{ApiResult, AppError};
use crate::handlers::coreswift_external::{spawn_lead_push, CapturedLead};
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
pub struct Lead {
    pub id: Uuid,
    #[sqlx(rename = "tenant_id")]
    pub aid: Uuid,
    pub name: String,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub company: Option<String>,
    pub status: Option<String>,
    pub source: Option<String>,
    pub surface_id: Option<Uuid>,
    pub workflow_id: Option<Uuid>,
    pub notes: Option<String>,
    pub custom_fields: serde_json::Value,
    // What happened to this lead's CoreSwift delivery (migration 137). The customer opens the lead,
    // not the app log, so the outcome and the hub's own refusal sentence travel with the row and are
    // shown in the console's CoreSwift column (kanban t_26a98918). NULL = never attempted (sync off,
    // or the lead predates it); 'pushed' / 'failed' / 'skipped' otherwise.
    pub coreswift_sync_status: Option<String>,
    pub coreswift_sync_detail: Option<String>,
    pub coreswift_synced_at: Option<chrono::DateTime<chrono::Utc>>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}
#[derive(Deserialize)]
pub struct ListQuery {
    pub status: Option<String>,
    pub surface_id: Option<Uuid>,
    #[serde(default)]
    pub page: i64,
    #[serde(default)]
    pub per_page: i64,
}
#[derive(Deserialize)]
pub struct CreateInput {
    pub name: String,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub company: Option<String>,
    pub status: Option<String>,
    pub source: Option<String>,
    pub surface_id: Option<Uuid>,
    pub workflow_id: Option<Uuid>,
    pub notes: Option<String>,
    pub custom_fields: Option<serde_json::Value>,
}
#[derive(Deserialize)]
pub struct UpdateInput {
    pub name: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub company: Option<String>,
    pub status: Option<String>,
    pub source: Option<String>,
    pub surface_id: Option<Uuid>,
    pub workflow_id: Option<Uuid>,
    pub notes: Option<String>,
    pub custom_fields: Option<serde_json::Value>,
}

// Gate rule 5d / class 14 (kanban t_15a04e9d): the statement must be a COMPLETE compile-time
// literal, visible at the site. A `const` ident cannot be joined by `concat!`, but a `macro_rules!`
// that expands to a literal can — so the select list stays written ONCE here and every statement is
// still one literal at compile time.
macro_rules! cols {
    () => {
        "SELECT id, tenant_id, name, email, phone, company, status, source, surface_id, workflow_id, notes, custom_fields, coreswift_sync_status, coreswift_sync_detail, coreswift_synced_at, created_at, updated_at FROM leads"
    };
}

const BY_ID: &str = concat!(cols!(), " WHERE id = $1");
const BY_ID_AID: &str = concat!(cols!(), " WHERE id = $1 AND tenant_id = $2");
const UPD: &str = "UPDATE leads SET name=COALESCE($2,name), email=COALESCE($3,email), phone=COALESCE($4,phone), company=COALESCE($5,company), status=COALESCE($6,status), source=COALESCE($7,source), surface_id=COALESCE($8,surface_id), workflow_id=COALESCE($9,workflow_id), notes=COALESCE($10,notes), custom_fields=COALESCE($11,custom_fields), updated_at=NOW() WHERE id=$1 AND tenant_id=$12";

/// `custom_fields` must be a JSON object of answers (or absent/null). An array, string or number is
/// refused at the door: silently storing one would break the `field:<key>` mapping that reads object
/// keys, and a caller that sent one meant to send an object.
fn validate_custom_fields(v: &Option<serde_json::Value>) -> Result<(), AppError> {
    match v {
        None | Some(serde_json::Value::Null) | Some(serde_json::Value::Object(_)) => Ok(()),
        Some(_) => Err(AppError::BadRequest(
            "custom_fields must be a JSON object of answers".into(),
        )),
    }
}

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
    let rows = if query.status.is_some() && query.surface_id.is_some() {
        sqlx::query_as::<_, Lead>("SELECT * FROM leads WHERE tenant_id=$1 AND status=$2 AND surface_id=$3 ORDER BY created_at DESC LIMIT $4 OFFSET $5").bind(aid).bind(&query.status).bind(query.surface_id).bind(limit).bind(offset).fetch_all(&state.db).await?
    } else if query.status.is_some() {
        sqlx::query_as::<_, Lead>("SELECT * FROM leads WHERE tenant_id=$1 AND status=$2 ORDER BY created_at DESC LIMIT $3 OFFSET $4").bind(aid).bind(&query.status).bind(limit).bind(offset).fetch_all(&state.db).await?
    } else if query.surface_id.is_some() {
        sqlx::query_as::<_, Lead>("SELECT * FROM leads WHERE tenant_id=$1 AND surface_id=$2 ORDER BY created_at DESC LIMIT $3 OFFSET $4").bind(aid).bind(query.surface_id).bind(limit).bind(offset).fetch_all(&state.db).await?
    } else {
        sqlx::query_as::<_, Lead>(
            "SELECT * FROM leads WHERE tenant_id=$1 ORDER BY created_at DESC LIMIT $2 OFFSET $3",
        )
        .bind(aid)
        .bind(limit)
        .bind(offset)
        .fetch_all(&state.db)
        .await?
    };
    Ok(Json(json!({"leads": rows, "count": rows.len()})))
}
pub async fn create(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(b): Json<CreateInput>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    // Lead-capture input contract v1 (fleet constant): the five standard fields are validated
    // server-side with the fleet sentences, and stored normalised (trim → collapse whitespace →
    // strip control; email lower-cased; phone kept as +digits). A bad value is a 422, never a 500,
    // never a silent save.
    let name = crate::lead_input::validate_name(&b.name).map_err(AppError::Validation)?;
    let email = match b.email.as_deref() {
        Some(e) if !e.trim().is_empty() => {
            Some(crate::lead_input::validate_email(e).map_err(AppError::Validation)?)
        }
        _ => None,
    };
    let phone = match b.phone.as_deref() {
        Some(p) if !p.trim().is_empty() => {
            Some(crate::lead_input::validate_phone(p).map_err(AppError::Validation)?)
        }
        _ => None,
    };
    let company = match b.company.as_deref() {
        Some(c) if !c.trim().is_empty() => {
            Some(crate::lead_input::validate_business_name(c).map_err(AppError::Validation)?)
        }
        _ => None,
    };
    validate_custom_fields(&b.custom_fields)?;
    let id = Uuid::new_v4();
    let custom_fields = b
        .custom_fields
        .clone()
        .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));
    sqlx::query("INSERT INTO leads (id, tenant_id, name, email, phone, company, status, source, surface_id, workflow_id, notes, custom_fields) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)")
        .bind(id).bind(aid).bind(&name).bind(&email).bind(&phone).bind(&company)
        .bind(&b.status).bind(&b.source).bind(b.surface_id).bind(b.workflow_id).bind(&b.notes)
        .bind(&custom_fields)
        .execute(&state.db).await?;
    let row = sqlx::query_as::<_, Lead>(BY_ID)
        .bind(id)
        .fetch_one(&state.db)
        .await?;

    // INBOUND CORE SWIFT PUSH (fleet standard R2, kanban t_4b20c221): a captured lead belongs in
    // the hub. Gated by the account's `coreswift_sync` switch (OFF/absent = stays local), uses the
    // account's own BYOK key, and is fire-and-forget so a missing/slow/broken hub never fails the
    // capture. The outcome is recorded on the lead; a failure is queued for the retry worker.
    let lead_for_push = CapturedLead::from_name(
        &name,
        email.clone(),
        phone.clone(),
        company.clone(),
        b.source.clone(),
    )
    .with_custom_fields(b.custom_fields.clone());
    spawn_lead_push(
        state.clone(),
        aid,
        id,
        lead_for_push,
        b.workflow_id,
        b.surface_id,
        b.status.clone(),
    );

    Ok((StatusCode::CREATED, Json(json!({"lead": row}))))
}
pub async fn get(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let row = sqlx::query_as::<_, Lead>(BY_ID_AID)
        .bind(id)
        .bind(aid)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("Lead not found".into()))?;
    Ok(Json(json!({"lead": row})))
}
pub async fn update(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(b): Json<UpdateInput>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let c = sqlx::query_as::<_, Lead>(BY_ID_AID)
        .bind(id)
        .bind(aid)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("Lead not found".into()))?;
    // Only the address the REQUEST carries is judged — the fleet reference (FunnelSwift
    // lead_handler.rs:592) does the same. Re-checking the row's existing value would make an
    // unrelated edit (notes, status) fail on a lead captured before this guard existed, while
    // changing nothing about what the UPDATE stores: the address is COALESCE'd from the row.
    // Lead-capture contract v1: phone, name and company now get the same 422 refusal the email
    // already had — a letter in the phone box, an over-long name, or a 201-char company is a
    // bad value, never a silent save.
    if let Some(email) = b.email.as_deref() {
        if !email.trim().is_empty() {
            crate::lead_input::validate_email(email).map_err(AppError::Validation)?;
        }
    }
    if let Some(phone) = b.phone.as_deref() {
        if !phone.trim().is_empty() {
            crate::lead_input::validate_phone(phone).map_err(AppError::Validation)?;
        }
    }
    if let Some(name) = b.name.as_deref() {
        crate::lead_input::validate_name(name).map_err(AppError::Validation)?;
    }
    if let Some(company) = b.company.as_deref() {
        crate::lead_input::validate_business_name(company).map_err(AppError::Validation)?;
    }
    validate_custom_fields(&b.custom_fields)?;
    sqlx::query(UPD)
        .bind(id)
        .bind(b.name.as_ref().unwrap_or(&c.name))
        .bind(b.email.as_ref().or(c.email.as_ref()))
        .bind(b.phone.as_ref().or(c.phone.as_ref()))
        .bind(b.company.as_ref().or(c.company.as_ref()))
        .bind(b.status.as_ref().or(c.status.as_ref()))
        .bind(b.source.as_ref().or(c.source.as_ref()))
        .bind(b.surface_id.or(c.surface_id))
        .bind(b.workflow_id.or(c.workflow_id))
        .bind(b.notes.as_ref().or(c.notes.as_ref()))
        .bind(b.custom_fields.as_ref())
        .bind(aid)
        .execute(&state.db)
        .await?;
    let row = sqlx::query_as::<_, Lead>(BY_ID)
        .bind(id)
        .fetch_one(&state.db)
        .await?;
    Ok(Json(json!({"lead": row})))
}
pub async fn delete(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let r = sqlx::query("DELETE FROM leads WHERE id=$1 AND tenant_id=$2")
        .bind(id)
        .bind(aid)
        .execute(&state.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound("Lead not found".into()));
    }
    Ok(Json(json!({"deleted": true})))
}
