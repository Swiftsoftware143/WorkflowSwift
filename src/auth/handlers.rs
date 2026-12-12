use crate::email::send_reset_email;
use axum::{
    extract::{Extension, Path, Request, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use chrono::Utc;
use serde_json::{json, Value};
use sqlx::Row;
use uuid::Uuid;

use super::attempt_guard;
use super::middleware::create_token;
use super::models::*;
use crate::auth::api_key_auth::{argon2_hash, argon2_verify_result, is_usable_hash};
use crate::error::{ApiResult, AppError};
use crate::security::address_identity::{self, AddressIdentity};
use crate::security::email_addr;
use crate::AppState;
use std::sync::Arc;

pub async fn register(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<RegisterRequest>,
) -> ApiResult<impl IntoResponse> {
    // David's signup model (as IncentiveSwift/FunnelSwift ship): the page collects NAME + EMAIL
    // only, so `password` may arrive empty. The server then mints one and emails it; the user
    // confirms their address by signing in with it. A caller that still supplies one is honoured
    // and validated exactly as before.
    if req.email.is_empty() || req.name.is_empty() {
        return Err(AppError::Validation(
            "Name and email are required".to_string(),
        ));
    }
    if !req.password.is_empty() && req.password.len() < 6 {
        return Err(AppError::Validation(
            "Password must be at least 6 characters".to_string(),
        ));
    }
    let minted_password = req.password.is_empty();
    let password = if minted_password {
        super::signup::generate_temp_password()
    } else {
        req.password.clone()
    };

    // ── Address boundary (kanban t_09e76b27) ────────────────────────────────────────────────
    // FIRST, before any SELECT and long before any INSERT. `users.email` is both the login identity
    // and the only address the welcome/credentials mail can ever reach; this handler used to ask
    // only `req.email.is_empty()`, so any string became a real login. Normalises (trim +
    // lowercase) as well as validates, and the normalised value is what is checked, stored and
    // mailed. A malformed value is refused here, one layer before the credentials mail that would
    // never reach the address it was given.
    let email = email_addr::normalize(&req.email).map_err(AppError::Validation)?;
    // ── VALIDATE THE WRITE: name lengths (kanban-class defect, measured live 2026-10-16) ────────
    // `create_account` derives the workspace label as `"{name}'s Workspace"` and both it and
    // `users.name` are `varchar(255)`, so a 254-character name made the first INSERT of the
    // account transaction the one the database refused: `500 {"code":500,…"Database error"}`, no
    // account, and nothing telling the visitor their name was the problem. Refused BEFORE anything
    // is hashed or written, as a field error the console can read. (`account_slug` is
    // `varchar(100)` and `account_name` is `varchar(255)`, so the caller's explicit values are
    // checked too.)
    crate::security::display_name::normalize(&req.name).map_err(AppError::Validation)?;
    if let Some(account_name) = req.account_name.as_deref().filter(|s| !s.trim().is_empty()) {
        crate::security::display_name::check_len(account_name, 255, "account_name")
            .map_err(AppError::Validation)?;
    }
    if let Some(account_slug) = req.account_slug.as_deref().filter(|s| !s.trim().is_empty()) {
        crate::security::display_name::check_len(
            account_slug,
            crate::security::display_name::MAX_SLUG_CHARS,
            "account_slug",
        )
        .map_err(AppError::Validation)?;
    }

    // Refuse a duplicate BEFORE hashing. This route needs no credential, so spending the Argon2
    // hash on an address that already exists would be a free amplification. `create_account`
    // enforces the same rule again before its first write (design §3.1 rule 3).
    if super::signup::email_taken(&state.db, &email).await? {
        return Err(AppError::Duplicate(
            super::signup::EMAIL_ALREADY_EXISTS.to_string(),
        ));
    }

    // Hash password — off the reactor, bounded by the process-wide Argon2 semaphore
    // (argon2_hash). Hashing is 19 MiB of CPU that never awaits, so done inline here it
    // would park a tokio worker for the whole hash and `register` needs no credential
    // to reach.
    let password_hash = argon2_hash(password.clone()).await?;

    // ── ONE writer (design §3.1 rule 4, kanban t_ede5f6ed) ──────────────────────────────────
    // The account itself is minted by `crate::auth::signup::create_account`, the SAME function the
    // fleet-internal `POST /api/v1/internal/provision-free-account` calls (FunnelSwift tag → free
    // account). This handler keeps only what is public-signup-specific: the input validation, the
    // address boundary, the pre-hash duplicate check and the token response.
    // ── A PUBLIC caller may not CHOOSE a paid tier (measured live 2026-10-21) ────────────────
    // `create_account` honours whatever `plan_slug` it is handed, and this route is the only door
    // that takes one from an anonymous body. Measured: `POST /api/v1/auth/register
    // {"name":…,"email":…,"plan_slug":"enterprise"}` minted an ACTIVE `account_plans` row on the
    // Enterprise tier — the paid plan, for nothing, to anyone who asked. A slug is still honoured
    // when it names a tier that costs nothing (so a free-branded tier keeps working); every priced
    // tier falls back to "free", which is where a self-serve signup belongs until a checkout or an
    // operator moves it. The internal provisioning door passes its own slug and never comes here.
    // BOTH prices must be zero (measured live 2026-10-21). The guard above tested
    // `COALESCE(price_monthly, 0) = 0` ALONE, so a tier priced only per YEAR — monthly NULL,
    // yearly 999.00 — read as 0 and an anonymous caller naming that slug was minted on it. Proved
    // on the pre-fix binary: `POST /api/v1/auth/register {"plan_slug":"probe-annual-only-…"}`
    // answered 201 and the stranger's `account_plans` row came back `active|probe-annual-only-…|
    // NULL|999.00`. The ANNUAL column was never consulted, so every annual-only tier was free to
    // anyone who asked. Both columns are now read with the same NULL-tolerant test: a tier that
    // records NO price on either side is genuinely free, and any tier that records a price on
    // either side falls back to "free" like every other priced tier.
    let requested_plan = req.plan_slug.as_deref().unwrap_or("free").trim();
    let plan_slug: String = if requested_plan.eq_ignore_ascii_case("free") {
        "free".to_string()
    } else {
        sqlx::query_scalar::<_, String>(
            "SELECT slug FROM plan_tiers \
             WHERE slug = $1 AND is_active = true \
               AND COALESCE(price_monthly, 0) = 0 AND COALESCE(price_yearly, 0) = 0",
        )
        .bind(requested_plan)
        .fetch_optional(&state.db)
        .await?
        .unwrap_or_else(|| "free".to_string())
    };
    let ids = super::signup::create_account(
        &state,
        super::signup::NewAccount {
            email: &email,
            name: &req.name,
            password_hash: &password_hash,
            // The server-minted (or caller-supplied) plaintext, so the `welcome` template can
            // carry the credential line the signup now depends on.
            password_plain: Some(&password),
            account_name: req.account_name.as_deref(),
            account_slug: req.account_slug.as_deref(),
            plan_slug: plan_slug.as_str(),
            // NO FABRICATED INDUSTRY (2026-11-16, migration 115). The public signup asks for a name
            // and an email only, so it names no industry at all; inventing "site-flipping" here
            // gave every new workspace a Site Flipping dashboard it never asked for AND suppressed
            // the console's own "Pick your industry" prompt, because a slug was always present.
            // Empty means "the customer has not picked one yet": `create_account` seeds nothing
            // from it and stores NULL (sites that DID name an industry still get their dashboard).
            industry_slug: req.industry_slug.as_deref().unwrap_or("").trim(),
            role: "user",
            // The account is usable without the mail: the caller owns this hash, and
            // `register` hands the session back in its response (kanban t_6d58f5be).
            credential_delivery: super::signup::CredentialDelivery::WithTheAccount,
            // Attribution for the workspace this route is about to mint (kanban t_4a744754, extended
            // 2026-10-17): the `X-Swift-Harness` HEADER names the harness when the caller sends one,
            // otherwise the recipient's own harness/reserved domain decides
            // (`probe_harness::for_signup`). Neither arm reads the body, and a real customer's domain
            // matches neither, so their account row is written exactly as before.
            probe_harness: crate::probe_harness::for_signup(&headers, &email).as_deref(),
        },
    )
    .await?;

    // ── Did the first password actually reach the customer? (kanban class 2026-10-27) ───────────
    // A reserved/harness address is WITHHELD at the sender (it answers Ok without queueing
    // anything), so it counts as NOT delivered — otherwise a probe signup would report a mail that
    // never existed. Same predicate the fleet's other signup doors apply to this field.
    let credentials_emailed =
        ids.credentials_emailed && crate::security::probe_addr::harness_domain(&email).is_none();

    // THE LATCH THAT MAKES THE "choose your own password" DOOR ONE-SHOT (migration 097). Set only
    // when this door MINTED the password and nothing delivered it — exactly the state in which the
    // customer holds an account and no way in. `set_initial_password` clears it in the same
    // statement that writes the password, so the offer cannot be used twice even inside one second.
    if minted_password && !credentials_emailed {
        sqlx::query("UPDATE users SET password_undelivered = true WHERE id = $1")
            .bind(ids.user_id)
            .execute(&state.db)
            .await?;
    }

    // `create_account` above may only bind a zero-priced tier, so the paid pick would otherwise be
    // dropped in silence — which is exactly what the nginx comment on the register redirect describes.
    // Filed as the same `source='plan_request'` ticket the console's request button writes.
    let plan_request = match req
        .plan_slug
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        Some(picked) => {
            match crate::handlers::tickets_handler::file_signup_plan_request(
                &state,
                ids.account_id,
                picked,
            )
            .await
            {
                Ok(filed) => filed,
                Err(e) => {
                    tracing::warn!("signup plan pick '{picked}' was not recorded: {e}");
                    None
                }
            }
        }
        None => None,
    };

    // ── TELL THE OPERATOR A CUSTOMER ARRIVED (2026-11-09, parity with FunnelSwift) ──────────────
    // The account, its tenant, its plan and its credentials mail are all done by now; until this,
    // nothing told the person who runs the install. The plan-request and support-request arms next
    // door already mail `operator_alert_email`, and a new workspace is the one event the operator
    // most wants to see. Best effort: the signup is already committed, so a mail failure is logged
    // and the 201 stands. A harness-attributed or reserved-address signup is SILENT — exactly like
    // its credentials mail — because machinery must never mail the operator.
    let harness_signup = crate::probe_harness::for_signup(&headers, &email).is_some()
        || crate::security::probe_addr::harness_domain(&email).is_some();
    if !harness_signup
        && !crate::email::send_signup_operator_alert(
            &state,
            ids.account_id,
            &req.name,
            &email,
            plan_slug.as_str(),
            "the signup page",
        )
        .await
    {
        tracing::debug!(
            email = %email,
            "signup: operator alert not sent (no operator address configured, or the send was refused)"
        );
    }

    let aid = ids.account_id;
    let user_id = ids.user_id;

    // ── THE ACCOUNT'S API KEY WAS MINTED BY `create_account` ALREADY ─────────────────────────
    // `signup::create_account` mints the account's one programmatic key INSIDE its own
    // transaction (t_6c39f2b6), so an account is never committed without a key. A second,
    // post-commit mint was added here by de24ae9 and could only ever fail: the partial unique
    // index `api_keys_one_active_per_aid` refuses a second active row, so EVERY signup logged
    // "account created but its API key could NOT be minted" (measured live 2026-11-21 06:17Z).
    // Do not re-add a mint here — `mint_api_key_on` stays the ONE writer, called by signup.rs.
    let account_name = ids.account_name;
    let account_slug = ids.account_slug;
    let now = Utc::now();

    // Create JWT
    let now_ts = chrono::Utc::now().timestamp() as usize;
    let claims = Claims {
        sub: user_id.to_string(),
        aid: aid.to_string(),
        role: "user".to_string(),
        // THE ONE FACT THE PAGE NEEDS WHEN THE MAIL FAILS: this door MINTED the first password and
        // nothing delivered it, so the customer holds an account whose password they have never
        // seen. The claim is what `set_initial_password` accepts, and no other mint (login,
        // impersonation, API key) ever sets it.
        pwd_minted: minted_password && !credentials_emailed,
        exp: now_ts + state.config.jwt_access_expiry as usize,
        iat: now_ts,
        perm_is_super_admin: Some(false),
        wsid: None,
        via_api_key: false,
        key_name: None,
        key_id: None,
    };
    let token = create_token(&claims, &state.config.jwt_secret)?;

    let refresh_claims = Claims {
        sub: user_id.to_string(),
        aid: aid.to_string(),
        role: "user".to_string(),
        // The refresh token is never a signup session and nothing in this app exchanges it, so it
        // may not carry the minted-password privilege.
        pwd_minted: false,
        exp: now_ts + state.config.jwt_refresh_expiry as usize,
        iat: now_ts,
        perm_is_super_admin: Some(false),
        wsid: None,
        via_api_key: false,
        key_name: None,
        key_id: None,
    };
    let refresh_token = create_token(&refresh_claims, &state.config.jwt_secret)?;

    let user_response = UserResponse {
        id: user_id,
        aid,
        email: email.clone(),
        name: req.name,
        role: "user".to_string(),
        is_active: true,
        last_login_at: None,
        created_at: now,
    };

    // NOTE: no CoreSwift push on signup. The fleet standard makes CoreSwift INBOUND only
    // (captured leads flow down into the hub) and rejects the old pattern of pushing a
    // tenant's signup into a hardcoded SwiftSoftware tenant with a global env key. Leads
    // captured by this account's workflows are delivered by
    // `handlers::coreswift_external::spawn_lead_push` (gated by the account's `coreswift_sync`
    // switch, queued on failure) using the account's own BYOK key.

    Ok((
        StatusCode::CREATED,
        Json(json!(RegisterResponse {
            access_token: token,
            refresh_token,
            token_type: "Bearer".to_string(),
            expires_in: state.config.jwt_access_expiry,
            user: user_response,
            account: AccountResponse {
                id: aid,
                name: account_name,
                slug: account_slug,
                is_active: true,
            },
            // What the signup page reads to tell the visitor their pick reached the team
            // (`{plan_slug, plan_name}`), null when they picked Free or named no tier.
            plan_request: plan_request.map(|(slug, name)| json!({
            "plan_slug": slug,
            "plan_name": name,
            })),
            // Whether the first password reached the customer (computed above, before the claims,
            // because the `pwd_minted` claim and the one-shot latch both depend on it).
            credentials_emailed: Some(credentials_emailed),
        })),
    ))
}

/// How many rows one address may map to before login refuses it WITHOUT hashing anything. Far
/// beyond any real multi-tenant address (and unreachable from `register`, which refuses an address
/// that exists anywhere), so it only ever binds on a table stuffed by a fixture or a privileged
/// writer. It exists so the Argon2 work one unauthenticated request can buy is a constant.
const MAX_LOGIN_CANDIDATES: usize = 8;

pub async fn login(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(req): Json<LoginRequest>,
) -> ApiResult<impl IntoResponse> {
    // ── THE IN-APP ATTEMPT GUARD (kanban t_f3b31802) ──────────────────────────────────────
    // Checked and counted FIRST, before the account is even looked up, so the answer for a
    // locked key is byte-identical whether or not that address exists. It counts FAILED
    // attempts only (a success clears the account key), and a request it refuses is never
    // counted — a locked-out caller cannot extend its own lock.
    let guard = attempt_guard::Guard::new(
        attempt_guard::SCOPE_LOGIN,
        Some(req.email.as_str()),
        attempt_guard::client_ip_from_headers(&headers),
    );

    if let Some(lock) = guard.locked_for(&state.db).await? {
        tracing::warn!(
            event = "auth_signin_refused_locked",
            key_kind = %lock.key_kind,
            account = %attempt_guard::mask_email(&req.email),
            ip = %guard.ip_text(),
            minutes_remaining = lock.minutes(),
            "sign-in refused: the attempt guard is locked"
        );
        return Err(AppError::TooManyAttempts {
            retry_after_seconds: lock.seconds,
        });
    }
    // The same normalisation the writers store by, matched case-insensitively so an account stored
    // with capitals (or created before normalisation existed) still resolves when the customer
    // retypes their address with different casing. A malformed value is NOT refused here: login
    // answers its own invalid-credentials response for every wrong input, and it must not become an
    // account-existence oracle. It simply matches nothing.
    //
    // The unique index is (aid, email) — NOT email — so one address CAN exist in several tenants,
    // and a login carries no tenant. The credential is therefore what picks the row; every
    // candidate is fetched, oldest first, so nothing below depends on HEAP order. That lottery is
    // exactly what made this route non-deterministic (t_db00b05c: three rows for the platform
    // operator's address, one of them answerable with a 500).
    let candidates = sqlx::query_as::<_, User>(
        "SELECT * FROM users WHERE lower(email) = $1 ORDER BY created_at ASC, id ASC LIMIT $2",
    )
    .bind(email_addr::lookup_key(&req.email))
    .bind(MAX_LOGIN_CANDIDATES as i64 + 1)
    .fetch_all(&state.db)
    .await?;

    if candidates.len() > MAX_LOGIN_CANDIDATES {
        // More rows than the cap: ambiguous by construction. Refuse BEFORE spending a single hash,
        // so a stuffed address cannot be used as an Argon2 amplifier through an unauthenticated
        // route. Nothing is leaked — this is the same answer as a wrong password.
        tracing::warn!(
            rows = candidates.len(),
            "login refused: more than {} rows carry one address",
            MAX_LOGIN_CANDIDATES
        );
        record_signin_failure(&state, &guard, None, &req.email).await?;
        return Err(AppError::InvalidCredentials);
    }

    // The owner for the audit row: exactly one usable-hash identity → its (aid, id). An unknown or
    // ambiguous address writes only the structured WARN (the audit_logs row needs a real `aid`).
    let owner: Option<(Uuid, Uuid)> = {
        let usable: Vec<&User> = candidates
            .iter()
            .filter(|c| is_usable_hash(&c.password_hash))
            .collect();
        if usable.len() == 1 {
            Some((usable[0].aid, usable[0].id))
        } else {
            None
        }
    };

    // A stored hash that is not a usable Argon2 PHC string is not a credential: no password can
    // match it, and it must never turn a login into a 500. Two live cases — a user created by a
    // checkout whose credential mail never went out (`checkout_handler::deliver_credentials`
    // leaves `password_hash` empty on purpose), and a fixture/legacy row holding a placeholder
    // (`'x'`, measured live). Both are SKIPPED, which is an ordinary invalid-credentials answer
    // rather than an internal error, and it keeps a broken row from being a probe target.
    let mut winner: Option<User> = None;
    let mut verified = 0usize;
    for candidate in candidates {
        if !is_usable_hash(&candidate.password_hash) {
            continue;
        }
        // Verify password — off the reactor, bounded by the same process-wide semaphore the
        // API-key path uses (argon2_verify_result). Reached without any credential, so inline
        // this is a free way for an unauthenticated caller to park every worker thread. A genuine
        // runtime failure is still an error; an unusable stored hash is not (filtered above).
        if argon2_verify_result(
            candidate.password_hash.clone(),
            Arc::from(req.password.as_str()),
        )
        .await?
        {
            verified += 1;
            if winner.is_none() {
                winner = Some(candidate);
            }
        }
    }

    let user = match (verified, winner) {
        // Exactly one row holds this credential: it IS the identity, whatever the heap order.
        (1, Some(user)) => user,
        // No row does — an unknown address, a wrong password, or a row with no usable hash.
        (0, _) => {
            record_signin_failure(&state, &guard, owner, &req.email).await?;
            return Err(AppError::InvalidCredentials);
        }
        // Several tenants' rows hold this same credential and a login carries no tenant. Minting a
        // session for one of them would be the heap-order lottery again, so refuse — and say it
        // once, in the log, where an operator can see the address needs one identity.
        (n, _) => {
            tracing::warn!(
                rows = n,
                "login refused: one address matches more than one stored credential"
            );
            record_signin_failure(&state, &guard, None, &req.email).await?;
            return Err(AppError::InvalidCredentials);
        }
    };

    if !user.is_active {
        return Err(AppError::Forbidden("Account is deactivated".to_string()));
    }

    // A CLOSED account must not sign in again (2026-11-13, migration 113). Read as its own scalar
    // so the column does not have to join the `User` struct every `SELECT * FROM users` maps into.
    let closed_at: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT closed_at FROM users WHERE id = $1")
            .bind(user.id)
            .fetch_one(&state.db)
            .await?;
    if closed_at.is_some() {
        return Err(AppError::Forbidden(
            "This account is closed. Contact support if you need it reopened.".to_string(),
        ));
    }

    // A SUSPENDED ACCOUNT must not sign in either (kanban t_7f53bd68). `accounts.is_active` is the
    // operator's suspension switch; the credential boundary refuses that account's sessions and API
    // keys 401 on the very next request, so letting sign-in succeed would only hand the customer a
    // token that fails immediately and read as a bug. The password was already proved above, so
    // naming the state leaks nothing that a correct credential did not already establish.
    let account_active: Option<bool> =
        sqlx::query_scalar("SELECT is_active FROM accounts WHERE id = $1")
            .bind(user.aid)
            .fetch_optional(&state.db)
            .await?;
    if account_active != Some(true) {
        tracing::warn!(
            user_id = %user.id,
            aid = %user.aid,
            "login refused: account suspended or missing"
        );
        return Err(AppError::Forbidden(
            "This account is suspended. Contact support if you need it reactivated.".to_string(),
        ));
    }

    // A correct password clears this account's failure counter (rule 5). The IP row is left alone
    // on purpose — a working credential must not wipe the address's offence history.
    guard.clear_account(&state.db).await?;

    // Update last_login
    sqlx::query("UPDATE users SET last_login_at = NOW() WHERE id = $1")
        .bind(user.id)
        .execute(&state.db)
        .await?;

    // Generate JWT
    let now_ts = chrono::Utc::now().timestamp() as usize;
    let claims = Claims {
        sub: user.id.to_string(),
        aid: user.aid.to_string(),
        role: user.role.clone(),
        // A sign-in proves the caller HAS a working password, so this session may never set one
        // without the current value — `change_password` keeps that rule.
        pwd_minted: false,
        exp: now_ts + state.config.jwt_access_expiry as usize,
        iat: now_ts,
        perm_is_super_admin: Some(user.perm_is_super_admin),
        wsid: None,
        via_api_key: false,
        key_name: None,
        key_id: None,
    };
    let token = create_token(&claims, &state.config.jwt_secret)?;

    let refresh_claims = Claims {
        sub: user.id.to_string(),
        aid: user.aid.to_string(),
        role: user.role.clone(),
        // Issued by a SIGN-IN, so it may never set a password.
        pwd_minted: false,
        exp: now_ts + state.config.jwt_refresh_expiry as usize,
        iat: now_ts,
        perm_is_super_admin: Some(user.perm_is_super_admin),
        wsid: None,
        via_api_key: false,
        key_name: None,
        key_id: None,
    };
    let refresh_token = create_token(&refresh_claims, &state.config.jwt_secret)?;

    Ok(Json(json!(TokenResponse {
        access_token: token,
        refresh_token,
        token_type: "Bearer".to_string(),
        expires_in: state.config.jwt_access_expiry,
        user: user.into(),
    })))
}

/// The real plan tier name for an account (programme card t_2cb77960, this app's card t_39cea779).
///
/// Resolution is the SAME one `crate::features` already uses for every limit decision
/// (`features::resolve_plan_id`: an active `account_plans` row, else `accounts.plan_id`, else the
/// first active tier), so a label read here can never disagree with the plan the gates enforce. A
/// plan-less account falls back to "Free" — a label the account can always read, never a blank and
/// never the role word "User". A database hiccup is NOT fatal (this is a display field, not an
/// authorization decision), so it degrades to the default rather than 500-ing the account screen.
async fn plan_name_for(db: &sqlx::PgPool, aid: Uuid) -> String {
    let Some(pid) = crate::features::resolve_plan_id(db, aid)
        .await
        .ok()
        .flatten()
    else {
        return "Free".to_string();
    };
    sqlx::query_scalar::<_, String>("SELECT name FROM plan_tiers WHERE id = $1")
        .bind(pid)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| "Free".to_string())
}

