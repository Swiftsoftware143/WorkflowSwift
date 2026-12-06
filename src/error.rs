use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("Authentication required")]
    Unauthorized,

    /// A 401 that NAMES why, for a credential that is valid but may not act: the signup
    /// password door (kanban class 2026-10-27) refuses a session that did not mint-and-fail, and
    /// refuses the SAME session a second time once the password is set. The bare
    /// [`AppError::Unauthorized`] sentence would leave the customer with nothing to do; this
    /// carries the one instruction that works. Status stays 401 — the credential is the problem,
    /// not the request.
    #[error("{0}")]
    UnauthorizedWith(String),

    /// A 401 that carries the server's own sentence (ported with the private-email module,
    /// kanban t_473a6895). Same status as [`AppError::UnauthorizedWith`]; kept as a distinct
    /// variant because the ported handlers use this name and the fleet contract is one sentence
    /// per refusal.
    #[error("{0}")]
    UnauthorizedReason(String),

    /// 503 carrying an operator-facing sentence ("this deployment is not set up yet"). Ported
    /// with the private-email module: a missing mail provider credential is not the customer's
    /// fault and must not read as a 500.
    #[error("{0}")]
    ServiceUnavailable(String),

    #[error("Invalid credentials")]
    InvalidCredentials,

    /// The caller IS signed in but the `current_password` they supplied does not match the stored
    /// one (programme card t_2cb77960, this app's card t_39cea779). Deliberately distinct from
    /// [`AppError::InvalidCredentials`]: a wrong CURRENT password on the change-password form must
    /// name the field the user has to fix — the fleet contract is exactly the sentence
    /// "Current password is incorrect" — instead of the generic "Invalid credentials" a failed
    /// sign-in answers, which would leave the account screen with nothing useful to show.
    #[error("Current password is incorrect")]
    InvalidPassword,

    #[error("Forbidden: {0}")]
    Forbidden(String),

    #[error("Resource not found: {0}")]
    NotFound(String),

    #[error("Resource already exists: {0}")]
    Duplicate(String),

    /// 409 carrying the operator's own sentence WITHOUT the "already exists" boilerplate.
    /// The "you already have a key — use Regenerate" refusal is the customer's next step,
    /// not a generic duplicate warning, so it must not be prefixed.
    #[error("{0}")]
    Conflict(String),

    #[error("Validation error: {0}")]
    Validation(String),

    #[error("{0}")]
    BadRequest(String),

    /// A request body bigger than the upload envelope. **413**, carrying the sentence the file
    /// picker shows, because this variant exists to stop the extractor's own words
    /// ("length limit exceeded") reaching a customer who simply chose a large photo.
    #[error("{0}")]
    PayloadTooLarge(String),
    #[error("Upgrade required: {0}")]
    UpgradeRequired(String),

    #[error("Database error: {0}")]
    Database(#[from] sqlx::Error),

    #[error("Hashing error: {0}")]
    Hash(String),

    #[error("Internal server error: {0}")]
    Internal(String),

    /// An upstream dependency (n8n, an integration target) refused or could not
    /// answer. The message is passed through to the caller on purpose: the whole
    /// point of this variant is that "the thing you asked for did not happen"
    /// must be visible, not hidden behind a generic 500 or a 200.
    #[error("Upstream failure: {0}")]
    Upstream(String),

    /// An upstream provider (the CoreSwift hub) was reached and REFUSED, or could not be
    /// reached at all. **424 Failed Dependency**, carrying the provider's own words.
    ///
    /// WHY 424 AND NOT 400/500: the manual CoreSwift push discarded the hub's reason entirely
    /// (the shared helper returned a bare `bool`), so a rejected key was reported to the
    /// operator as a generic "push failed or account not connected". 424 says "the action
    /// depended on another action and that action failed" — exactly true — and unlike 502 it is
    /// not rewritten by the CDN edge.
    #[error("Upstream refused: {0}")]
    UpstreamRefused(String),

    #[error("Too many requests: {0}")]
    TooManyRequests(String),

    /// 429 — THE SIGN-IN ATTEMPT GUARD (kanban t_f3b31802, `auth::attempt_guard`): too many
    /// failed sign-ins for this account or this address inside 15 minutes. The sentence is the
    /// fleet standard, word for word, and it is deliberately the SAME whether or not the address
    /// exists — an account-keyed refusal that confirmed the account would be an existence oracle.
    /// Carries the remaining time twice: in the sentence (whole minutes) and as
    /// `retry_after_seconds` + a `Retry-After` header (seconds).
    #[error("too many attempts")]
    TooManyAttempts { retry_after_seconds: i64 },

    /// 429 — the same ceiling on the password-recovery doors, in their OWN bucket. A separate
    /// variant only because the sentence must not tell somebody whose reset is throttled to "reset
    /// your password": the shape (429 + `Retry-After` + seconds) is identical.
    #[error("too many reset requests")]
    TooManyResetRequests { retry_after_seconds: i64 },

    #[error("JWT error: {0}")]
    Jwt(#[from] jsonwebtoken::errors::Error),
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        // The attempt guard's refusals carry the remaining time TWICE: in the sentence (whole
        // minutes, what a person reads) and as `retry_after_seconds` in the body plus a standard
        // `Retry-After` header (seconds, what a script obeys). Both come from the same number.
        let retry_after = match &self {
            AppError::TooManyAttempts {
                retry_after_seconds,
            }
            | AppError::TooManyResetRequests {
                retry_after_seconds,
            } => Some(*retry_after_seconds),
            _ => None,
        };
        let (status, message) = match &self {
            AppError::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                "Authentication required".to_string(),
            ),
            AppError::UnauthorizedWith(msg) => (StatusCode::UNAUTHORIZED, msg.clone()),
            AppError::UnauthorizedReason(msg) => (StatusCode::UNAUTHORIZED, msg.clone()),
            AppError::ServiceUnavailable(msg) => {
                tracing::warn!("Service unavailable: {}", msg);
                (StatusCode::SERVICE_UNAVAILABLE, msg.clone())
            }
            AppError::InvalidCredentials => {
                (StatusCode::UNAUTHORIZED, "Invalid credentials".to_string())
            }
            AppError::InvalidPassword => (
                StatusCode::UNAUTHORIZED,
                "Current password is incorrect".to_string(),
            ),
            AppError::Forbidden(msg) => (StatusCode::FORBIDDEN, msg.clone()),
            AppError::NotFound(msg) => (StatusCode::NOT_FOUND, msg.clone()),
            AppError::Duplicate(msg) => (StatusCode::CONFLICT, msg.clone()),
            AppError::Conflict(msg) => (StatusCode::CONFLICT, msg.clone()),
            AppError::Validation(msg) => (StatusCode::UNPROCESSABLE_ENTITY, msg.clone()),
            AppError::BadRequest(msg) => (StatusCode::BAD_REQUEST, msg.clone()),
            AppError::PayloadTooLarge(msg) => (StatusCode::PAYLOAD_TOO_LARGE, msg.clone()),
            AppError::UpgradeRequired(msg) => (StatusCode::PAYMENT_REQUIRED, msg.clone()),
            AppError::UpstreamRefused(msg) => {
                tracing::warn!(upstream_error = %msg, "Upstream provider refused");
                (StatusCode::FAILED_DEPENDENCY, msg.clone())
            }
            AppError::Hash(msg) => {
                tracing::error!("Password hashing error: {}", msg);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Password hashing error".to_string(),
                )
            }
            AppError::Internal(msg) => {
                tracing::error!("Internal error: {}", msg);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Internal server error".to_string(),
                )
            }
            AppError::Database(e) => {
                tracing::error!(error = %e, "Database error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Database error".to_string(),
                )
            }
            AppError::TooManyRequests(msg) => (StatusCode::TOO_MANY_REQUESTS, msg.clone()),
            AppError::TooManyAttempts {
                retry_after_seconds,
            } => (
                StatusCode::TOO_MANY_REQUESTS,
                format!(
                    "Too many attempts. Try again in {} minutes, or reset your password.",
                    minutes_from_seconds(*retry_after_seconds)
                ),
            ),
            AppError::TooManyResetRequests {
                retry_after_seconds,
            } => (
                StatusCode::TOO_MANY_REQUESTS,
                format!(
                    "Too many reset requests. Try again in {} minutes.",
                    minutes_from_seconds(*retry_after_seconds)
                ),
            ),
            AppError::Upstream(msg) => {
                tracing::warn!(upstream_error = %msg, "Upstream dependency failed");
                (StatusCode::BAD_GATEWAY, msg.clone())
            }
            AppError::Jwt(e) => {
                tracing::warn!(error = %e, "JWT error");
                (StatusCode::UNAUTHORIZED, "Invalid token".to_string())
            }
        };

        let mut payload = json!({
            "error": true,
            "message": message,
            "code": status.as_u16()
        });
        if let Some(seconds) = retry_after {
            payload["retry_after_seconds"] = json!(seconds.max(1));
        }

        let mut response = (status, Json(payload)).into_response();
        if let Some(seconds) = retry_after {
            // A header value, not a sentence: `Retry-After` is defined in seconds (RFC 9110 §10.2.3).
            if let Ok(value) = axum::http::HeaderValue::from_str(&seconds.max(1).to_string()) {
                response
                    .headers_mut()
                    .insert(axum::http::header::RETRY_AFTER, value);
            }
        }
        response
    }
}

/// Whole minutes for a caller-facing sentence: rounded UP, minimum 1 — "try again in 0 minutes"
/// would be a promise the clock cannot keep.
fn minutes_from_seconds(seconds: i64) -> i64 {
    let seconds = seconds.max(1);
    let whole = seconds / 60;
    let partial = i64::from(seconds % 60 != 0);
    (whole + partial).max(1)
}

pub type ApiResult<T> = Result<T, AppError>;

/// The fleet-canonical result alias the shared `integration_schema` module uses.
pub type AppResult<T> = Result<T, AppError>;
