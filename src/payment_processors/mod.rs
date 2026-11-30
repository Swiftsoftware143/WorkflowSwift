//! Payment processors — THREE selectable slots and ONE active processor per workspace (kanban t_4bdff519).
//!
//! Port of the CoreSwift pattern proved on t_4241f51d. Why this exists: every money path in the
//! fleet was built around ONE provider, and the owner is now choosing between Stripe direct, NMI
//! and Electronic Payments (EPI). Rather than bake a processor into code, the choice is a SETTING:
//! each workspace may hold all three slots, exactly one of them is active for checkout, and
//! switching is one request.
//!
//! What this module owns:
//!   * the three slots, stored in `provider_keys` beside every other credential. The primary secret
//!     is `api_key` (sealed `enc:v1:` per account) and the companion credentials live one-per-value
//!     in `provider_keys.secrets`, sealed the same way. Nothing here is ever logged or returned in
//!     clear — reads answer `api_key_masked` and `secrets_masked`, and only the ACCOUNT ADMIN can
//!     ask.
//!   * the active-processor setting (`payment_processor_settings`, one row per workspace).
//!   * a TEST CONNECTION per slot that never moves money: Stripe's `GET /v1/account`, NMI's
//!     read-only query API, and EPI/Merchant360's `GET /me`.
//!   * one signed receiver per provider. Each refuses an unsigned, forged or stale delivery with a
//!     4xx BEFORE parsing the body, and a signed event is RECORDED, never acted on — no money state
//!     changes here. A receiver for a processor that is configured but NOT active answers 409 in
//!     words, which is what makes "switching the active processor changes which receiver is
//!     consulted" observable.
//!
//! Deliberately out of scope: prices, charging, subscriptions. This card makes the processor a
//! setting.

pub mod slots;
pub mod test_connection;
pub mod webhooks;

use crate::AppState;
use axum::Router;

pub use slots::{active_for, list_processors, load, set_active, Slot, NOT_SET_UP};
pub use test_connection::test_processor;

/// Account admin for the BYOK credential surfaces (kanban t_4bdff519, adapter map).
///
/// `require_account_admin` in CoreSwift gates on the workspace's owner/admin roles; this app's live
/// roles are `super_admin`, `company_admin`, `admin` and `user`, and the platform flag
/// (`perm_is_super_admin`) always passes. A `member`/`user` holding the account id must not manage —
/// or even enumerate — the workspace's payment credentials.
pub fn is_account_admin(claims: &crate::auth::models::Claims) -> bool {
    claims.perm_is_super_admin.unwrap_or(false)
        || matches!(
            claims.role.as_str(),
            "super_admin" | "company_admin" | "admin"
        )
}

/// The account-admin surface, nested at `/api/v1/payment-processors`. It carries NO auth or
/// rate-limit layer of its own: `routes.rs` nests it inside `protected_routes`, where it inherits
/// the app's auth, per-account rate limit and body-read deadline exactly like `/provider-keys`.
pub fn router(_state: AppState) -> Router<AppState> {
    Router::new()
        // GET  — the three slots, which is active, and the webhook address for each.
        // PUT  — choose the active processor (a setting, not a deploy).
        .route("/", axum::routing::get(list_processors).put(set_active))
        // POST — prove one slot's credentials with a call that cannot move money.
        .route("/{provider}/test", axum::routing::post(test_processor))
}