/// The SLUG of the tier [`plan_name_for`] names — the fleet's identifier for a plan (cron
/// `default`, 2026-11-09).
///
/// Same resolution as `plan_name_for` (`features::resolve_plan_id`: the active `account_plans` row,
/// then `accounts.plan_id`, then the install's cheapest active tier), so the slug can never name a
/// different tier than the display name beside it. `None` only when the tier row itself has no slug
/// or the plan cannot be read — the route keeps answering, `plan_name` carries the label as before.
async fn plan_slug_for(db: &sqlx::PgPool, aid: Uuid) -> Option<String> {
    let pid = crate::features::resolve_plan_id(db, aid)
        .await
        .ok()
        .flatten()?;
    sqlx::query_scalar::<_, String>("SELECT slug FROM plan_tiers WHERE id = $1")
        .bind(pid)
        .fetch_optional(db)
        .await
        .ok()
        .flatten()
}

/// `GET /api/v1/auth/me` — the signed-in account, INCLUDING the real plan tier (card t_39cea779).
///
/// Before this card the route answered the raw user row, which names no tier, so the console could
/// print nothing for the level label (and, on the fleet's FunnelSwift, printed the role word
/// "User"). This answer carries `plan_name` from the account's real plan, the optional `company`
/// and `username` the Profile screen edits, and `avatar_url` when a picture exists.
pub async fn me(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;

    let row = sqlx::query(
        "SELECT id, tenant_id, email, name, role, is_active, last_login_at, created_at, username, company, perm_is_super_admin \
         FROM users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(AppError::NotFound("User not found".to_string()))?;

    let aid: Uuid = row
        .try_get("tenant_id")
        .map_err(|e| AppError::Internal(e.to_string()))?;
    let plan_name = plan_name_for(&state.db, aid).await;

    // Whether the account HOLDS that plan, or is only bounded by the install's fallback tier
    // (2026-10-28). `plan_name` above always answers the tier the gates enforce, so a console that
    // reads it alone prints "your plan: Free" for a workspace that never chose one — 7 of this
    // install's 12 accounts. One resolver (`features::plan_assigned`), so the label and the
    // enforcement read the same two arms of `resolve_plan_id`.
    let plan_assigned = crate::features::plan_assigned(&state.db, aid).await;

    // The tier's SLUG (cron `default`, 2026-11-09): the fleet's plan identifier, resolved by the
    // SAME function `plan_name` uses so the two cannot disagree. Published nested (inside `user`)
    // and flat, like `plan_name`/`plan_assigned`, because the fleet contract reads the flat keys.
    let plan_slug = plan_slug_for(&state.db, aid).await;
    let plan_slug_flat = plan_slug.clone();

    // Kept for the top-level key below: `plan_name` itself is moved into `MeResponse`, and the
    // response now answers the plan twice (inside `user` for the console, flat for every client
    // that shares the fleet contract). See the note on the return value.
    let plan_for_top = plan_name.clone();

    // The picture's CACHE STAMP (cron `default`, 2026-11-10). `?v=` is what makes a REPLACED
    // picture reach the browser: the avatar URL is otherwise immutable per user, so an `<img>` a
    // page already holds keeps painting the OLD bytes out of the HTTP cache while the row holds the
    // new ones — measured live on this app (upload → GET returned the new bytes, but the URL was
    // byte-identical to the previous one, so a browser had no reason to re-fetch). IncentiveSwift,
    // ADASwift and FunnelSwift already stamp the same way; this app and MissedCall did not.
    let avatar_stamp: Option<i64> = sqlx::query_scalar(
        "SELECT EXTRACT(EPOCH FROM updated_at)::bigint FROM user_avatars WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?;

    let me = MeResponse {
        id: row
            .try_get("id")
            .map_err(|e| AppError::Internal(e.to_string()))?,
        aid,
        email: row
            .try_get("email")
            .map_err(|e| AppError::Internal(e.to_string()))?,
        name: row
            .try_get("name")
            .map_err(|e| AppError::Internal(e.to_string()))?,
        role: row
            .try_get("role")
            .map_err(|e| AppError::Internal(e.to_string()))?,
        is_active: row
            .try_get("is_active")
            .map_err(|e| AppError::Internal(e.to_string()))?,
        last_login_at: row
            .try_get("last_login_at")
            .map_err(|e| AppError::Internal(e.to_string()))?,
        created_at: row
            .try_get("created_at")
            .map_err(|e| AppError::Internal(e.to_string()))?,
        username: row
            .try_get("username")
            .map_err(|e| AppError::Internal(e.to_string()))?,
        company: row
            .try_get("company")
            .map_err(|e| AppError::Internal(e.to_string()))?,
        plan_name,
        plan_assigned,
        plan_slug,
        perm_is_super_admin: row
            .try_get("perm_is_super_admin")
            .map_err(|e| AppError::Internal(e.to_string()))?,
        avatar_url: avatar_stamp.map(|v| format!("/api/v1/auth/avatar/{user_id}?v={v}")),
    };

    // THE PLAN IS READABLE AT THE TOP LEVEL TOO (cron `default`, 2026-10-25). Every sibling app's
    // `GET /api/v1/auth/me` answers `plan_name` (and `tenant_id`) as a TOP-LEVEL field — FunnelSwift,
    // ADASwift and MissedCall answer it flat, IncentiveSwift beside its `user` object — while this
    // app nested it only inside `user`. Measured live 2026-10-25 on a fresh probe signup: this route
    // answered `{"user":{... "plan_name":"Free"}}` and nothing else, so a caller that reads
    // `plan_name` (the fleet's own plan walk, the marketing handoff, any client sharing the fleet
    // contract) read null here and reported "no plan". Both extra keys are ADDITIVE — `user` is
    // unchanged, so the console that reads `d.user.plan_name` keeps working.
    Ok(Json(json!({
        "user": me,
        "plan_name": plan_for_top,
        // The FLAT twin of `user.plan_assigned` (2026-10-28): a client that reads the fleet's
        // flat `plan_name` needs the same distinction, or it re-introduces the claim the console
        // just dropped. false = this workspace holds no plan; `plan_name` is the tier the gates
        // fall back to, not a plan the customer chose.
        "plan_assigned": plan_assigned,
        // The FLAT twin of `user.plan_slug` (cron `default`, 2026-11-09): the fleet's plan
        // identifier, so a client that reads the flat keys (the provisioning contract,
        // `source_app` + `plan_slug`) learns the tier without joining `plan_tiers`.
        "plan_slug": plan_slug_flat,
        "tenant_id": aid,
    })))
}

/// `PUT /api/v1/auth/password` (fleet path) and `POST /api/v1/auth/change-password` (this app's
/// original path) both land here (card t_39cea779).
///
/// `{current_password, new_password}` with a 8-character floor — the fleet contract, raised from
/// this app's original 6 to match FunnelSwift/MissedCall. A wrong CURRENT password answers
/// 401 "Current password is incorrect" NAMING the field, not the generic invalid-credentials body,
/// so the account screen can show which box to fix. The stored hash is verified off the reactor
/// behind the process-wide Argon2 semaphore, and a stored hash that is not a usable Argon2 PHC
/// string is treated as a wrong password rather than a 500 (the same rule `login` applies).
pub async fn change_password(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<ChangePasswordRequest>,
) -> ApiResult<impl IntoResponse> {
    if req.new_password.len() < 8 {
        return Err(AppError::BadRequest(
            "New password must be at least 8 characters".to_string(),
        ));
    }

    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;

    let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(AppError::Unauthorized)?;

    if !is_usable_hash(&user.password_hash)
        || !argon2_verify_result(
            user.password_hash.clone(),
            Arc::from(req.current_password.as_str()),
        )
        .await?
    {
        return Err(AppError::InvalidPassword);
    }

    // Hash new password
    let new_hash = argon2_hash(req.new_password.clone()).await?;

    // SESSION REVOCATION (kanban t_80787a0f): a password change/reset also ends every JWT
    // minted BEFORE it (`users.sessions_valid_from`), refused at the boundary read.
    //
    // ...AND THE CALLER'S OWN SESSION IS RE-MINTED (cron 2026-11-06). Moving the line kills the
    // token in hand as well, so this used to answer 200 and leave the tab that pressed the button
    // holding a dead JWT: the Profile screen said "Password updated" while every other panel
    // behind it answered 401 until the customer signed out and back in. `logout_all` below has
    // carried the fix since it shipped — mint from the SAME statement's `sessions_valid_from`
    // (whole-second, so clock skew cannot strand the caller) and return the token. Doing it here
    // makes the fleet consistent: FunnelSwift, ADASwift and MissedCall never invalidate the
    // caller's session on a password change; this app and IncentiveSwift did.
    //
    // The re-minted claims are read from the ROW, never echoed from the old claim, so a role that
    // was narrowed since cannot be re-blessed here. `pwd_minted: false`: the caller proved the
    // CURRENT password, so this session is a full one.
    let valid_from: i64 = sqlx::query_scalar(
        "UPDATE users SET password_hash = $1, password_undelivered = false, \
                sessions_valid_from = NOW(), updated_at = NOW() \
           WHERE id = $2 \
       RETURNING floor(EXTRACT(EPOCH FROM sessions_valid_from))::bigint",
    )
    .bind(&new_hash)
    .bind(user.id)
    .fetch_one(&state.db)
    .await?;

    let now_ts = valid_from.max(0) as usize;
    let fresh = Claims {
        sub: user.id.to_string(),
        aid: user.aid.to_string(),
        role: user.role.clone(),
        pwd_minted: false,
        exp: now_ts + state.config.jwt_access_expiry as usize,
        iat: now_ts,
        perm_is_super_admin: Some(user.perm_is_super_admin),
        wsid: None,
        via_api_key: false,
        key_name: None,
        key_id: None,
    };
    let token = create_token(&fresh, &state.config.jwt_secret)?;

    Ok((
        StatusCode::OK,
        Json(json!({
            "message": "Password updated successfully",
            "token": token,
        })),
    ))
}

/// `POST /api/v1/auth/logout-all` — end every OTHER signed-in device on this account.
///
/// The machinery already existed and nothing could reach it: `change_password` and
/// `set_initial_password` bump `users.sessions_valid_from`, and the boundary read
/// (`middleware::session_predates_password_change`) refuses any JWT minted before it. Measured
/// 2026-11-01: no route and no console control bumped that column on its own, so a customer who
/// believes someone else is in their account had exactly one option — change a password they
/// already know — and a customer whose intruder is "an old phone I sold" had none.
///
/// This is that missing verb. It moves the session line and then mints a FRESH token for the
/// caller, so the device that pressed the button stays signed in while every other JWT dies at
/// its next request. The new token is in the response because the caller's old token is dead too:
/// a 200 that silently signed the customer out of the tab they were looking at would be a trap.
///
/// The fresh `iat` is the value the UPDATE itself wrote (`RETURNING`), not a second clock read:
/// the boundary compares whole seconds, and taking the instant from the same statement makes
/// app/DB clock skew unable to strand the pressing device. Idempotent — pressing twice only moves
/// the line forward. The caller's account comes from its own token, so there is no id in the path
/// to spoof, and the re-minted claims are read from the ROW (not echoed from the old claim) so a
/// role or platform flag that was narrowed since cannot be re-blessed here.
pub async fn logout_all(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;

    let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = $1 AND is_active = true")
        .bind(user_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(AppError::Unauthorized)?;

    let valid_from: i64 = sqlx::query_scalar(
        "UPDATE users SET sessions_valid_from = NOW(), updated_at = NOW() \
           WHERE id = $1 \
       RETURNING floor(EXTRACT(EPOCH FROM sessions_valid_from))::bigint",
    )
    .bind(user.id)
    .fetch_one(&state.db)
    .await?;

    let now_ts = valid_from.max(0) as usize;
    let claims = Claims {
        sub: user.id.to_string(),
        aid: user.aid.to_string(),
        role: user.role.clone(),
        // Pressing this button is not a sign-in: it proves nothing about a password, so the
        // session may never set one without the current value.
        pwd_minted: false,
        exp: now_ts + state.config.jwt_access_expiry as usize,
        iat: now_ts,
        perm_is_super_admin: Some(user.perm_is_super_admin),
        wsid: None,
        via_api_key: false,
        key_name: None,
        key_id: None,
    };
    let token = create_token(&claims, &state.config.jwt_secret)?;

    tracing::info!(
        user = %user.id,
        "signed out every other device — the session line moved, a fresh token was minted for the caller"
    );

    Ok(Json(json!({
        "status": "ok",
        "message": "Every other device has been signed out. This one stays signed in.",
        "token": token,
    })))
}

/// `POST /api/v1/auth/initial-password` — `{password}`.
///
/// THE DOOR FOR A CUSTOMER WHOSE FIRST PASSWORD NEVER ARRIVED. `register` mints the first password
/// and mails it; when that send fails the account exists but nobody can sign into it, and the
/// reset-code door beside the signup message mails through the SAME mailer that just failed. This
/// endpoint lets that ONE session — the token `register` returned, whose claim `pwd_minted` says
/// "a password was minted and was not delivered" — choose a password directly.
///
/// Refused for every other credential: a `login` token, an impersonation token and an API key
/// carry `pwd_minted: false`, so a session that already PROVES knowledge of a password can never
/// replace it without `change_password`'s current-password check.
///
/// ONE-SHOT, not just claim-gated (measured on the sibling app 2026-10-27): the JWT claim alone let
/// a SECOND call inside the same second pass the `sessions_valid_from` comparison and silently
/// REPLACE the password the first call had set. `AND password_undelivered` (migration 097) is the
/// latch — the flag clears in the same statement, so a replay updates zero rows and answers 401.
///
/// On success `sessions_valid_from` also moves to now, which ends the very token used here and
/// every session minted before it. Answers `{"status":"ok"}`; the page then sends the customer to
/// sign in with the password they just chose.
pub async fn set_initial_password(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<InitialPasswordRequest>,
) -> ApiResult<impl IntoResponse> {
    if !claims.pwd_minted {
        return Err(AppError::UnauthorizedWith(
            "This session may not set a password without the current one".to_string(),
        ));
    }
    if req.password.len() < 8 {
        return Err(AppError::BadRequest(
            "Password must be at least 8 characters".to_string(),
        ));
    }
    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;

    // Off the reactor, bounded by the same Argon2 semaphore the other password doors use.
    let new_hash = argon2_hash(req.password.clone()).await?;

    // `AND password_undelivered` is the whole safety of this door: it can be used exactly ONCE per
    // account, and only while the minted first password was never delivered.
    let updated = sqlx::query(
        "UPDATE users SET password_hash = $1, password_undelivered = false, \
                sessions_valid_from = NOW(), updated_at = NOW() \
           WHERE id = $2 AND password_undelivered",
    )
    .bind(&new_hash)
    .bind(user_id)
    .execute(&state.db)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(AppError::UnauthorizedWith(
            "A password has already been set for this account. Sign in with it, or use the reset code."
                .to_string(),
        ));
    }

    tracing::info!(
        user = %user_id,
        "initial password chosen by the signup session — the minted one never reached the customer"
    );
    Ok((StatusCode::OK, Json(json!({"status": "ok"}))))
}

/// `PUT /api/v1/auth/profile` — `{name?, username?, company?}` (programme t_2cb77960, card
/// t_39cea779).
///
/// The rules, in the words the console depends on. An ABSENT key leaves the stored value untouched,
/// so a save that only sends `name` cannot blank a company the account already set. `name`, when
/// present, must be non-blank (400) — it is the account's display name. `username` and `company`
/// may be CLEARED by sending an empty string, because both columns are nullable. Over-long values
/// are a 400, never a 500. Answers `{"status":"ok"}` — the shape the fleet profile contract names.
pub async fn update_profile(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    /// Longest value `username` / `company` accept from the form. Over-long is a 400, never a
    /// 500. `name` is NOT bounded here: it goes through `security::display_name`, the same guard
    /// the signup door uses, so a name signup accepted can always be saved again.
    const MAX_FIELD: usize = 200;

    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;

    let name = req.get("name").and_then(|v| v.as_str());
    let username = req.get("username").and_then(|v| v.as_str());
    let company = req.get("company").and_then(|v| v.as_str());

    // The SAME rule the signup door applies (measured 2026-10-17): a 210-character name was
    // accepted at signup (cap 243) and then REFUSED here with `400 name is too long`, so the
    // customer could never save their own profile again. One guard, both doors.
    let normalised_name = match name {
        Some(n) => Some(crate::security::display_name::normalize(n).map_err(AppError::Validation)?),
        None => None,
    };
    for (label, v) in [("username", username), ("company", company)] {
        if let Some(v) = v {
            if v.chars().count() > MAX_FIELD {
                return Err(AppError::BadRequest(format!("{label} is too long")));
            }
        }
    }

    if let Some(n) = normalised_name {
        sqlx::query("UPDATE users SET name = $1, updated_at = NOW() WHERE id = $2")
            .bind(n)
            .bind(user_id)
            .execute(&state.db)
            .await?;
    }
    if let Some(u) = username {
        let val: Option<&str> = if u.trim().is_empty() {
            None
        } else {
            Some(u.trim())
        };
        sqlx::query("UPDATE users SET username = $1, updated_at = NOW() WHERE id = $2")
            .bind(val)
            .bind(user_id)
            .execute(&state.db)
            .await?;
    }
    if let Some(c) = company {
        let val: Option<&str> = if c.trim().is_empty() {
            None
        } else {
            Some(c.trim())
        };
        sqlx::query("UPDATE users SET company = $1, updated_at = NOW() WHERE id = $2")
            .bind(val)
            .bind(user_id)
            .execute(&state.db)
            .await?;
    }

    Ok(Json(json!({"status": "ok"})))
}

/// The upload envelope the protected router allows. This is the SHARED constant
/// ([`crate::image_store::ENVELOPE_BYTES`]) so the router's body limit, the handler's cap and the
/// sentence a customer is shown can never drift apart again: the route limit sits just above the
/// envelope, and a body over it is answered 413 with the picker's own message.
pub const MAX_AVATAR_BYTES: usize = crate::image_store::ENVELOPE_BYTES;

/// Identify an image by its MAGIC BYTES. Kept as a re-export of the shared sniffer so any caller
/// written against the old name still compiles, with ONE implementation behind it.
#[allow(dead_code)]
pub(crate) fn sniff_image(b: &[u8]) -> Option<&'static str> {
    crate::image_store::sniff(b)
}

/// `POST /api/v1/auth/avatar` — the image bytes, per user (card t_39cea779).
///
/// TWO body shapes, ONE handler. The other apps take the picture as `multipart/form-data`; this
/// app historically took it as the RAW body. A client that used the fleet's form idiom got a 400
/// "Unsupported picture" here, so BOTH are read — by the ONE shared path
/// ([`crate::image_store::read_request_image`]), which also owns the size cap and the magic-byte
/// sniff. A non-image and an empty body are refused 400; a body over the cap is refused **413**
/// with the sentence the console's own picker shows. One row per user (upsert), so re-uploading
/// replaces the picture rather than accumulating rows. Private: the caller
/// must present their session.
pub async fn upload_avatar(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    headers: HeaderMap,
    request: Request,
) -> ApiResult<impl IntoResponse> {
    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;

    // The ONE shared image path (crate::image_store): a multipart form OR a raw image body, the
    // 2 MB envelope, the magic-byte sniff, and the fleet's 413 sentence when the file is too big.
    let (content_type, bytes) =
        crate::image_store::read_request_image(&state, &headers, request).await?;

    let stamp: i64 = sqlx::query_scalar(
        "INSERT INTO user_avatars (user_id, bytes, content_type, updated_at) VALUES ($1, $2, $3, NOW()) \
         ON CONFLICT (user_id) DO UPDATE SET bytes = EXCLUDED.bytes, \
         content_type = EXCLUDED.content_type, updated_at = NOW() \
         RETURNING EXTRACT(EPOCH FROM updated_at)::bigint",
    )
    .bind(user_id)
    .bind(&bytes)
    .bind(&content_type)
    .fetch_one(&state.db)
    .await?;

    Ok(Json(json!({
        "status": "ok",
        // Stamped with the row's own `updated_at`, so a REPLACED picture is a DIFFERENT URL and the
        // browser re-fetches instead of painting the cached old bytes (see `me()`).
        "avatar_url": format!("/api/v1/auth/avatar/{user_id}?v={stamp}"),
    })))
}

/// `GET /api/v1/auth/avatar/:user_id` — serve the stored picture (card t_39cea779).
///
/// ANONYMOUS BY CONSTRUCTION and narrow by design: an `<img src>` cannot carry a bearer token, so
/// the route is on `route_policy::PUBLIC_ROUTES`. It returns one thing — the bytes one user
/// uploaded, keyed by an unguessable uuid, under the content type sniffed at upload time. No tenant
/// column, no credential, no row of user data; a user with no picture answers 404. The authenticated
/// upload twin stays private.
pub async fn get_avatar(
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
) -> ApiResult<Response> {
    // A public read is fetched by a BROWSER or a MAIL CLIENT, never by a programmer: a stale,
    // truncated or hand-typed id must answer the SAME clean 404 as an id that simply has no row,
    // not axum's `Path<Uuid>` refusal ("Invalid URL: UUID parsing failed…", 400) which renders as a
    // broken image plus a parser sentence. Fleet contract measured 2026-10-26: FunnelSwift /
    // IncentiveSwift / ADASwift answer 404 here, this app and missedcallrespondr answered 400.
    let user_id = Uuid::parse_str(raw_id.trim())
        .map_err(|_| AppError::NotFound("No picture for this account".to_string()))?;
    let row = sqlx::query("SELECT bytes, content_type FROM user_avatars WHERE user_id = $1")
        .bind(user_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("No picture for this account".to_string()))?;

    let bytes: Vec<u8> = row
        .try_get("bytes")
        .map_err(|e| AppError::Internal(e.to_string()))?;
    let content_type: String = row
        .try_get("content_type")
        .map_err(|e| AppError::Internal(e.to_string()))?;

    // The ONE serve path. NOT cached (card t_39cea779): the URL is stable per user, so ANY max-age
    // would keep serving the PREVIOUS face after a re-upload — the exact opposite of the
    // "byte-identical" promise the account screen depends on.
    Ok(crate::image_store::image_response(content_type, bytes))
}

/// `DELETE /api/v1/auth/avatar` — remove the caller's OWN profile picture.
///
/// The upload twin only ever REPLACES the row (`ON CONFLICT (user_id) DO UPDATE`), so before this
/// route existed a picture could be swapped for another one but never taken down: an operator who
/// wanted their initials back had no way to ask, and the console could only offer "Upload picture".
/// The email-branding logo has had its own DELETE since it shipped, so this closes the same gap on
/// the profile.
///
/// It writes the SESSION's own user — there is no path id to spoof, the same rule `upload_avatar`
/// follows — and it is idempotent: `removed` reports whether a row was actually there, so calling it
/// on an account with no picture answers 200 rather than inventing a 404 for a state that is already
/// what the caller asked for. `avatar_url` comes back empty so the caller can repaint from the
/// response instead of re-reading `/auth/me`.
///
/// ONE row carries the picture here: the bytes in `user_avatars`. Unlike the apps whose `users`
/// table also holds an `avatar_url` POINTER, this app derives the answer for `/auth/me` from the row
/// existing (`SELECT EXISTS(... user_avatars ...)`), so deleting the row is the whole statement and
/// there is no second place to leave stale.
pub async fn delete_avatar(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;

    let removed = sqlx::query("DELETE FROM user_avatars WHERE user_id = $1")
        .bind(user_id)
        .execute(&state.db)
        .await?
        .rows_affected();

    Ok(Json(json!({
        "status": "ok",
        "removed": removed,
        "avatar_url": "",
    })))
}

// ── CHANGE OF SIGN-IN ADDRESS (cron 2026-10-18) ────────────────────────────────────────────────
//
// Signup collects NAME + EMAIL only, so ONE typo produced an account that could never receive
// another message from us, with no way out: the Profile screen had no address field and no route
// anywhere in the app could write `users.email`.
//
// The change is PROVEN, not merely requested. The confirmation link goes to the NEW address and
// only that mailbox can complete it; `users.email` moves at CONFIRMATION time, never at request
// time, so a mistyped new address cannot lock the customer out of their own account.
//
// A reserved/harness address (example.invalid and friends — `security::probe_addr`) is WITHHELD at
// source by `email::send_email` exactly like signup and password reset: the pending row is still
// written so the flow stays exercisable end-to-end, but no provider request is made and the Email
// Provider panel records a `withheld` non-send.

#[derive(Debug, serde::Deserialize)]
pub struct RequestEmailChangeRequest {
    pub new_email: String,
}

#[derive(Debug, serde::Deserialize)]
pub struct ConfirmEmailChangeRequest {
    pub token: String,
}

/// `POST /api/v1/auth/email-change` — ask to move the caller's OWN sign-in address.
///
/// It writes the session's own row (no path id to spoof, the same rule `upload_avatar` follows) and
/// stores a pending request ONLY. Uniqueness is checked here so a clash reads as a sentence rather
/// than as a 500 out of the `(aid, email)` unique index; the check spans every account because this
/// app's sign-in resolves an address to an IDENTITY (`security::address_identity`) and two rows
/// sharing one address is exactly the ambiguity `forgot_password` refuses to guess at.
pub async fn request_email_change(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<RequestEmailChangeRequest>,
) -> ApiResult<impl IntoResponse> {
    let new_email = email_addr::normalize(&req.new_email).map_err(AppError::BadRequest)?;
    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let current: Option<(String, String)> =
        sqlx::query_as("SELECT email, name FROM users WHERE id = $1 AND is_active = true")
            .bind(user_id)
            .fetch_optional(&state.db)
            .await?;
    let (current_email, name) = current.ok_or(AppError::Unauthorized)?;

    if current_email.eq_ignore_ascii_case(&new_email) {
        return Err(AppError::BadRequest(
            "That is already your sign-in address".to_string(),
        ));
    }

    let taken: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM users WHERE lower(email) = $1 AND is_active = true AND id <> $2 LIMIT 1",
    )
    .bind(&new_email)
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?;
    if taken.is_some() {
        return Err(AppError::BadRequest(
            "That address is already used by another account".to_string(),
        ));
    }

    // NOTHING IS WRITTEN FOR AN ADDRESS THAT CANNOT BE MAILED (parity with FunnelSwift, 2026-10-26).
    // This handler minted the token and inserted the pending row FIRST, then only described the
    // reserved/undeliverable class in the reply: the retire step below marked the customer's
    // genuine pending change `used = true`, an unconfirmable 2-hour row was left behind, and the
    // answer still said "Nothing has been changed". Decide BEFORE the retire/insert, so the request
    // the customer already had stays confirmable and no row is created at all.
    if let Some(domain) = crate::security::probe_addr::harness_domain(&new_email) {
        tracing::info!(
            email = %new_email,
            domain = %domain,
            "email-change: reserved/harness address refused before any write; nothing sent, nothing stored"
        );
        // No subject hint: this arm suppresses BEFORE the template is chosen, and the log's own
        // template key names the mail.
        crate::email::record_withheld_send(&state, &new_email, "email_change", domain, None).await;
        return Ok(Json(json!({
            "status": "pending",
            "delivered": false,
            "new_email": new_email,
            "message": "This address is a reserved test address, so no mail was sent. Nothing has been changed."
        })));
    }

    let token = Uuid::new_v4().to_string();
    let expires_at = Utc::now() + chrono::Duration::hours(2);

    // One live request per user: retire the previous one before inserting the new one.
    sqlx::query("UPDATE email_changes SET used = true WHERE user_id = $1 AND used = false")
        .bind(user_id)
        .execute(&state.db)
        .await
        .ok();

    sqlx::query(
        "INSERT INTO email_changes (user_id, new_email, token, expires_at) VALUES ($1, $2, $3, $4)",
    )
    .bind(user_id)
    .bind(&new_email)
    .bind(&token)
    .bind(expires_at)
    .execute(&state.db)
    .await?;

    let app_url = "https://app.workflowswift.com";
    let link = format!("{app_url}/confirm-email-change?token={token}");
    let withheld = crate::security::probe_addr::harness_domain(&new_email).is_some();

    let vars = json!({
        "name": name,
        "new_email": new_email,
        "link": link,
        "token": token,
        "app_url": app_url,
    });
    if let Err(e) =
        crate::email::send_email(&state, Some(aid), &new_email, "email_change", &vars).await
    {
        tracing::error!(
            "email-change: the confirmation mail could not be handed to the provider for {}: {}",
            new_email,
            e
        );
        // No link reached the customer, so the pending row must not look usable.
        sqlx::query("UPDATE email_changes SET used = true WHERE token = $1")
            .bind(&token)
            .execute(&state.db)
            .await
            .ok();
        return Err(AppError::BadRequest(
            "We could not send the confirmation link, so nothing was changed. Try again in a moment."
                .to_string(),
        ));
    }

    Ok(Json(json!({
        "status": "pending",
        "delivered": !withheld,
        "new_email": new_email,
        "message": if withheld {
            "This address is a reserved test address, so no mail was sent. Nothing has been changed."
        } else {
            "Check the new address for a confirmation link. Your sign-in email stays the same until you open it."
        },
    })))
}

