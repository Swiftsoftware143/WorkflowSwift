//! Target-side affiliate provisioning receiver (2026-12-12).
//!
//! Contract: `/opt/swift/docs/affiliate-target-side-contract-20261211.md` — the RECEIVING half of
//! the affiliate blueprint. The flagship (FunnelSwift) provisions a free, affiliate-ATTRIBUTED
//! account here with one signed call:
//!
//!     POST /api/v1/internal/provision
//!     X-Timestamp:     <unix seconds>
//!     X-Signature:     sha256=<hex HMAC-SHA256(timestamp + "." + raw body)>
//!     Idempotency-Key: <uuid — the flagship's event id>
//!
//! Attribution lives on the ACCOUNT (`accounts.referred_by_affiliate_id`, write-once), never a
//! user row: one email = one account, and an account has several users. First touch wins and
//! attribution is written AT CREATION only — an account that already exists (attributed or not)
//! has had its first touch, so a later provisioning call attaches NOTHING (David 2026-12-14: one
//! person, one record, one affiliate per software). This is deliberately a DIFFERENT receiver from
//! `provision_free_account` (the tag door): that one is a shared-key receiver with no attribution,
//! this one is HMAC-signed and carries the affiliate id.

use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::auth::signup::{create_account, CredentialDelivery, NewAccount};
use crate::error::AppError;
use crate::AppState;

/// Replay window in seconds — a delivery older (or further in the future) than this is refused
/// even if its MAC verifies (contract §1).
const REPLAY_WINDOW_SECS: i64 = 300;

/// How long a claim link stays valid before the setup token expires.
const CLAIM_TOKEN_HOURS: i64 = 24;

#[derive(Debug, Deserialize)]
pub struct ProvisionRequest {
    pub event_id: String,
    #[serde(default)]
    pub event: String,
    pub email: String,
    #[serde(default)]
    pub full_name: String,
    pub affiliate_id: String,
    #[serde(default)]
    pub target_app: String,
    #[serde(default)]
    pub consent: Option<Value>,
}

/// Constant-time verify of a hex HMAC-SHA256 over `message` against `sha256=<hex>`. `verify_slice`
/// is the constant-time property a signature check needs; `hex::decode` on the supplied value means
/// a malformed hex never reaches the comparison.
pub(crate) fn signature_matches(secret: &str, message: &str, given: &str) -> bool {
    let Some(given_hex) = given.trim().strip_prefix("sha256=") else {
        return false;
    };
    let Ok(expected) = hex::decode(given_hex) else {
        return false;
    };
    use hmac::{Hmac, Mac};
    type HmacSha256 = Hmac<sha2::Sha256>;
    let Ok(mut mac) = HmacSha256::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(message.as_bytes());
    mac.verify_slice(&expected).is_ok()
}

fn answer(status: StatusCode, body: Value) -> Response {
    (status, Json(body)).into_response()
}

fn header(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
}

/// True when `signed_at` is within the replay window of `now` (an ABSOLUTE difference, so a stamp
/// in the future is bounded the same way as one in the past — contract §1).
fn within_window(now: i64, signed_at: i64) -> bool {
    (now - signed_at).abs() <= REPLAY_WINDOW_SECS
}

/// Read one `admin_settings` value as a string (default when absent or non-string). The entry-plan
/// slug is the same knob the tag door reads, so both receivers land new accounts on the same tier.
async fn admin_setting_str(
    db: &sqlx::PgPool,
    key: &str,
    default: &str,
) -> Result<String, AppError> {
    let v: Option<Value> = sqlx::query_scalar("SELECT value FROM admin_settings WHERE key = $1")
        .bind(key)
        .fetch_optional(db)
        .await?;
    Ok(v.and_then(|j| j.as_str().map(str::to_string))
        .unwrap_or_else(|| default.to_string()))
}

