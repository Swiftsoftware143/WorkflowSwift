//! The three slots, the sealed companion credentials, and the ONE active processor per workspace.
//!
//! Storage is the one the app already uses for provider credentials: `provider_keys`. The primary
//! secret is `api_key` (sealed per account by `provider_key_crypto`), and the companions a provider
//! needs beside it (Stripe's publishable key and webhook signing secret, NMI's tokenization key and
//! signing key, EPI's signing secret) are sealed ONE VALUE AT A TIME into `provider_keys.secrets`.
//! A read never returns either in clear: `api_key_masked` / `secrets_masked` are what the console
//! gets, and the plaintext only ever exists inside this process for the length of one provider call.

use crate::auth::models::Claims;
use crate::error::{ApiResult, AppError};
use crate::AppState;
use axum::{
    extract::{Extension, State},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sqlx::Row;
use std::collections::BTreeMap;
use uuid::Uuid;

/// The three processors this app can hold, in the order the console shows them.
pub const PROVIDERS: [&str; 3] = ["stripe", "nmi", "epi"];

/// The buyer-facing console; also the base of the webhook addresses shown to the operator.
/// Overridable with `PUBLIC_APP_URL`, like the sibling `branding::APP_URL` readers.
pub const DEFAULT_APP_URL: &str = "https://app.workflowswift.com";

/// The refusal a checkout owes a buyer when no processor is set up. The card pins this sentence; it
/// is deliberately a sentence, not an error code, and it is used only where NOTHING was attempted.
pub const NOT_SET_UP: &str = "Payments are not set up for this workspace yet";

pub fn is_known(provider: &str) -> bool {
    PROVIDERS.contains(&provider)
}

pub fn provider_name(provider: &str) -> &'static str {
    match provider {
        "stripe" => "Stripe",
        "nmi" => "NMI",
        "epi" => "Electronic Payments (EPI)",
        _ => "That payment processor",
    }
}

/// A slot as this process holds it: plaintext secrets in memory, never serialised directly.
#[derive(Clone)]
pub struct Slot {
    pub provider: String,
    pub aid: Uuid,
    /// The primary credential: Stripe secret key, NMI security key, EPI (m360) API key.
    pub api_key: String,
    /// Sealed-at-rest, decrypted here: publishable key / tokenization key / webhook signing secret.
    pub secrets: BTreeMap<String, String>,
    /// NON-SECRET companions only (NMI username, EPI terminal id; Stripe publishable key is kept sealed).
    pub metadata: Value,
    pub base_url: Option<String>,
    pub is_active: bool,
}

impl std::fmt::Debug for Slot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // A slot must never leak its secrets through a `{:?}` in a log line.
        f.debug_struct("Slot")
            .field("provider", &self.provider)
            .field("aid", &self.aid)
            .field("api_key_len", &self.api_key.len())
            .field("secret_fields", &self.secrets.keys().collect::<Vec<_>>())
            .field("is_active", &self.is_active)
            .finish()
    }
}

impl Slot {
    /// Is this slot usable for checkout? A stored credential that the operator switched OFF is
    /// stored, not spendable.
    pub fn configured(&self) -> bool {
        self.is_active && !self.api_key.trim().is_empty()
    }

    pub fn secret(&self, field: &str) -> Option<&str> {
        self.secrets
            .get(field)
            .map(String::as_str)
            .filter(|v| !v.trim().is_empty())
    }

    pub fn masked_api_key(&self) -> String {
        crate::handlers::provider_keys_handler::mask_key(&self.api_key)
    }

    /// What a read may show of the companion credentials: the same first-3/last-3 mask as `api_key`.
    pub fn masked_secrets(&self) -> Value {
        let mut out = Map::new();
        for (k, v) in &self.secrets {
            if !v.trim().is_empty() {
                out.insert(
                    k.clone(),
                    json!(crate::handlers::provider_keys_handler::mask_key(v)),
                );
            }
        }
        Value::Object(out)
    }
}

