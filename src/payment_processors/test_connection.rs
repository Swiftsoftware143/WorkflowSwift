//! TEST CONNECTION per slot — a call that CANNOT move money.
//!
//! The owner's rule for this card is explicit: prove the credential without charging anything. So
//! each arm is a read / query:
//!   * Stripe    — `GET /v1/account` with the secret key. Answers the account id and, from the key's
//!     own prefix, whether it is a test or a live key.
//!   * NMI       — the read-only Query API (`POST /api/query.php`, `report_type=transaction`). No
//!     transaction is created; a bad key answers `<response>2</response>` + its own text.
//!   * EPI       — Merchant360's `GET /me`, which echoes the key's merchant, scopes and mode.
//!
//! A wrong key is not an error of this service: the provider's own refusal sentence is returned
//! VERBATIM in `message`, with `ok: false`, so the console can show exactly what the provider said.

use crate::auth::models::Claims;
use crate::error::{ApiResult, AppError};
use crate::payment_processors::slots::{self, Slot};
use crate::AppState;
use axum::{
    extract::{Extension, Path, State},
    Json,
};
use serde_json::{json, Value};
use std::time::Duration;
use uuid::Uuid;

const DEFAULT_STRIPE_API: &str = "https://api.stripe.com";
const DEFAULT_NMI_API: &str = "https://secure.nmi.com";
const DEFAULT_EPI_API: &str = "https://www.merchant360.com/api/m360/v1";
const PROVIDER_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Debug, Default)]
struct TestOutcome {
    ok: bool,
    message: String,
    account: Option<String>,
    mode: Option<String>,
    detail: Option<String>,
    http_status: Option<u16>,
}

impl TestOutcome {
    fn to_json(&self, provider: &str) -> Value {
        json!({
            "provider": provider,
            "ok": self.ok,
            "message": self.message,
            "account": self.account,
            "mode": self.mode,
            "detail": self.detail,
            "http_status": self.http_status,
        })
    }
}

fn client() -> Result<reqwest::Client, AppError> {
    reqwest::Client::builder()
        .timeout(PROVIDER_TIMEOUT)
        .user_agent("WorkflowSwift-payment-test/1.0")
        .build()
        .map_err(|e| AppError::Internal(format!("payment test client: {e}")))
}

/// The provider's refusal, trimmed: never a key, never a stack, never empty.
fn short(text: &str, cap: usize) -> String {
    let cleaned = text.trim().replace(['\n', '\r'], " ");
    if cleaned.is_empty() {
        return String::new();
    }
    cleaned.chars().take(cap).collect()
}

fn json_message(body: &str) -> Option<String> {
    let parsed: Value = serde_json::from_str(body).ok()?;
    let msg = parsed
        .get("error")
        .and_then(|e| {
            e.get("message")
                .and_then(|m| m.as_str())
                .or_else(|| e.get("code").and_then(|c| c.as_str()))
                .or_else(|| e.as_str())
        })
        .or_else(|| parsed.get("message").and_then(|m| m.as_str()))
        .map(str::to_string)
        .filter(|m| !m.trim().is_empty());
    msg
}

fn xml_tag(body: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    let value = body[start..end].trim().to_string();
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

/// The key prefix is the only place Stripe states the mode of a secret key; `/v1/account` itself
/// does not.
fn stripe_mode(key: &str) -> &'static str {
    if key.starts_with("sk_test_") || key.starts_with("rk_test_") {
        "test"
    } else {
        "live"
    }
}

fn epi_mode(key: &str, body: &Value) -> String {
    if let Some(mode) = body
        .get("mode")
        .and_then(|m| m.as_str())
        .filter(|m| !m.is_empty())
    {
        return mode.to_string();
    }
    if key.starts_with("m360_test_") {
        "test".to_string()
    } else if key.starts_with("m360_live_") {
        "live".to_string()
    } else {
        "unknown".to_string()
    }
}

