//! Canonical CoreSwift spoke endpoints (fleet standard, same paths in every app):
//!
//!     GET  /api/v1/integrations/coreswift/status -> {"connected": bool, "base_url": "..."}
//!     GET  /api/v1/integrations/coreswift/lists  -> proxy hub GET  /api/external/lists
//!     POST /api/v1/integrations/coreswift/push   -> proxy hub POST /api/external/contacts
//!
//! These delegate to `handlers::coreswift_external` — the same module the automatic
//! capture-time push uses — so there is exactly ONE CoreSwift code path in this crate,
//! not a second "manual push" implementation that can drift from the capture path.

use axum::{extract::State, response::IntoResponse, Extension, Json};
use serde_json::{json, Value};
use sqlx::Row;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::error::{ApiResult, AppError};
use crate::handlers::coreswift_external::{
    get_coreswift_connection, hub_get_contact_fields, hub_get_lists, hub_get_whoami, hub_probe,
    load_sync_settings, push_lead_to_coreswift_detailed, sync_settings_from_value,
    write_sync_settings, CapturedLead,
};
use crate::state::AppState;

fn account_id(claims: &Claims) -> ApiResult<Uuid> {
    Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)
}

/// GET /api/v1/integrations/coreswift/status
pub async fn coreswift_status(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let aid = account_id(&claims)?;
    let conn = get_coreswift_connection(&state, aid).await;

    // The account's OWN switch, so the Integration Center can render the real state instead of
    // guessing (kanban t_4b20c221). `enabled` is what every capture door honours.
    let sync = load_sync_settings(&state, aid).await;
    // `mapping` is returned too, so the console can re-render the rules that were saved instead of
    // making the customer re-type them on every visit (Zapier-style field mapping).
    let sync_json = json!({
        "enabled": sync.enabled,
        "list_id": sync.list_id,
        "tags": sync.tags,
        "mapping": sync
            .mapping
            .iter()
            .map(|m| json!({"from": m.from, "to": m.to}))
            .collect::<Vec<_>>(),
    });

    match conn {
        Some((_key, base_url)) => Ok(Json(json!({
            "provider": "coreswift",
            "connected": true,
            "base_url": base_url,
            "sync": sync_json,
        }))),
        None => Ok(Json(json!({
            "provider": "coreswift",
            "connected": false,
            "base_url": serde_json::Value::Null,
            "sync": sync_json,
        }))),
    }
}