fn jsonb(row: &sqlx::postgres::PgRow, column: &str) -> Value {
    row.get::<Option<Value>, _>(column).unwrap_or(json!({}))
}

/// One slot for one workspace, or `None` when the workspace never stored it.
///
/// Reads scope by `COALESCE(aid, tenant_id)`: the account column is the one the code writes, the
/// legacy `tenant_id` mirror is a fallback for a row that landed before the rename (kanban
/// t_4bdff519 adapter map).
pub async fn load(db: &sqlx::PgPool, aid: Uuid, provider: &str) -> Result<Option<Slot>, AppError> {
    let row = sqlx::query(
        "SELECT COALESCE(aid, tenant_id) AS aid, provider, api_key, secrets, metadata, base_url, \
                COALESCE(is_active, true) AS is_active \
           FROM provider_keys WHERE COALESCE(aid, tenant_id) = $1 AND provider = $2",
    )
    .bind(aid)
    .bind(provider)
    .fetch_optional(db)
    .await?;

    let Some(r) = row else {
        return Ok(None);
    };

    let aid: Uuid = r.get("aid");
    let sealed_key: String = r.get("api_key");
    let sealed_secrets = jsonb(&r, "secrets");
    let mut secrets = BTreeMap::new();
    if let Value::Object(map) = sealed_secrets {
        for (field, stored) in map {
            if let Some(sealed) = stored.as_str() {
                let plain = crate::security::provider_key_crypto::open_in(db, sealed).await?;
                if !plain.trim().is_empty() {
                    secrets.insert(field, plain);
                }
            }
        }
    }
    let api_key = crate::security::provider_key_crypto::open_in(db, &sealed_key).await?;

    Ok(Some(Slot {
        provider: r.get::<String, _>("provider"),
        aid,
        api_key,
        secrets,
        metadata: jsonb(&r, "metadata"),
        base_url: r
            .get::<Option<String>, _>("base_url")
            .map(|b| b.trim().to_string())
            .filter(|b| !b.is_empty()),
        is_active: r.get::<bool, _>("is_active"),
    }))
}

/// The processor this workspace chose. `None` = nobody chose. There is no platform fallback here:
/// the platform-level arm in checkout is the legacy `payment_providers` table, not a slot.
pub async fn active_for(db: &sqlx::PgPool, aid: Uuid) -> Option<(String, &'static str)> {
    let provider: Option<String> = sqlx::query_scalar::<_, String>(
        "SELECT active_provider FROM payment_processor_settings WHERE tenant_id = $1",
    )
    .bind(aid)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
    .map(|p| p.trim().to_ascii_lowercase())
    .filter(|p| is_known(p));

    provider.map(|p| (p, "workspace"))
}