pub async fn provision(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AppError> {
    // 0. Configured? An unset secret means the receiver can verify nothing, so it refuses before
    //    reading the body (the same "unconfigured receiver" shape as the PayPal webhook id).
    if state.config.affiliate_hmac_secret.is_empty() {
        return Ok(answer(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "status": "not_configured" }),
        ));
    }

    // 1. All three headers are required.
    let Some(timestamp) = header(&headers, "x-timestamp") else {
        return Ok(answer(
            StatusCode::UNAUTHORIZED,
            json!({ "status": "missing_timestamp" }),
        ));
    };
    let Some(signature) = header(&headers, "x-signature") else {
        return Ok(answer(
            StatusCode::UNAUTHORIZED,
            json!({ "status": "missing_signature" }),
        ));
    };
    let Some(idempotency_key) = header(&headers, "idempotency-key") else {
        return Ok(answer(
            StatusCode::UNAUTHORIZED,
            json!({ "status": "missing_idempotency_key" }),
        ));
    };

    // 2. Replay window (§1): bound |now - signed_at| before trusting the MAC.
    let Ok(signed_at) = timestamp.trim().parse::<i64>() else {
        return Ok(answer(
            StatusCode::UNAUTHORIZED,
            json!({ "status": "bad_timestamp" }),
        ));
    };
    let now = chrono::Utc::now().timestamp();
    if !within_window(now, signed_at) {
        return Ok(answer(
            StatusCode::UNAUTHORIZED,
            json!({ "status": "stale_timestamp" }),
        ));
    }

    // 3. Signature over `timestamp.body` — the RAW body bytes, never re-serialised.
    let body_text = String::from_utf8_lossy(&body);
    let signed = format!("{}.{}", timestamp.trim(), body_text);
    if !signature_matches(
        &state.config.affiliate_hmac_secret,
        &signed,
        signature.trim(),
    ) {
        return Ok(answer(
            StatusCode::UNAUTHORIZED,
            json!({ "status": "bad_signature" }),
        ));
    }

    // 4. Body.
    let req: ProvisionRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(_) => {
            return Ok(answer(
                StatusCode::BAD_REQUEST,
                json!({ "status": "bad_body" }),
            ))
        }
    };
    let Ok(event_id) = Uuid::parse_str(req.event_id.trim()) else {
        return Ok(answer(
            StatusCode::BAD_REQUEST,
            json!({ "status": "bad_event_id" }),
        ));
    };
    // The header and the body name the SAME event id (contract: Idempotency-Key = event id).
    // Requiring them to agree closes the "same header key, different body" idempotency bypass.
    let Ok(header_event_id) = Uuid::parse_str(idempotency_key.trim()) else {
        return Ok(answer(
            StatusCode::UNAUTHORIZED,
            json!({ "status": "bad_idempotency_key" }),
        ));
    };
    if header_event_id != event_id {
        return Ok(answer(
            StatusCode::UNAUTHORIZED,
            json!({ "status": "idempotency_key_mismatch" }),
        ));
    }
    let Ok(affiliate_id) = Uuid::parse_str(req.affiliate_id.trim()) else {
        return Ok(answer(
            StatusCode::BAD_REQUEST,
            json!({ "status": "bad_affiliate_id" }),
        ));
    };
    let email = match crate::security::email_addr::normalize(&req.email) {
        Ok(e) => e,
        Err(_) => {
            return Ok(answer(
                StatusCode::BAD_REQUEST,
                json!({ "status": "bad_email" }),
            ))
        }
    };

    // 5. Idempotency (§2): the event id is the PRIMARY KEY, so a replayed delivery conflicts and
    //    answers already_processed with nothing written.
    let inserted = sqlx::query(
        "INSERT INTO processed_provisioning_events (event_id, email, affiliate_id) \
         VALUES ($1, $2, $3)",
    )
    .bind(event_id)
    .bind(&email)
    .bind(affiliate_id)
    .execute(&state.db)
    .await;
    match inserted {
        Ok(_) => {}
        Err(sqlx::Error::Database(db_err)) if db_err.is_unique_violation() => {
            // A replayed delivery (same event id): the SAME account was already provisioned.
            // Answer `created: false` with that account, so the flagship's retry ladder can
            // reconcile without ever minting a second account.
            let account_id: Option<Uuid> = sqlx::query_scalar(
                "SELECT tenant_id FROM users \
                 WHERE lower(email) = $1 ORDER BY created_at ASC, id ASC LIMIT 1",
            )
            .bind(&email)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
            return Ok(answer(
                StatusCode::OK,
                json!({
                    "status": "already_processed",
                    "account_id": account_id.map(|a| a.to_string()).unwrap_or_default(),
                    "created": false,
                }),
            ));
        }
        Err(e) => return Err(AppError::Database(e)),
    }

    // 6. Suppression (§7): a bounce/complaint/opt-out address is not minted.
    let suppressed: Option<String> = sqlx::query_scalar(
        "SELECT reason FROM email_suppressions WHERE tenant_id = $1 AND address = $2 LIMIT 1",
    )
    .bind(crate::compliance::PLATFORM_TENANT)
    .bind(crate::compliance::normalise(&email))
    .fetch_optional(&state.db)
    .await?;
    if suppressed.is_some() {
        return Ok(answer(StatusCode::OK, json!({ "status": "suppressed" })));
    }

    // 7. Account resolution: one email = one account.
    let existing: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT id, tenant_id FROM users \
         WHERE lower(email) = $1 ORDER BY created_at ASC, id ASC LIMIT 1",
    )
    .bind(&email)
    .fetch_optional(&state.db)
    .await?;

    // 7a. Existing account — FIRST TOUCH WINS, and an account that already exists has had its
    // first touch. A provisioning call arriving later attaches NOTHING: otherwise every affiliate
    // could re-claim the whole customer list on day one (the dated decision superseding the older
    // draft's "existing account, no attribution → attach it"). Attribution is written at CREATION
    // only, and a second affiliate never overwrites the first (David 2026-12-14: one person, one
    // record, one affiliate per software).
    if let Some((_user_id, account_id)) = existing {
        let current: Option<Uuid> = sqlx::query_scalar::<_, Option<Uuid>>(
            "SELECT referred_by_affiliate_id FROM accounts WHERE id = $1",
        )
        .bind(account_id)
        .fetch_optional(&state.db)
        .await?
        .flatten();
        let status = if current.is_some() {
            "already_attributed"
        } else {
            "already_exists"
        };
        tracing::info!(
            event = "affiliate_provision_existing",
            %event_id,
            status,
            %account_id,
            "address already has an account; no attribution written"
        );
        return Ok(answer(
            StatusCode::OK,
            json!({
                "status": status,
                "account_id": account_id.to_string(),
                "created": false,
            }),
        ));
    }

    // 7b. New account — free tier, attributed, ONE claim email (never a password). The account is
    //     minted through the ONE shared signup core (`create_account`) with
    //     `CredentialDelivery::ViaClaimLink`: the committed row carries the empty `password_hash`
    //     marker (so login refuses until the owner claims) and NO welcome mail is sent — the claim
    //     mail below is the only mail.
    let name = {
        let n = req.full_name.trim().to_string();
        if n.is_empty() {
            email.clone()
        } else {
            n
        }
    };
    let plan_slug = admin_setting_str(&state.db, "provision_entry_plan_slug", "free").await?;
    let account_slug = crate::auth::signup::unique_account_slug(&state.db, &name).await?;
    let probe_harness = crate::probe_harness::for_machine_door(&email);

    let ids = match create_account(
        &state,
        NewAccount {
            email: &email,
            name: &name,
            // Ignored by ViaClaimLink (the committed row carries the empty marker either way).
            password_hash: "",
            password_plain: None,
            account_name: None,
            account_slug: Some(&account_slug),
            plan_slug: &plan_slug,
            industry_slug: "site-flipping",
            role: "user",
            credential_delivery: CredentialDelivery::ViaClaimLink,
            probe_harness: probe_harness.as_deref(),
        },
    )
    .await
    {
        Ok(ids) => ids,
        Err(AppError::Duplicate(_)) => {
            // A concurrent call minted the account between the pre-check and here.
            let account_id: Option<Uuid> = sqlx::query_scalar(
                "SELECT tenant_id FROM users \
                 WHERE lower(email) = $1 ORDER BY created_at ASC, id ASC LIMIT 1",
            )
            .bind(&email)
            .fetch_optional(&state.db)
            .await?;
            return Ok(answer(
                StatusCode::OK,
                json!({
                    "status": "already_exists",
                    "account_id": account_id.map(|a| a.to_string()).unwrap_or_default(),
                    "created": false,
                }),
            ));
        }
        Err(other) => return Err(other),
    };

    // Attribution on the freshly-minted account.
    sqlx::query(
        "UPDATE accounts SET referred_by_affiliate_id = $1, referred_at = NOW() WHERE id = $2",
    )
    .bind(affiliate_id)
    .bind(ids.account_id)
    .execute(&state.db)
    .await?;

    // The owner has no usable password yet; the claim link is the delivery.
    sqlx::query("UPDATE users SET password_undelivered = true WHERE id = $1")
        .bind(ids.user_id)
        .execute(&state.db)
        .await?;

    // Mint a single-use setup token in the EXISTING reset table (contract proof #5), stored as a
    // digest exactly like a password reset.
    let token = Uuid::new_v4().to_string();
    let expires_at = chrono::Utc::now() + chrono::Duration::hours(CLAIM_TOKEN_HOURS);
    sqlx::query("INSERT INTO password_resets (user_id, token, expires_at) VALUES ($1, $2, $3)")
        .bind(ids.user_id)
        .bind(crate::security::reset_token::hash(&token))
        .bind(expires_at)
        .execute(&state.db)
        .await?;

    // One claim email — a link, never a password (contract §6).
    let claim_url = format!("{}/set-password?t={}", crate::email::APP_URL, token);
    let claim_vars = json!({
        "name": name,
        "email": email,
        "claim_url": claim_url,
        "app_url": crate::email::APP_URL,
    });
    let claim_sent = crate::email::send_email(
        &state,
        Some(ids.account_id),
        &email,
        "claim_account",
        &claim_vars,
    )
    .await
    .is_ok();

    tracing::info!(
        account = %ids.account_id,
        user = %ids.user_id,
        email = %email,
        affiliate = %affiliate_id,
        claim_email_sent = claim_sent,
        "affiliate provisioning: minted an attributed free account"
    );

    Ok(answer(
        StatusCode::CREATED,
        json!({
            "status": "created",
            "account_id": ids.account_id.to_string(),
            "plan_slug": plan_slug,
            "claim_email_sent": claim_sent,
            "created": true,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 4231 Test Case 2 (key "Jefe", data "what do ya want for nothing?") — the SAME vector the
    /// outbound §6B signer pins, so this receiver's verify and the outbox's sign cannot drift.
    #[test]
    fn signature_matches_accepts_the_rfc_4231_vector() {
        assert!(signature_matches(
            "Jefe",
            "what do ya want for nothing?",
            "sha256=5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
        ));
    }

    #[test]
    fn signature_matches_rejects_a_wrong_signature() {
        assert!(!signature_matches(
            "Jefe",
            "what do ya want for nothing?",
            "sha256=0000000000000000000000000000000000000000000000000000000000000000",
        ));
    }

    #[test]
    fn signature_matches_rejects_malformed_input() {
        // A missing `sha256=` prefix, a non-hex digest, and a wrong key each verify as false.
        assert!(!signature_matches(
            "Jefe",
            "what do ya want for nothing?",
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
        ));
        assert!(!signature_matches("Jefe", "data", "sha256=not-hex"));
        assert!(!signature_matches(
            "wrong-key",
            "what do ya want for nothing?",
            "sha256=5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
        ));
    }

    #[test]
    fn the_replay_window_bounds_future_and_past() {
        let now = 1_700_000_000;
        // Exactly at the boundary is accepted; one second past is refused, in both directions.
        assert!(within_window(now, now - REPLAY_WINDOW_SECS));
        assert!(within_window(now, now + REPLAY_WINDOW_SECS));
        assert!(!within_window(now, now - REPLAY_WINDOW_SECS - 1));
        assert!(!within_window(now, now + REPLAY_WINDOW_SECS + 1));
    }
}