/// PUT /api/v1/integrations/coreswift/sync — THE write door for the lead-sync switch.
///
/// The document lives in `accounts.settings` under `coreswift_sync`, validated and NORMALISED here
/// and written through the same `coreswift_external::write_sync_settings` helper the reader shares,
/// so the writer and every capture door cannot disagree about what was stored. `enabled: true` with
/// no resolvable hub credential is REFUSED in words: an "on" switch with no key turns every capture
/// into a silent `skipped`, which reads to the customer as "the sync is broken".
pub async fn coreswift_sync_put(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<Value>,
) -> ApiResult<impl IntoResponse> {
    let aid = account_id(&claims)?;
    let Some(obj) = body.as_object() else {
        return Err(AppError::BadRequest(
            "coreswift_sync must be an object such as {\"enabled\": true, \"list_id\": \"<hub list id>\", \"tags\": [\"vip\"]}"
                .into(),
        ));
    };
    let enabled = obj
        .get("enabled")
        .and_then(|v| v.as_bool())
        .ok_or_else(|| {
            AppError::BadRequest("coreswift_sync: `enabled` must be true or false".into())
        })?;
    // A list id the hub cannot parse is refused rather than dropped: silently storing a bad id would
    // put every future lead OUTSIDE the list the workspace chose. An EMPTY string is not a bad id —
    // the console's "No list — into the CRM only" option submits exactly "", so "" means NONE. This
    // arm lives once, in `coreswift_external::parse_list_id`.
    let list_id = crate::handlers::coreswift_external::parse_list_id(obj.get("list_id"))
        .map_err(AppError::BadRequest)?;
    let tags_raw = match obj.get("tags") {
        None | Some(Value::Null) => json!([]),
        Some(v) if v.is_array() => v.clone(),
        Some(_) => {
            return Err(AppError::BadRequest(
                "coreswift_sync: `tags` must be a list of tag names".into(),
            ))
        }
    };
    // Zapier-style field mapping. The normaliser below owns the per-rule rules (max 30, 80 chars
    // per side, duplicates collapsed, unknown sources dropped); this arm only refuses a value that
    // is not a list at all, so a typo is answered in words instead of silently dropped.
    let mapping_raw = match obj.get("mapping") {
        None | Some(Value::Null) => json!([]),
        Some(v) if v.is_array() => v.clone(),
        Some(_) => {
            return Err(AppError::BadRequest(
                "coreswift_sync: `mapping` must be a list of {\"from\": \"...\", \"to\": \"...\"} rules"
                    .into(),
            ))
        }
    };

    if enabled {
        let conn = get_coreswift_connection(&state, aid).await;
        if conn.is_none() {
            return Err(AppError::BadRequest(
                "Connect CoreSwift first: store your CoreSwift API key on the Integration Center, \
                 then switch lead sync on. Without a key there is nothing to push into and no \
                 capture could reach your CRM."
                    .into(),
            ));
        }
    }

    // Normalise through the SAME reader the capture doors use, so the writer and the reader cannot
    // disagree about what was stored.
    let normalised = sync_settings_from_value(&json!({
        "enabled": enabled,
        "list_id": list_id,
        "tags": tags_raw,
        "mapping": mapping_raw,
    }));
    let mapping_json: Vec<Value> = normalised
        .mapping
        .iter()
        .map(|m| json!({"from": m.from, "to": m.to}))
        .collect();
    let stored = json!({
        "enabled": normalised.enabled,
        "list_id": normalised.list_id,
        "tags": normalised.tags,
        "mapping": &mapping_json,
    });
    write_sync_settings(&state, aid, &stored).await?;

    tracing::info!(%aid, enabled = normalised.enabled, mappings = normalised.mapping.len(),
                   "coreswift lead-sync switch written");
    Ok(Json(json!({
        "message": "Lead sync updated",
        "sync": {
            "enabled": normalised.enabled,
            "list_id": normalised.list_id,
            "tags": normalised.tags,
            "mapping": mapping_json,
        },
    })))
}

/// GET /api/v1/integrations/coreswift/lists — proxy the hub's list picker.
pub async fn coreswift_lists(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let aid = account_id(&claims)?;
    match hub_get_lists(&state, aid).await {
        Ok(body) => Ok((axum::http::StatusCode::OK, Json(body))),
        // 424 when CoreSwift was reached and refused (or could not be reached) — carrying the
        // hub's own sentence — and 400 only when the local setup is what is missing.
        Err(e) if e.upstream => Err(AppError::UpstreamRefused(e.reason)),
        Err(e) => Err(AppError::BadRequest(e.reason)),
    }
}

/// GET /api/v1/integrations/coreswift/fields — proxy the hub's live contact field catalogue.
///
/// This is the right-hand column of the two-column field mapper (kanban t_addbe2d6): the
/// destination's real, key-scoped fields (`{fields:[{key,label,type,custom}], total}`), never a
/// hardcoded list. A disconnected account is answered 400 with the refusal sentence; a hub that
/// was reached and refused is 424 with the hub's own words — never a bare 500.
pub async fn coreswift_fields(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let aid = account_id(&claims)?;
    match hub_get_contact_fields(&state, aid).await {
        Ok(body) => Ok((axum::http::StatusCode::OK, Json(body))),
        Err(e) if e.upstream => Err(AppError::UpstreamRefused(e.reason)),
        Err(e) => Err(AppError::BadRequest(e.reason)),
    }
}

