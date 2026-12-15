//! Default-deny routing for the mounted surface (kanban t_061a4e26). Precedent, copied not
//! redesigned: `CoreSwift-CRM/src/auth/route_policy.rs` @0ca91e5, `FunnelSwift/src/auth/route_policy.rs`
//! @704fc21, `IncentiveSwift/src/security/route_policy.rs` @47c909a4.
//!
//! # The rule
//!
//! **A mounted route is PRIVATE unless it appears in one of the two lists below.**
//! [`crate::auth::boundary::require_credential`] is mounted once, OUTSIDE the routing layers
//! (`src/main.rs`), and reads only this module. Nothing else decides whether a route may be
//! reached anonymously.
//!
//! # The census (measured 2026-10-06, from `src/routes.rs`, then verified live with an anonymous
//! probe)
//!
//! ```text
//!   179 mounted `.route(..)` calls in the one routing file, and 39 `.nest(..)` targets
//!        (two of them — `/step-integrations` and `/available-integrations` — are deliberately
//!        commented out, see the note beside the list below)
//!   160 mounts reach `protected_routes`  (39 nested sub-routers, 153 route entries, plus the six
//!        direct mounts: /impersonate, /stop-impersonation, /checkout/{create,sessions},
//!        /payment-providers, /payment-providers/{provider_type})
//!    24 mounts reach `public_routes` (which merges `public_body_routes` and nests `auth_public`)
//!
//!   (+2 from kanban t_ede5f6ed: `/api/v1/internal/provision-free-account` joins the public body
//!    sub-router as a named key route, `/api/v1/admin/provisioning-settings` joins the protected
//!    admin router.)
//!
//!   (+1 from kanban t_48e4dd2a: `POST /api/v1/payment-providers/{provider_type}/test`, the
//!    operator's read-only payment-key check, joins `protected_routes`. It is PRIVATE — it tests or
//!    reads the INSTALL's own payment credential — so neither list below changes: the census moves
//!    by one mount (its counts are measured at each census, not maintained here), not by one
//!    public placement. `the_payment_key_check_is_mounted_and_private` pins that.)
//!
//!   live, with NO credential, against 127.0.0.1:8085:
//!    22 of those 24 are DELIBERATE   -> 12 [`PUBLIC_ROUTES`] + 10 [`INTERNAL_ROUTES`]
//!     2 of them were NOT             ->  `/api/v1/bridge-tasks`, `/api/v1/bridge-results`
//!
//!   (+1 from kanban t_39cea779: `/api/v1/auth/avatar/{user_id}`, the account-picture READ, joins
//!    [`PUBLIC_ROUTES`] — an `<img src>` carries no token — for 13 public + 10 internal = 23.)
//!   (+1, 2026-10-30: `/api/v1/public/plans`, the marketing pricing page's price list. Read before
//!    any account exists, so it cannot carry a session; it returns slug, name and the two amounts
//!    only — for 16 public + 10 internal = 26.)
//!
//!   (+0, 2026-11-16: `GET|PUT /api/v1/admin/billing-settings`, the operator's "how a customer pays
//!    you" words, joins `protected_routes` under the platform-admin gate. PRIVATE by construction —
//!    it is platform configuration, not tenant data — so neither list below moves.
//!    `tenant_and_operator_surfaces_are_not_public` pins it. The pin in
//!    `the_census_shape_is_what_the_docs_say` was ALSO re-measured here: it read 19 + 10 = 29 while
//!    the lists really held 21 + 10 = 31, because commit 47c2c72 added the two public support-desk
//!    routes without moving it. That drift was already red at HEAD.)
//! ```
//!
//! # What this app's contribution is
//!
//! WorkflowSwift already had a fail-closed SHAPE — a request is public by being registered in the
//! `public_routes` sub-router and private by being registered in `protected_routes`, which carries
//! `auth::middleware::auth_middleware` — and an earlier lane (kanban t_73f6724d) deleted the dead
//! auth-skip list that used to sit inside that middleware. There is therefore no
//! `path.starts_with(..)` bypass anywhere in this app to close, and the census found **one**
//! accidental-anonymous class rather than a handful:
//!
//! 1. **Two anonymous file readers.** `GET /api/v1/bridge-tasks` and `GET /api/v1/bridge-results`
//!    were registered on the anonymous router and their handlers take only `State` — no extractor,
//!    no key check — then read `/opt/ai-bridge/{inbound,outbound}/*.json` off the host filesystem
//!    and return the parsed contents. They are NOT deliberate public surfaces: every caller sends a
//!    credential. The only console panel that reads them (`www-admin/index.html::renderBridge`) goes
//!    through the panel's `api()` helper, which attaches a bearer token, and the
//!    fleet's own admin sweep (`/opt/swift/bin/ws-admin-api-sweep.py`, which mints a super-admin
//!    token) reads `/api/v1/bridge-tasks` the same way. They are now mounted on the PROTECTED router
//!    — same paths, so both callers are unaffected (proved live: 200 with a token before and after,
//!    401 anonymous after).
//!
//!    Being on the protected router only proved a credential was PRESENT (kanban t_9aee74f9): the
//!    queue these two read is the platform's own, with no account id to filter by, so a signed-in
//!    tenant of any account still read every file. Both handlers now answer `403` unless
//!    `claims.perm_is_super_admin` is set — the same flag this app's admin surface refuses on — and
//!    the console hides the Bridge screen from a tenant. Measured after the gate: tenant 403,
//!    operator 200, anonymous 401.
//! 2. **The default-allow shape that remains** is placement itself: with the old arrangement the
//!    only thing keeping a newly mounted route private was the author registering it in the right
//!    sub-router, and there was no committed list, no test, and no boundary. This module is that
//!    list; [`crate::auth::boundary::require_credential`] is that boundary. A route added to
//!    `public_routes` tomorrow without an entry here answers 401 anonymous instead of answering its
//!    handler.
//! 3. **A fail-OPEN machine receiver.** `POST /api/v1/incoming` checks `X-Internal-Key` only when
//!    the server HAS one configured (`if !state.config.internal_sync_key.is_empty()`), so an
//!    unconfigured (or blanked) key would make the receiver anonymous. It is named in
//!    [`INTERNAL_ROUTES`] and the key is now demanded at the boundary too, where an empty configured
//!    key can never match an empty header.
//!
//! # Credentials accepted
//!
//! * **App JWT** — `Authorization: Bearer <jwt>`, HS256 over `JWT_SECRET`, verified with the SAME
//!   `auth::middleware::verify_token` the protected router and the handlers use, so a token that
//!   passes here cannot fail their check.
//! * **Issued API key** — `Authorization: Bearer workflowswift_<...>`. The key is opaque and its
//!   validation is a database read (`auth::api_key_auth::authenticate`, against `api_keys`) that
//!   `auth_middleware` already performs, so the boundary requires only that the presented bearer has
//!   the app's key shape and leaves the decision where the credential lives.
//! * **`X-Internal-Key`** — the app's own `INTERNAL_SYNC_KEY`, for [`INTERNAL_ROUTES`] only,
//!   compared length-independently, and never accepted when the app has no key configured.
//!
//! The boundary never *widens* a caller's reach: it decides nothing about tenancy, roles, or which
//! account a request may touch. It can only refuse a caller that presents no credential at all.
//!
//! # Adding a route
//!
//! Leave it out of both lists and it is private. Add an entry only when the route must answer a
//! caller that presents no credential — and add the shape to the test module below, so the decision
//! and its reason are recorded with the code.

