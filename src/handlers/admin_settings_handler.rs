use axum::{
    extract::{Json, Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    Extension,
};
use serde_json::json;
use sqlx::Row;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::error::{ApiResult, AppError};
use crate::features as plan_limits;
use crate::security::email_addr;
use crate::AppState;

/// Collect the canonical per-plan limit / flag values out of an admin plan payload.
/// They may arrive at the top level (`{"max_workflows": 1}`) or inside `features`
/// (`{"features": {"max_workflows": 1}}`); both are normalised into one map so the
/// stored `features` JSONB is the single source of truth the API enforces.
fn collect_plan_limits(req: &serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
    let mut out = serde_json::Map::new();
    if let Some(obj) = req.as_object() {
        for (k, v) in obj {
            if k == "features" {
                continue;
            }
            // `credits_monthly` is read by the SIGNUP with a hard cast
            // (`(features->>'credits_monthly')::integer`, src/auth/signup.rs), so an empty box must
            // never reach the JSONB: `''` would raise inside the signup transaction and fail every
            // signup on that tier. A whole number is stored as a JSON NUMBER; blank/absent leaves
            // the key exactly as it was, which is what "this tier grants no credits" means.
            if k == "credits_monthly" {
                let n = v
                    .as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()));
                if let Some(n) = n {
                    if n >= 0 {
                        out.insert(k.clone(), serde_json::json!(n));
                    }
                }
                continue;
            }
            if plan_limits::NUMERIC_LIMIT_KEYS.contains(&k.as_str())
                || plan_limits::BOOLEAN_FLAG_KEYS.contains(&k.as_str())
                || matches!(k.as_str(), "can_deploy_n8n" | "has_api_access")
            {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    if let Some(feats) = req.get("features").and_then(|v| v.as_object()) {
        for (k, v) in feats {
            out.insert(k.clone(), v.clone());
        }
    }
    out
}

/// Top-level numeric limit from a normalised limit map.
fn limit_i32(map: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<i32> {
    map.get(key).and_then(|v| {
        v.as_i64()
            .map(|n| n as i32)
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i32>().ok()))
    })
}

/// Top-level boolean flag from a normalised limit map.
fn flag_bool(map: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<bool> {
    map.get(key).and_then(|v| {
        v.as_bool().or_else(|| {
            v.as_str().map(|s| {
                matches!(
                    s.trim().to_ascii_lowercase().as_str(),
                    "true" | "yes" | "on" | "1" | "enabled"
                )
            })
        })
    })
}

/// Lenient top-level i32 read from a RAW request body.
///
/// The admin console's forms submit every input as TEXT, so the strict `as_i64()` these two plan
/// handlers used before made a typed limit a silent no-op: the `COALESCE` in the UPDATE kept the
/// stored value and the panel reported "Saved!". Measured 2026-10-12: `PUT /api/v1/admin/plans/{id}`
/// with `{"max_workflows":"50"}` left the column untouched, so a tier's limits could be set once at
/// creation and never changed from the console.
fn req_i32(req: &serde_json::Value, key: &str) -> Option<i32> {
    req.get(key).and_then(|v| {
        v.as_i64()
            .map(|n| n as i32)
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i32>().ok()))
    })
}

/// Lenient top-level bool read from a RAW request body — same reason as [`req_i32`].
/// A value that is neither true-ish nor false-ish is treated as ABSENT (`None`) so the UPDATE's
/// `COALESCE` leaves the stored flag alone instead of mis-reading a typo as `false`.
fn req_bool(req: &serde_json::Value, key: &str) -> Option<bool> {
    req.get(key).and_then(|v| {
        if let Some(b) = v.as_bool() {
            return Some(b);
        }
        v.as_str()
            .map(|s| s.trim().to_ascii_lowercase())
            .and_then(|s| match s.as_str() {
                "true" | "yes" | "on" | "1" | "enabled" => Some(true),
                "false" | "no" | "off" | "0" | "disabled" => Some(false),
                _ => None,
            })
    })
}

/// Field-name hints that mark a stored value as a secret.
const SECRET_HINTS: [&str; 8] = [
    "password",
    "api_key",
    "apikey",
    "secret",
    "token",
    "private_key",
    "credential",
    "smtp_pass",
];

/// Mask a secret value — keep first/last 3 chars so an admin can tell which
/// key is configured, while the full value never leaves the server.
fn mask_secret(value: &str) -> String {
    if value.len() > 6 {
        format!("{}...{}", &value[..3], &value[value.len() - 3..])
    } else {
        "***".to_string()
    }
}

fn is_secret_field(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    SECRET_HINTS.iter().any(|h| n.contains(h))
}

/// Recursively replace secret-looking string values with a masked form.
/// The raw value stays in the DB (email.rs reads it directly) — only API
/// responses are redacted.
fn redact_secrets(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if is_secret_field(k) {
                    if let serde_json::Value::String(s) = v {
                        if !s.is_empty() {
                            let masked = mask_secret(s);
                            *s = masked;
                        }
                    }
                } else {
                    redact_secrets(v);
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items.iter_mut() {
                redact_secrets(item);
            }
        }
        _ => {}
    }
}

/// GET /api/v1/admin/settings — list all admin settings
/// The settings rows whose value carries a SEALED credential. ONE list: the key that is opened on
/// the way out (`open_row_secrets`) and sealed on the way in (`seal_row_secrets`) must be the same
/// key, or a credential would round-trip as ciphertext.
///
/// `email` (kanban t_a794cb09) and `sms` (kanban t_d3ff37ef) — the app's two outbound providers.
const SECRET_SETTINGS_KEYS: [&str; 2] = ["email", "sms"];

/// Open the credential fields of a settings row IN PLACE after a DB read, so what reaches the admin
/// panel is the credential (which `redact_secrets` then masks) and never the `enc:v1:` envelope.
/// Best-effort: a row that cannot be opened is logged and left alone rather than failing the view.
async fn open_row_secrets(pool: &sqlx::PgPool, key: &str, value: &mut serde_json::Value) {
    if !SECRET_SETTINGS_KEYS.contains(&key) {
        return;
    }
    let opened = match key {
        "email" => crate::email::open_config_secrets(pool, value).await,
        "sms" => crate::sms::open_config_secrets(pool, value).await,
        _ => return,
    };
    if let Err(e) = opened {
        tracing::error!(error = %e, key, "could not open admin_settings credentials for the admin view");
    }
}

/// Seal the credential fields of a settings row IN PLACE before it is stored, so the generic
/// `PUT /api/v1/admin/settings/{key}` route cannot store a provider key in the clear.
async fn seal_row_secrets(
    pool: &sqlx::PgPool,
    key: &str,
    value: &mut serde_json::Value,
) -> Result<(), AppError> {
    if !SECRET_SETTINGS_KEYS.contains(&key) {
        return Ok(());
    }
    let sealed = match key {
        "email" => crate::email::seal_config_secrets(pool, value).await,
        "sms" => crate::sms::seal_config_secrets(pool, value).await,
        _ => return Ok(()),
    };
    sealed.map_err(|e| AppError::Internal(format!("Failed to seal {key} credentials: {e}")))
}

/// The at-rest posture of a settings row's credential, read from the STORED value (before
/// `open_row_secrets` replaces the envelope with the plaintext). `None` for a key that carries no
/// credential. Returns `(credential_present, sealed)`.
///
/// This is what makes the panels honest: until 2026-10-16 the SMS panel asserted "sealed at rest"
/// and the Provider Keys panel asserted "encrypted at rest" unconditionally, so an operator could
/// not tell a sealed row from a legacy plaintext one (the rule CoreSwift's panel set, kanban
/// t_d1fcda7e). The panel now prints the MEASURED answer.
fn row_credential_posture(key: &str, stored: &serde_json::Value) -> Option<(bool, bool)> {
    match key {
        "email" => Some((
            crate::email::stored_credential_present(stored),
            crate::email::stored_credential_sealed(stored),
        )),
        "sms" => Some((
            crate::sms::stored_credential_present(stored),
            crate::sms::stored_credential_sealed(stored),
        )),
        _ => None,
    }
}

/// GET /api/v1/admin/settings — list all admin settings
pub async fn list_settings(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let rows =
        sqlx::query("SELECT key, value, description, updated_at FROM admin_settings ORDER BY key")
            .fetch_all(&state.db)
            .await?;

    let mut settings = serde_json::Map::new();
    let mut items = Vec::new();
    for row in &rows {
        let key: String = row.try_get("key")?;
        let mut value: serde_json::Value = row.try_get("value")?;
        // At-rest posture from the STORED value, before the open below replaces the envelope.
        let posture = row_credential_posture(&key, &value);
        // Same read-path rule as `get_setting` (kanban t_a794cb09): mask the DECRYPTED credential.
        open_row_secrets(&state.db, &key, &mut value).await;
        if is_secret_field(&key) {
            if let serde_json::Value::String(s) = &value {
                if !s.is_empty() {
                    value = json!(mask_secret(s));
                }
            }
        } else {
            redact_secrets(&mut value);
        }
        let description: Option<String> = row.try_get("description").ok();
        let updated_at: chrono::DateTime<chrono::Utc> = row.try_get("updated_at")?;
        let mut item = json!({
            "key": key,
            "value": value,
            "description": description,
            "updated_at": updated_at.to_rfc3339()
        });
        if let Some((present, sealed)) = posture {
            item["credential_present"] = json!(present);
            item["sealed"] = json!(sealed);
        }
        items.push(item);
        settings.insert(
            key,
            json!({
                "value": value,
                "description": description,
                "updated_at": updated_at.to_rfc3339()
            }),
        );
    }

    Ok(Json(json!({ "settings": settings, "items": items })))
}

/// GET /api/v1/admin/settings/:key — get a specific setting
pub async fn get_setting(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(key): Path<String>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let row = sqlx::query(
        "SELECT key, value, description, updated_at FROM admin_settings WHERE key = $1",
    )
    .bind(&key)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Setting '{}' not found", key)))?;

    let key_str: String = row.try_get("key")?;
    let mut value: serde_json::Value = row.try_get("value")?;
    // The at-rest posture is read from the STORED value, BEFORE `open_row_secrets` replaces the
    // envelope with the plaintext — after the open, `sealed` is unanswerable from this object.
    let posture = row_credential_posture(&key_str, &value);
    // `admin_settings.email` carries a SEALED credential (kanban t_a794cb09): open it FIRST, so
    // the mask the admin is shown is derived from the credential and never from the envelope
    // (`enc...XYZ`), and so the panel never round-trips ciphertext as though it were the key.
    // `admin_settings.sms` is the same row shape for the SMS provider (kanban t_d3ff37ef).
    open_row_secrets(&state.db, &key_str, &mut value).await;
    if is_secret_field(&key_str) {
        if let serde_json::Value::String(s) = &value {
            if !s.is_empty() {
                value = json!(mask_secret(s));
            }
        }
    } else {
        redact_secrets(&mut value);
    }
    let description: Option<String> = row.try_get("description").ok();
    let updated_at: chrono::DateTime<chrono::Utc> = row.try_get("updated_at")?;

    let mut out = json!({
        "key": key_str,
        "value": value,
        "description": description,
        "updated_at": updated_at.to_rfc3339()
    });
    // The panel prints the MEASURED at-rest posture instead of asserting it (kanban cron-1016).
    if let Some((present, sealed)) = posture {
        out["credential_present"] = json!(present);
        out["sealed"] = json!(sealed);
    }

    Ok(Json(out))
}

/// Recursively replace values that look like our own mask (`abc...xyz`) with the
/// value already stored, so a round-trip through the admin UI can never overwrite
/// a real credential with its own mask.
fn merge_masked_secrets(new: &mut serde_json::Value, old: &serde_json::Value) {
    if let serde_json::Value::Object(map) = new {
        for (k, v) in map.iter_mut() {
            if is_secret_field(k) {
                if let serde_json::Value::String(s) = v {
                    let looks_masked = s.contains("...") || s == "***";
                    if looks_masked {
                        if let Some(serde_json::Value::String(existing)) = old.get(k) {
                            if !existing.is_empty() {
                                *s = existing.clone();
                            }
                        }
                    }
                }
            } else {
                let child = old.get(k).cloned().unwrap_or(serde_json::Value::Null);
                merge_masked_secrets(v, &child);
            }
        }
    }
}

/// PUT /api/v1/admin/settings/:key — update a setting
pub async fn update_setting(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(key): Path<String>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let value = req
        .get("value")
        .ok_or_else(|| AppError::Validation("value is required".to_string()))?
        .clone();
    let description = req.get("description").and_then(|v| v.as_str());

    // Keep stored credentials when the client sends back a masked placeholder.
    let existing: Option<serde_json::Value> =
        sqlx::query_scalar("SELECT value FROM admin_settings WHERE key = $1")
            .bind(&key)
            .fetch_optional(&state.db)
            .await?;
    let mut value = value;
    if let Some(old) = existing {
        if !is_secret_field(&key) {
            merge_masked_secrets(&mut value, &old);
        }
    }

    let admin_id = Uuid::parse_str(&claims.sub).unwrap_or(Uuid::nil());

    // `admin_settings.email` holds a credential (kanban t_a794cb09): seal it before it reaches the
    // database, so this generic route cannot store the fleet-wide Mailgun private key in the clear.
    // `admin_settings.sms` holds one too (kanban t_d3ff37ef), under the same rule.
    seal_row_secrets(&state.db, &key, &mut value).await?;

    sqlx::query(
        r#"INSERT INTO admin_settings (key, value, description, updated_at, updated_by)
           VALUES ($1, $2::jsonb, $3, NOW(), $4)
           ON CONFLICT (key) DO UPDATE SET value = $2::jsonb, description = COALESCE($3, admin_settings.description), updated_at = NOW(), updated_by = $4"#
    )
    .bind(&key)
    .bind(value.to_string())
    .bind(description)
    .bind(admin_id)
    .execute(&state.db)
    .await?;

    Ok(Json(json!({"message": "Setting updated", "key": key})))
}

// ── Retention Settings (convenience wrapper) ──

/// GET /api/v1/admin/retention — get retention policy
pub async fn get_retention_policy(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let row = sqlx::query("SELECT value, updated_at FROM admin_settings WHERE key = 'retention'")
        .fetch_optional(&state.db)
        .await?;

    let policy = match row {
        Some(r) => {
            let val: serde_json::Value = r.try_get("value")?;
            let updated: chrono::DateTime<chrono::Utc> = r.try_get("updated_at")?;
            json!({
                "policy": val,
                "updated_at": updated.to_rfc3339()
            })
        }
        None => json!({
            "policy": {"default_days": 90, "max_days": 365, "min_days": 1},
            "updated_at": null
        }),
    };

    Ok(Json(policy))
}

/// PUT /api/v1/admin/retention — update retention policy
pub async fn update_retention_policy(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let default_days = req
        .get("default_days")
        .and_then(|v| v.as_i64())
        .unwrap_or(90);
    let max_days = req.get("max_days").and_then(|v| v.as_i64()).unwrap_or(365);
    let min_days = req.get("min_days").and_then(|v| v.as_i64()).unwrap_or(1);

    let admin_id = Uuid::parse_str(&claims.sub).unwrap_or(Uuid::nil());

    sqlx::query(
        r#"INSERT INTO admin_settings (key, value, description, updated_at, updated_by)
           VALUES ('retention', $1::jsonb, 'Global data retention policy', NOW(), $2)
           ON CONFLICT (key) DO UPDATE SET value = $1::jsonb, updated_at = NOW(), updated_by = $2"#,
    )
    .bind(
        json!({
            "default_days": default_days,
            "max_days": max_days,
            "min_days": min_days
        })
        .to_string(),
    )
    .bind(admin_id)
    .execute(&state.db)
    .await?;

    Ok(Json(json!({
        "message": "Retention policy updated",
        "policy": {
            "default_days": default_days,
            "max_days": max_days,
            "min_days": min_days
        }
    })))
}

// ── Plan Feature Definitions ──