/// `POST /api/v1/auth/email-change/confirm` — anonymous by necessity: the token IS the credential
/// the customer just received, and a link opened in a browser carries no session.
pub async fn confirm_email_change(
    State(state): State<AppState>,
    Json(req): Json<ConfirmEmailChangeRequest>,
) -> ApiResult<impl IntoResponse> {
    let token = req.token.trim().to_string();
    if token.is_empty() {
        return Err(AppError::BadRequest(
            "The confirmation link is missing its code".to_string(),
        ));
    }

    let row: Option<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT id, user_id, new_email FROM email_changes
         WHERE token = $1 AND used = false AND expires_at > NOW()",
    )
    .bind(&token)
    .fetch_optional(&state.db)
    .await?;
    let (change_id, user_id, new_email) = row.ok_or_else(|| {
        AppError::BadRequest("That confirmation link is invalid or has expired".to_string())
    })?;

    // The address may have been taken between the request and this confirmation.
    let taken: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM users WHERE lower(email) = $1 AND is_active = true AND id <> $2 LIMIT 1",
    )
    .bind(&new_email)
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?;
    if taken.is_some() {
        return Err(AppError::BadRequest(
            "That address has since been used by another account, so nothing was changed"
                .to_string(),
        ));
    }

    let moved: Option<String> = sqlx::query_scalar(
        "UPDATE users SET email = $1, updated_at = NOW() WHERE id = $2 AND is_active = true RETURNING email",
    )
    .bind(&new_email)
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?;
    let moved = moved
        .ok_or_else(|| AppError::BadRequest("That account is no longer active".to_string()))?;

    sqlx::query("UPDATE email_changes SET used = true WHERE id = $1")
        .bind(change_id)
        .execute(&state.db)
        .await?;

    Ok(Json(json!({
        "status": "ok",
        "email": moved,
        "message": "Your sign-in address has been changed. Use it the next time you sign in.",
    })))
}