/// Routes that may be reached with NO credential at all.
///
/// Templates use axum's `{param}` spelling and match by segment (see [`matches_template`]), so
/// `/api/v1/instances/{id}/callback` accepts `/api/v1/instances/<uuid>/callback` but never
/// `/api/v1/instances/<uuid>/callback/extra`.
pub const PUBLIC_ROUTES: &[&str] = &[
    // --- liveness ------------------------------------------------------------------------------
    // Read by the fleet uptime watchdog, by nginx and by this app's deploy script (which fails the
    // deploy on anything but 200). Returns service name + crate version only, never tenant data.
    // (`/` is the same handler on the root router; it is outside the guarded prefix and so is not
    // listed here — see `is_guarded_path`.)
    "/api/v1/health",
    // --- account entry points ------------------------------------------------------------------
    // Login/register/recovery: a credential is CREATED here, so they are anonymous by definition.
    // All five are nested in `auth_public`, which carries the in-flight ceiling
    // (`rate_limit::password_auth_shed_middleware`) that bounds Argon2 work — the abuse control
    // lives on the same sub-router.
    "/api/v1/auth/login",
    "/api/v1/auth/register",
    "/api/v1/auth/forgot-password",
    "/api/v1/auth/reset-password",
    "/api/v1/auth/set-password",
    // --- public catalogues ---------------------------------------------------------------------
    // Read BEFORE a session exists: the signup wizard and the admin provider pickers populate
    // themselves from these (`industries`, `available-providers`, `provider-presets`). Each reads
    // platform-level vocabulary rows — `industries`, `available_providers`,
    // `integration_provider_presets` — and none of them takes an account or is scoped by one.
    "/api/v1/industries",
    "/api/v1/available-providers",
    "/api/v1/provider-presets",
    // --- the contact page's own filing arm (2026-11-06) ----------------------------------------
    // A visitor who is NOT signed in files a help request. Every support address this product
    // printed lived on a domain publishing MX = 0, so a locked-out customer's message bounced; the
    // form now files it into the operator's ticket queue instead. No credential, no workspace: ONE
    // ticket with a NULL aid, the address the visitor typed, at most three per address per hour.
    "/api/v1/public/support-request",
    // --- reading the ANSWER to that message (2026-11-06) ----------------------------------------
    // The visitor who filed it is not signed in, so the answer cannot be read behind a session.
    // The ticket id (an unguessable uuid) plus the address they filed with ARE the credential;
    // anything that does not match both answers one neutral 404. Narrow by construction: one row,
    // only when it carries no workspace (a workspace ticket is read by its own users through
    // `/tickets/{id}`), returning the subject, the status and the answer — never the description,
    // never a list, never another visitor's row.
    "/api/v1/public/support-answer",
    // --- the marketing price list (2026-10-30) -------------------------------------------------
    // `www/workflowswift/pricing.html` reads this before a visitor has an account, so it cannot
    // carry a session. Deliberately NARROWER than the authenticated `/api/v1/plans`: slug, name and
    // the two amounts, active tiers only. No plan id, no checkout_url, no payment_provider.
    "/api/v1/public/plans",
    // --- public download -----------------------------------------------------------------------
    // The shipped Chrome extension's own zip. It is distributed to end users who have no account
    // yet; it contains no tenant data.
    "/api/v1/extension.zip",
    // --- the account picture READ --------------------------------------------------------------
    // An `<img src="/api/v1/auth/avatar/<uuid>">` carries no token, so this one route is public by
    // construction (card t_39cea779). It is narrow by design: one user's stored bytes, keyed by an
    // unguessable uuid, under the content type sniffed at upload time; 404 when there is no picture.
    // The authenticated POST twin (`/api/v1/auth/avatar`) is NOT here and must never be — the tests
    // below pin both directions.
    "/api/v1/auth/avatar/{user_id}",
    // --- the account's email-branding LOGO READ (kanban t_c3cfe7ba) -----------------------------
    // Same shape as the avatar read above: a mail client renders `<img src="/api/v1/branding/logo/
    // <uuid>">` with no credential, so this route is public by construction. Narrow by design —
    // one account's stored bytes, keyed by an unguessable uuid, under the content type sniffed at
    // upload time; 404 when there is no logo. The authenticated read/write twins
    // (`/api/v1/settings/branding` and `/api/v1/settings/branding/logo`) are NOT here and must
    // never be.
    "/api/v1/branding/logo/{account_id}",
    // --- the ONE shared legal page per doc kind (fleet standard 2026-12-15) ----------------------
    // Public by design: the text is published legal text, and a mail footer links here with no
    // session. Narrow by design — reads one account's one doc (`?account_id=<uuid>`), returns only
    // the resolved title/body, never another account's text, never a list.
    "/api/v1/legal/{slug}",
    // --- bridge liveness ping ------------------------------------------------------------------
    // Returns the constant `{"status":"bridge-ok"}` and reads nothing. The two bridge LISTINGS that
    // used to sit beside it are NOT here: they return host filesystem contents and every caller
    // sends a credential, so they are private now (see the module docs, finding 1).
    "/api/v1/bridge-ping",
    // --- payment receivers whose own SIGNATURE is the credential ---------------------------------
    // Stripe and PayPal post here with no session; the receiver verifies the HMAC over the raw body
    // (`security::webhook_security` + the per-request freshness stamp) and answers 503 to a delivery
    // it cannot verify. The receiver reads the raw bytes before it checks anything, which is why
    // both are also mounted with the body-read deadline. This is a receiver surface, not a data
    // surface: an unverified delivery is refused, never answered with tenant data.
    "/api/v1/webhooks/stripe",
    "/api/v1/webhooks/paypal",
    // --- the affiliate provisioning receiver (contract 2026-12-11) --------------------------------
    // FunnelSwift posts a provisioned account here with no session; the credential is a HMAC-SHA256
    // over `X-Timestamp` + "." + raw body, verified in the handler before anything is written. A
    // receiver surface, never a data surface — an unverified delivery is refused.
    "/api/v1/internal/provision",
    // --- the three payment-processor receivers (kanban t_4bdff519) --------------------------------
    // Stripe, NMI and EPI post here with no session; the receiver verifies the provider's OWN
    // signature over the raw body BEFORE parsing anything and records a verified event, never
    // acting on it (no money state changes here).
    "/api/v1/webhooks/payment/stripe",
    "/api/v1/webhooks/payment/nmi",
    "/api/v1/webhooks/payment/epi",
    // --- the mail provider's delivery receiver (kanban t_473a6895) ------------------------------
    // Mailgun posts a delivery here with no session; the credential is the per-domain signing key
    // the handler verifies against `timestamp` + `token` + `signature`. A domain with no key
    // configured accepts nothing, so an unconfigured address is refused rather than trusted. Reads
    // the raw body (urlencoded or multipart, attachments included) before it can verify anything,
    // which is why it is mounted with its own body-read deadline and a 25 MB envelope.
    "/api/v1/webhooks/mailgun/inbound",
    // The provider's DELIVERY events (2026-11-22): a hard bounce, a spam complaint and a list
    // unsubscribe, posted with no session like every provider webhook. The credential is a secret
    // this app generates and carries IN THE PATH (`mailgun_events_token`), compared in constant
    // time before anything is written; a wrong token is a 403 and records nothing.
    "/api/v1/webhooks/mailgun/events/{token}",
    // The OTHER receiver a domain can choose (measured live 2026-11-14: the console hands a
    // SendGrid-hosted customer this URL, and the router existed but was never mounted, so it
    // answered 404). SendGrid signs nothing — the unguessable per-domain `inbound_token` in the
    // path IS the credential, and a token that names no domain writes nothing.
    "/api/v1/webhooks/sendgrid/inbound/{token}",
    // --- the thank-you page's checkout lookup (2026-11-14) -----------------------------------------
    // A provider sends the buyer back to `/thank-you.html` with no session, and that page asks this
    // route what happened. Anonymous by construction, narrow by design: it answers presentation-safe
    // fields of ONE checkout whose id is an unguessable uuid (type, plan name, amount, currency,
    // status, created_at) and never an account id, user id, provider session id or metadata.
    "/api/v1/checkout/session/{id}",
    // --- the sign-in ADDRESS CHANGE's confirmation arm (cron 2026-10-18) -------------------------
    // Anonymous by necessity: the customer opens the link from their NEW mailbox, in a browser with
    // no session, and the single-use token in the link IS the credential. Narrow by design — it
    // reads one unexpired `email_changes` row, writes `users.email` on the caller's OWN row and
    // nothing else. The REQUEST twin (`POST /api/v1/auth/email-change`) is NOT here and must never
    // be: it needs the session whose address it is.
    "/api/v1/auth/email-change/confirm",
    // --- the email opt-out (2026-11-20) ----------------------------------------------------------
    // A person who does not have an account here opens this from a notification mail, in a browser
    // with no session. The HMAC token in the path IS the credential: it names exactly one address
    // and one class, it cannot be forged without this app's secret, and the handler writes one
    // suppression row for that address and nothing else. Both arms (the page and the RFC 8058
    // one-click POST) are anonymous for that reason. Nothing about any account is read or returned.
    "/api/v1/public/unsubscribe/{token}",
    "/api/v1/public/unsubscribe",
];