/// GET /api/v1/admin/feature-definitions — list all definable features
pub async fn list_feature_definitions(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let rows = sqlx::query(
        "SELECT key, label, description, value_type, default_value, unit, category, sort_order, is_visible
         FROM plan_feature_definitions ORDER BY category, sort_order"
    )
    .fetch_all(&state.db)
    .await?;

    let mut features = Vec::new();
    for row in &rows {
        features.push(json!({
            "key": row.try_get::<String, _>("key")?,
            "label": row.try_get::<String, _>("label")?,
            "description": row.try_get::<Option<String>, _>("description")?,
            "value_type": row.try_get::<String, _>("value_type")?,
            "default_value": row.try_get::<serde_json::Value, _>("default_value")?,
            "unit": row.try_get::<Option<String>, _>("unit")?,
            "category": row.try_get::<String, _>("category")?,
            "sort_order": row.try_get::<i32, _>("sort_order")?,
            "is_visible": row.try_get::<bool, _>("is_visible")?
        }));
    }

    Ok(Json(json!({"features": features})))
}

// ── Plan Management (admin, full control) ──

/// GET /api/v1/admin/plans — list all plans with full details
pub async fn admin_list_plans(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let plans = sqlx::query(
        "SELECT id, name, slug, description, price_monthly::text as price_monthly,
                price_yearly::text as price_yearly, features, checkout_url,
                is_active, sort_order, created_at,
                max_workflows, max_users, retention_days, can_deploy_n8n, has_api_access,
                payment_provider, max_notify_per_hour
         FROM plan_tiers ORDER BY sort_order ASC NULLS LAST",
    )
    .fetch_all(&state.db)
    .await?;

    let mut result = Vec::new();
    for row in &plans {
        let id: Uuid = row.try_get("id")?;
        let name: String = row.try_get("name")?;
        let slug: String = row.try_get("slug")?;
        let description: Option<String> = row.try_get("description").ok();
        let price_monthly: Option<String> = row.try_get("price_monthly").ok();
        let price_yearly: Option<String> = row.try_get("price_yearly").ok();
        let features: Option<serde_json::Value> = row.try_get("features").ok();
        let checkout_url: Option<String> = row.try_get("checkout_url").ok();
        let is_active: bool = row.try_get("is_active")?;
        let sort_order: Option<i32> = row.try_get("sort_order").ok();
        let created_at: chrono::DateTime<chrono::Utc> = row.try_get("created_at")?;
        // The panel must report what the GATE will do, not one of the two stores it reads.
        // These used to echo the legacy dedicated columns verbatim, while the gate resolves the
        // `features` JSONB first and only falls back to the column. On the live data that made
        // this endpoint tell the admin "no API access" for Starter/Professional/Enterprise (a
        // plan the gate let mint keys) and "no n8n deploy" for a plan the gate lets deploy.
        // Resolving through the gate's OWN helpers here -- plus the column repair in
        // migrations/069 -- is what makes panel == gate by construction (kanban t_d08c1146).
        let max_workflows = plan_limits::resolve_limit(&state.db, id, "max_workflows")
            .await?
            .map(|n| n as i32);
        let max_users = plan_limits::resolve_limit(&state.db, id, "max_users")
            .await?
            .map(|n| n as i32);
        let retention_days = plan_limits::resolve_limit(&state.db, id, "retention_days")
            .await?
            .map(|n| n as i32);
        let can_deploy_n8n = plan_limits::resolve_tier_flag(&state.db, id, "n8n_deploy").await?;
        let has_api_access = plan_limits::resolve_tier_flag(&state.db, id, "api_access").await?;
        let payment_provider: Option<String> = row.try_get("payment_provider").ok();
        // The hourly Notify cap is the ONE entitlement the gate reads from the legacy COLUMN
        // (`notify::per_hour_cap`: plan_tiers.max_notify_per_hour, else the install-wide
        // admin_settings.limits.notify_per_hour, else DEFAULT_NOTIFY_PER_HOUR), so report that
        // column -- NULL means "no plan-specific cap", which is what the panel's blank box
        // means too. It was absent from this response, so the Edit form rendered the field
        // blank for a tier whose cap WAS stored and an operator could not see it.
        let max_notify_per_hour: Option<i32> = row.try_get("max_notify_per_hour").ok();
        // ── CREDITS INCLUDED PER MONTH (2026-11-07) ─────────────────────────────────────────
        // `signup::create_account` grants a new workspace `plan_tiers.features->>'credits_monthly'`
        // credits when the tier declares them — but NO tier declared one and NO surface wrote the
        // key, so every new workspace (free or paid) started at 0 credits while the dashboard told
        // it "Workflows will not run until credits are added". That made the grant path dead code
        // and left the operator no way to fund a tier. The value is read from the SAME place the
        // signup reads it (`features` JSONB), so panel == grant by construction.
        let credits_monthly = features
            .as_ref()
            .and_then(|f| f.get("credits_monthly"))
            .cloned();

        // Get feature_limits for this plan
        let limits =
            sqlx::query("SELECT feature_key, limit_value FROM feature_limits WHERE plan_id = $1")
                .bind(id)
                .fetch_all(&state.db)
                .await?;

        let mut limits_map = serde_json::Map::new();
        for lr in &limits {
            let fk: String = lr.try_get("feature_key")?;
            let lv: i32 = lr.try_get("limit_value")?;
            limits_map.insert(fk, json!(lv));
        }

        result.push(json!({
            "id": id.to_string(),
            "name": name,
            "slug": slug,
            "description": description,
            "price_monthly": price_monthly,
            "price_yearly": price_yearly,
            "features": features,
            "checkout_url": checkout_url,
            "is_active": is_active,
            "sort_order": sort_order,
            "created_at": created_at.to_rfc3339(),
            "max_workflows": max_workflows,
            "max_users": max_users,
            "retention_days": retention_days,
            "can_deploy_n8n": can_deploy_n8n,
            "has_api_access": has_api_access,
            "payment_provider": payment_provider,
            "max_notify_per_hour": max_notify_per_hour,
            "credits_monthly": credits_monthly,
            "feature_limits": limits_map
        }));
    }

    Ok(Json(json!({"plans": result})))
}

/// THE DEAD LINK REFUSED AT SAVE TIME (2026-11-11).
///
/// [`require_hosted_payment_url`] above proves the SHAPE of a payment link; it cannot tell a live page
/// from a slug that was retired, mistyped, or pasted from a different product. Measured live on this
/// app: `PUT /api/v1/admin/plans/{id}` stored `https://buy.stripe.com/probe-dead-9c1a7b2e` and
/// answered 200 with the value on the row — so the tier stayed on sale-by-link and a buyer pressing
/// Upgrade was handed a 404. Same defect class that made every CoreSwift plan page dead; the fix
/// belongs at the moment the operator pastes the link, not in the buyer's face.
///
/// The verdict is deliberately CONSERVATIVE — it refuses only what is definitively dead:
/// * a transport failure that proves there is no such host (`is_connect`: DNS failure, refused
///   connection);
/// * a `404 Not Found` / `410 Gone` from the host that answered.
///
/// `Ok(None)` means VERIFIED (a real page answered, or no link at all). `Ok(Some(note))` means the
/// save is allowed but we could not judge the page — measured 2026-11-11: `buy.stripe.com` answers
/// `403 AccessDenied` (S3-style) to this box for EVERY slug, live or dead, so status alone can never
/// clear a Stripe Payment Link. The save then carries the note and the console shows it, which is
/// honest where a silent green tick would not be. A timeout is not a verdict either.
async fn require_hosted_payment_url_resolves(raw: &str) -> ApiResult<Option<String>> {
    let url = raw.trim().to_string();
    if url.is_empty() {
        return Ok(None);
    }
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(6))
        .redirect(reqwest::redirect::Policy::limited(6))
        .user_agent(
            "Mozilla/5.0 (compatible; WorkflowSwift-link-check/1.0; +https://workflowswift.com)",
        )
        .build()
    {
        Ok(c) => c,
        // A client we cannot build is OUR problem, not the operator's: never block the save on it.
        Err(_) => return Ok(Some(unverified_link_note())),
    };
    match client.get(&url).send().await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            if status == 404 || status == 410 {
                return Err(AppError::BadRequest(format!(
                    "That payment link did not work, so it was NOT saved: the payment page answered \
                     {status} (it does not exist any more). A buyer pressing Upgrade on this tier \
                     would have landed on that broken page. Open the link in your own browser first, \
                     copy the address a buyer should see, and paste that — or leave the box empty if \
                     this tier is not sold by link."
                )));
            }
            // A page a browser can load (2xx/3xx) is confirmed; a robot refusal is not a verdict.
            if (200..400).contains(&status) {
                Ok(None)
            } else {
                Ok(Some(unverified_link_note()))
            }
        }
        Err(e) if e.is_connect() => Err(AppError::BadRequest(
            "That payment link did not work, so it was NOT saved: the address could not be reached \
             at all (no such site, or the connection was refused). A buyer pressing Upgrade on this \
             tier would have landed on that broken page. Open the link in your own browser first, \
             copy the address a buyer should see, and paste that — or leave the box empty if this \
             tier is not sold by link."
                .to_string(),
        )),
        // Timeout or a mid-flight failure: we could not verify it, so we do not refuse it.
        Err(_) => Ok(Some(unverified_link_note())),
    }
}

/// What the console says when a link was saved but could not be judged. Worded for the operator.
fn unverified_link_note() -> String {
    "Saved, but we could not confirm that payment page works: it refused our check (a payment \
     provider often blocks automated visits). Open the link once in your own browser to be sure a \
     buyer lands somewhere live."
        .to_string()
}

/// POST /api/v1/admin/plans — create a new plan
/// A tier's `checkout_url` is a hosted payment page an OPERATOR pastes in, so refuse a typo at
/// SAVE time instead of at the till.
///
/// The till already drops an unusable link (`checkout_handler::is_hosted_payment_url`) — but the
/// operator only found out when a customer pressed Upgrade: measured live 2026-10-25,
/// `POST /api/v1/admin/plans` stored `buy.stripe.com/not-a-url` and answered "Plan created", after
/// which `hosted_payment_link` treated the tier as having NO link and the press fell through to the
/// refusal arm. create and update now judge the link with the till's own predicate. A blank box
/// stays allowed (a free tier, or one sold another way, carries no link).
fn require_hosted_payment_url(raw: &str) -> ApiResult<()> {
    let u = raw.trim();
    if u.is_empty() || crate::handlers::checkout_handler::is_hosted_payment_url(u) {
        return Ok(());
    }
    Err(AppError::BadRequest(
        "The payment link must be a full https:// address, for example https://buy.stripe.com/abc123. \
         It is where a buyer is sent when they pick this plan, so a link without https:// cannot take \
         a payment. Leave the box empty if this plan is not sold by link."
            .to_string(),
    ))
}

/// Write a tier's `feature_limits` overrides (`{"max_industries": 3}`) — the table
/// `GET /plans/capabilities` reads a plan's industry allowance from — for ONE plan.
///
/// ONE writer for BOTH plan doors (2026-10-29). `admin_update_plan_full` has always upserted this
/// map; `admin_create_plan` did not, so a tier created from the console could never carry an
/// industry allowance, and the Plans panel had no box naming the field either — the only writer was
/// SQL. Measured live 2026-10-29: `feature_limits` held a max_industries row for all four tiers and
/// the console could not read or set one. A value that is not a whole number is refused with the
/// field's name rather than dropped, because a silent no-op is what makes an operator believe a
/// limit was saved (`req_i32`'s lesson, 2026-10-12).
async fn apply_feature_limits(
    db: &sqlx::PgPool,
    plan_id: Uuid,
    req: &serde_json::Value,
) -> ApiResult<()> {
    let Some(map) = req.get("feature_limits").and_then(|v| v.as_object()) else {
        return Ok(());
    };
    for (fkey, fval) in map {
        let limit = fval
            .as_i64()
            .or_else(|| fval.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
            .ok_or_else(|| {
                AppError::Validation(format!(
                    "The allowance for '{fkey}' must be a whole number (-1 means unlimited)."
                ))
            })?;
        // UPDATE-then-INSERT, never `ON CONFLICT`: this table has NO unique index on
        // (plan_id, feature_key) — measured live 2026-10-29, the only index is the id primary key —
        // so the console's save answered "Database error / there is no unique or exclusion
        // constraint matching the ON CONFLICT specification" and no tier's allowance could be
        // written at all. Two statements need no schema change and stay correct if an operator
        // ever adds the index.
        let updated = sqlx::query(
            "UPDATE feature_limits SET limit_value = $3 WHERE plan_id = $1 AND feature_key = $2",
        )
        .bind(plan_id)
        .bind(fkey)
        .bind(limit as i32)
        .execute(db)
        .await?;
        if updated.rows_affected() == 0 {
            sqlx::query("INSERT INTO feature_limits (plan_id, feature_key, limit_value) VALUES ($1, $2, $3)")
                .bind(plan_id)
                .bind(fkey)
                .bind(limit as i32)
                .execute(db)
                .await?;
        }
    }
    Ok(())
}

pub async fn admin_create_plan(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let name = req
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::Validation("Plan name is required".to_string()))?;
    let slug_default = name.to_lowercase().replace(' ', "-");
    let slug = req
        .get("slug")
        .and_then(|v| v.as_str())
        .unwrap_or(&slug_default);
    let description = req.get("description").and_then(|v| v.as_str());
    let price_monthly = req.get("price_monthly").and_then(|v| {
        v.as_str()
            .map(|s| s.to_string())
            .or_else(|| v.as_f64().map(|n| format!("{:.2}", n)))
    });
    let price_yearly = req.get("price_yearly").and_then(|v| {
        v.as_str()
            .map(|s| s.to_string())
            .or_else(|| v.as_f64().map(|n| format!("{:.2}", n)))
    });
    // Lenient: the admin panel posts form inputs as strings ("true"/"false", "50").
    let is_active = req_bool(&req, "is_active").unwrap_or(true);
    let sort_order = req_i32(&req, "sort_order");

    // Every canonical limit/flag the admin sent, in ONE place, so the stored
    // features JSONB is exactly what the API enforcement reads back.
    let limit_map = collect_plan_limits(&req);
    let features_json = serde_json::Value::Object(limit_map.clone());
    let max_workflows = limit_i32(&limit_map, "max_workflows");
    let max_users = limit_i32(&limit_map, "max_users");
    let retention_days = limit_i32(&limit_map, "retention_days");
    // The hourly outbound Notify cap. It was settable ONLY by the update route, so the panel's Add
    // form silently dropped it on a new tier while its Edit twin honoured it — one field, two
    // behaviours. Read the same way as its siblings here (kanban t_d3ff37ef introduced the cap).
    let max_notify_per_hour = req_i32(&req, "max_notify_per_hour");
    let can_deploy_n8n =
        flag_bool(&limit_map, "n8n_deploy").or(flag_bool(&limit_map, "can_deploy_n8n"));
    let has_api_access =
        flag_bool(&limit_map, "api_access").or(flag_bool(&limit_map, "has_api_access"));

    let payment_provider = req
        .get("payment_provider")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    // ── A TIER CAN CARRY ITS OWN PAYMENT PAGE (2026-10-24) ─────────────────────────────────
    // `plan_tiers.checkout_url` has existed since migration 010 and `admin_list_plans` has always
    // echoed it, but NO surface wrote it and the till never read it — so on an install whose
    // `payment_providers` is EMPTY (this one) every press on Upgrade could only be refused even
    // when the operator already had a working way to be paid. An operator who already has a hosted
    // payment page — a Stripe Payment Link, a PayPal button, any https page — can now paste it here
    // and `checkout_handler::create_checkout_session` hands the buyer straight to it. A typo is
    // judged at the till (`is_hosted_payment_url`), so a bad paste refuses the sale rather than
    // sending a buyer somewhere broken. Blank means "no link".
    let checkout_url = req
        .get("checkout_url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut link_warning: Option<String> = None;
    if let Some(url) = checkout_url {
        require_hosted_payment_url(url)?;
        // A link that is well-formed but DEAD is refused here, before a buyer can be handed it; one
        // we could not judge is saved with the note the console shows the operator.
        link_warning = require_hosted_payment_url_resolves(url).await?;
    }

    let plan = sqlx::query(
        r#"INSERT INTO plan_tiers (id, name, slug, description, price_monthly, price_yearly, features, is_active, sort_order, payment_provider,
                                  max_workflows, max_users, retention_days, can_deploy_n8n, has_api_access, max_notify_per_hour, checkout_url)
           VALUES ($1, $2, $3, $4, $5::numeric, $6::numeric, $7::jsonb, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)
           RETURNING id, name, slug"#,
    )
    .bind(Uuid::new_v4())
    .bind(name)
    .bind(slug)
    .bind(description)
    .bind(price_monthly)
    .bind(price_yearly)
    .bind(features_json.to_string())
    .bind(is_active)
    .bind(sort_order)
    .bind(&payment_provider)
    .bind(max_workflows)
    .bind(max_users)
    .bind(retention_days)
    .bind(can_deploy_n8n)
    .bind(has_api_access)
    .bind(max_notify_per_hour)
    .bind(checkout_url)
    .fetch_one(&state.db)
    .await?;

    let plan_id: Uuid = plan.try_get("id")?;
    let plan_name: String = plan.try_get("name")?;

    // A tier is also its industry allowance (`feature_limits`), and a tier created here must carry
    // one: the field is part of the same console form as its price and caps (2026-10-29).
    apply_feature_limits(&state.db, plan_id, &req).await?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "message": "Plan created",
            "link_warning": link_warning,
            "plan": { "id": plan_id.to_string(), "name": plan_name, "slug": slug }
        })),
    ))
}