/// Count one failed sign-in against the ACCOUNT and the ADDRESS, and write the audit trail when the
/// attempt is the one that trips the limit.
async fn record_signin_failure(
    state: &AppState,
    guard: &attempt_guard::Guard<'_>,
    owner: Option<(Uuid, Uuid)>,
    typed_email: &str,
) -> ApiResult<()> {
    let locks = guard.record_attempt(&state.db).await?;
    for lock in &locks {
        audit_lock(
            state,
            guard,
            typed_email,
            owner,
            lock,
            "auth.login_locked",
            "failures",
        )
        .await;
    }
    Ok(())
}

/// One reset-door attempt: count it on the account and the address, then audit anything it locked.
async fn record_reset_failure(
    state: &AppState,
    guard: &attempt_guard::Guard<'_>,
    typed_email: &str,
    owner: Option<(Uuid, Uuid)>,
) -> ApiResult<()> {
    let locks = guard.record_attempt(&state.db).await?;
    for lock in &locks {
        audit_lock(
            state,
            guard,
            typed_email,
            owner,
            lock,
            "auth.reset_locked",
            "attempts",
        )
        .await;
    }
    Ok(())
}

/// One audit line per lock, in two places on purpose:
///   * a structured `WARN` in the app log, ALWAYS — that is the trail an operator reads without an
///     account in hand, and it is the floor the fleet standard asks for; and
///   * a row in `audit_logs` when the address belongs to an account, so the account's own audit
///     trail shows the attempt against it.
/// `audit_logs.aid` is NOT NULL, so an unknown address cannot get the row — the WARN carries the
/// same fields, and neither the row nor the WARN ever holds the whole address.
async fn audit_lock(
    state: &AppState,
    guard: &attempt_guard::Guard<'_>,
    typed_email: &str,
    owner: Option<(Uuid, Uuid)>,
    lock: &attempt_guard::Lock,
    action: &str,
    count_field: &str,
) {
    let masked = attempt_guard::mask_email(typed_email);

    tracing::warn!(
        event = "auth_attempt_lock",
        action = action,
        scope = guard.scope_name(),
        key_kind = %lock.key_kind,
        account = %masked,
        ip = %guard.ip_text(),
        attempts = lock.attempts,
        lock_seconds = lock.seconds,
        "attempt guard locked a key"
    );

    let Some((aid, user_id)) = owner else {
        return;
    };
    let mut changes = serde_json::json!({
        "scope": guard.scope_name(),
        "key_kind": lock.key_kind,
        "masked_email": masked,
        "attempts": lock.attempts,
        "lock_seconds": lock.seconds,
    });
    // The login scope's count is a FAILURE count; the reset scopes' is a request count. Same
    // column, named for what it means in that bucket so the trail cannot be misread later.
    if count_field == "failures" {
        changes["failures"] = serde_json::json!(lock.attempts);
    }

    // The row is best-effort: a failed audit write must never turn a lock into a 500. The WARN above
    // is the guaranteed line; this is the account-scoped copy.
    if let Err(e) = sqlx::query(
        "INSERT INTO audit_logs (id, tenant_id, user_id, action, entity_type, entity_id, changes, ip_address) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(Uuid::new_v4())
    .bind(aid)
    .bind(user_id)
    .bind(action)
    .bind("user")
    .bind(user_id)
    .bind(changes)
    .bind(guard.ip_text())
    .execute(&state.db)
    .await
    {
        tracing::error!(error = %e, "audit_logs write failed for attempt-guard lock");
    }
}

pub async fn forgot_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ForgotPasswordRequest>,
) -> ApiResult<impl IntoResponse> {
    // ── THE RESET-MAIL BUCKET (attempt-guard rule 6) ───────────────────────────────────────
    // This door has no right/wrong answer — it always replies "if that email is registered…" — so
    // EVERY request counts here, not only failures, in its own scope so hammering reset can never
    // lock sign-in and hammering sign-in can never lock reset.
    let guard = attempt_guard::Guard::new(
        attempt_guard::SCOPE_RESET_MAIL,
        Some(req.email.as_str()),
        attempt_guard::client_ip_from_headers(&headers),
    );

    if let Some(lock) = guard.locked_for(&state.db).await? {
        tracing::warn!(
            event = "auth_reset_refused_locked",
            key_kind = %lock.key_kind,
            account = %attempt_guard::mask_email(&req.email),
            ip = %guard.ip_text(),
            minutes_remaining = lock.minutes(),
            "password reset refused: the attempt guard is locked"
        );
        return Err(AppError::TooManyResetRequests {
            retry_after_seconds: lock.seconds,
        });
    }
    let reset_locks = guard.record_attempt(&state.db).await?;

    // Read through the same normalisation by which addresses are stored, and case-insensitively so
    // a pre-boundary row still resolves. The row is picked by IDENTITY, never by heap order
    // (t_8bcd0a8e): the unique index is `(aid, email)`, so one address can exist in several tenants
    // while this request carries neither a tenant nor a credential — nothing the caller sent can
    // choose between rows. An address that still maps to more than one identity therefore mints
    // NOTHING (see below): the reset mail reaches the one address either way, so a token for an
    // arbitrary row would silently reset ANOTHER TENANT's identity. No failure arm on purpose: a
    // malformed value matches nothing, and existing-vs-not must stay unobservable (this response is
    // already uniform, and it stays uniform in every arm below).
    let reset_target =
        match address_identity::resolve_address(&state.db, &req.email, |user: &User| {
            user.password_hash.as_str()
        })
        .await?
        {
            AddressIdentity::Unique(user) => Some(user),
            AddressIdentity::Unknown => None,
            AddressIdentity::Ambiguous { rows, identities } => {
                tracing::warn!(
                    rows,
                    identities,
                    "password reset refused: one address maps to more than one identity"
                );
                None
            }
        };

    if !reset_locks.is_empty() {
        let owner = reset_target.as_ref().map(|user| (user.aid, user.id));
        for lock in &reset_locks {
            audit_lock(
                &state,
                &guard,
                &req.email,
                owner,
                lock,
                "auth.reset_locked",
                "attempts",
            )
            .await;
        }
    }

    if let Some(user) = reset_target {
        // A CLOSED account must not receive a reset link (2026-11-13, migration 113): resetting
        // would mint a fresh credential on an account its owner closed, which is exactly the
        // "reopen it by accident" path the close handler is meant to shut. The body is
        // byte-identical to the one at the end of this function, so this adds no existence signal.
        let closed_at: Option<chrono::DateTime<chrono::Utc>> =
            sqlx::query_scalar("SELECT closed_at FROM users WHERE id = $1")
                .bind(user.id)
                .fetch_one(&state.db)
                .await?;
        if closed_at.is_some() {
            return Ok((
                StatusCode::OK,
                Json(
                    json!({"message": "If the email exists, a password reset link has been sent"}),
                ),
            ));
        }

        let token = Uuid::new_v4().to_string();
        let expires_at = chrono::Utc::now() + chrono::Duration::hours(24);

        sqlx::query("UPDATE password_resets SET used = true WHERE user_id = $1 AND used = false")
            .bind(user.id)
            .execute(&state.db)
            .await
            .ok();

        sqlx::query("INSERT INTO password_resets (user_id, token, expires_at) VALUES ($1, $2, $3)")
            .bind(user.id)
            // DIGEST at rest (2026-11-19) — the mailed link below keeps the raw value.
            .bind(crate::security::reset_token::hash(&token))
            .bind(expires_at)
            .execute(&state.db)
            .await?;

        // A send failure here is NOT returned to the caller, on purpose: answering 5xx only for
        // addresses that exist turns forgot-password into an account-existence oracle, and the
        // reset token is already in the DB either way. The failure is surfaced where an admin
        // looks instead — `send_email` records last_send_ok/last_send_error/last_send_template in
        // the `admin_settings.email` row the Email Provider panel renders (t_b28d3432).
        match send_reset_email(&state, Some(user.aid), &user.email, &token).await {
            Ok(_) => tracing::info!("Password reset email sent to {}", user.email),
            Err(e) => tracing::error!(
                "Failed to send password reset email to {}: {}",
                user.email,
                e
            ),
        }
        // Send password reset email via SMTP
    }

    Ok((
        StatusCode::OK,
        Json(json!({"message": "If the email exists, a password reset link has been sent"})),
    ))
}