/// GET /api/v1/integrations/coreswift/whoami — proxy the hub's workspace identity.
///
/// The mapper's header reads "Connected to <workspace>" from this (`{name, slug, ...}`), so a
/// connected account sees a human name rather than a bare URL.
pub async fn coreswift_whoami(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let aid = account_id(&claims)?;
    match hub_get_whoami(&state, aid).await {
        Ok(body) => Ok((axum::http::StatusCode::OK, Json(body))),
        Err(e) if e.upstream => Err(AppError::UpstreamRefused(e.reason)),
        Err(e) => Err(AppError::BadRequest(e.reason)),
    }
}

/// POST /api/v1/integrations/coreswift/push — THE manual fallback for the inbound path.
///
/// Body may carry the lead inline (`name`/`first_name`/`email`/`phone`/`company`); when it
/// does not, the account's most recently captured lead is pushed. Same helper either way.
pub async fn coreswift_push(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    let aid = account_id(&claims)?;

    let str_field = |k: &str| -> Option<String> {
        body.get(k)
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };

    let list_id = str_field("list_id");
    let tags: Vec<String> = body
        .get("tags")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let fields = body.get("fields").cloned().unwrap_or(json!({}));

    let lead = if body.get("email").is_some()
        || body.get("name").is_some()
        || body.get("first_name").is_some()
        || body.get("phone").is_some()
    {
        CapturedLead::from_parts(
            str_field("first_name"),
            str_field("last_name"),
            str_field("email"),
            str_field("phone"),
            str_field("company"),
            str_field("source"),
        )
    } else {
        // Manual fallback with no body: push the latest captured lead for this account.
        let row = sqlx::query(
            "SELECT name, email, phone, company, source FROM leads WHERE tenant_id = $1 ORDER BY created_at DESC LIMIT 1",
        )
        .bind(aid)
        .fetch_optional(&state.db)
        .await?;

        let row = row.ok_or_else(|| {
            AppError::BadRequest("No captured lead to push — capture a lead first".into())
        })?;

        CapturedLead::from_name(
            &row.try_get::<String, _>("name").unwrap_or_default(),
            row.try_get::<Option<String>, _>("email").unwrap_or(None),
            row.try_get::<Option<String>, _>("phone").unwrap_or(None),
            row.try_get::<Option<String>, _>("company").unwrap_or(None),
            row.try_get::<Option<String>, _>("source").unwrap_or(None),
        )
    };

    // The hub's OWN reason reaches the operator. The shared helper used to return a bare `bool`,
    // so a rejected key was reported as a generic "push failed or account not connected" while
    // CoreSwift's 401 sentence sat in the log. Now: 424 when CoreSwift refused or was
    // unreachable, 400 when the local setup is the problem.
    push_lead_to_coreswift_detailed(
        &state,
        aid,
        &lead,
        list_id,
        &tags,
        fields,
        "manual /integrations/coreswift/push",
    )
    .await
    .map_err(|e| {
        if e.upstream {
            AppError::UpstreamRefused(e.reason)
        } else {
            AppError::BadRequest(e.reason)
        }
    })?;

    Ok(Json(json!({
        "status": "pushed",
        "provider": "coreswift",
        "contact": {
            "name": lead.full_name,
            "email": lead.email,
            "phone": lead.phone,
            "company": lead.company,
        },
    })))
}

/// POST /api/v1/provider-keys/:provider/test — live probe of a stored key.
/// CoreSwift is probed against the hub's `/api/external/lists`.
pub async fn test_provider_key(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    axum::extract::Path(provider): axum::extract::Path<String>,
) -> ApiResult<impl IntoResponse> {
    let aid = account_id(&claims)?;

    if provider != "coreswift" {
        return Ok(Json(json!({
            "provider": provider,
            "ok": serde_json::Value::Null,
            "message": "No live connection test available for this provider yet",
        })));
    }

    match hub_probe(&state, aid).await {
        Ok((code, body)) => Ok(Json(json!({
            "provider": "coreswift",
            "ok": code == 200,
            "status": code,
            "message": if code == 200 {
                "CoreSwift reachable — key accepted".to_string()
            } else {
                format!("CoreSwift returned {code}: {body}")
            },
        }))),
        Err(e) => Ok(Json(json!({
            "provider": "coreswift",
            "ok": false,
            "message": e,
        }))),
    }
}