/// PUT /api/v1/admin/plans/:id — full plan update
pub async fn admin_update_plan_full(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    // Check exists
    let _existing = sqlx::query("SELECT id, name, slug FROM plan_tiers WHERE id = $1")
        .bind(id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("Plan not found".to_string()))?;

    let name = req.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let slug = req.get("slug").and_then(|v| v.as_str()).unwrap_or("");
    let description = req.get("description").and_then(|v| v.as_str());
    let price_monthly = req.get("price_monthly").and_then(|v| {
        v.as_str()
            .map(|s| s.to_string())
            .or_else(|| v.as_f64().map(|n| format!("{:.2}", n)))
    });
    let price_yearly = req.get("price_yearly").and_then(|v| {
        v.as_str()
            .map(|s| s.to_string())
            .or_else(|| v.as_f64().map(|n| format!("{:.2}", n)))
    });
    // Lenient reads (`req_i32`/`req_bool`): the admin panel submits every field as TEXT, and the
    // previous strict `as_i64()`/`as_bool()` made a typed limit a silent no-op — the `COALESCE`
    // below kept the stored value, so a tier's price and limits could be set once at creation and
    // never changed from the console (measured 2026-10-12).
    let is_active = req_bool(&req, "is_active");
    let sort_order = req_i32(&req, "sort_order");
    let max_workflows = req_i32(&req, "max_workflows");
    let max_users = req_i32(&req, "max_users");
    let retention_days = req_i32(&req, "retention_days");
    let can_deploy_n8n = req_bool(&req, "can_deploy_n8n");
    let has_api_access = req_bool(&req, "has_api_access");
    // The hourly outbound Notify cap (kanban t_d3ff37ef). -1 = unlimited, the same convention the
    // sibling caps use; it is read live by `crate::notify::per_hour_cap`.
    let max_notify_per_hour = req_i32(&req, "max_notify_per_hour");
    let payment_provider = req
        .get("payment_provider")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    // ── The tier's own hosted payment page: THREE cases, and they must stay distinguishable ────
    // absent = leave whatever is stored; `null` or `""` = CLEAR the link (that is how a tier comes
    // off sale-by-link, and the console's empty box posts `""`); anything else = set it. A plain
    // `Option<&str>` collapses "absent" and "null"/blank into one value, which is why the SQL below
    // is a CASE on a separate "was the field present" flag — without it a pasted link could never be
    // removed again. Same semantics as IncentiveSwift's `Option<Option<String>>` arm (1b2cc34d).
    let checkout_url_set = req.get("checkout_url").is_some();
    let checkout_url_value: Option<String> = req
        .get("checkout_url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    let mut link_warning: Option<String> = None;
    if let Some(url) = checkout_url_value.as_deref() {
        require_hosted_payment_url(url)?;
        // Same save-time verdict as `admin_create_plan`: a dead page is refused, not stored; one we
        // could not judge is saved with the note the console shows the operator.
        link_warning = require_hosted_payment_url_resolves(url).await?;
    }

    let name_use = if name.is_empty() {
        let n: String = sqlx::query_scalar("SELECT name FROM plan_tiers WHERE id = $1")
            .bind(id)
            .fetch_one(&state.db)
            .await?;
        n
    } else {
        name.to_string()
    };

    let slug_use = if slug.is_empty() {
        let s: String = sqlx::query_scalar("SELECT slug FROM plan_tiers WHERE id = $1")
            .bind(id)
            .fetch_one(&state.db)
            .await?;
        s
    } else {
        slug.to_string()
    };

    sqlx::query(
        r#"UPDATE plan_tiers SET
            name = COALESCE($1, name),
            slug = COALESCE($2, slug),
            description = COALESCE($3, description),
            price_monthly = COALESCE($4::numeric, price_monthly),
            price_yearly = COALESCE($5::numeric, price_yearly),
            is_active = COALESCE($6, is_active),
            sort_order = COALESCE($7, sort_order),
            max_workflows = COALESCE($8, max_workflows),
            max_users = COALESCE($9, max_users),
            retention_days = COALESCE($10, retention_days),
            can_deploy_n8n = COALESCE($11, can_deploy_n8n),
            has_api_access = COALESCE($12, has_api_access),
            payment_provider = COALESCE($13, payment_provider),
            max_notify_per_hour = COALESCE($14, max_notify_per_hour),
            checkout_url = CASE WHEN $15 THEN $16::text ELSE checkout_url END
         WHERE id = $17"#,
    )
    .bind(if name.is_empty() {
        None
    } else {
        Some(&name_use)
    })
    .bind(if slug.is_empty() {
        None
    } else {
        Some(&slug_use)
    })
    .bind(description)
    .bind(&price_monthly)
    .bind(&price_yearly)
    .bind(is_active)
    .bind(sort_order)
    .bind(max_workflows)
    .bind(max_users)
    .bind(retention_days)
    .bind(can_deploy_n8n)
    .bind(has_api_access)
    .bind(&payment_provider)
    .bind(max_notify_per_hour)
    // "was the field present" first, then the value: absent leaves the stored link alone, present
    // with no usable value CLEARS it, present with a value sets it.
    .bind(checkout_url_set)
    .bind(&checkout_url_value)
    .bind(id)
    .execute(&state.db)
    .await?;

    // Feature-limit overrides, through the SAME writer the create door uses (2026-10-29): the
    // console posts these as text (`-1`), and the old inline arm's strict `as_i64()` dropped a
    // string silently.
    apply_feature_limits(&state.db, id, &req).await?;

    // Persist every canonical limit/flag the admin sent into `features` JSONB.
    // MERGE, never replace: the Plans UI saves one field at a time and a replace
    // would silently wipe the limits it did not resend. The legacy dedicated
    // columns are mirrored so both views of a plan agree.
    let limit_map = collect_plan_limits(&req);
    if !limit_map.is_empty() {
        sqlx::query(
            "UPDATE plan_tiers SET features = COALESCE(features, '{}'::jsonb) || $1::jsonb \
             WHERE id = $2",
        )
        .bind(serde_json::Value::Object(limit_map.clone()).to_string())
        .bind(id)
        .execute(&state.db)
        .await?;

        sqlx::query(
            r#"UPDATE plan_tiers SET
                max_workflows  = COALESCE($1, max_workflows),
                max_users      = COALESCE($2, max_users),
                retention_days = COALESCE($3, retention_days),
                can_deploy_n8n = COALESCE($4, can_deploy_n8n),
                has_api_access = COALESCE($5, has_api_access),
                max_notify_per_hour = COALESCE($6, max_notify_per_hour)
               WHERE id = $7"#,
        )
        .bind(limit_i32(&limit_map, "max_workflows"))
        .bind(limit_i32(&limit_map, "max_users"))
        .bind(limit_i32(&limit_map, "retention_days"))
        .bind(flag_bool(&limit_map, "n8n_deploy").or(flag_bool(&limit_map, "can_deploy_n8n")))
        .bind(flag_bool(&limit_map, "api_access").or(flag_bool(&limit_map, "has_api_access")))
        .bind(limit_i32(&limit_map, "max_notify_per_hour"))
        .bind(id)
        .execute(&state.db)
        .await?;
    }

    Ok(Json(
        json!({"message": "Plan updated", "plan_id": id.to_string(), "link_warning": link_warning}),
    ))
}

/// DELETE /api/v1/admin/plans/:id — delete a plan
pub async fn admin_delete_plan(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let result = sqlx::query("DELETE FROM plan_tiers WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound("Plan not found".to_string()));
    }

    // A tier's industry allowance (`feature_limits`) is NOT a child with a foreign key — measured
    // live 2026-10-29: `feature_limits` references plan_tiers by a plain uuid column, so deleting a
    // tier left its row behind for ever, pointing at a plan that no longer exists. Every deleted
    // tier therefore left an orphan the console could no longer show, and any future id reuse would
    // inherit a stranger's allowance. Clear it with the tier.
    sqlx::query("DELETE FROM feature_limits WHERE plan_id = $1")
        .bind(id)
        .execute(&state.db)
        .await?;

    Ok(Json(json!({"message": "Plan deleted"})))
}

// ── Account-level retention override ──

/// Is this workspace's OWNER address fleet machinery rather than a customer?
///
/// Two arms, both the fleet's own definitions:
///  * `security::probe_addr::attribution_domain` — the harness domains the mail layer attributes
///    (`swiftsoftware.dev/.net/.local`, `sw.dev`, `example.*`, `.invalid`, `.test`) plus the fleet's
///    disposable inbox (`maxxspace.com`). A workspace minted on one is a probe BY CONSTRUCTION.
///  * `security::email_addr::is_reserved_address` — the RFC 2606/6761 class that can never receive
///    mail, so it cannot be a customer's login.
///
/// An ordinary address on a routable domain answers `false`, so a real customer row is untouched.
pub(crate) fn owner_is_fleet_machinery(email: &str) -> bool {
    let addr = email.trim();
    if addr.is_empty() {
        return false;
    }
    crate::security::probe_addr::attribution_domain(addr).is_some()
        || crate::security::email_addr::is_reserved_address(addr)
}

/// GET /api/v1/admin/accounts — list accounts with retention info
pub async fn admin_list_accounts(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    // HARNESS TRAFFIC IS NOT A CUSTOMER (measured live 2026-10-21). The fleet's probe harnesses sign
    // up through the real door, so every run mints an account tagged from the `X-Swift-Harness`
    // header (`accounts.probe_harness`); their teardown retires the identity but not the account, so
    // this list carried `Dash Probe's Workspace` (tag `cron-dash-walk`, zero users) among the real
    // workspaces. The tag is authoritative and NULL for every real customer, so hiding tagged rows
    // cannot hide a customer; `?include_probe=1` keeps them observable for support.
    let include_probe = params
        .get("include_probe")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);

    // THE OWNER'S OWN COMPANIES ARE NOT CUSTOMERS (2026-11-21). `portfolio_companies` holds the
    // operator's businesses (Xride Drivers, BV Premiere, Giraudy Capital, ZaarHub, SwiftImpact
    // Solutions today) and every one of them is ALSO an `accounts` row, so this list served all 5 of
    // them among the 11 accounts with nothing on the row to tell them apart from a paying customer.
    // They are held back by default and reachable with `?include_portfolio=1`, exactly the shape
    // `include_probe` already has, and each row carries `is_portfolio` so the console can badge it.
    // The match is the same pair `list_portfolio_companies` opens by (`portfolio_companies.id` =
    // the account id when self-owned, else the account slug), so the row held back here is the row
    // the Portfolio screen can open.
    let include_portfolio = params
        .get("include_portfolio")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);

    let accounts = sqlx::query(
        r#"WITH resolved AS (
               SELECT a.id, a.name, a.account_slug, a.is_active, a.retention_days,
                      a.retention_purge_at, a.created_at,
                      COALESCE(a.probe_harness, '') AS probe_harness,
                      -- The workspace's credit balance, on the row that shows its tier (2026-11-09).
                      -- `POST /admin/accounts/{id}/credits` can now ADD or REMOVE credits, and a
                      -- control that moves a number the operator cannot see is a coin toss: every
                      -- row here reads the SAME `SUM(amount)` over `credit_transactions` the run
                      -- gate enforces, so the figure on the panel is the figure the app spends.
                      (SELECT COALESCE(SUM(ct.amount), 0)
                         FROM credit_transactions ct WHERE ct.tenant_id = a.id) AS credits_balance,
                      COALESCE(
                          (SELECT ap.plan_id FROM account_plans ap
                            WHERE ap.tenant_id = a.id AND ap.status = 'active'
                            ORDER BY ap.started_at DESC LIMIT 1),
                          a.plan_id,
                          (SELECT pt.id FROM plan_tiers pt WHERE pt.is_active = true
                            ORDER BY pt.price_monthly ASC NULLS LAST, pt.name ASC,
                                     pt.created_at ASC LIMIT 1)
                      ) AS plan_id,
                      -- DOES THIS ACCOUNT HOLD THAT PLAN, or is it only bounded by it? (cron
                      -- `default`, 2026-10-29). The COALESCE above FALLS BACK to the install's
                      -- cheapest active tier, so a workspace that never chose a plan still resolves
                      -- to a tier — and this list answered it in a `plan` object indistinguishable
                      -- from a purchased one. The Accounts screen therefore selected "Free" for
                      -- every such row (measured live: 10 of 12 accounts here hold no plan at all,
                      -- including ZaarHub, SwiftImpact, Giraudy Capital and the operator's own
                      -- workspaces). `/auth/me` has published this distinction since 2026-10-28
                      -- (`features::plan_assigned`); the operator's list never did, so the screen
                      -- that ASSIGNS plans could not tell a blank row from a bought one. The two
                      -- arms are exactly the ones `resolve_plan_id` prefers, computed in SQL so the
                      -- list costs one query rather than one per row.
                      (EXISTS (SELECT 1 FROM account_plans apx
                                WHERE apx.tenant_id = a.id AND apx.status = 'active')
                       OR a.plan_id IS NOT NULL) AS plan_assigned,
                      -- IS THIS ROW ONE OF THE OPERATOR'S OWN COMPANIES? (2026-11-21) Same pair the
                      -- Portfolio screen opens by: the account IS the company (id equal), or it is
                      -- the sibling account carrying the company's slug. Computed in the CTE so the
                      -- WHERE below and the row's own badge agree by construction.
                      EXISTS (SELECT 1 FROM portfolio_companies p
                               WHERE p.id = a.id OR p.slug = a.account_slug) AS is_portfolio
               FROM accounts a
                 WHERE ($1::bool
                    OR COALESCE(a.probe_harness, '') = ''
                    OR a.probe_harness ~* '^CNRY')
                   -- The operator's own businesses are held back from the customer list unless
                   -- `?include_portfolio=1` asks for them (2026-11-21): they are not customers, and
                   -- with no marker on the row the operator could not tell them apart from one.
                   AND ($2::bool
                    OR NOT EXISTS (SELECT 1 FROM portfolio_companies p
                                    WHERE p.id = a.id OR p.slug = a.account_slug))
           )
           SELECT r.id, r.name, r.account_slug, r.is_active, r.retention_days,
                  r.retention_purge_at, r.created_at, r.probe_harness, r.credits_balance,
                  p.name as plan_name, p.slug as plan_slug, r.plan_assigned, r.is_portfolio,
                  (SELECT u.email FROM users u WHERE u.tenant_id = r.id
                   ORDER BY CASE WHEN u.role IN ('owner','company_admin','admin','super_admin')
                                 THEN 0 ELSE 1 END,
                            u.created_at ASC
                   LIMIT 1) AS owner_email,
                  -- DID THIS WORKSPACE'S OWNER EVER RECEIVE THE PASSWORD WE MINTED? (2026-11-05)
                  -- `users.password_undelivered` is set by the signup door when it mints a first
                  -- password and the mail carrying it never leaves. The app has always known that,
                  -- per user; this list never published it, so the operator could only learn it
                  -- from an Email Log refusal or from the customer saying they cannot sign in.
                  -- The SAME owner ordering as `owner_email` above, so the badge and the address
                  -- describe one person. NULL/absent user => false (nothing to deliver).
                  COALESCE((SELECT u.password_undelivered FROM users u WHERE u.tenant_id = r.id
                   ORDER BY CASE WHEN u.role IN ('owner','company_admin','admin','super_admin')
                                 THEN 0 ELSE 1 END,
                            u.created_at ASC
                   LIMIT 1), false) AS owner_credentials_undelivered,
                  (SELECT COUNT(*) FROM users lc WHERE lc.tenant_id = r.id) AS user_count,
                  (SELECT MAX(lu.last_login_at) FROM users lu WHERE lu.tenant_id = r.id) AS last_sign_in
           FROM resolved r
           LEFT JOIN plan_tiers p ON p.id = r.plan_id
           ORDER BY r.created_at DESC"#,
    )
    .bind(include_probe)
    .bind(include_portfolio)
    .fetch_all(&state.db)
    .await?;

    let mut result = Vec::new();
    for row in &accounts {
        let id: Uuid = row.try_get("id")?;
        let name: Option<String> = row.try_get("name").ok();
        // The account's OWNER, i.e. the workspace's own user - the same value `POST
        // /admin/accounts/create` takes as `email` and stores on the `users` row it mints for the
        // new account. It used to be the literal `None`, so this list returned twelve `"email":
        // null` fields and the operator could not tell one workspace from another (kanban
        // t_81a1ba13): `email` was not a wrong COLUMN, it was never read at all. NULL now means
        // exactly one thing - an account with no user row (David Giraudy's Workspace, David Admin's
        // Workspace and the app's own account today).
        // `owner_email` carries the same value under the fleet-wide spelling the FunnelSwift and
        // missedcallrespondr operator lists use, so one operator tool reads all three.
        let email: Option<String> = row.try_get("owner_email").ok().flatten();
        // A HARNESS THAT NEVER SENT THE TAG IS STILL NOT A CUSTOMER (measured live 2026-10-31).
        // `accounts.probe_harness` is written only by the door from the `X-Swift-Harness` header,
        // so the nightly tenancy canaries (`probe-canary-a/b@swiftsoftware.dev`) carry NO tag and
        // this list served them as customers — 12 accounts, 2 of them machinery — while the
        // operator's console already badges exactly those rows "a probe, not a customer" from the
        // owner address and its own comment says the server holds probe rows back. The two
        // surfaces disagreed about the same row.
        //
        // The owner address is the second signal every account has, applied here the same way the
        // tagged arm is: held back from the default answer, published with `reserved_owner: true`
        // when `?include_probe=1` asks for the full list. An account with no user row has no
        // address to judge by and is left alone, exactly as before.
        let reserved_owner = email
            .as_deref()
            .map(owner_is_fleet_machinery)
            .unwrap_or(false);
        if reserved_owner && !include_probe {
            continue;
        }
        let slug: Option<String> = row.try_get("account_slug").ok();
        let is_active: bool = row.try_get("is_active")?;
        let retention_days: Option<i32> = row.try_get("retention_days").ok();
        let retention_purge_at: Option<chrono::DateTime<chrono::Utc>> =
            row.try_get("retention_purge_at").ok();
        let created_at: chrono::DateTime<chrono::Utc> = row.try_get("created_at")?;
        let plan_name: Option<String> = row.try_get("plan_name").ok();
        let plan_slug: Option<String> = row.try_get("plan_slug").ok();
        // Whether this account HOLDS the plan above or is only bounded by it (2026-10-29). Read
        // from the same two arms `features::plan_assigned` prefers, computed in the list's own
        // SQL. `false` = nobody ever put this workspace on a plan and the tier above is the
        // install's fallback; the console must say so rather than presenting it as a purchase.
        let plan_assigned: bool = row.try_get("plan_assigned").unwrap_or(true);
        // Whether this row is one of the OPERATOR'S OWN companies rather than a customer
        // (2026-11-21). Only reachable with `?include_portfolio=1`; published so the console can
        // badge the row it asked back into the list instead of showing it as a paying customer.
        let is_portfolio: bool = row.try_get("is_portfolio").unwrap_or(false);
        // The AUTHORITATIVE harness attribution (kanban t_4a744754): written at signup by the door
        // that minted the account. Published so the operator's list can badge a harness row
        // instead of GUESSING from its owner address — a harness that signed up with an
        // ordinary-looking address read as a customer. COALESCEd to '' so a pre-column row is
        // empty, never null.
        let probe_harness: String = row.try_get("probe_harness").unwrap_or_default();
        // Whether the workspace was ever actually USED (cron 2026-10-27). Every signup mints an
        // account and mails its credentials, and `users.last_login_at` is stamped on every successful
        // login — but this list never read it, so a workspace nobody ever entered was
        // indistinguishable from one in daily use. `MAX` over the account's users is the last time
        // ANYONE in it got in; NULL means nobody ever did, which the console renders as "Never".
        let last_sign_in: Option<chrono::DateTime<chrono::Utc>> =
            row.try_get("last_sign_in").ok().flatten();
        // The balance the panel row prints beside the tier (2026-11-09). Same ledger the run gate
        // sums, so `Adjust credits` moves the number this row shows.
        let credits_balance: i64 = row.try_get("credits_balance").unwrap_or(0);

        result.push(json!({
            "id": id.to_string(),
            "name": name,
            "email": email,
            "owner_email": email,
            // TRUE => the signup door minted this workspace owner's first password and the
            // mail carrying it never went out, so nobody has ever read it and they cannot sign
            // in. Read from the row above; a missing column reads as FALSE so an older query
            // can never badge a healthy customer.
            "owner_credentials_undelivered": row
                .try_get::<Option<bool>, _>("owner_credentials_undelivered")
                .ok()
                .flatten()
                .unwrap_or(false),
            "slug": slug,
            "is_active": is_active,
            "probe_harness": probe_harness,
            // true => the owner sits on a reserved / fleet-harness address, so this row is
            // fleet machinery rather than a customer. Only reachable with `?include_probe=1`,
            // the same field MissedCall, IncentiveSwift, FunnelSwift and ADASwift publish.
            "reserved_owner": reserved_owner,
            "retention_days": retention_days,
            "retention_purge_at": retention_purge_at.map(|t| t.to_rfc3339()),
            // How many logins this workspace holds (2026-11-14). ZERO means nobody can sign in to
            // it at all: the row exists, its plan and its keys may exist, and every console action
            // here is keyed on a user id — so the repair used to be a psql session. Measured live
            // the same day: three accounts answered NULL email for exactly this reason. The
            // Accounts screen badges that row and offers `Create login`.
            "user_count": row.try_get::<i64, _>("user_count").unwrap_or(0),
            "last_sign_in": last_sign_in.map(|t| t.to_rfc3339()),
            "created_at": created_at.to_rfc3339(),
            // `plan` is the tier this workspace RESOLVES to (the gates' answer, fallback included);
            // `plan_assigned` says whether a human actually put it there. The Accounts screen keys
            // its "no plan chosen yet" wording off this, so a fallback tier is never painted as a
            // purchase — the same pair `/auth/me` has answered since 2026-10-28.
            "plan": plan_name.map(|n| json!({"name": n, "slug": plan_slug})),
            "plan_assigned": plan_assigned,
            // true => one of the operator's own portfolio companies, not a customer. Only present
            // in the answer when `?include_portfolio=1` asked for those rows back.
            "is_portfolio": is_portfolio,
            // The workspace's live credit balance (2026-11-09) — the figure `Adjust credits` moves.
            "credits_balance": credits_balance,
            "n8n_provisioned": false
        }));
    }

    Ok(Json(json!({"accounts": result})))
}