/// `GET /api/v1/payment-processors` — the three slots, their masked credentials, and which one is
/// active.
pub async fn list_processors(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
) -> ApiResult<Json<Value>> {
    if !crate::payment_processors::is_account_admin(&c) {
        return Err(AppError::Forbidden("Admin access required".to_string()));
    }
    let aid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let active = active_for(&s.db, aid).await;

    let catalogue = sqlx::query(
        "SELECT key, name, description, requires_base_url, requires_metadata, requires_secrets \
           FROM available_providers WHERE key = ANY($1)",
    )
    .bind(&PROVIDERS[..])
    .fetch_all(&s.db)
    .await?;

    let app = std::env::var("PUBLIC_APP_URL")
        .ok()
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| DEFAULT_APP_URL.to_string());

    let mut items = Vec::new();
    for provider in PROVIDERS {
        let meta = catalogue
            .iter()
            .find(|r| r.get::<String, _>("key") == provider);
        let slot = load(&s.db, aid, provider).await?;
        let (name, description, requires_base_url, requires_metadata, requires_secrets) = match meta
        {
            Some(r) => (
                r.get::<String, _>("name"),
                r.get::<Option<String>, _>("description")
                    .unwrap_or_default(),
                r.get::<Option<bool>, _>("requires_base_url")
                    .unwrap_or(false),
                jsonb(r, "requires_metadata"),
                jsonb(r, "requires_secrets"),
            ),
            None => (
                provider_name(provider).to_string(),
                String::new(),
                false,
                json!([]),
                json!([]),
            ),
        };
        items.push(json!({
            "provider": provider,
            "name": name,
            "description": description,
            "requires_base_url": requires_base_url,
            "requires_metadata": requires_metadata,
            "requires_secrets": requires_secrets,
            "configured": slot.as_ref().map(Slot::configured).unwrap_or(false),
            "enabled": slot.as_ref().map(|sl| sl.is_active).unwrap_or(false),
            "api_key_masked": slot.as_ref().map(Slot::masked_api_key).unwrap_or_default(),
            "secrets_masked": slot.as_ref().map(Slot::masked_secrets).unwrap_or_else(|| json!({})),
            "metadata": slot.as_ref().map(|sl| sl.metadata.clone()).unwrap_or_else(|| json!({})),
            "base_url": slot.as_ref().and_then(|sl| sl.base_url.clone()),
            "active": active.as_ref().map(|(a, _)| a == provider).unwrap_or(false),
            "webhook_url": format!("{}/api/v1/webhooks/payment/{}", app.trim_end_matches('/'), provider),
        }));
    }

    Ok(Json(json!({
        "active": active.as_ref().map(|(a, _)| a.clone()),
        "active_source": active.as_ref().map(|(_, src)| *src),
        "not_configured_sentence": NOT_SET_UP,
        "count": items.len(),
        "items": items,
    })))
}

#[derive(Debug, Deserialize)]
pub struct SetActiveRequest {
    pub provider: String,
}

/// `PUT /api/v1/payment-processors` — choose THE processor checkout uses. A setting, not a deploy.
///
/// Refused unless that slot is actually configured: choosing an empty slot would silently turn card
/// payments off, and the operator would find out from a buyer.
pub async fn set_active(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Json(req): Json<SetActiveRequest>,
) -> ApiResult<Json<Value>> {
    if !crate::payment_processors::is_account_admin(&c) {
        return Err(AppError::Forbidden("Admin access required".to_string()));
    }
    let aid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let provider = req.provider.trim().to_ascii_lowercase();
    if !is_known(&provider) {
        return Err(AppError::BadRequest(
            "Choose one of: stripe, nmi, epi. Nothing was changed.".to_string(),
        ));
    }

    let slot = load(&s.db, aid, &provider)
        .await?
        .filter(Slot::configured)
        .ok_or_else(|| {
            AppError::BadRequest(format!(
                "{} is not connected on this workspace yet: paste its keys first, then choose it. \
                 Nothing was changed.",
                provider_name(&provider)
            ))
        })?;

    sqlx::query(
        "INSERT INTO payment_processor_settings (tenant_id, active_provider, updated_at) \
         VALUES ($1, $2, NOW()) \
         ON CONFLICT (tenant_id) DO UPDATE \
            SET active_provider = EXCLUDED.active_provider, updated_at = NOW()",
    )
    .bind(aid)
    .bind(&provider)
    .execute(&s.db)
    .await?;

    // The row above is the setting; this line is what makes a switch visible in the log beside the
    // receiver's own 409 (which names the active processor).
    tracing::info!(
        account = %aid,
        processor = %provider,
        masked_key = %slot.masked_api_key(),
        "active payment processor switched"
    );

    Ok(Json(json!({
        "active": provider,
        "active_source": "workspace",
        "configured": true,
    })))
}

