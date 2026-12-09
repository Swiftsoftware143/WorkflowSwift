use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    pub sub: String,
    pub aid: String,
    pub role: String,
    pub exp: usize,
    pub iat: usize,
    pub perm_is_super_admin: Option<bool>,
    /// TRUE only on the token `register` returns when it had to MINT the first password and the
    /// mail carrying it did not leave the building. `set_initial_password` is the only handler that
    /// accepts it, and saving a password clears `users.password_undelivered` (the latch that makes
    /// the offer one-shot), so the claim can never be replayed into a password overwrite. Every
    /// other mint leaves it `false`; `#[serde(default)]` keeps tokens issued before this field
    /// existed decodable — they were all delivered-password sessions.
    #[serde(default)]
    pub pwd_minted: bool,
    /// The workspace this session is working in (`workspaces.id`). `None` on a token minted before
    /// the switcher shipped, or on an impersonation/API-key token. Switching re-mints with this set.
    #[serde(default)]
    pub wsid: Option<String>,
    /// TRUE only when the bearer was resolved as an issued API key (`auth::api_key_auth::authenticate`),
    /// never a session JWT. The erasure and close handlers refuse it, because a durable key that can
    /// end or wipe an account is exactly the door the fleet standard §4 closes. `#[serde(default)]`
    /// keeps tokens issued before this field existed decodable — they are all session tokens.
    #[serde(default)]
    pub via_api_key: bool,
    /// The API key's own `name` (its console label) when the bearer was an API key — the MCP door
    /// uses it as the audit subject so a write is attributable to the KEY, never to bytes of it.
    /// `None` on a session JWT and on tokens minted before the field existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_name: Option<String>,
    /// The API key ROW id (`api_keys.id`) when the bearer was an API key — the audit subject's
    /// stable actor id (kanban t_bb4d4d33). A label can repeat; an id survives a rotation of the
    /// key's value. `None` on a session JWT and on tokens minted before the field existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_id: Option<Uuid>,
}

/// Body of `POST /api/v1/auth/initial-password` — the password a customer whose credentials mail
/// failed chooses for themselves (kanban class 2026-10-27).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitialPasswordRequest {
    pub password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub id: Uuid,
    pub aid: Uuid,
    pub email: String,
    pub password_hash: String,
    pub name: String,
    pub role: String,
    pub is_active: bool,
    pub last_login_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub perm_is_super_admin: bool,
    pub permissions: serde_json::Value,
}

impl<'r> sqlx::FromRow<'r, sqlx::postgres::PgRow> for User {
    fn from_row(row: &'r sqlx::postgres::PgRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            id: row.try_get("id")?,
            aid: row.try_get("tenant_id")?,
            email: row.try_get("email")?,
            password_hash: row.try_get("password_hash")?,
            name: row.try_get("name")?,
            role: row.try_get("role")?,
            is_active: row.try_get("is_active")?,
            last_login_at: row.try_get("last_login_at")?,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
            perm_is_super_admin: row.try_get("perm_is_super_admin")?,
            permissions: row.try_get("permissions")?,
        })
    }
}