/// POST /api/v1/admin/accounts/:id/resend-credentials
///
/// THE OPERATOR'S REMEDY FOR "I never got the email and I can't sign in" (2026-11-05).
///
/// `users.password_undelivered` records that state, and `admin_list_accounts` now publishes it on
/// the row (`owner_credentials_undelivered`) so the console can badge it. This is the action behind
/// the badge: without it the operator could see a stuck customer and still had no way to help —
/// the only other door that clears the latch is the CUSTOMER's own one-shot `initial-password`
/// choice, which needs the session the signup returned.
///
/// It mints a new password with the app's own generator, hashes it off the reactor through the
/// same Argon2 semaphore every password door uses, clears the latch, ends the account's existing
/// sessions and mails it through the SAME `welcome` template the signup door uses. The password is
/// returned in `handover_password` ONLY when nothing left (reserved address, or the send failed),
/// because otherwise the operator would have nothing to hand the customer. It is never logged.
pub async fn admin_resend_credentials(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    // The SAME owner ordering the list publishes, so the badge and the action describe one person.
    let row = sqlx::query(
        r#"SELECT u.id, u.email, COALESCE(NULLIF(u.name, ''), u.email) AS name
             FROM users u
            WHERE u.tenant_id = $1
            ORDER BY CASE WHEN u.role IN ('owner','company_admin','admin','super_admin')
                          THEN 0 ELSE 1 END,
                     u.created_at ASC
            LIMIT 1"#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| {
        AppError::NotFound("This workspace has no user to send a password to".to_string())
    })?;

    let user_id: Uuid = row.try_get("id")?;
    let email: String = row.try_get("email").unwrap_or_default();
    let name: String = row.try_get("name").unwrap_or_else(|_| email.clone());

    let password = crate::auth::signup::generate_temp_password();
    let password_hash = crate::auth::api_key_auth::argon2_hash(password.clone()).await?;

    sqlx::query(
        "UPDATE users SET password_hash = $1, password_undelivered = false, \
                sessions_valid_from = NOW(), updated_at = NOW() \
           WHERE id = $2",
    )
    .bind(&password_hash)
    .bind(user_id)
    .execute(&state.db)
    .await?;

    // A reserved/harness address is WITHHELD at the sender (it answers Ok without queueing
    // anything), so it counts as NOT delivered — otherwise the console would tell the operator to
    // wait for a mail that was deliberately never sent. Same predicate `auth::register` applies.
    let withheld = crate::security::probe_addr::harness_domain(&email).is_some();
    let mut emailed = false;
    if !withheld {
        let app_url = "https://app.workflowswift.com";
        let vars = json!({
            "name": name,
            "email": email,
            "password": password,
            "app_url": app_url,
            "url": app_url,
        });
        match crate::email::send_email(&state, Some(id), &email, "welcome", &vars).await {
            Ok(()) => emailed = true,
            Err(e) => tracing::error!(
                account = %id,
                user = %user_id,
                "operator re-issued a password but the mail failed: {e}"
            ),
        }
    }

    tracing::info!(
        account = %id,
        user = %user_id,
        emailed,
        withheld,
        "operator re-issued a workspace owner's password"
    );

    Ok(Json(json!({
        "id": user_id.to_string(),
        "email": email,
        "credentials_emailed": emailed,
        "withheld": withheld,
        "handover_password": if emailed { serde_json::Value::Null } else { json!(password) },
    })))
}

/// POST /api/v1/admin/accounts/:id/owner — give a workspace that has NO login its first owner.
///
/// Measured on live 2026-11-14: three accounts ("David Giraudy's Workspace", "David Admin's
/// Workspace" and this app's own workspace) carried a name, a slug and a plan but not ONE `users`
/// row, so the person named on them could never sign in. Every console action is keyed on a user id
/// — "Send login" needs an owner row, the Users screen needs a row to act on — so the operator's only
/// repair was SQL, and `admin_list_accounts` could only render the row with a NULL owner.
///
/// Refusals are sentences a screen can print: a workspace that already has a login is a 409 (giving
/// someone else access is what adding a teammate does), an address that already belongs to an account
/// is a 409, and a missing or malformed address is a 422. The owner row and its API keys are ONE
/// transaction, committed before any mail is attempted — the same unit of work every signup door
/// uses, so a rolled-back attempt writes nothing. A reserved/harness address is WITHHELD at the
/// sender exactly as the signup and resend doors withhold it, so the password comes back in
/// `handover_password` and `users.password_undelivered` stays TRUE until a human has it.
pub async fn admin_create_account_owner(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    body: Option<Json<serde_json::Value>>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let account_name: String = sqlx::query_scalar("SELECT name FROM accounts WHERE id = $1")
        .bind(id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("Workspace not found".to_string()))?;

    // A workspace that already has a person in it is NOT this route's job: minting a second owner
    // behind the operator's back would make "who owns this" ambiguous.
    let existing: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE tenant_id = $1")
        .bind(id)
        .fetch_one(&state.db)
        .await?;
    if existing > 0 {
        return Err(AppError::Conflict(format!(
            "This workspace already has {existing} login(s) — give the owner a password instead."
        )));
    }

    let req = body.map(|Json(v)| v).unwrap_or(serde_json::Value::Null);
    let email = req
        .get("email")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase())
        .ok_or_else(|| {
            AppError::Validation(
                "Give this workspace an email address for its owner: nobody can sign in without one."
                    .to_string(),
            )
        })?;
    let parts: Vec<&str> = email.split('@').collect();
    let shaped = parts.len() == 2
        && !parts[0].is_empty()
        && parts[1].contains('.')
        && !parts[1].starts_with('.')
        && !email.chars().any(char::is_whitespace);
    if !shaped {
        return Err(AppError::Validation(
            "email: that value is not a valid email address.".to_string(),
        ));
    }
    if crate::auth::signup::email_taken(&state.db, &email).await? {
        return Err(AppError::Duplicate(
            crate::auth::signup::EMAIL_ALREADY_EXISTS.to_string(),
        ));
    }

    let owner_name = req
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| account_name.clone());

    let password = crate::auth::signup::generate_temp_password();
    let hash = crate::auth::api_key_auth::argon2_hash(password.clone()).await?;
    let user_id = Uuid::new_v4();

    // ONE unit of work: the owner row can never exist without the keys an account is provisioned
    // with (the same pairing `create_account` mints), so a failure leaves the workspace exactly as
    // it was rather than half-repaired.
    let mut tx = state.db.begin().await?;
    sqlx::query(
        r#"INSERT INTO users (id, tenant_id, email, password_hash, name, role, is_active, created_at, updated_at)
           VALUES ($1, $2, $3, $4, $5, 'user', true, NOW(), NOW())"#,
    )
    .bind(user_id)
    .bind(id)
    .bind(&email)
    .bind(&hash)
    .bind(&owner_name)
    .execute(&mut *tx)
    .await
    .map_err(|e| {
        if let sqlx::Error::Database(ref db_err) = e {
            if matches!(
                db_err.constraint(),
                Some("users_aid_email_key" | "users_email_lower_unique")
            ) {
                return AppError::Duplicate(crate::auth::signup::EMAIL_ALREADY_EXISTS.to_string());
            }
        }
        AppError::from(e)
    })?;
    crate::handlers::integration_center_handler::mint_user_key_on(
        &mut tx,
        user_id,
        id,
        "primary",
        Some("operator-created login"),
    )
    .await?;
    crate::handlers::api_key_handler::mint_api_key_on(
        &mut tx,
        user_id,
        id,
        "operator-created login",
        "",
    )
    .await?;
    tx.commit().await?;

    // A reserved/harness address is WITHHELD at the sender (it answers Ok without queueing
    // anything), so it counts as NOT delivered — the same predicate every signup door applies.
    let withheld = crate::security::probe_addr::harness_domain(&email).is_some();
    let mut emailed = false;
    if !withheld {
        let app_url = "https://app.workflowswift.com";
        match crate::email::send_email(
            &state,
            Some(id),
            &email,
            "welcome",
            &json!({
                "name": owner_name,
                "email": email,
                "password": password,
                "app_url": app_url,
                "url": app_url,
            }),
        )
        .await
        {
            Ok(()) => emailed = true,
            Err(e) => tracing::error!(
                account = %id,
                user = %user_id,
                "operator minted a first owner login but the welcome mail failed: {e}"
            ),
        }
    }
    // Mark the credential undelivered unless a mail actually left, so the console keeps the badge
    // until a human has the password in hand.
    let mark = if emailed {
        Ok(())
    } else {
        sqlx::query("UPDATE users SET password_undelivered = true WHERE id = $1")
            .bind(user_id)
            .execute(&state.db)
            .await
            .map(|_| ())
            .map_err(AppError::from)
    };
    if let Err(e) = mark {
        tracing::warn!(user = %user_id, "could not mark the undelivered credential: {e}");
    }

    tracing::info!(
        account = %id,
        user = %user_id,
        emailed,
        withheld,
        "operator minted a workspace's first owner login"
    );

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "tenant_id": id.to_string(),
            "owner_user_id": user_id.to_string(),
            "owner_email": email,
            "credentials_emailed": emailed,
            "withheld": withheld,
            "handover_password": if emailed { serde_json::Value::Null } else { json!(password) },
            "message": if withheld {
                "Login created — that address is a reserved test address, so no mail was sent; the \
                 password is in this response."
            } else if emailed {
                "Login created and the details emailed to the owner."
            } else {
                "Login created, but no email left the system; the password is in this response."
            },
        })),
    ))
}