/// Every workspace that has a signing secret for this provider, with that secret decrypted.
///
/// A provider's shared endpoint has no account in the URL, so the account is identified by WHOSE
/// secret verifies the signature — the same rule Stripe's own multi-tenant relays use. Bounded by
/// the number of workspaces that configured the processor (a handful), and each row is sealed at
/// rest. Returns `(aid, api_key, webhook_signing_secret)` — the primary secret travels too, because
/// a candidate that cannot even open its api_key is not a usable workspace.
pub async fn signing_candidates(
    db: &sqlx::PgPool,
    provider: &str,
) -> Result<Vec<(Uuid, String, String)>, AppError> {
    let rows = sqlx::query(
        "SELECT COALESCE(aid, tenant_id) AS aid, api_key, secrets->>'webhook_signing_secret' AS sealed \
           FROM provider_keys \
          WHERE provider = $1 AND COALESCE(is_active, true) \
            AND COALESCE(secrets->>'webhook_signing_secret', '') <> ''",
    )
    .bind(provider)
    .fetch_all(db)
    .await?;

    let mut out = Vec::new();
    for r in rows {
        let aid: Uuid = r.get("aid");
        let sealed_key: String = r.get("api_key");
        let sealed: Option<String> = r.get("sealed");
        let secret = crate::security::provider_key_crypto::open_in(
            db,
            sealed.as_deref().unwrap_or_default(),
        )
        .await?;
        if secret.trim().is_empty() {
            continue;
        }
        let api_key = crate::security::provider_key_crypto::open_in(db, &sealed_key).await?;
        out.push((aid, api_key, secret));
    }
    Ok(out)
}

/// Record a VERIFIED event. Answers `false` when this exact delivery was already stored (a replay).
///
/// Nothing here changes money: an event is evidence, not an instruction.
#[allow(clippy::too_many_arguments)]
pub async fn record_event(
    db: &sqlx::PgPool,
    aid: Uuid,
    provider: &str,
    event_id: Option<&str>,
    event_type: Option<&str>,
    replay_key: Option<&str>,
    payload: &Value,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "INSERT INTO payment_processor_webhook_events \
             (tenant_id, provider, event_id, event_type, signature_verified, replay_key, payload) \
         VALUES ($1, $2, $3, $4, true, $5, $6) \
         ON CONFLICT (tenant_id, provider, replay_key) WHERE replay_key IS NOT NULL DO NOTHING",
    )
    .bind(aid)
    .bind(provider)
    .bind(event_id)
    .bind(event_type)
    .bind(replay_key)
    .bind(payload)
    .execute(db)
    .await?;

    Ok(result.rows_affected() == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(provider: &str, key: &str) -> Slot {
        Slot {
            provider: provider.to_string(),
            aid: Uuid::from_u128(1),
            api_key: key.to_string(),
            secrets: BTreeMap::new(),
            metadata: json!({}),
            base_url: None,
            is_active: true,
        }
    }

    #[test]
    fn a_disabled_or_empty_slot_is_not_configured() {
        let mut s = slot("stripe", "«redacted:sk_test_…»");
        assert!(s.configured());
        s.is_active = false;
        assert!(!s.configured());
        let empty = slot("nmi", "  ");
        assert!(!empty.configured());
    }

    #[test]
    fn a_debug_line_never_carries_a_secret() {
        let mut s = slot("stripe", "«redacted:sk_live_…»");
        s.secrets
            .insert("webhook_signing_secret".into(), "whsec_topsecret".into());
        let printed = format!("{s:?}");
        assert!(!printed.contains("supersecretvalue"));
        assert!(!printed.contains("topsecret"));
        assert!(printed.contains("api_key_len"));
    }

    #[test]
    fn masked_values_keep_only_three_characters_each_side() {
        let mut s = slot("nmi", "abcdefghijkl");
        s.secrets
            .insert("tokenization_key".into(), "0123456789".into());
        assert_eq!(s.masked_api_key(), "abc...jkl");
        assert_eq!(
            s.masked_secrets()
                .get("tokenization_key")
                .and_then(|v| v.as_str()),
            Some("012...789")
        );
        assert_eq!(provider_name("epi"), "Electronic Payments (EPI)");
        assert!(is_known("stripe") && is_known("nmi") && is_known("epi"));
        assert!(!is_known("mintbird"));
    }
}