/// The signed-in account as `GET /api/v1/auth/me` answers it (programme card t_2cb77960, this
/// app's card t_39cea779).
///
/// Wider than [`UserResponse`] by exactly the fields the account screen needs and the raw users
/// row does not carry: `plan_name` (the REAL tier, never the role word "User"), the optional
/// `username`/`company` the Profile screen edits, and `avatar_url` when a picture exists. Optional
/// fields are skipped when absent so a caller that reads `user.company === undefined` sees "not
/// set" rather than an explicit null.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeResponse {
    pub id: Uuid,
    pub aid: Uuid,
    pub email: String,
    pub name: String,
    pub role: String,
    pub is_active: bool,
    pub last_login_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    /// The SAME flag the admin middleware enforces (`claims.perm_is_super_admin`, set from
    /// `users.perm_is_super_admin`). The admin console needs it to know whether the operator
    /// surface is its own: without it the console offered its Admin tab to a tenant user whose
    /// every call under it answered 403 "Admin access required".
    pub perm_is_super_admin: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub company: Option<String>,
    pub plan_name: String,
    /// Whether this account HOLDS the plan `plan_name` names, or is only BOUNDED by it
    /// (2026-10-28). `plan_name` always answers the tier the write gates enforce; for an account
    /// with no active `account_plans` row that is the install's fallback tier, which is what its
    /// limits are but not something the customer chose. A console must read this before it writes
    /// "your plan" beside the name. `features::plan_assigned` is the one resolver for it, and it
    /// degrades to `true`, so an unreadable row can never make a paid workspace look plan-less.
    pub plan_assigned: bool,
    /// The SLUG of the tier `plan_name` names — the fleet's identifier for a plan (cron `default`,
    /// 2026-11-09). The tag→free-account provisioning contract names a tier by `source_app` +
    /// `plan_slug`, and every sibling app now publishes it on this route (ADASwift `plan_slug`,
    /// FunnelSwift since 2026-11-09); this one answered only the display NAME, so a client had to
    /// join `plan_tiers` itself to learn which tier a workspace holds. None when the row carries no
    /// slug — additive, so no existing reader of `plan_name`/`plan_assigned` moves.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserResponse {
    pub id: Uuid,
    pub aid: Uuid,
    pub email: String,
    pub name: String,
    pub role: String,
    pub is_active: bool,
    pub last_login_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

impl From<User> for UserResponse {
    fn from(u: User) -> Self {
        Self {
            id: u.id,
            aid: u.aid,
            email: u.email,
            name: u.name,
            role: u.role,
            is_active: u.is_active,
            last_login_at: u.last_login_at,
            created_at: u.created_at,
        }
    }
}

/// Request for admin to create a user account
#[derive(Debug, Deserialize)]
pub struct AdminCreateAccountRequest {
    pub name: String,
    pub email: String,
    pub account_name: Option<String>,
    pub account_slug: Option<String>,
    pub plan_slug: Option<String>,
    pub industry_slug: Option<String>,
}

/// Request for inviting a team member
#[derive(Debug, Deserialize)]
pub struct TeamInviteRequest {
    pub name: String,
    pub email: String,
    pub role: Option<String>,
    pub permissions: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub token_type: String,
    pub expires_in: i64,
    pub user: UserResponse,
}

#[derive(Debug, Deserialize)]
pub struct RegisterRequest {
    pub name: String,
    pub email: String,
    /// OPTIONAL: the signup page collects NAME + EMAIL only (David's model), so a missing
    /// `password` deserialises to `""`; the server then mints one and emails it.
    #[serde(default)]
    pub password: String,
    pub account_name: Option<String>,
    pub account_slug: Option<String>,
    pub industry_slug: Option<String>,
    pub plan_slug: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub token_type: String,
    pub expires_in: i64,
    pub user: UserResponse,
    pub account: AccountResponse,
    /// The paid tier the visitor picked on the pricing page, once it has been filed as a
    /// machine-readable `plan_request` ticket (`{plan_slug, plan_name}`). Null when they picked
    /// Free, named no tier, or the catalogue no longer holds it.
    pub plan_request: Option<serde_json::Value>,
    /// The REGISTER answer only: whether the welcome/credentials mail carrying the first password
    /// actually left the building. A customer whose mail failed held an account nobody could sign
    /// into while the page told them to check an inbox that would stay empty — the defect
    /// FunnelSwift, ADASwift, IncentiveSwift and missedcallrespondr already answer this field for.
    /// Absent (`None`) on every response that is not a signup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credentials_emailed: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountResponse {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub is_active: bool,
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

#[derive(Debug, Deserialize)]
pub struct ForgotPasswordRequest {
    pub email: String,
}

#[derive(Debug, Deserialize)]
pub struct ResetPasswordRequest {
    pub token: String,
    pub new_password: String,
}

#[derive(Debug, Serialize)]
pub struct MessageResponse {
    pub message: String,
}