/// DELETE /api/v1/admin/accounts/:id — permanently delete account + all data
pub async fn admin_delete_account(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let exists =
        sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM accounts WHERE id = $1)")
            .bind(id)
            .fetch_one(&state.db)
            .await
            .unwrap_or(false);

    if !exists {
        return Err(AppError::NotFound("Account not found".to_string()));
    }

    // HARD delete, so the n8n mirrors have to be retired FIRST. `workflows.aid -> accounts(id)` is
    // ON DELETE CASCADE, so `DELETE FROM accounts` below takes every `workflows` row with it; the
    // app mirrors each of those rows into n8n under the name `WFS <workflow_id>`
    // (src/n8n_converter.rs), and nothing else ever removes the mirror. Deleting the account first
    // is exactly how a `WFS <uuid>` orphan is born (kanban t_a965cf32). Refuse the whole wipe when
    // the mirrors cannot be retired — an orphaned mirror is a silent, permanent leak, while a 502
    // on an admin route is loud and retryable.
    let retired = crate::handlers::workflow_handler::retire_account_n8n_mirrors(&state, id)
        .await
        .map_err(|e| {
            AppError::Upstream(format!(
                "refusing to delete account {}: its n8n `WFS <uuid>` mirrors must be retired first and could not be ({})",
                id, e
            ))
        })?;

    sqlx::query("DELETE FROM n8n_account_config WHERE tenant_id = $1")
        .bind(id)
        .execute(&state.db)
        .await
        .ok();

    sqlx::query("DELETE FROM accounts WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?;

    tracing::info!(%id, mirrors_retired = retired, "Account and all associated data deleted");
    Ok(Json(
        json!({"status": "deleted", "account_id": id.to_string()}),
    ))
}

/// PUT /api/v1/admin/accounts/:id/active — the operator's SUSPENSION switch (kanban t_7f53bd68).
///
/// `accounts.is_active` used to be written exactly once (signup) and read by NOTHING: the console
/// painted an Active/Inactive badge from a flag no credential path consulted, so "suspending" an
/// account was not an action this app could perform at all. Both credential paths now read the
/// column — `auth::middleware::account_is_live` for a session and
/// `auth::api_key_auth::authenticate` for an API key (which is also the MCP door's resolver) — and
/// `execution_worker` stops advancing queued steps for a suspended account. This route is the one
/// writer that makes the switch real.
///
/// Refused by rule, mirroring the delete arm's refusals because a suspension can break the platform
/// just as quietly:
///   * the account you are signed in as (a self-lockout this console could not undo);
///   * a portfolio company (the operator's own business — suspending it would break its own
///     sync/tooling across the fleet);
///   * this app's own workspace (`account_slug = 'workflowswift'`).
///
/// Suspending deletes and retains NOTHING, and it does not need to bump
/// `users.sessions_valid_from`: every request re-reads the account row, so the next call from a live
/// session or a live API key is refused 401. Reactivating is the same write with `true`; both
/// directions are idempotent.
pub async fn admin_set_account_active(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let want = req
        .get("is_active")
        .and_then(|v| v.as_bool())
        .ok_or_else(|| {
            AppError::BadRequest(
                "is_active must be true (reactivate) or false (suspend)".to_string(),
            )
        })?;

    if !want && Some(id) == Uuid::parse_str(claims.aid.trim()).ok() {
        return Err(AppError::Forbidden(
            "refusing to suspend the account you are signed in as".to_string(),
        ));
    }

    let row: Option<(String, String)> =
        sqlx::query_as("SELECT name, account_slug FROM accounts WHERE id = $1")
            .bind(id)
            .fetch_optional(&state.db)
            .await?;

    let (name, slug) = row.ok_or_else(|| AppError::NotFound("Account not found".to_string()))?;

    if !want {
        let hay = format!("{} {}", name, slug).to_lowercase();
        if let Some(hit) = PORTFOLIO_ACCOUNT_MARKERS.iter().find(|m| hay.contains(*m)) {
            return Err(AppError::Forbidden(format!(
                "refusing to suspend a portfolio company ({})",
                hit
            )));
        }
        if slug.trim().eq_ignore_ascii_case(PLATFORM_ACCOUNT_SLUG) {
            return Err(AppError::Forbidden(format!(
                "refusing to suspend this app's own workspace ({})",
                PLATFORM_ACCOUNT_SLUG
            )));
        }
    }

    let now_active: bool = sqlx::query_scalar(
        "UPDATE accounts SET is_active = $2, updated_at = NOW() WHERE id = $1 RETURNING is_active",
    )
    .bind(id)
    .bind(want)
    .fetch_one(&state.db)
    .await?;

    tracing::warn!(
        admin = %claims.sub,
        account_id = %id,
        account_slug = %slug,
        is_active = now_active,
        "admin changed an account's active flag"
    );

    Ok(Json(json!({
        "id": id.to_string(),
        "name": name,
        "account_slug": slug,
        "is_active": now_active,
        "message": if now_active {
            "Account reactivated — its users and API keys work again."
        } else {
            "Account suspended — every session and API key for it is refused 401, and its queued workflow steps stop advancing."
        },
    })))
}

/// The portfolio accounts are kept by rule (never deleted from any panel): SwiftImpact, ZaarHub
/// and Giraudy Capital each hold an account in EVERY app, plus whatever the platform itself flags.
///
/// This app carries NO `is_portfolio` column to read that from — measured on the live schema
/// 2026-10-10, `accounts` is (id, name, account_slug, is_active, created_at, updated_at,
/// industry_slug, footer_year, footer_company, retention_days, retention_purge_at,
/// active_industry_sources, icon, payment_provider, hexomatic_key, sort_order, plan_id, settings),
/// and `portfolio_companies` here is a per-account CHILD table, not a tenant marker — so the marker
/// is read off the name/slug exactly as the CoreSwift leg does.
const PORTFOLIO_ACCOUNT_MARKERS: [&str; 3] = ["swiftimpact", "zaarhub", "giraudy"];

/// This app's OWN workspace — the one account carrying the app's own name. It is not recreatable
/// from the panel, so it is refused by rule. Matched by EXACT slug, never as a substring, so the
/// probe workspaces (`workflowswift-verify-probe`, `workflowswift-…`) stay deletable.
const PLATFORM_ACCOUNT_SLUG: &str = "workflowswift";

/// POST /api/v1/admin/accounts/bulk-delete — retire several accounts in one call (kanban t_265ce9f9).
///
/// This is the same operation as `DELETE /api/v1/admin/accounts/{id}` below, batched: that route
/// ALREADY hard-deletes an account and everything hanging off it (measured on the live DB
/// 2026-10-10: all 47 foreign keys referencing `accounts` are `ON DELETE CASCADE`, so no
/// hand-rolled child sweep is needed), and it retires the account's `WFS <uuid>` n8n mirrors FIRST,
/// refusing the whole wipe when they cannot be retired. This arm keeps both properties and answers
/// PER ID, so one refused or missing id cannot sink the batch — the panel shows the reason next to
/// the row that was kept.
///
/// Three deletes are refused by rule and cannot be forced from the panel:
///   * the account the caller is SIGNED IN AS — that is a lockout, not a cleanup;
///   * a portfolio company (a name/slug carrying a portfolio marker);
///   * this app's own workspace (`account_slug = 'workflowswift'`).
pub async fn admin_bulk_delete_accounts(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let raw_ids = req
        .get("ids")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let caller = Uuid::parse_str(claims.aid.trim()).ok();
    let mut deleted: Vec<String> = Vec::new();
    let mut failed: Vec<serde_json::Value> = Vec::new();

    for v in raw_ids {
        let raw = v.as_str().unwrap_or_default().trim().to_string();
        let id = match Uuid::parse_str(&raw) {
            Ok(u) => u,
            Err(_) => {
                failed.push(json!({"id": raw, "error": "not a valid id"}));
                continue;
            }
        };

        if Some(id) == caller {
            failed.push(json!({
                "id": raw,
                "error": "refusing to delete the account you are signed in as"
            }));
            continue;
        }

        let row: Option<(String, String)> =
            sqlx::query_as("SELECT name, account_slug FROM accounts WHERE id = $1")
                .bind(id)
                .fetch_optional(&state.db)
                .await?;

        let (name, slug) = match row {
            Some(r) => r,
            None => {
                failed.push(json!({"id": raw, "error": "account not found"}));
                continue;
            }
        };

        let hay = format!("{} {}", name, slug).to_lowercase();
        if let Some(hit) = PORTFOLIO_ACCOUNT_MARKERS.iter().find(|m| hay.contains(*m)) {
            failed.push(json!({
                "id": raw,
                "error": format!("refusing to delete a portfolio company ({})", hit)
            }));
            continue;
        }

        if slug.trim().eq_ignore_ascii_case(PLATFORM_ACCOUNT_SLUG) {
            failed.push(json!({
                "id": raw,
                "error": format!(
                    "refusing to delete this app's own workspace ({})",
                    PLATFORM_ACCOUNT_SLUG
                )
            }));
            continue;
        }

        // HARD delete, so the n8n mirrors have to be retired FIRST — the same rule the single-id
        // route applies, and for the same reason (a `WFS <uuid>` orphan is a silent, permanent
        // leak). Refuse this id when they cannot be retired; the rest of the batch still runs.
        if let Err(e) =
            crate::handlers::workflow_handler::retire_account_n8n_mirrors(&state, id).await
        {
            failed.push(json!({
                "id": raw,
                "error": format!(
                    "refusing to delete account {}: its n8n `WFS <uuid>` mirrors must be retired first and could not be ({})",
                    id, e
                )
            }));
            continue;
        }

        sqlx::query("DELETE FROM n8n_account_config WHERE tenant_id = $1")
            .bind(id)
            .execute(&state.db)
            .await
            .ok();

        match sqlx::query("DELETE FROM accounts WHERE id = $1")
            .bind(id)
            .execute(&state.db)
            .await
        {
            Ok(r) if r.rows_affected() == 0 => {
                failed.push(json!({"id": raw, "error": "account not found"}))
            }
            Ok(_) => deleted.push(raw),
            Err(e) => failed.push(json!({"id": raw, "error": e.to_string()})),
        }
    }

    let status = if failed.is_empty() {
        "deleted"
    } else if deleted.is_empty() {
        "failed"
    } else {
        "partial"
    };

    Ok(Json(json!({
        "status": status,
        "deleted": deleted.len(),
        "deleted_ids": deleted,
        "failed": failed,
    })))
}

/// PUT /api/v1/admin/accounts/:id/retention — override account retention
pub async fn admin_set_account_retention(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let retention_days = req
        .get("retention_days")
        .and_then(|v| v.as_i64())
        .ok_or_else(|| AppError::Validation("retention_days is required".to_string()))?
        as i32;

    let purge_at = req
        .get("purge_at")
        .and_then(|v| v.as_str())
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&chrono::Utc));

    if retention_days < 1 {
        return Err(AppError::Validation(
            "retention_days must be at least 1".to_string(),
        ));
    }

    sqlx::query("UPDATE accounts SET retention_days = $1, retention_purge_at = $2 WHERE id = $3")
        .bind(retention_days)
        .bind(purge_at)
        .bind(id)
        .execute(&state.db)
        .await?;

    Ok(Json(json!({
        "message": "Account retention updated",
        "retention_days": retention_days
    })))
}

/// POST /api/v1/admin/accounts/:id/credits — move a workspace's credit balance by hand.
///
/// WHY THIS EXISTS (2026-11-09): every credit movement this app shipped is a SIGNUP grant,
/// workflow USAGE, a rollover, or the resolve of a `credit_pack_request` ticket. None of them can
/// CORRECT a balance — a refund, a goodwill top-up, or reversing a grant that went to the wrong
/// workspace had no route at all, so the operator had to open SQL — while the customer's own
/// `/credits/deduct` is tenant-scoped and can only SPEND. This writes the same row every other
/// movement writes (`credit_transactions`), because the balance the run gate enforces, the history
/// the customer reads and the figure the operator's account list prints are all `SUM(amount)` over
/// that one ledger.
///
/// Refusals are 4xx and NOTHING is written: a zero amount, a note shorter than 3 characters (an
/// unexplained money movement is not auditable), an account that does not exist, and a deduction
/// larger than the balance (credits are not a debt).
pub async fn admin_adjust_credits(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let amount = req.get("amount").and_then(|v| v.as_i64()).ok_or_else(|| {
        AppError::Validation("amount is required (a signed whole number of credits)".to_string())
    })?;
    if amount == 0 {
        return Err(AppError::Validation(
            "amount must not be zero — there is nothing to record".to_string(),
        ));
    }
    const MAX_ADJUST: i64 = 1_000_000;
    if amount.abs() > MAX_ADJUST {
        return Err(AppError::Validation(format!(
            "amount must be within +/-{MAX_ADJUST} credits in one adjustment"
        )));
    }
    let note = req
        .get("note")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if note.chars().count() < 3 {
        return Err(AppError::Validation(
            "note is required — say why the balance is moving (at least 3 characters)".to_string(),
        ));
    }
    if note.chars().count() > 200 {
        return Err(AppError::Validation(
            "note: 200 characters at most".to_string(),
        ));
    }

    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM accounts WHERE id = $1)")
        .bind(id)
        .fetch_one(&state.db)
        .await?;
    if !exists {
        return Err(AppError::NotFound("No account with that id".to_string()));
    }

    // Who moved the money: the ledger line has to name a person, not only an id.
    let admin_email: String =
        sqlx::query_scalar("SELECT COALESCE(email, '') FROM users WHERE id = $1")
            .bind(Uuid::parse_str(&claims.sub).unwrap_or(Uuid::nil()))
            .fetch_optional(&state.db)
            .await?
            .unwrap_or_default();

    let before: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount), 0) FROM credit_transactions WHERE tenant_id = $1",
    )
    .bind(id)
    .fetch_one(&state.db)
    .await?;
    let after = before + amount;
    if after < 0 {
        return Err(AppError::Validation(format!(
            "That would leave the workspace at {after} credits. It has {before}, so at most {} can be removed.",
            before.max(0)
        )));
    }

    let tx_id = Uuid::new_v4();
    let description = if admin_email.is_empty() {
        format!("Admin adjustment: {note}")
    } else {
        format!("Admin adjustment by {admin_email}: {note}")
    };
    sqlx::query(
        r#"INSERT INTO credit_transactions (id, tenant_id, amount, transaction_type, description)
           VALUES ($1, $2, $3, 'admin_adjust', $4)"#,
    )
    .bind(tx_id)
    .bind(id)
    .bind(amount as i32)
    .bind(&description)
    .execute(&state.db)
    .await?;

    Ok(Json(json!({
        "message": if amount > 0 {
            format!("Added {amount} credits")
        } else {
            format!("Removed {} credits", -amount)
        },
        "transaction_id": tx_id.to_string(),
        "amount": amount,
        "balance_before": before,
        "balance": after,
    })))
}