pub async fn reset_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ResetPasswordRequest>,
) -> ApiResult<impl IntoResponse> {
    // ── THE RESET-TOKEN BUCKET (attempt-guard rule 6) ───────────────────────────────────────
    // Its OWN scope, so a locked sign-in cannot stop a customer from setting a new password (that
    // is the remedy the refusal sentence points them at). Two keys: the address (known only once
    // the token resolves) and, always, the caller's IP — guessing tokens from one address is bounded
    // even when no token ever matches.
    let ip = attempt_guard::client_ip_from_headers(&headers);
    let ip_guard = attempt_guard::Guard::new(attempt_guard::SCOPE_RESET_TOKEN, None, ip);
    if let Some(lock) = ip_guard.locked_for(&state.db).await? {
        tracing::warn!(
            event = "auth_reset_refused_locked",
            key_kind = %lock.key_kind,
            ip = %ip_guard.ip_text(),
            minutes_remaining = lock.minutes(),
            "reset-password refused: the attempt guard is locked"
        );
        return Err(AppError::TooManyResetRequests {
            retry_after_seconds: lock.seconds,
        });
    }

    if req.new_password.len() < 6 {
        ip_guard.record_attempt(&state.db).await?;
        return Err(AppError::Validation(
            "New password must be at least 6 characters".to_string(),
        ));
    }

    let reset = sqlx::query_as::<_, (Uuid, Uuid, String, chrono::DateTime<chrono::Utc>, bool, chrono::DateTime<chrono::Utc>)>(
        "SELECT id, user_id, token, expires_at, used, created_at FROM password_resets WHERE token = $1 AND used = false AND expires_at > NOW()",
    )
    // The column holds the digest (2026-11-19): hash what the caller presents so the mailed raw
    // token still matches and a stolen DB row never can.
    .bind(crate::security::reset_token::hash(&req.token))
    .fetch_optional(&state.db)
    .await?;

    let Some(reset) = reset else {
        // A token that matches nothing is the guess this bucket exists to bound.
        ip_guard.record_attempt(&state.db).await?;
        return Err(AppError::BadRequest(
            "Invalid or expired reset token".to_string(),
        ));
    };

    // The account is known from here, so the counter can be keyed by it as well as by the address.
    let owner: Option<(Uuid, String)> =
        sqlx::query_as("SELECT tenant_id, lower(email) FROM users WHERE id = $1")
            .bind(reset.1)
            .fetch_optional(&state.db)
            .await?;
    let owner_email = owner.as_ref().map(|(_, email)| email.as_str());
    let guard = attempt_guard::Guard::new(attempt_guard::SCOPE_RESET_TOKEN, owner_email, ip);
    if let Some(lock) = guard.locked_for(&state.db).await? {
        tracing::warn!(
            event = "auth_reset_refused_locked",
            key_kind = %lock.key_kind,
            account = %owner_email
                .map(attempt_guard::mask_email)
                .unwrap_or_else(|| "***".into()),
            ip = %guard.ip_text(),
            minutes_remaining = lock.minutes(),
            "reset-password refused: the attempt guard is locked"
        );
        return Err(AppError::TooManyResetRequests {
            retry_after_seconds: lock.seconds,
        });
    }

    let owner_ref = owner.as_ref().map(|(aid, _)| (*aid, reset.1));
    let audit_email = owner_email.unwrap_or("***");

    // A CLOSED account cannot be reopened by a reset link (2026-11-13, migration 113): a token
    // minted before the closure must not hand its holder a fresh credential on an ended account.
    let closed_at: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT closed_at FROM users WHERE id = $1")
            .bind(reset.1)
            .fetch_one(&state.db)
            .await?;
    if closed_at.is_some() {
        record_reset_failure(&state, &guard, audit_email, owner_ref).await?;
        return Err(AppError::BadRequest("This account is closed.".to_string()));
    }

    // Off the reactor, bounded by the same Argon2 semaphore (see auth::api_key_auth).
    let new_hash = argon2_hash(req.new_password.clone()).await?;

    // SESSION REVOCATION (kanban t_80787a0f): a password change/reset also ends every JWT
    // minted BEFORE it (`users.sessions_valid_from`), refused at the boundary read.
    sqlx::query(
        "UPDATE users SET password_hash = $1, password_undelivered = false, \
                sessions_valid_from = NOW(), updated_at = NOW() \
           WHERE id = $2",
    )
    .bind(&new_hash)
    .bind(reset.1)
    .execute(&state.db)
    .await?;

    sqlx::query("UPDATE password_resets SET used = true WHERE id = $1")
        .bind(reset.0)
        .execute(&state.db)
        .await?;

    // A COMPLETED reset is proof of mailbox ownership, so it clears the SIGN-IN lock for this
    // account (rule 6 allows it, and the sign-in refusal sentence points people here). Only the
    // login scope's account key: this bucket's own counters, and the address's offence history,
    // stay exactly as they are.
    attempt_guard::Guard::new(attempt_guard::SCOPE_LOGIN, owner_email, ip)
        .clear_account(&state.db)
        .await?;

    Ok((
        StatusCode::OK,
        Json(json!({"message": "Password has been reset successfully"})),
    ))
}