/// Service-to-service routes whose own shared key (`X-Internal-Key` = `INTERNAL_SYNC_KEY`) is the
/// credential.
///
/// Every handler in this list already checks that key itself — the boundary demands it as well, so
/// that a route added under one of these prefixes without an entry here is an ordinary PRIVATE route
/// rather than one whose safety depends on its author remembering.
///
/// The one receiver that also accepts a user SESSION is `/api/v1/instances/{id}/callback`: n8n
/// writes an execution result back with the shared key, but a caller that ran the instance from the
/// panel presents a JWT and the handler verifies the instance belongs to that account. The boundary
/// therefore accepts the shared key OR any credential the app recognises on this arm; the handler
/// still makes the real decision.
pub const INTERNAL_ROUTES: &[&str] = &[
    // The machine receivers. Six of these deserialize their `Json` body BEFORE the handler body
    // runs, i.e. an anonymous POST reaches handler code today — which is exactly why the key is
    // demanded at the boundary as well.
    "/api/v1/internal/dashboard-data-seed",
    "/api/v1/internal/portfolio-companies",
    "/api/v1/internal/portfolio-sync",
    "/api/v1/internal/tags/assign",
    "/api/v1/internal/tags/delete",
    // n8n's own failure report for a graph run it could not complete.
    "/api/v1/n8n/run-outcome",
    // A Notify step's email/SMS send, called by the generated graph.
    "/api/v1/notify/dispatch",
    // The inbound receiver. Its handler checks the key only when one is CONFIGURED (fail-open when
    // unset); the boundary closes that shape — `presents_internal_key` refuses an empty configured
    // key, so an unconfigured receiver is private rather than open.
    "/api/v1/incoming",
    // n8n's execution-result callback (shared key) or the panel (JWT scoped to the instance).
    "/api/v1/instances/{id}/callback",
    // FunnelSwift's tag → free-account receiver (design §3.1, kanban t_ede5f6ed). The handler
    // checks `x-internal-key` itself with the same fail-closed posture; naming it here is what
    // makes the boundary demand the key as well, so the route is never reachable on the session
    // arm alone.
    "/api/v1/internal/provision-free-account",
];