/// PUT /api/v1/admin/accounts/:id/plan — put an account on a plan (platform admin only).
///
/// This is the only supported way to change which tier an account is entitled to. Before it
/// existed there was none at all: `billing.enabled` is false (no self-serve checkout), the
/// admin console only CRUDs the tier *definitions*, and the resolver in `features.rs` reads the
/// newest active `account_plans` row first. So a signup that landed on `free` — and `free`
/// denies `api_access` — could only be moved by hand-written SQL, which made
/// `POST /api/v1/api-keys` a permanent 402 for that account.
///
/// Deliberately does NOT write `accounts.plan_id`: that column is the signup default and the
/// resolver consults it only when the account has NO active plan row, so writing both would
/// create a second, silently-diverging source of truth. It also does not touch any tier's
/// contents — what a plan grants is a product/pricing decision, not this route's business.
pub async fn admin_assign_plan(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let slug = req
        .get("plan_slug")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::Validation("plan_slug is required".to_string()))?;

    let exists =
        sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM accounts WHERE id = $1)")
            .bind(id)
            .fetch_one(&state.db)
            .await
            .unwrap_or(false);
    if !exists {
        return Err(AppError::NotFound("Account not found".to_string()));
    }

    let plan: Option<(Uuid, String, Option<String>)> = sqlx::query_as(
        "SELECT id, slug, name FROM plan_tiers WHERE slug = $1 AND is_active = true",
    )
    .bind(&slug)
    .fetch_optional(&state.db)
    .await?;
    let (plan_id, plan_slug, plan_name) =
        plan.ok_or_else(|| AppError::Validation(format!("No active plan with slug '{slug}'")))?;

    // WHAT THE WORKSPACE IS LEAVING — read BEFORE the swap, so the customer is only told about a
    // plan that actually moved (kanban t_e12d2e73).
    let previous_plan_id = crate::handlers::plan_handler::assigned_plan_id(&state.db, id).await;

    let mut tx = state.db.begin().await?;

    // Supersede whatever the account is on now, so the resolver (newest active row first) can
    // never be ambiguous about which tier applies. `status` is a plain varchar with no enum
    // constraint; 'superseded' is the only non-'active' value this code writes. `is_active` is
    // the legacy boolean the table carries alongside `status` and is cleared here too: nothing
    // used to write it at all, so a superseded row stayed `is_active = true` forever and any
    // reader filtering on the flag (there was one, credit_handler's next_reset) saw two live
    // rows. Migration 057 aligns the two columns for existing history and puts a partial unique
    // index on (aid) WHERE status = 'active' so the invariant is enforced by the database, not
    // by convention.
    sqlx::query(
        "UPDATE account_plans SET status = 'superseded', is_active = false, expires_at = NOW() \
         WHERE tenant_id = $1 AND status = 'active'",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;

    // Plain INSERT, never `ON CONFLICT (tenant_id, plan_id)`: account_plans carries only its PK plus a
    // non-unique index on tenant_id, so that conflict target is a guaranteed 500. (Migration 057 adds a
    // PARTIAL unique index on (tenant_id) WHERE status = 'active' - targeting that from an upsert would
    // need the predicate repeated in the conflict target, which is why this stays a plain INSERT
    // inside a superseding transaction.)
    sqlx::query(
        "INSERT INTO account_plans (tenant_id, plan_id, status, started_at) \
         VALUES ($1, $2, 'active', NOW())",
    )
    .bind(id)
    .bind(plan_id)
    .execute(&mut *tx)
    .await?;

    // FUND THE PLAN — an assignment that leaves the workspace at 0 credits cannot run anything
    // (kanban t_b0774174). ONE shared rule, gated on an empty ledger so a later plan move never
    // re-credits this workspace.
    crate::handlers::credit_handler::grant_plan_welcome_credits(&mut tx, id, plan_id).await?;

    tx.commit().await?;

    tracing::info!(account = %id, plan = %plan_slug, "Platform admin moved an account onto a plan");

    // TELL THE CUSTOMER THEY WERE MOVED (kanban t_e12d2e73). This install sells nothing through a
    // payment provider, so the operator's click IS the purchase — and it used to be silent. Best
    // effort by design: the plan is already committed, so a mail failure never fails the assignment;
    // the answer carries what happened so the console can say it in plain English.
    let (notified, notify_reason) =
        crate::handlers::plan_handler::notify_plan_change(&state, id, plan_id, previous_plan_id)
            .await;

    Ok(Json(json!({
        "message": "Plan updated",
        "account_id": id.to_string(),
        "plan": { "slug": plan_slug, "name": plan_name },
        "notified": notified,
        "notify_reason": notify_reason,
    })))
}

/// GET /api/v1/admin/usage — aggregated usage stats per account
/// Shows credit balance, workflow runs, n8n provisioned status and the PLAN TIER the gates
/// enforce for that workspace (resolved exactly as `/admin/accounts` resolves it).
pub async fn admin_usage_dashboard(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    // FLEET MACHINERY IS NOT A CUSTOMER — this screen counted it as one (measured live 2026-11-01).
    //
    // `/admin/accounts` has held probe rows back since 2026-10-21 (the `probe_harness` tag) and
    // since 2026-10-31 (an owner on a reserved/harness address), and publishes `?include_probe=1`
    // to show them. This dashboard — the operator's one view of "how many workspaces are out
    // there" — applied neither arm: it answered **12 workspaces** where the Accounts screen showed
    // **9**, the extra three being the two tenancy canaries (`probe-canary-a/b@swiftsoftware.dev`)
    // and a `verify-fixture-…@swiftsoftware.dev` harness workspace. So the platform's headline
    // customer count, the per-account table and the plan picker beside it all presented test
    // machinery as paying customers, and the two screens disagreed about the same rows.
    //
    // Both arms are reused here rather than re-invented: the `probe_harness` tag predicate (with
    // the `CNRY` canary fixtures deliberately kept visible, as the list does), and
    // `owner_is_fleet_machinery` for the owner address. They are applied in Rust after ONE
    // unfiltered read so `probe_hidden` can report how many rows were withheld — a total that is
    // silently short is the same defect in a different coat.
    let include_probe = params
        .get("include_probe")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);

    let rows = sqlx::query(
        r#"WITH resolved AS (
               SELECT a.id as tenant_id, a.name as account_name, a.created_at,
                      COALESCE(a.probe_harness, '') AS probe_harness,
                      COALESCE(
                          (SELECT ap.plan_id FROM account_plans ap
                            WHERE ap.tenant_id = a.id AND ap.status = 'active'
                            ORDER BY ap.started_at DESC LIMIT 1),
                          a.plan_id,
                          (SELECT pt.id FROM plan_tiers pt WHERE pt.is_active = true
                            ORDER BY pt.price_monthly ASC NULLS LAST, pt.name ASC,
                                     pt.created_at ASC LIMIT 1)
                      ) AS plan_id
               FROM accounts a
           )
           SELECT r.tenant_id, r.account_name, r.created_at, r.probe_harness,
            COALESCE(ct.balance, 0) as credits_balance,
            COALESCE(wf.run_count, 0) as workflows_run,
            CASE WHEN n8n.tenant_id IS NOT NULL THEN true ELSE false END as n8n_provisioned,
            p.name as plan_name,
            p.slug as plan_slug,
            (SELECT u.email FROM users u WHERE u.tenant_id = r.tenant_id
             ORDER BY CASE WHEN u.role IN ('owner','company_admin','admin','super_admin')
                           THEN 0 ELSE 1 END,
                      u.created_at ASC
             LIMIT 1) AS owner_email
           FROM resolved r
           LEFT JOIN (
               SELECT tenant_id, SUM(amount) as balance
               FROM credit_transactions
               GROUP BY tenant_id
           ) ct ON ct.tenant_id = r.tenant_id
           LEFT JOIN (
               SELECT tenant_id, COUNT(*) as run_count
               FROM workflow_instances
               GROUP BY tenant_id
           ) wf ON wf.tenant_id = r.tenant_id
           LEFT JOIN n8n_account_config n8n ON n8n.tenant_id = r.tenant_id
           LEFT JOIN plan_tiers p ON p.id = r.plan_id
           ORDER BY r.created_at DESC"#,
    )
    .fetch_all(&state.db)
    .await?;

    let mut result = Vec::new();
    let mut hidden = 0usize;
    for row in &rows {
        let aid: Uuid = row.try_get("tenant_id")?;
        let account_name: Option<String> = row.try_get("account_name").ok();
        // The account's OWNER address — the same arm `/admin/accounts` judges, and the reason a
        // row can be fleet machinery even though no harness ever tagged it (the two tenancy
        // canaries are minted by a cron monitor, not by the tagged signup door).
        let owner_email: Option<String> = row.try_get("owner_email").ok().flatten();
        let probe_harness: String = row.try_get("probe_harness").unwrap_or_default();
        let reserved_owner = owner_email
            .as_deref()
            .map(owner_is_fleet_machinery)
            .unwrap_or(false);
        // Two independent arms, the same pair the Accounts list applies: an owner on a reserved /
        // harness address, or a `probe_harness` tag written by the tagged signup door. The `CNRY`
        // tag is the tenancy-canary fixture, which the list deliberately KEEPS visible so it stays
        // deletable by eye — match that, or the two screens disagree again.
        let canary_fixture = probe_harness.to_ascii_uppercase().starts_with("CNRY");
        let machinery = reserved_owner || (!probe_harness.is_empty() && !canary_fixture);
        if machinery && !include_probe {
            hidden += 1;
            continue;
        }
        let credits_balance: i64 = row.try_get("credits_balance").unwrap_or(0);
        let workflows_run: i64 = row.try_get("workflows_run").unwrap_or(0);
        let n8n_provisioned: bool = row.try_get("n8n_provisioned").unwrap_or(false);
        let created_at: chrono::DateTime<chrono::Utc> = row.try_get("created_at")?;
        // The tier the GATES enforce, resolved by the same expression /admin/accounts uses
        // (active subscription row -> accounts.plan_id -> cheapest active tier), so the plan an
        // operator reads here can never disagree with the plan a write is refused against.
        let plan_name: Option<String> = row.try_get("plan_name").ok();
        let plan_slug: Option<String> = row.try_get("plan_slug").ok();

        result.push(json!({
            "aid": aid.to_string(),
            "account_name": account_name,
            "owner_email": owner_email,
            "probe_harness": probe_harness,
            // true => this row is fleet machinery (a harness-minted workspace or an owner on a
            // reserved address). Only reachable with `?include_probe=1`, the same field the
            // Accounts list publishes, so the console can badge it instead of counting it.
            "reserved_owner": reserved_owner,
            "credits_balance": credits_balance,
            "workflows_run": workflows_run,
            "n8n_provisioned": n8n_provisioned,
            "plan_name": plan_name,
            "plan_slug": plan_slug,
            "created_at": created_at.to_rfc3339()
        }));
    }

    // `total` counts what the caller was SHOWN; `probe_hidden` says how many rows the default
    // answer held back, so the number on the screen is never silently short.
    Ok(Json(json!({
        "accounts": result,
        "total": result.len(),
        "probe_hidden": hidden,
    })))
}

// ── Admin Account Creation ──