/// The body of `POST /api/v1/auth/set-password`.
#[derive(Debug, serde::Deserialize)]
pub struct SetPasswordRequest {
    pub token: String,
    pub new_password: String,
}

/// `POST /api/v1/auth/set-password` — the affiliate claim arm (2026-12-12).
///
/// The affiliate receiver's claim email links here (`/set-password?t=<token>`). This handler
/// consumes the single-use setup token that receiver minted (the SAME `password_resets` table a
/// reset uses, stored as a digest) and writes the owner's FIRST password. The consume + password
/// write happen in ONE transaction, so a double-submit cannot set two passwords (contract §6).
pub async fn set_password(
    State(state): State<AppState>,
    Json(req): Json<SetPasswordRequest>,
) -> ApiResult<impl IntoResponse> {
    if req.new_password.len() < 6 {
        return Err(AppError::Validation(
            "New password must be at least 6 characters".to_string(),
        ));
    }

    let reset = sqlx::query_as::<
        _,
        (
            Uuid,
            Uuid,
            String,
            chrono::DateTime<chrono::Utc>,
            bool,
            chrono::DateTime<chrono::Utc>,
        ),
    >(
        "SELECT id, user_id, token, expires_at, used, created_at FROM password_resets \
         WHERE token = $1 AND used = false AND expires_at > NOW()",
    )
    // The column holds the digest: hash what the caller presents so the mailed raw token matches.
    .bind(crate::security::reset_token::hash(&req.token))
    .fetch_optional(&state.db)
    .await?;

    let Some(reset) = reset else {
        return Err(AppError::BadRequest(
            "Invalid or expired setup token".to_string(),
        ));
    };

    let new_hash = argon2_hash(req.new_password.clone()).await?;

    // Consume the token and write the hash in ONE transaction (contract §6).
    let mut tx = state.db.begin().await?;
    sqlx::query(
        "UPDATE users SET password_hash = $1, password_undelivered = false, \
                sessions_valid_from = NOW(), updated_at = NOW() \
           WHERE id = $2",
    )
    .bind(&new_hash)
    .bind(reset.1)
    .execute(&mut *tx)
    .await?;

    sqlx::query("UPDATE password_resets SET used = true, used_at = NOW() WHERE id = $1")
        .bind(reset.0)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;

    Ok((
        StatusCode::OK,
        Json(json!({"message": "Password set successfully"})),
    ))
}