async fn stripe_test(slot: &Slot) -> Result<TestOutcome, AppError> {
    let base = slot
        .base_url
        .clone()
        .unwrap_or_else(|| DEFAULT_STRIPE_API.to_string());
    let url = format!("{}/v1/account", base.trim_end_matches('/'));
    let http = client()?;
    let resp = match http.get(&url).bearer_auth(&slot.api_key).send().await {
        Ok(r) => r,
        Err(e) => {
            return Ok(TestOutcome {
                ok: false,
                message: format!("Could not reach Stripe to test this key ({e})."),
                detail: Some(e.to_string()),
                ..Default::default()
            })
        }
    };
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);

    if status.is_success() {
        let id = parsed
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("this account")
            .to_string();
        let mode = stripe_mode(&slot.api_key);
        return Ok(TestOutcome {
            ok: true,
            message: format!("Connected as {id} ({mode} mode)"),
            account: Some(id),
            mode: Some(mode.to_string()),
            detail: None,
            http_status: Some(status.as_u16()),
        });
    }

    let provider_said =
        json_message(&body).unwrap_or_else(|| format!("Stripe answered HTTP {}", status.as_u16()));
    Ok(TestOutcome {
        ok: false,
        message: format!("Stripe refused this key: {}", short(&provider_said, 240)),
        detail: Some(short(&body, 400)),
        http_status: Some(status.as_u16()),
        ..Default::default()
    })
}

async fn nmi_test(slot: &Slot) -> Result<TestOutcome, AppError> {
    let base = slot
        .base_url
        .clone()
        .unwrap_or_else(|| DEFAULT_NMI_API.to_string());
    let url = format!("{}/api/query.php", base.trim_end_matches('/'));
    let http = client()?;

    // READ-ONLY: report_type=transaction, one impossible id. NMI answers its auth verdict without
    // creating, holding or moving a cent.
    let form: Vec<(&str, String)> = vec![
        ("security_key", slot.api_key.clone()),
        ("report_type", "transaction".to_string()),
        ("transaction_id", "0".to_string()),
    ];
    let resp = match http.post(&url).form(&form).send().await {
        Ok(r) => r,
        Err(e) => {
            return Ok(TestOutcome {
                ok: false,
                message: format!("Could not reach NMI to test this key ({e})."),
                detail: Some(e.to_string()),
                ..Default::default()
            })
        }
    };
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    let code = xml_tag(&body, "response");
    // NMI answers a bad key with `<error_response>Specified API key not found …</error_response>`
    // (measured live 2026-11-30), so that tag is the refusal sentence — not "HTTP 200".
    let text = xml_tag(&body, "responsetext")
        .or_else(|| xml_tag(&body, "error_response"))
        .or_else(|| xml_tag(&body, "error"))
        .unwrap_or_else(|| format!("NMI answered HTTP {}", status.as_u16()));

    if status.is_success() && code.as_deref() == Some("1") {
        return Ok(TestOutcome {
            ok: true,
            message: format!(
                "Connected to NMI — the Query API answered {}.",
                short(&text, 160)
            ),
            account: slot
                .metadata
                .get("username")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            mode: None,
            detail: Some(short(&body, 400)),
            http_status: Some(status.as_u16()),
        });
    }

    Ok(TestOutcome {
        ok: false,
        message: format!("NMI refused this key: {}", short(&text, 240)),
        detail: Some(short(&body, 400)),
        http_status: Some(status.as_u16()),
        ..Default::default()
    })
}

async fn epi_test(slot: &Slot) -> Result<TestOutcome, AppError> {
    let base = slot
        .base_url
        .clone()
        .unwrap_or_else(|| DEFAULT_EPI_API.to_string());
    let url = format!("{}/me", base.trim_end_matches('/'));
    let http = client()?;
    let resp = match http.get(&url).bearer_auth(&slot.api_key).send().await {
        Ok(r) => r,
        Err(e) => {
            return Ok(TestOutcome {
                ok: false,
                message: format!("Could not reach Electronic Payments to test this key ({e})."),
                detail: Some(e.to_string()),
                ..Default::default()
            })
        }
    };
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);

    if status.is_success() {
        let account = parsed
            .get("merchant")
            .and_then(|m| {
                m.get("name")
                    .or_else(|| m.get("id"))
                    .and_then(|v| v.as_str())
            })
            .or_else(|| {
                parsed
                    .get("name")
                    .or_else(|| parsed.get("merchant_name"))
                    .or_else(|| parsed.get("business_name"))
                    .or_else(|| parsed.get("id"))
                    .and_then(|v| v.as_str())
            })
            .unwrap_or("this merchant")
            .to_string();
        let mode = epi_mode(&slot.api_key, &parsed);
        return Ok(TestOutcome {
            ok: true,
            message: format!("Connected as {account} ({mode} mode)"),
            account: Some(account),
            mode: Some(mode),
            detail: Some(short(&body, 400)),
            http_status: Some(status.as_u16()),
        });
    }

    let provider_said = json_message(&body)
        .unwrap_or_else(|| format!("Electronic Payments answered HTTP {}", status.as_u16()));
    Ok(TestOutcome {
        ok: false,
        message: format!(
            "Electronic Payments refused this key: {}",
            short(&provider_said, 240)
        ),
        detail: Some(short(&body, 400)),
        http_status: Some(status.as_u16()),
        ..Default::default()
    })
}