/// POST /api/v1/admin/accounts/create
/// Only super_admin can call this. Creates a new account + user with role="user",
/// assigns a plan, and sends a welcome email with login credentials.
pub async fn admin_create_account(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    headers: axum::http::HeaderMap,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let name = req
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let email = req
        .get("email")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let account_name = req
        .get("account_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let plan_slug = req
        .get("plan_slug")
        .and_then(|v| v.as_str())
        .unwrap_or("starter")
        .to_string();
    let industry_slug = req
        .get("industry_slug")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    if name.is_empty() || email.is_empty() || account_name.is_empty() {
        return Err(AppError::Validation(
            "name, email, and account_name are required".to_string(),
        ));
    }

    // ── Address boundary (kanban t_09e76b27) ────────────────────────────────────────────────
    // Before the duplicate SELECT and long before the INSERT. `users.email` is the login identity
    // AND the only address this account's welcome mail (which carries the temporary password) can
    // ever reach, so a malformed value would mint a customer nobody can reach. Normalises
    // (trim + lowercase) as well as validates; the normalised value is checked, stored and mailed.
    let email = email_addr::normalize(&email).map_err(AppError::Validation)?;

    // Check for existing user by email
    let existing =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM users WHERE lower(email) = $1")
            .bind(&email)
            .fetch_one(&state.db)
            .await
            .unwrap_or(0);

    if existing > 0 {
        return Err(AppError::Duplicate(
            crate::auth::signup::EMAIL_ALREADY_EXISTS.to_string(),
        ));
    }

    // Resolve the plan BEFORE anything is created. The old order inserted the account + user and
    // SENT the welcome mail first, then looked the slug up and silently skipped `account_plans`
    // when it matched no plan — so a mistyped plan_slug answered 201 "created" with
    // email_sent=true over a tenant owned by NO plan (measured live 2026-10-11: HTTP 201,
    // account + user rows, 0 account_plans rows). Refuse instead, naming the slugs that exist,
    // and create nothing.
    let plan_id: Uuid = match sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM plan_tiers WHERE slug = $1 AND is_active = true",
    )
    .bind(&plan_slug)
    .fetch_optional(&state.db)
    .await?
    {
        Some(id) => id,
        None => {
            let valid: Vec<String> = sqlx::query_scalar(
                "SELECT slug FROM plan_tiers WHERE is_active = true ORDER BY slug",
            )
            .fetch_all(&state.db)
            .await?;
            return Err(AppError::Validation(format!(
                "unknown plan_slug '{}' — valid plans are: {}",
                plan_slug,
                valid.join(", ")
            )));
        }
    };

    // Create the account.
    // `slug` is NOT named here any more (kanban t_27bd3765): the column was dropped by
    // migrations/078_drop_accounts_slug_column.sql, and naming it would make this handler a
    // guaranteed ERROR 42703 on every admin account creation. The local was already fed from the
    // request's `account_slug`, so it is named for what it is now.
    let account_id = Uuid::new_v4();
    let account_slug = req
        .get("account_slug")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            account_name
                .to_lowercase()
                .replace(|c: char| !c.is_alphanumeric() && c != '-', "-")
                .trim_matches('-')
                .to_string()
        });

    // TWO CUSTOMERS MAY SHARE A NAME (cron 2026-10-31, measured live). `accounts.account_slug`
    // carries a UNIQUE constraint (`tenants_slug_key`, a legacy name), and this door wrote the slug
    // straight from the display name — so creating a second workspace called "Acme Corp" hit
    // `duplicate key value violates unique constraint "tenants_slug_key"`, which the handler
    // surfaced as `500 {"error":"Database error"}`. The operator was told nothing they could act on,
    // and the workspace was simply not created. Measured: two `POST /admin/accounts/create` calls
    // with the same `account_name` answered 201 then 500.
    //
    // A slug is an internal identifier, not the customer's name: the list, the mail and the console
    // all show `accounts.name`. So a collision is resolved the way the rest of the fleet resolves it
    // (see `portfolio_handler` / `portfolio_sync_handler`: CONCAT the id's first 8 chars), by
    // suffixing — not by refusing the operator's second customer. An explicitly supplied
    // `account_slug` is still honoured verbatim (the caller asked for that exact value).
    let account_slug = {
        let mut candidate = account_slug;
        let explicit = req.get("account_slug").and_then(|v| v.as_str()).is_some();
        if !explicit {
            let taken = sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM accounts WHERE account_slug = $1",
            )
            .bind(&candidate)
            .fetch_one(&state.db)
            .await?;
            if taken > 0 {
                candidate = format!(
                    "{}-{}",
                    candidate,
                    account_id.to_string().get(..8).unwrap_or("dup")
                );
            }
        }
        candidate
    };

    // NOT marked with `probe_harness` on purpose (kanban t_4a744754): an AUTHENTICATED admin-console create-account
    // door, not the served, unauthenticated signup that the `X-Swift-Harness` marker exists for.
    //
    // THE ADDRESS ARM IS STILL NEEDED HERE (cron 2026-10-31, measured live). A fleet harness that
    // provisions a workspace through THIS door with a test address used to leave the tag NULL — so the
    // operator's Accounts list, which hides tagged rows, presented it as a customer. Measured: the
    // account `Verify Fixture` (owner `verify-fixture-5d797d8e@swiftsoftware.dev`, created by a
    // `hermes verify` run on 2026-10-28) sat among twelve real workspaces and could not be told from
    // one. `probe_harness::for_signup` already returns the header marker when a harness sends one and
    // otherwise attributes by the OWNER ADDRESS — a fleet test/reserved domain only. A real customer's
    // address is on neither list, so their workspace is byte-identical to before: no tag, no hidden
    // row. Same rule the signup door applies, so the two doors cannot drift.
    let probe_harness = crate::probe_harness::for_signup(&headers, &email);
    sqlx::query(
        r#"INSERT INTO accounts (id, name, account_slug, probe_harness)
           VALUES ($1, $2, $3, $4)"#,
    )
    .bind(account_id)
    .bind(&account_name)
    .bind(&account_slug)
    .bind(&probe_harness)
    .execute(&state.db)
    .await?;

    // Assign the plan to the account. Plain INSERT, not
    // `ON CONFLICT (tenant_id, plan_id)`: the live account_plans table has no unique or exclusion
    // constraint on (tenant_id, plan_id) — only its PK on id — so that clause made every call to
    // this handler a 500 ("no unique or exclusion constraint matching the ON CONFLICT
    // specification"). account_id here is a brand-new Uuid, so there is nothing to conflict
    // with; this mirrors what `register` already does (auth/handlers.rs).
    sqlx::query(
        r#"INSERT INTO account_plans (tenant_id, plan_id, status, started_at)
           VALUES ($1, $2, 'active', NOW())"#,
    )
    .bind(account_id)
    .bind(plan_id)
    .execute(&state.db)
    .await?;

    // Set industry if provided
    if !industry_slug.is_empty() {
        // The industry has to exist before an account can be tagged with it.
        let industry_exists: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM industries WHERE slug = $1")
                .bind(&industry_slug)
                .fetch_optional(&state.db)
                .await?
                .flatten();

        if industry_exists.is_some() {
            // `account_industries` is keyed by (aid, industry_slug) — that is the UNIQUE index
            // (`account_industries_aid_industry_slug_key`) and the pair every other writer
            // (auth/handlers.rs, workspace_handler.rs, industry_handler.rs) and every reader uses.
            // `account_id` / `industry_id` are not columns of this table; naming them made this
            // block a guaranteed ERROR 42703 on account creation (kanban t_b9c74751).
            // DO NOTHING keeps the old behaviour exactly — an existing row is left untouched, so an
            // industry the account deactivated is not silently re-activated — without the
            // check-then-insert race the deleted COUNT query carried.
            sqlx::query(
                r#"INSERT INTO account_industries (tenant_id, industry_slug) VALUES ($1, $2)
                   ON CONFLICT (tenant_id, industry_slug) DO NOTHING"#,
            )
            .bind(account_id)
            .bind(&industry_slug)
            .execute(&state.db)
            .await?;
        }
    }

    // Generate temp password and create user. Off the reactor, under the shared Argon2
    // semaphore (auth::api_key_auth::argon2_hash) — same bound as every other hash site.
    let temp_password = Uuid::new_v4().to_string();
    let hash = crate::auth::api_key_auth::argon2_hash(temp_password.clone()).await?;

    let user_id = Uuid::new_v4();
    let now = chrono::Utc::now();

    sqlx::query(
        r#"INSERT INTO users (id, tenant_id, email, password_hash, name, role, is_active, created_at, updated_at)
           VALUES ($1, $2, $3, $4, $5, 'user', true, $6, $6)"#,
    )
    .bind(user_id)
    .bind(account_id)
    .bind(&email)
    .bind(&hash)
    .bind(&name)
    .bind(now)
    .execute(&state.db)
    .await
    // The case-insensitive `users_email_lower_unique` backstop (kanban t_e14c6243): a racer that
    // passed the pre-check above but lost at INSERT must answer the SAME refusal sentence, never a
    // bare 500.
    .map_err(|e| {
        if let sqlx::Error::Database(ref db_err) = e {
            if matches!(
                db_err.constraint(),
                Some("users_aid_email_key" | "users_email_lower_unique")
            ) {
                return AppError::Duplicate(crate::auth::signup::EMAIL_ALREADY_EXISTS.to_string());
            }
        }
        AppError::from(e)
    })?;

    // Send welcome email
    let email_result = crate::email::send_email(
        &state,
        Some(account_id),
        &email,
        "welcome",
        &json!({
            "name": name,
            "email": email,
            "password": temp_password,
            "app_url": "https://app.workflowswift.com",
        }),
    )
    .await;

    match email_result {
        Ok(_) => tracing::info!("Welcome email sent to {}", email),
        Err(ref e) => tracing::error!("Failed to send welcome email to {}: {}", email, e),
    }

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "status": "created",
            "account_id": account_id,
            "user_id": user_id,
            "email": email,
            "temporary_password": temp_password,
            "email_sent": email_result.as_ref().ok().is_some(),
        })),
    ))
}

// ── Admin Email Template Management ──

/// GET /api/v1/admin/email-templates — list all email templates
pub async fn admin_list_email_templates(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let rows = sqlx::query(
        r#"SELECT id, name, subject, body, html_body, template_type, is_html, is_default,
                      created_at, updated_at
           FROM email_templates ORDER BY name ASC"#,
    )
    .fetch_all(&state.db)
    .await?;

    let mut result = Vec::new();
    for row in &rows {
        let id: Uuid = row.try_get("id")?;
        let name: String = row.try_get("name")?;
        let subject: Option<String> = row.try_get("subject").ok();
        // The WORDING is what this screen exists to change, and the console cannot show an
        // input it never received (kanban t_ws-mailtpl, measured live 2026-10-14): without
        // these two the panel's Edit opened with empty body boxes over templates whose
        // wording is stored and sent.
        let body: Option<String> = row.try_get("body").ok();
        let html_body: Option<String> = row.try_get("html_body").ok();
        let template_type: Option<String> = row.try_get("template_type").ok();
        let is_html: Option<bool> = row.try_get("is_html").ok();
        let is_default: Option<bool> = row.try_get("is_default").ok();
        let created_at: chrono::DateTime<chrono::Utc> = row.try_get("created_at")?;
        let updated_at: chrono::DateTime<chrono::Utc> = row.try_get("updated_at")?;

        result.push(json!({
            "id": id.to_string(),
            "name": name,
            "subject": subject,
            "body": body,
            "html_body": html_body,
            "template_type": template_type,
            "is_html": is_html,
            "is_default": is_default,
            "created_at": created_at.to_rfc3339(),
            "updated_at": updated_at.to_rfc3339(),
        }));
    }

    Ok(Json(json!({"templates": result, "count": result.len()})))
}

/// GET /api/v1/admin/email-templates/types — the template types this app sends, the merge fields
/// each one fills, and whether a stored (editable) row exists for it.
///
/// The console cannot invent this. `render_template` substitutes only the keys a caller binds, so a
/// template naming a field nobody binds is delivered with the placeholder left in the message (the
/// sender WARNs about the leftovers, after the customer has already been sent one). Every list below
/// is taken from the app's own `send_email(...)` call sites, plus the three keys `render_template`
/// always binds.
pub async fn admin_email_template_types(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    // Which types already have a row an operator can edit HERE, and which still use the built-in
    // wording. Read from the same table the sender resolves against.
    let stored: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT template_type FROM email_templates WHERE template_type IS NOT NULL",
    )
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();

    // (type, what it is, the fields that call site binds)
    let specs: [(&str, &str, &[&str]); 11] = [
        (
            "welcome",
            "A new account's login details.",
            &["name", "email", "password", "plan_name"],
        ),
        (
            "password_reset",
            "The reset link a signed-out user asked for.",
            &["name", "token"],
        ),
        (
            "email_change",
            "Confirms a new email address and carries its link.",
            &["name", "new_email", "token", "link"],
        ),
        (
            "team_invite",
            "An invitation to join a workspace.",
            &["name", "email", "password", "account_name"],
        ),
        (
            "purchase_confirmed",
            "A paid plan's receipt.",
            &["name", "email", "plan_name"],
        ),
        (
            "plan_request_receipt",
            "Acknowledges a plan request (nothing is charged).",
            &["name", "ticket_subject"],
        ),
        (
            "plan_request_operator_alert",
            "Tells the operator a plan was requested.",
            &["requester", "workspace", "plan", "admin_url"],
        ),
        (
            "ticket_update",
            "A support ticket's reply or status change.",
            &[
                "name",
                "ticket_id",
                "ticket_subject",
                "reply",
                "plan_name",
                "public_visitor",
            ],
        ),
        (
            "workflow_notify",
            "A workflow's own notification email.",
            &["name", "email", "subject"],
        ),
        (
            "email_test",
            "The test message from Admin > Settings > Email.",
            &["name"],
        ),
        (
            "branding_preview",
            "The preview of an account's branding.",
            &["name", "email"],
        ),
    ];

    let types: Vec<serde_json::Value> = specs
        .iter()
        .map(|(t, what, fields)| {
            let mut merge: Vec<&str> = fields.to_vec();
            // `render_template` binds these three on EVERY send, whatever the caller passed.
            for universal in ["app_name", "app_url", "login_url"] {
                if !merge.contains(&universal) {
                    merge.push(universal);
                }
            }
            json!({
                "type": t,
                "description": what,
                "merge_fields": merge,
                "editable": stored.iter().any(|s| s == t),
            })
        })
        .collect();

    Ok(Json(json!({ "types": types, "count": types.len() })))
}

/// POST /api/v1/admin/email-templates — create a new email template
pub async fn admin_create_email_template(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let name = req
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let template_type = req
        .get("template_type")
        .and_then(|v| v.as_str())
        .unwrap_or("custom")
        .to_string();
    let subject = req.get("subject").and_then(|v| v.as_str());
    let body = req.get("body").and_then(|v| v.as_str());
    let html_body = req.get("html_body").and_then(|v| v.as_str());
    let is_html = req.get("is_html").and_then(|v| v.as_bool()).unwrap_or(true);
    let is_default = req
        .get("is_default")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    if name.is_empty() {
        return Err(AppError::Validation(
            "Template name is required".to_string(),
        ));
    }

    let template_id = Uuid::new_v4();
    // The system scope — a template owned by no account — is `aid IS NULL`. It is BOUND, not written
    // into the query text: gate rule 5a (class 5) forbids a UUID literal inside SQL, and
    // UUID-into-TEXT is how a hand-copied row id silently outlives the row it named. Until
    // migrations/070_email_templates_aid_fk.sql this bound `Uuid::nil()`, the sentinel the seeded
    // system rows carried; that file normalises the sentinel to NULL and then arms
    // `email_templates_aid_fkey` (ON DELETE CASCADE), so a nil-UUID bind would now raise 23503 and
    // NULL is the value the column is meant to hold. The row this writes sits in the same place the
    // partial unique index always put it: COALESCE(tenant_id, nil-uuid) over `tenant_id IS NULL AND is_default`.
    // The sibling `email_templates_handler::create` that bound the same value is GONE (kanban
    // t_00e7b709): its INSERT omitted `template_type`/`subject`, so it never wrote a row, and this
    // super-admin-gated family is now the app's ONLY email-template create path.
    let aid = None::<Uuid>;
    sqlx::query(
        r#"INSERT INTO email_templates (id, tenant_id, name, subject, body, html_body, template_type, is_html, is_default)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)"#,
    )
    .bind(template_id)
    .bind(aid)
    .bind(&name)
    .bind(subject)
    .bind(body)
    .bind(html_body)
    .bind(&template_type)
    .bind(is_html)
    .bind(is_default)
    .execute(&state.db)
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(json!({"id": template_id.to_string(), "status": "created"})),
    ))
}

/// PUT /api/v1/admin/email-templates/{id} — update an email template
pub async fn admin_update_email_template(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(template_id): Path<Uuid>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let existing =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM email_templates WHERE id = $1")
            .bind(template_id)
            .fetch_one(&state.db)
            .await
            .unwrap_or(0);

    if existing == 0 {
        return Err(AppError::NotFound("Email template not found".to_string()));
    }

    if let Some(name) = req.get("name").and_then(|v| v.as_str()) {
        sqlx::query("UPDATE email_templates SET name = $1 WHERE id = $2")
            .bind(name)
            .bind(template_id)
            .execute(&state.db)
            .await?;
    }
    if let Some(subject) = req.get("subject").and_then(|v| v.as_str()) {
        sqlx::query("UPDATE email_templates SET subject = $1 WHERE id = $2")
            .bind(subject)
            .bind(template_id)
            .execute(&state.db)
            .await?;
    }
    if let Some(body) = req.get("body").and_then(|v| v.as_str()) {
        sqlx::query("UPDATE email_templates SET body = $1 WHERE id = $2")
            .bind(body)
            .bind(template_id)
            .execute(&state.db)
            .await?;
    }
    if let Some(html_body) = req.get("html_body").and_then(|v| v.as_str()) {
        sqlx::query("UPDATE email_templates SET html_body = $1 WHERE id = $2")
            .bind(html_body)
            .bind(template_id)
            .execute(&state.db)
            .await?;
    }
    if let Some(is_html) = req.get("is_html").and_then(|v| v.as_bool()) {
        sqlx::query("UPDATE email_templates SET is_html = $1 WHERE id = $2")
            .bind(is_html)
            .bind(template_id)
            .execute(&state.db)
            .await?;
    }
    if let Some(template_type) = req.get("template_type").and_then(|v| v.as_str()) {
        sqlx::query("UPDATE email_templates SET template_type = $1 WHERE id = $2")
            .bind(template_type)
            .bind(template_id)
            .execute(&state.db)
            .await?;
    }

    sqlx::query("UPDATE email_templates SET updated_at = NOW() WHERE id = $1")
        .bind(template_id)
        .execute(&state.db)
        .await?;

    Ok(Json(json!({"status": "updated"})))
}