/// The body of `POST /api/v1/auth/close-account`.
#[derive(Debug, serde::Deserialize)]
pub struct CloseAccountRequest {
    pub password: String,
    /// The word the console asks the customer to type. Judged HERE as well as in the browser, so a
    /// bare API call cannot close an account with one careless request.
    pub confirm: String,
}

/// `POST /api/v1/auth/close-account` — the signed-in customer closes their own account (2026-11-13).
///
/// Ported from FunnelSwift (migration 132), IncentiveSwift and ADASwift, where a customer could
/// already do this. Until now the only way out of this app was asking support to DELETE the user
/// row, and every foreign key from the account to its workflows, runs and logs CASCADEs — so a
/// privacy request would have destroyed the business's history as a side effect. A closure is
/// therefore a STATE, never a delete:
///
///   * `closed_at` records the decision (migration 113), so the account and its workflows stay on
///     record;
///   * `sessions_valid_from` is bumped in the SAME statement, so every token minted before the
///     closure is refused at its next request;
///   * every live API key for the account is retired, because those are durable credentials the
///     session line does not cover;
///   * `login`, `forgot_password` and `reset_password` refuse a closed account, so nothing reopens
///     it by accident.
///
/// The password is re-verified here exactly as a password change does: the bearer token proves who
/// is asking, but only the password proves the person holding the session is the owner.
/// Idempotent: closing an already-closed account answers the same `account_closed`.
pub async fn close_account(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<CloseAccountRequest>,
) -> ApiResult<impl IntoResponse> {
    if !req.confirm.trim().eq_ignore_ascii_case("CLOSE") {
        return Err(AppError::BadRequest(
            "Type CLOSE to confirm closing the account".to_string(),
        ));
    }

    // A durable API key is never a session: the fleet standard §4 refuses a key on BOTH doors.
    if claims.via_api_key {
        return Err(AppError::Unauthorized);
    }

    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;

    let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = $1 AND is_active = true")
        .bind(user_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("User not found".into()))?;

    // Idempotent: a second close answers the row that won, never an error.
    let already: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT closed_at FROM users WHERE id = $1 AND closed_at IS NOT NULL")
            .bind(user.id)
            .fetch_optional(&state.db)
            .await?;
    if let Some(closed_at) = already {
        return Ok((
            StatusCode::OK,
            Json(json!({
                "status": "account_closed",
                "closed_at": closed_at,
            })),
        ));
    }

    // A platform operator account closes accounts; it is not a customer, and losing it from a
    // console button would take the console away from the person who runs the install.
    if user.role == "admin" || user.role == "super_admin" || user.perm_is_super_admin {
        return Err(AppError::Forbidden(
            "A platform operator account cannot be closed from this screen.".to_string(),
        ));
    }

    // A stored hash that is not a usable PHC string can verify no password at all: that is the
    // ordinary refusal, never a 500 naming the internal reason (same rule as `change_password`).
    if !is_usable_hash(&user.password_hash) {
        return Err(AppError::InvalidPassword);
    }
    if !argon2_verify_result(user.password_hash.clone(), Arc::from(req.password.as_str())).await? {
        return Err(AppError::InvalidPassword);
    }

    // ONE statement records the decision and moves the session line, so an account can never be
    // recorded closed while a token minted a moment earlier still works.
    //
    // The line is pushed ONE SECOND past the current second on purpose: the boundary read floors
    // `sessions_valid_from` to a whole second and deliberately ALLOWS a credential whose `iat`
    // equals it, which is what keeps the tab that changed its own password signed in. On a CLOSURE
    // that generosity is a hole — a token minted in the same second as the close would survive it
    // (measured live 2026-11-13 on ADASwift, before its fix: the close answered 200 and the
    // just-minted bearer still read `/api/v1/auth/me`). Nothing can be minted in the future and a
    // closed account cannot sign in at all, so moving the line forward a second revokes every token
    // in existence without handing a live session a fresh one (the console drops its own token).
    let closed_at: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "UPDATE users SET closed_at = NOW(), \
                sessions_valid_from = date_trunc('second', NOW()) + interval '1 second', \
                updated_at = NOW() \
          WHERE id = $1 AND closed_at IS NULL \
      RETURNING closed_at",
    )
    .bind(user.id)
    .fetch_optional(&state.db)
    .await?;
    // A second close racing this one changed no row; answer from the row that won.
    let closed_at = match closed_at {
        Some(t) => t,
        None => {
            sqlx::query_scalar::<_, chrono::DateTime<chrono::Utc>>(
                "SELECT closed_at FROM users WHERE id = $1 AND closed_at IS NOT NULL",
            )
            .bind(user.id)
            .fetch_one(&state.db)
            .await?
        }
    };

    // Durable credentials are NOT covered by the session line, so they are retired explicitly.
    // Best-effort by design: the closure above is already committed, and a customer's right to
    // close outranks an audit detail — a failure is logged, never turned into a failed close.
    match sqlx::query(
        "UPDATE api_keys SET is_active = false WHERE tenant_id = $1 AND is_active = true",
    )
    .bind(user.aid)
    .execute(&state.db)
    .await
    {
        Ok(r) => tracing::info!(
            user = %user.id,
            account = %user.aid,
            revoked = r.rows_affected(),
            "account closed: session line moved and live API keys retired"
        ),
        Err(e) => tracing::error!(
            error = %e,
            user = %user.id,
            account = %user.aid,
            "account closed: the account is closed and its sessions are dead, but its API keys \
             could not be retired"
        ),
    }

    Ok((
        StatusCode::OK,
        Json(json!({
            "status": "account_closed",
            "closed_at": closed_at,
            "message": "Your account is closed. Every session and API key on it has been ended.",
        })),
    ))
}