/// `POST /api/v1/payment-processors/{provider}/test`
pub async fn test_processor(
    State(s): State<AppState>,
    Extension(c): Extension<Claims>,
    Path(provider): Path<String>,
) -> ApiResult<Json<Value>> {
    if !crate::payment_processors::is_account_admin(&c) {
        return Err(AppError::Forbidden("Admin access required".to_string()));
    }
    let aid = Uuid::parse_str(&c.aid).map_err(|_| AppError::Unauthorized)?;
    let provider = provider.trim().to_ascii_lowercase();
    if !slots::is_known(&provider) {
        return Err(AppError::NotFound(format!(
            "No payment processor named '{}' — this app supports stripe, nmi and epi.",
            provider
        )));
    }

    let slot = slots::load(&s.db, aid, &provider)
        .await?
        .filter(|sl| !sl.api_key.trim().is_empty())
        .ok_or_else(|| {
            AppError::BadRequest(format!(
                "{} is not configured on this workspace yet: paste its keys first. Nothing was sent \
                 to the provider.",
                slots::provider_name(&provider)
            ))
        })?;

    let outcome = match provider.as_str() {
        "stripe" => stripe_test(&slot).await?,
        "nmi" => nmi_test(&slot).await?,
        "epi" => epi_test(&slot).await?,
        _ => unreachable!("is_known narrowed the three"),
    };

    // The outcome, never the credential.
    tracing::info!(
        account = %aid,
        processor = %provider,
        ok = outcome.ok,
        http_status = outcome.http_status,
        "payment processor test connection"
    );

    Ok(Json(outcome.to_json(&provider)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stripe_states_the_mode_from_the_key_prefix() {
        assert_eq!(stripe_mode("sk_test_abc"), "test");
        assert_eq!(stripe_mode("rk_test_abc"), "test");
        assert_eq!(stripe_mode("sk_live_abc"), "live");
        assert_eq!(stripe_mode("pk_live_abc"), "live");
    }

    #[test]
    fn xml_tags_are_read_without_a_parser() {
        let body = "<nm_response><response>2</response><responsetext>Invalid Security Key</responsetext></nm_response>";
        assert_eq!(xml_tag(body, "response").as_deref(), Some("2"));
        assert_eq!(
            xml_tag(body, "responsetext").as_deref(),
            Some("Invalid Security Key")
        );
        assert_eq!(xml_tag(body, "missing"), None);
        // The shape NMI really answers a bad key with (measured live 2026-11-30).
        let refused = "<?xml version=\"1.0\"?><nm_response><error_response>Specified API key not found REFID:1</error_response></nm_response>";
        assert_eq!(
            xml_tag(refused, "error_response").as_deref(),
            Some("Specified API key not found REFID:1")
        );
    }

    #[test]
    fn refusals_are_trimmed_and_never_empty() {
        assert_eq!(short("  ", 10), "");
        assert_eq!(short("line1\nline2", 40), "line1 line2");
        assert_eq!(short(&"x".repeat(500), 240).chars().count(), 240);
        assert_eq!(
            json_message(r#"{"error":{"message":"Invalid API Key provided: sk_***"}}"#).as_deref(),
            Some("Invalid API Key provided: sk_***")
        );
        assert_eq!(json_message("not json"), None);
    }

    #[test]
    fn epi_mode_prefers_the_answer_then_the_key_prefix() {
        assert_eq!(epi_mode("m360_live_x", &json!({"mode": "test"})), "test");
        assert_eq!(epi_mode("m360_test_x", &json!({})), "test");
        assert_eq!(epi_mode("m360_live_x", &json!({})), "live");
        assert_eq!(epi_mode("other", &json!({})), "unknown");
    }
}