/// DELETE /api/v1/admin/email-templates/{id} — delete an email template
pub async fn admin_delete_email_template(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(template_id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let existing =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM email_templates WHERE id = $1")
            .bind(template_id)
            .fetch_one(&state.db)
            .await
            .unwrap_or(0);

    if existing == 0 {
        return Err(AppError::NotFound("Email template not found".to_string()));
    }

    sqlx::query("DELETE FROM email_templates WHERE id = $1")
        .bind(template_id)
        .execute(&state.db)
        .await?;

    Ok(Json(json!({"status": "deleted"})))
}

// ── Helper ──

/// POST /api/v1/impersonate — generate JWT for impersonating a tenant.
///
/// Super-admin only: without the gate ANY authenticated caller could mint a token for ANY
/// tenant (a cross-tenant takeover). The tenant registry is `accounts` — the table the rest of
/// the app uses (the legacy `tenants` table has 0 rows, so the lookup could never match).
pub async fn admin_impersonate(
    Extension(claims): Extension<Claims>,
    State(state): State<AppState>,
    Json(body): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let target_tenant_id = body
        .get("tenant_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::BadRequest("tenant_id is required".into()))?;

    let tid = Uuid::parse_str(target_tenant_id)
        .map_err(|_| AppError::BadRequest("Invalid tenant_id".into()))?;

    // Check the account (tenant) exists
    let _tenant_name: String = sqlx::query_scalar("SELECT name FROM accounts WHERE id = $1")
        .bind(tid)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("Tenant not found".into()))?;

    // Find a user in this tenant
    let user: Option<(String, String)> =
        sqlx::query_as("SELECT id::text, name FROM users WHERE tenant_id = $1 LIMIT 1")
            .bind(tid)
            .fetch_optional(&state.db)
            .await?;

    let (user_id, user_name) = match user {
        Some(u) => u,
        None => return Err(AppError::NotFound("No user found in this tenant".into())),
    };

    let now = chrono::Utc::now().timestamp() as usize;
    let imp_claims = Claims {
        sub: user_id,
        aid: target_tenant_id.to_string(),
        role: "impersonated".to_string(),
        // An impersonation session is not a signup door: it may never claim the minted-password
        // privilege that `set_initial_password` accepts.
        pwd_minted: false,
        exp: now + 900,
        iat: now,
        perm_is_super_admin: Some(false),
        wsid: None,
        via_api_key: false,
        key_name: None,
        key_id: None,
    };

    let token = jsonwebtoken::encode(
        &jsonwebtoken::Header::default(),
        &imp_claims,
        &jsonwebtoken::EncodingKey::from_secret(state.config.jwt_secret.as_bytes()),
    )
    .map_err(|e| AppError::Internal(format!("JWT encode error: {}", e)))?;

    Ok(Json(serde_json::json!({
        "impersonation_token": token,
        "tenant_id": target_tenant_id,
        "user_name": user_name,
        "expires_in": 900
    })))
}

/// POST /api/v1/stop-impersonation
pub async fn admin_stop_impersonation() -> ApiResult<impl IntoResponse> {
    Ok(Json(serde_json::json!({
        "status": "impersonation_stopped",
        "note": "Drop impersonation token"
    })))
}

/// POST /api/v1/admin/settings/email/test — send a REAL test message through the
/// provider saved in Admin > Settings > Email.
///
/// The provider's actual outcome is returned (never a fabricated "OK"), so the
/// admin can prove a configuration works after entering the credentials. When
/// nothing is configured the send is skipped and the reason is reported.
pub async fn test_email_settings(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let to = req
        .get("to")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if !to.contains('@') {
        return Err(AppError::Validation(
            "a valid recipient email is required".to_string(),
        ));
    }

    let vars = json!({
        "name": "Admin",
        "app_url": "https://app.workflowswift.com"
    });

    // The operator's diagnostic renders no template and resolves the GLOBAL provider, so it is
    // deliberately NOT branded (`None`): there is no account context here (see the branding skill).
    //
    // A press aimed at a reserved/harness address is a NON-SEND — the send layer suppresses it before
    // any provider request and records it as `withheld`. Answering "sent" here contradicted the
    // panel's own "Last email was NOT SENT" banner on the same screen, so the response now names the
    // truth while STILL going through `send_email` (which is what writes the history row).
    let withheld = crate::security::probe_addr::harness_domain(&to).map(str::to_string);
    match crate::email::send_email(&state, None, &to, "email_test", &vars).await {
        Ok(_) => match withheld {
            Some(domain) => Ok(Json(json!({
                "status": "withheld",
                "to": to,
                "detail": format!(
                    "'{domain}' is a reserved/harness address, so nothing was sent and no provider was contacted"
                ),
            }))),
            None => Ok(Json(json!({ "status": "sent", "to": to }))),
        },
        Err(e) => Ok(Json(json!({ "status": "error", "detail": e }))),
    }
}

/// POST /api/v1/admin/settings/sms/test — send a REAL test message through the provider saved in
/// Admin > Settings > SMS (kanban t_d3ff37ef).
///
/// The same contract as the email test: the provider's OWN outcome is returned, never a fabricated
/// "OK", so an admin can prove a configuration after entering the credentials. The number is
/// normalised to E.164 first, because that is the only shape this product dials.
pub async fn test_sms_settings(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let to = req
        .get("to")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    crate::sms::normalize_phone(&to).map_err(AppError::Validation)?;

    match crate::sms::send_sms(
        &state,
        &to,
        "WorkflowSwift: your SMS provider is configured.",
    )
    .await
    {
        Ok(()) => Ok(Json(json!({ "status": "sent", "to": to }))),
        // A WITHHELD NUMBER IS NOT A CONFIGURATION ERROR (2026-11-22). Nothing was attempted, and
        // no credential would make the NANP fiction block deliverable, so the admin is told what
        // actually happened instead of being sent hunting for a broken key.
        Err(e) if crate::sms::suppressed_reason(&e).is_some() => Ok(Json(
            json!({ "status": "suppressed", "to": to, "detail": e }),
        )),
        Err(e) => Ok(Json(json!({ "status": "error", "detail": e }))),
    }
}

/// `GET /api/v1/admin/email-log` — the last 50 transactional sends this installation attempted,
/// newest first (migration 091).
///
/// The Email Provider panel's `last_send_*` fields answer "what happened to the most recent
/// message?" and are overwritten by the next mail — so a credentials mail the provider refused at
/// signup used to disappear the moment any later send succeeded. This is the history behind that
/// one-line status: `withheld` = nothing was attempted (reserved/harness recipient), `failed` = the
/// transport refused it, `sent` = the provider accepted it.
///
/// THOSE `withheld` ROWS ARE NOT IN THE LIST (2026-10-23), with one deliberate exception (2026-12-07).
/// Every fleet probe signup writes one, so the tail was 49/50 harness addresses when measured live on
/// this app — the history could not answer the question it exists for ("did that customer ever get
/// their password?") because real attempts had been pushed out of the window by rows that were never
/// sends. The tail now lists real attempts only, and `withheld_7d` counts the harness rows that are
/// not shown, so nothing is silently dropped.
///
/// A do-not-mail refusal is DIFFERENT and IS shown: it is a non-send for a REAL recipient (the
/// customer who unsubscribed, or whose address hard-bounced onto the list), so the query re-admits
/// `withheld` rows whose `detail` names the do-not-mail list. `opt_out_7d` counts those separately so
/// the operator can tell a probe (invisible, counted in `withheld_7d`) from a person to act on.
pub async fn email_log(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;
    let rows = sqlx::query(
        "SELECT to_email, template, status, detail, created_at FROM email_send_log \
         WHERE status <> 'withheld' OR COALESCE(detail, '') LIKE '%do-not-mail list%' \
         ORDER BY created_at DESC LIMIT 50",
    )
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    let withheld: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM email_send_log \
          WHERE status = 'withheld' \
            AND COALESCE(detail, '') NOT LIKE '%do-not-mail list%' \
            AND created_at > NOW() - INTERVAL '7 days'",
    )
    .fetch_one(&state.db)
    .await
    .unwrap_or(0);
    let opt_out: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM email_send_log \
          WHERE status = 'withheld' \
            AND COALESCE(detail, '') LIKE '%do-not-mail list%' \
            AND created_at > NOW() - INTERVAL '7 days'",
    )
    .fetch_one(&state.db)
    .await
    .unwrap_or(0);
    let sends: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            json!({
                "to": r.get::<String, _>("to_email"),
                "template": r.get::<Option<String>, _>("template"),
                "status": r.get::<String, _>("status"),
                "detail": r.get::<Option<String>, _>("detail"),
                "at": r.get::<chrono::DateTime<chrono::Utc>, _>("created_at").to_rfc3339(),
            })
        })
        .collect();
    Ok(Json(json!({
        "sends": sends,
        "withheld_7d": withheld,
        "opt_out_7d": opt_out,
    })))
}

/// `POST /api/v1/admin/email-log/send-reset` — the operator's "this customer never got in" action.
///
/// The history above answers *what left this installation*; it gave the operator nothing to DO when
/// a customer says the credentials mail never arrived. Telling that customer to use "forgot
/// password" cannot work — no mail from this app reaches them, so that flow fails the same way.
///
/// This mints a fresh reset token for the identity behind the address the operator clicked and sends
/// the app's own `password_reset` template through [`crate::email::send_email`], the SAME door every
/// customer mail takes: one template lookup, one branding header, one transport, and the
/// reserved/harness suppression arm all behave identically. Parity with the arms FunnelSwift,
/// ADASwift, IncentiveSwift and MissedCall Respondr ship.
///
/// Body: `{"email": "<address>"}`. Every arm that is not a server fault answers 200 with a plain
/// sentence; `sent` is true only when the provider hand-off actually happened.
#[derive(Debug, serde::Deserialize)]
pub struct SendResetForLogRequest {
    pub email: String,
}

pub async fn admin_send_reset(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<SendResetForLogRequest>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;
    let wanted = req.email.trim().to_ascii_lowercase();
    if wanted.is_empty() {
        return Err(AppError::Validation(
            "An email address is required.".to_string(),
        ));
    }

    // The identity behind the address, resolved by the SAME key `forgot_password` uses, so the
    // operator's click and the customer's own request mint from the same place. An address that
    // maps to more than one login mints NOTHING here either: a token for an arbitrary row would
    // silently reset another workspace's identity.
    let found = crate::security::address_identity::resolve_address(
        &state.db,
        &wanted,
        |user: &crate::auth::models::User| user.password_hash.as_str(),
    )
    .await?;
    let user = match found {
        crate::security::address_identity::AddressIdentity::Unique(u) => u,
        crate::security::address_identity::AddressIdentity::Unknown => {
            return Ok(Json(json!({
                "sent": false,
                "reason": "no_account",
                "message": "No account uses that address, so there is nobody to send sign-in help to.",
            })));
        }
        crate::security::address_identity::AddressIdentity::Ambiguous { rows, .. } => {
            tracing::warn!(
                rows,
                "operator reset refused: one address maps to more than one identity"
            );
            return Ok(Json(json!({
                "sent": false,
                "reason": "ambiguous",
                "message": format!(
                    "That address is used by {rows} logins, so a reset cannot pick one automatically. Ask the customer to use the reset link on the sign-in page."
                ),
            })));
        }
    };

    let token = Uuid::new_v4().to_string();
    let expires_at = chrono::Utc::now() + chrono::Duration::hours(24);
    // Retire any link the customer may still be holding: two live reset links for one login is a
    // support-call generator. Same 24h window as `forgot_password`, so both routes agree and the
    // panel's sentence is true.
    sqlx::query("UPDATE password_resets SET used = true WHERE user_id = $1 AND used = false")
        .bind(user.id)
        .execute(&state.db)
        .await
        .ok();
    sqlx::query("INSERT INTO password_resets (user_id, token, expires_at) VALUES ($1, $2, $3)")
        .bind(user.id)
        .bind(crate::security::reset_token::hash(&token))
        .bind(expires_at)
        .execute(&state.db)
        .await?;

    // Decided BEFORE the attempt, because `send_email` reports a deliberately-withheld message as
    // `Ok(())` (nothing was attempted, so nothing failed). Reading the flag afterwards would let
    // the panel tell the operator "on its way" for mail that never left the box.
    let withheld = crate::security::probe_addr::harness_domain(&user.email);
    let attempt = crate::email::send_reset_email(&state, Some(user.aid), &user.email, &token).await;
    if let Some(domain) = withheld {
        return Ok(Json(json!({
            "sent": false,
            "withheld": true,
            "reason": "reserved_address",
            "message": format!(
                "{} is a reserved test address ('{}'), so nothing was sent. A reset link was still issued for it.",
                user.email, domain
            ),
        })));
    }
    match attempt {
        Ok(()) => Ok(Json(json!({
            "sent": true,
            "message": format!("A reset link is on its way to {}.", user.email),
        }))),
        Err(e) => Ok(Json(json!({
            "sent": false,
            "reason": "send_failed",
            "message": format!(
                "The provider refused the message: {}",
                e.chars().take(200).collect::<String>()
            ),
        }))),
    }
}

// ── Plan payment pages: re-open them NOW (2026-11-13) ─────────────────────────────────────────
//
// WHY THIS EXISTS. A tier's hosted payment page (`plan_tiers.checkout_url`) is proven ONCE, when
// the operator saves it (`require_hosted_payment_url_resolves` refuses a 404/410 at save time).
// Nothing ever looked again — and a provider can retire the page, or delete the checkout slug.
// That is exactly how this fleet's CRM lost every paid plan's checkout: the plans still read
// sellable while a buyer pressing Upgrade landed on a 404. This endpoint asks the question again
// on demand and answers per plan, so the console can put the verdict on the plan it belongs to.
// It is a READ of remote pages (one GET each) and writes nothing.

/// What ONE stored payment page answered, as the operator needs to see it.
///
/// `needs_browser` is deliberately its own verdict: a payment provider that answers 403 to a
/// script has NOT told us the page is dead, and calling that dead would train the operator to
/// ignore the check.
async fn probe_payment_page(client: &reqwest::Client, url: &str) -> (&'static str, Option<u16>) {
    match client.get(url).send().await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            if status == 404 || status == 410 {
                ("dead", Some(status))
            } else if (200..400).contains(&status) {
                ("ok", Some(status))
            } else {
                ("needs_browser", Some(status))
            }
        }
        Err(e) => {
            tracing::info!("payment-page check: {url} did not answer: {e}");
            ("unreachable", None)
        }
    }
}

/// POST /api/v1/admin/plans/payment-pages/check — re-open every plan's stored payment page NOW.
///
/// Every plan carrying a link is probed, active or not: a retired plan is often the one an
/// operator is about to re-enable. Platform-admin only, writes nothing.
pub async fn check_plan_payment_pages(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&claims)?;

    let rows = sqlx::query(
        "SELECT id, name, slug, checkout_url, is_active FROM plan_tiers \
         WHERE checkout_url IS NOT NULL AND btrim(checkout_url) <> '' \
         ORDER BY sort_order ASC NULLS LAST, name ASC",
    )
    .fetch_all(&state.db)
    .await?;

    // A BROWSER-shaped user agent on purpose: several payment providers answer 403 to a bot UA,
    // and the operator would then see "could not check" on a page that opens fine for them.
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::limited(6))
        .user_agent(
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) \
             Chrome/131.0.0.0 Safari/537.36",
        )
        .build()
        .map_err(|e| {
            tracing::error!("payment-page check: could not build the HTTP client: {e:?}");
            AppError::Internal("Could not run the payment-page check just now".into())
        })?;

    let mut out: Vec<serde_json::Value> = Vec::with_capacity(rows.len());
    let mut dead = 0usize;
    let mut ok = 0usize;
    for row in rows.iter() {
        let id: Uuid = row.try_get("id")?;
        let name: String = row.try_get("name").unwrap_or_default();
        let slug: String = row.try_get("slug").unwrap_or_default();
        let url: String = row.try_get("checkout_url").unwrap_or_default();
        let is_active: bool = row.try_get("is_active").unwrap_or(true);
        let (reason, status) = if !crate::handlers::checkout_handler::is_hosted_payment_url(&url) {
            ("not_https", None)
        } else {
            probe_payment_page(&client, url.trim()).await
        };
        match reason {
            "dead" => dead += 1,
            "ok" => ok += 1,
            _ => {}
        }
        out.push(json!({
            "id": id.to_string(),
            "name": name,
            "slug": slug,
            "active": is_active,
            "url": url,
            "reason": reason,
            "status": status,
        }));
    }

    let checked = out.len();
    let message = if checked == 0 {
        "No plan carries a payment page, so there is nothing to check.".to_string()
    } else if dead == 0 && ok == checked {
        format!("Every one of the {checked} plan payment page(s) opened.")
    } else if dead > 0 {
        format!(
            "{dead} of {checked} plan payment page(s) answered a dead link. Those plans are \
             on sale and a buyer pressing Upgrade would land on a page that does not exist."
        )
    } else {
        format!(
            "{ok} of {checked} page(s) opened; the rest could not be judged from here. Open \
             those in your own browser before relying on them."
        )
    };

    Ok(Json(json!({
        "plans": out,
        "checked": checked,
        "opened": ok,
        "dead": dead,
        "message": message,
    })))
}

/// Tenant-admin gate. The canonical 403 for this app (`{"code":403,"error":true,
/// "message":"Admin access required"}`) — reused by surfaces_handler so there is exactly
/// one place that decides who may write tenant-wide definitions.
pub(crate) fn require_admin(claims: &Claims) -> Result<(), AppError> {
    if !claims.perm_is_super_admin.unwrap_or(false) {
        return Err(AppError::Forbidden("Admin access required".to_string()));
    }
    Ok(())
}