/// Is this path inside the API surface this boundary decides?
///
/// Only the `/api/v1` tree. The root `/` health probe and everything nginx serves from
/// `/opt/swift/nginx/www*/workflowswift/**` (the patient/user shells, `/robots.txt`, the static
/// assets) never reach a router here and carry no credential — they are outside the boundary by
/// construction, and a path that is not guarded is passed through untouched.
pub fn is_guarded_path(path: &str) -> bool {
    path == "/api/v1" || path.starts_with("/api/v1/")
}

/// May this path be reached with NO credential at all?
pub fn is_public_route(path: &str) -> bool {
    PUBLIC_ROUTES.iter().any(|t| matches_template(t, path))
}

/// Is this a service-to-service route, reached with the app's own shared key?
pub fn is_internal_route(path: &str) -> bool {
    INTERNAL_ROUTES.iter().any(|t| matches_template(t, path))
}

/// Does one template match one concrete path?
///
/// Segment-wise: the split lengths must agree and every template segment is either a `{param}` (any
/// one non-empty segment) or the identical literal. Deliberately stricter than a string prefix —
/// `/api/v1/tagsX` is a different route and must not be caught, and a template can never
/// accidentally swallow a longer path such as `/api/v1/internal/tags/assign/extra`.
fn matches_template(template: &str, path: &str) -> bool {
    let t: Vec<&str> = template.split('/').collect();
    let p: Vec<&str> = path.split('/').collect();
    if t.len() != p.len() {
        return false;
    }
    t.iter().zip(p.iter()).all(|(tseg, pseg)| {
        if tseg.starts_with('{') && tseg.ends_with('}') {
            !pseg.is_empty()
        } else {
            tseg == pseg
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{is_guarded_path, is_internal_route, is_public_route, matches_template};

    /// Every `.route(..)` this app mounts in the MAIN routing file, so the census is a scan of it.
    ///
    /// A NESTED sub-router (the SendGrid inbound receiver) mounts its own paths in the module that
    /// builds it; those are listed in [`NESTED_SOURCES`] and composed with their nest prefix, so a
    /// route can never be invisible to this census just because it is declared one file away.
    const ROUTES_SRC: &str = include_str!("../routes.rs");

    /// `<nest prefix in the URL the boundary sees>` -> `the source of the router mounted there`.
    ///
    /// Measured 2026-11-16: `POST /api/v1/webhooks/sendgrid/inbound/{token}` is public by design
    /// (the token in the URL is the credential) but its `.route("/inbound/{token}")` lives in
    /// `private_email::webhook_handler::sendgrid_router`, so this census saw no mount and reported
    /// a live auth widening that was not there. One entry per nested router.
    const NESTED_SOURCES: &[(&str, &str)] = &[(
        "/api/v1/webhooks/sendgrid",
        include_str!("../private_email/webhook_handler.rs"),
    )];

    /// Every `.route("<literal>"` path literal in one source file, in source order.
    fn literals_in(src: &'static str) -> Vec<&'static str> {
        let bytes = src.as_bytes();
        let mut out = Vec::new();
        let mut i = 0usize;
        while let Some(pos) = src[i..].find(".route(") {
            let mut j = i + pos + ".route(".len();
            while j < bytes.len() && (bytes[j] as char).is_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'"' {
                let start = j + 1;
                let mut k = start;
                while k < bytes.len() && bytes[k] != b'"' {
                    k += 1;
                }
                out.push(&src[start..k]);
            }
            i = j;
        }
        out
    }

    /// Every `.route("<literal>"` path literal in the routing file, in source order.
    fn route_literals() -> Vec<&'static str> {
        literals_in(ROUTES_SRC)
    }

    /// Is this keyed path backed by a route the router really mounts?
    ///
    /// The allowlist is written with the `/api/v1` prefix the boundary sees; the literals in
    /// `routes.rs` are relative to the sub-router that mounts them, and may themselves carry a nest
    /// prefix (`/internal/portfolio-sync`, `/webhooks/stripe`) or none at all (`/login`, `/health`).
    /// So an entry is backed when some mounted literal is a SUFFIX of it — `/api/v1/auth/login`
    /// resolves through `.nest("/auth", ..)` to the `/login` literal.
    fn mounted(entry: &str) -> Option<&'static str> {
        let relative = entry.strip_prefix("/api/v1")?;
        if let Some(hit) = route_literals()
            .into_iter()
            .find(|lit| !lit.is_empty() && relative.ends_with(lit))
        {
            return Some(hit);
        }
        // A NESTED router mounts its paths in its own module: compose the nest prefix with that
        // module's literal, or an anonymous route declared one file away is reported as unmounted
        // (measured 2026-11-16 on the SendGrid inbound receiver).
        for (prefix, src) in NESTED_SOURCES {
            let Some(tail) = entry.strip_prefix(*prefix) else {
                continue;
            };
            if let Some(hit) = literals_in(src)
                .into_iter()
                .find(|lit| !lit.is_empty() && tail.ends_with(lit))
            {
                return Some(hit);
            }
        }
        None
    }

    /// Every allowlist entry must name a route the router really mounts. A stale entry is a live
    /// auth widening waiting for a new route to be mounted at that path.
    #[test]
    fn every_allowlist_entry_names_a_mounted_route() {
        for entry in super::PUBLIC_ROUTES
            .iter()
            .chain(super::INTERNAL_ROUTES.iter())
        {
            assert!(
                mounted(entry).is_some(),
                "allowlist entry {} names a route src/routes.rs does not mount",
                entry
            );
            assert!(
                entry.starts_with("/api/v1/"),
                "{} is outside the guarded prefix",
                entry
            );
        }
        // the scan really sees the mounts (a silent zero would make the test vacuous)
        assert!(
            route_literals().len() > 150,
            "route literal scan found too few"
        );
    }

    #[test]
    fn neither_list_has_duplicates() {
        for list in [super::PUBLIC_ROUTES, super::INTERNAL_ROUTES] {
            let mut seen = std::collections::HashSet::new();
            for entry in list {
                assert!(seen.insert(*entry), "duplicate allowlist entry {}", entry);
            }
        }
    }

    #[test]
    fn the_two_lists_are_disjoint() {
        for entry in super::PUBLIC_ROUTES {
            assert!(
                !super::INTERNAL_ROUTES.contains(entry),
                "{} is in both lists — an anonymous entry wins by accident",
                entry
            );
        }
    }

    /// The two anonymous file readers this card found are private: an entry here would be exactly
    /// the regression the card exists to close.
    #[test]
    fn the_found_anonymous_file_readers_are_not_public() {
        for path in ["/api/v1/bridge-tasks", "/api/v1/bridge-results"] {
            assert!(!is_public_route(path), "{} must be private", path);
            assert!(!is_internal_route(path), "{} must be private", path);
            assert!(
                is_guarded_path(path),
                "{} must be decided by the boundary",
                path
            );
        }
        // ...and they are still mounted (the fix moved them, it did not delete them).
        assert!(mounted("/api/v1/bridge-tasks").is_some());
        assert!(mounted("/api/v1/bridge-results").is_some());
    }

    /// Tenant and operator surfaces must never be anonymous.
    #[test]
    fn tenant_and_operator_surfaces_are_not_public() {
        for path in [
            "/api/v1/auth/me",
            "/api/v1/auth/profile",
            "/api/v1/accounts",
            "/api/v1/users",
            "/api/v1/workflows",
            "/api/v1/instances",
            "/api/v1/templates",
            "/api/v1/dashboard/stats",
            "/api/v1/provider-keys",
            // The account-admin payment-processor surface (kanban t_4bdff519): BYOK credentials,
            // never anonymous.
            "/api/v1/payment-processors",
            "/api/v1/api-keys",
            "/api/v1/credits/balance",
            "/api/v1/portfolio-companies",
            "/api/v1/leads",
            "/api/v1/tickets",
            "/api/v1/webhooks",
            "/api/v1/admin/accounts",
            "/api/v1/admin/plans",
            "/api/v1/admin/settings",
            // The operator's "how a customer pays you" words (2026-11-16). Platform configuration,
            // not tenant data: a workspace token must be refused here like every other admin route.
            "/api/v1/admin/billing-settings",
            "/api/v1/admin/users",
            "/api/v1/impersonate",
            "/api/v1/checkout/create",
            // The till's own status, added 2026-11-16 with `payment_instructions`: it names whether
            // this install can sell and publishes the operator's paying instructions, so it must
            // never answer an anonymous caller.
            "/api/v1/checkout/status",
        ] {
            assert!(!is_public_route(path), "{} must not be anonymous", path);
            assert!(!is_internal_route(path), "{} must not be a key route", path);
        }
    }

    /// ...while the deliberate participant surfaces stay public, so a future lane cannot "harden"
    /// the app by deleting a signup or a payment webhook.
    #[test]
    fn the_deliberate_public_surfaces_stay_public() {
        for path in [
            "/api/v1/health",
            "/api/v1/auth/login",
            "/api/v1/auth/register",
            "/api/v1/auth/forgot-password",
            "/api/v1/auth/reset-password",
            "/api/v1/industries",
            "/api/v1/available-providers",
            "/api/v1/provider-presets",
            "/api/v1/extension.zip",
            "/api/v1/bridge-ping",
            "/api/v1/webhooks/stripe",
            "/api/v1/webhooks/paypal",
            // The three payment-processor receivers (kanban t_4bdff519): the provider's own
            // signature is the credential, so they are anonymous by construction.
            "/api/v1/webhooks/payment/stripe",
            "/api/v1/webhooks/payment/nmi",
            "/api/v1/webhooks/payment/epi",
            "/api/v1/auth/avatar/user-one",
            // The marketing pricing page's price list: read before a visitor has an account.
            "/api/v1/public/plans",
        ] {
            assert!(is_public_route(path), "{} must stay anonymous", path);
        }
        // A POST is not made public by its path matching a GET-only entry in spirit: the lists are
        // paths, not method sets, and the boundary sees methods too — pinned in boundary.rs.
        assert!(is_public_route("/api/v1/webhooks/stripe"));
    }

    /// The account picture: the READ is public, the UPLOAD twin is NOT (card t_39cea779). An
    /// `<img src>` cannot carry a token, so the GET must be anonymous; but the POST writes bytes
    /// under the caller's own session and must never be. Both directions are pinned, and the
    /// template is segment-exact so a deeper path is not caught by it either way.
    ///
    /// The path now carries TWO private methods — the upload (POST) and the picture REMOVAL
    /// (DELETE, added with the picture-removal gap). The boundary classifies by PATH, so one
    /// assertion covers both: neither an anonymous upload nor an anonymous delete may reach a
    /// handler, and the session is what decides whose picture is written.
    #[test]
    fn the_avatar_read_is_public_and_the_upload_is_not() {
        assert!(is_public_route("/api/v1/auth/avatar/user-one"));
        assert!(
            !is_public_route("/api/v1/auth/avatar"),
            "the upload/delete twin must never be anonymous"
        );
        assert!(
            !is_public_route("/api/v1/auth/avatar/x/extra"),
            "the template must not swallow a deeper path"
        );
        // ...and both routes are really mounted, so neither assertion is vacuous. (`mounted` compares
        // LITERALS, so the read is looked up with its `{user_id}` spelling, exactly as the allowlist
        // entry carries it.)
        assert!(mounted("/api/v1/auth/avatar").is_some());
        assert!(mounted("/api/v1/auth/avatar/{user_id}").is_some());
    }

    /// The thank-you page's checkout lookup (2026-11-14): mounted, and anonymous in ONE direction
    /// only — the single-checkout READ is public because the provider redirect carries no session,
    /// while the LISTING stays on the caller's own credential and the template is segment-exact so
    /// a deeper path cannot slip in either way.
    #[test]
    fn the_thank_you_session_lookup_is_public_and_the_listing_is_not() {
        assert!(is_public_route("/api/v1/checkout/session/session-one"));
        assert!(
            !is_public_route("/api/v1/checkout/sessions"),
            "the listing stays on the caller's own session"
        );
        assert!(
            !is_public_route("/api/v1/checkout/session/x/extra"),
            "the template must not swallow a deeper path"
        );
        assert!(!is_public_route("/api/v1/checkout/session"));
        // ...and the route is really mounted, so the public assertion is not vacuous.
        assert!(mounted("/api/v1/checkout/session/{id}").is_some());
    }

    /// The fleet profile surface registers the fleet spelling of the password change beside this
    /// app's original one (card t_39cea779), so the contract path is really wired.
    #[test]
    fn the_fleet_password_path_is_mounted() {
        assert!(mounted("/api/v1/auth/password").is_some());
        assert!(mounted("/api/v1/auth/profile").is_some());
        assert!(mounted("/api/v1/auth/me").is_some());
        // "Sign out of every other device" (cron 2026-11-01): mounted, and PRIVATE — the account
        // comes from the caller's own token, so an anonymous caller must be refused at the
        // boundary rather than reach the handler. Both directions, so neither assertion is vacuous.
        assert!(mounted("/api/v1/auth/logout-all").is_some());
        assert!(!is_public_route("/api/v1/auth/logout-all"));
        assert!(!is_internal_route("/api/v1/auth/logout-all"));
    }

    /// The customer's exit door (2026-11-13, migration 113): mounted, and PRIVATE in both
    /// directions — the account comes from the caller's own token, so an anonymous caller must be
    /// refused at the boundary, and it must never be treated as an internal door.
    #[test]
    fn the_close_account_route_is_mounted_and_private() {
        assert!(
            mounted("/api/v1/auth/close-account").is_some(),
            "the close-account route is not mounted in src/routes.rs"
        );
        assert!(!is_public_route("/api/v1/auth/close-account"));
        assert!(!is_internal_route("/api/v1/auth/close-account"));
    }

    /// The affiliate receiver and its claim arm are both mounted and ANONYMOUS: their own signature
    /// is the credential, verified in the handler — never the shared `X-Internal-Key` and never a
    /// session.
    #[test]
    fn the_affiliate_receiver_is_mounted_and_public() {
        assert!(
            mounted("/api/v1/internal/provision").is_some(),
            "the affiliate provisioning receiver is not mounted in src/routes.rs"
        );
        assert!(is_public_route("/api/v1/internal/provision"));
        assert!(!is_internal_route("/api/v1/internal/provision"));
        assert!(
            mounted("/api/v1/auth/set-password").is_some(),
            "the affiliate claim arm is not mounted in src/routes.rs"
        );
        assert!(is_public_route("/api/v1/auth/set-password"));
        assert!(!is_internal_route("/api/v1/auth/set-password"));
    }

    #[test]
    fn internal_routes_are_named_and_not_public() {
        for path in [
            "/api/v1/internal/portfolio-sync",
            "/api/v1/internal/portfolio-companies",
            "/api/v1/internal/tags/assign",
            "/api/v1/internal/tags/delete",
            "/api/v1/internal/dashboard-data-seed",
            "/api/v1/n8n/run-outcome",
            "/api/v1/notify/dispatch",
            "/api/v1/incoming",
            "/api/v1/instances/instance-one/callback",
            "/api/v1/internal/provision-free-account",
        ] {
            assert!(is_internal_route(path), "{} is a named key route", path);
            assert!(!is_public_route(path), "{} must not be anonymous", path);
        }
        // The old arrangement had no `starts_with` bypass to close, and this pins that none is
        // introduced: an UNLISTED sibling under a wired prefix is an ordinary private route.
        for path in [
            "/api/v1/internal/whatever",
            "/api/v1/internal/tags/assignment",
            "/api/v1/n8n/whatever",
            "/api/v1/notify/whatever",
            "/api/v1/instances/instance-one/callback/extra",
        ] {
            assert!(!is_internal_route(path), "{} must be private", path);
            assert!(!is_public_route(path), "{} must be private", path);
        }
    }

    #[test]
    fn matching_is_segment_exact() {
        assert!(matches_template("/api/v1/tags", "/api/v1/tags"));
        assert!(!matches_template("/api/v1/tags", "/api/v1/tags/extra"));
        assert!(!matches_template("/api/v1/tags", "/api/v1/tagsX"));
        assert!(matches_template(
            "/api/v1/instances/{id}/callback",
            "/api/v1/instances/abc/callback"
        ));
        assert!(!matches_template(
            "/api/v1/instances/{id}/callback",
            "/api/v1/instances//callback"
        ));
        assert!(!matches_template(
            "/api/v1/instances/{id}/callback",
            "/api/v1/instances/abc/callback/1"
        ));
    }

    /// The served/non-API surface boundary: nothing outside `/api/v1` is decided here.
    #[test]
    fn served_surfaces_are_outside_the_guarded_prefix() {
        for path in [
            "/",
            "/robots.txt",
            "/extension.zip",
            "/admin/index.html",
            "/index.html",
        ] {
            assert!(!is_guarded_path(path), "{} must not be guarded", path);
        }
        assert!(is_guarded_path("/api/v1"));
        assert!(is_guarded_path("/api/v1/health"));
        assert!(!is_guarded_path("/api/v1x"));
        assert!(!is_guarded_path("/api/v2/health"));
    }

    /// The operator's payment-key check (kanban t_48e4dd2a) is mounted, and its path is PRIVATE:
    /// it tests a key the caller supplies and reads the install's own stored credential, so it must
    /// never be reachable by a caller who presents no credential. The sibling arm it sits beside
    /// (the DELETE) is asserted too, so a failure here cannot be an accident of an empty list.
    #[test]
    fn the_payment_key_check_is_mounted_and_private() {
        assert!(
            mounted("/api/v1/payment-providers/{provider_type}/test").is_some(),
            "the payment-key check is not mounted in src/routes.rs"
        );
        assert!(
            mounted("/api/v1/payment-providers/{provider_type}").is_some(),
            "the sibling payment-provider arm is not mounted"
        );
        for path in [
            "/api/v1/payment-providers/stripe/test",
            "/api/v1/payment-providers/paypal/test",
            "/api/v1/payment-providers/square/test",
            "/api/v1/payment-providers",
        ] {
            assert!(!is_public_route(path), "{} must be private", path);
            assert!(!is_internal_route(path), "{} must be private", path);
        }
    }

    /// The census shape the module docs claim, pinned so the numbers in the doc cannot drift away
    /// from the code without a test failing.
    #[test]
    fn the_census_shape_is_what_the_docs_say() {
        // Pin RE-MEASURED 2026-11-16 (kanban t_e3410910): PUBLIC_ROUTES holds 21, not 19. The
        // previous pair was ALREADY ADRIFT before this card touched anything — commit 47c2c72 (the
        // locked-out customer's support door) added `/api/v1/public/support-request` and
        // `/api/v1/public/support-answer` to the deliberate anonymous list and did not move this
        // pin, so the suite was red at HEAD. Recounted from the list itself: 21 + 10 = 31.
        // (`/api/v1/admin/billing-settings`, this card's route, is PRIVATE and lives in neither
        // list: `tenant_and_operator_surfaces_are_not_public` pins that.)
        // Pin RE-MEASURED 2026-11-20: PUBLIC_ROUTES holds 23 (the two email-opt-out arms —
        // `/api/v1/public/unsubscribe/{token}` and `/api/v1/public/unsubscribe` — joined the
        // deliberate anonymous list with the compliance gate), 23 + 10 = 33.
        // (`/api/v1/admin/billing-settings` and the new `/api/v1/admin/do-not-mail` pair are PRIVATE
        // and live in neither list: `tenant_and_operator_surfaces_are_not_public` pins that.)
        // Pin RE-MEASURED 2026-11-22: PUBLIC_ROUTES holds 24 — the provider's delivery-events
        // receiver (`/api/v1/webhooks/mailgun/events/{token}`, a hard bounce or complaint has to
        // reach the app with no session) joined the deliberate anonymous list, 24 + 10 = 34.
        // Pin RE-MEASURED 2026-11-30: PUBLIC_ROUTES holds 27 — the three payment-processor
        // receivers (`/api/v1/webhooks/payment/{stripe,nmi,epi}`, kanban t_4bdff519) joined the
        // deliberate anonymous list, 27 + 10 = 37.
        // Pin RE-MEASURED 2026-12-12: PUBLIC_ROUTES holds 29 — the affiliate provisioning receiver
        // (`/api/v1/internal/provision`, HMAC-signed, contract 2026-12-11) and the affiliate claim
        // arm (`/api/v1/auth/set-password`) joined the deliberate anonymous list, 29 + 10 = 39.
        // Pin RE-MEASURED 2026-12-15: PUBLIC_ROUTES holds 30 — the per-account shared legal page
        // (`/api/v1/legal/{slug}`, fleet standard 2026-12-15) joined the deliberate anonymous list,
        // 30 + 10 = 40.
        assert_eq!(super::PUBLIC_ROUTES.len(), 30, "PUBLIC_ROUTES size");
        assert_eq!(super::INTERNAL_ROUTES.len(), 10, "INTERNAL_ROUTES size");
        // The 22 deliberate anonymous placements the census found, minus the 2 moved to the
        // protected router, plus `/api/v1/auth/avatar/{user_id}` (the account-picture READ, card
        // t_39cea779) and `/api/v1/branding/logo/{account_id}` (the email-branding logo READ, card
        // t_c3cfe7ba), neither of which was anonymous before it existed, plus
        // `/api/v1/auth/email-change/confirm` (the sign-in address change's confirmation arm,
        // cron 2026-10-18: the token in the mailed link is the credential, so it cannot carry a
        // session), plus the two public support-desk routes above.
        assert_eq!(
            super::PUBLIC_ROUTES.len() + super::INTERNAL_ROUTES.len(),
            40
        );
    }

    /// The customer's erasure door (2026-11-24, migration 134): mounted, and PRIVATE in both
    /// directions — the account comes from the caller's own token, so an anonymous caller must be
    /// refused at the boundary, and it must never be treated as an internal door.
    #[test]
    fn the_erase_data_route_is_mounted_and_private() {
        assert!(
            mounted("/api/v1/auth/erase-data").is_some(),
            "the erase-data route is not mounted in src/routes.rs"
        );
        assert!(!is_public_route("/api/v1/auth/erase-data"));
        assert!(!is_internal_route("/api/v1/auth/erase-data"));
    }

    /// Source-level census over the erase handler: every lock the fleet standard §4 demands must be
    /// present in the handler body, so a future edit that drops one (the typed word, the API-key
    /// refusal, the admin refusal, the ownership refusal, the password verify, the SQL purge) fails
    /// this build instead of shipping an erasure door missing a guard.
    #[test]
    fn the_erasure_handler_carries_every_lock() {
        let src = include_str!("handlers.rs");
        for needle in [
            "eq_ignore_ascii_case(\"DELETE\")",
            "via_api_key",
            "super_admin",
            "company_admin",
            "argon2_verify_result",
            "erase_tenant(",
        ] {
            assert!(
                src.contains(needle),
                "the erase handler must carry the lock: {needle}"
            );
        }
    }

    /// Source-level census over the migration: the two retention tables must exist, invoices must
    /// be DETACHED (NOT NULL dropped) rather than deleted, and the census must RAISE on a partial
    /// purge so success is never reported on a half-erasure.
    #[test]
    fn the_erasure_migration_keeps_billing_and_raises() {
        let src = include_str!("../../migrations/134_account_erasure.sql");
        for needle in [
            "erasure_billing_retention",
            "account_erasures",
            "DROP NOT NULL",
            "RAISE EXCEPTION",
        ] {
            assert!(src.contains(needle), "the migration must keep: {needle}");
        }
        assert!(
            !src.contains("DELETE FROM invoices"),
            "invoices are retained (detached), never deleted"
        );
    }

    /// This app declares no MCP/API-key tool registry in its source (the fleet MCP server lives
    /// outside this repo), so no tool name can reach close/erase. The census walks every `.rs` file;
    /// if a tool registry is ever added, its marker shows up here and the test fails until the
    /// registry is pinned as not exposing a destructive tool.
    #[test]
    fn no_fleet_tool_can_erase() {
        fn rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).expect("read src dir") {
                let path = entry.expect("dir entry").path();
                if path.is_dir() {
                    rs_files(&path, out);
                } else if path.extension().map(|e| e == "rs").unwrap_or(false) {
                    out.push(path);
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rs_files(&src, &mut files);
        assert!(files.len() > 50, "the census must see a real source tree");
        let mut offenders = Vec::new();
        for file in files {
            // This file is where the marker vocabulary itself lives; it is not a tool registry.
            if file.to_string_lossy().ends_with("auth/route_policy.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&file).expect("read source file");
            for marker in ["register_tool", "tool_registry", "mcp_tools", "MCP_TOOLS"] {
                if text.contains(marker) {
                    offenders.push(format!("{}: {}", file.display(), marker));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "this app declares no MCP tool registry; found tool-registry markers at: {}",
            offenders.join(", ")
        );
    }
}