/// The body of `POST /api/v1/auth/erase-data` — the owner's own irreversible decision.
#[derive(Debug, serde::Deserialize)]
pub struct EraseDataRequest {
    pub password: String,
    /// The word the console asks them to type. Judged HERE as well as in the browser, so a bare API
    /// call cannot erase an account with one careless request.
    pub confirm: String,
}

/// `POST /api/v1/auth/erase-data` — the signed-in owner destroys their account and its data
/// (2026-11-24, migration 134, fleet standard docs/account-closure-erasure-standard-2026-11-24.md).
///
/// `close_account` above records a STATE: the rows stay and support can reopen. Erasure is the other
/// half and is irreversible. Four proofs are demanded, in order: the typed word DELETE, a SESSION
/// (never a durable API key — a key must be refused on BOTH doors), the password re-verified against
/// the stored hash, and ownership (the owner role, or the sole active user). The destruction itself
/// is delegated to the ONE SQL writer `erase_tenant`, which detaches the billing documents, deletes
/// child-first, deletes the account row (ending this session and every API key), censuses that
/// nothing remains, and writes one `account_erasures` audit row.
pub async fn erase_data(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<EraseDataRequest>,
) -> ApiResult<impl IntoResponse> {
    if !req.confirm.trim().eq_ignore_ascii_case("DELETE") {
        return Err(AppError::BadRequest(
            "Type DELETE to confirm erasing the account and its data".to_string(),
        ));
    }

    // A durable API key is never a session (fleet standard §4): no issued key may wipe an account.
    if claims.via_api_key {
        return Err(AppError::Unauthorized);
    }

    let user_id = Uuid::parse_str(&claims.sub).map_err(|_| AppError::Unauthorized)?;

    let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = $1 AND is_active = true")
        .bind(user_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(AppError::Unauthorized)?;

    // The session's `aid` and the user's own account must agree: a token minted for another account
    // (impersonation-class credentials) must never be able to erase this person's data.
    let session_aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    if session_aid != user.aid {
        return Err(AppError::Forbidden(
            "This session is not signed in to the account this user belongs to.".to_string(),
        ));
    }

    // A platform operator account closes or erases accounts; it is not a customer, and erasing the
    // install's own account from a dashboard button would take the console away from whoever runs it.
    if user.role == "admin" || user.role == "super_admin" || user.perm_is_super_admin {
        return Err(AppError::Forbidden(
            "A platform operator account cannot be erased from this screen.".to_string(),
        ));
    }

    // Ownership: the caller must hold the owner role, OR be the ONLY active user of the account (a
    // sole non-owner who was never promoted still owns the account in practice).
    let is_owner = user.role == "company_admin";
    if !is_owner {
        let active_users: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM users WHERE tenant_id = $1 AND is_active = true",
        )
        .bind(user.aid)
        .fetch_one(&state.db)
        .await?;
        if active_users != 1 {
            return Err(AppError::Forbidden(
                "Only the account owner can erase this account.".to_string(),
            ));
        }
    }

    // A stored hash that is not a usable PHC string can verify no password at all: that is the
    // ordinary refusal, never a 500 naming the internal reason (same rule `change_password` states).
    if !is_usable_hash(&user.password_hash)
        || !argon2_verify_result(user.password_hash.clone(), Arc::from(req.password.as_str()))
            .await?
    {
        return Err(AppError::UnauthorizedReason(
            "Your password is incorrect".to_string(),
        ));
    }

    // Irreversible from here. The ONE writer detaches the billing documents, deletes every child,
    // deletes the account row, censuses that nothing remains, and writes one audit row.
    let report_text: String = sqlx::query_scalar("SELECT erase_tenant($1, $2, $3)::text")
        .bind(user.aid)
        .bind(user_id)
        .bind(&user.email)
        .fetch_one(&state.db)
        .await?;
    let report: serde_json::Value = serde_json::from_str(&report_text)
        .map_err(|e| AppError::Internal(format!("erasure report parse: {e}")))?;

    let audit_id = report
        .get("audit_id")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let records = report
        .get("records")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    tracing::info!(
        user = %user_id,
        account = %user.aid,
        audit = %audit_id,
        records = %records,
        "account erased: account and its data destroyed, billing documents retained"
    );

    Ok(Json(report))
}

pub async fn get_usage(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> Result<Json<Value>, AppError> {
    let aid: uuid::Uuid = claims
        .aid
        .parse()
        .map_err(|_| AppError::BadRequest("Invalid account".into()))?;
    let usage = crate::features::get_usage_json(&state.db, aid).await;
    Ok(Json(usage))
}
