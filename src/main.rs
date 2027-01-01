#![allow(dead_code, unused_variables, unused_assignments, unused_must_use)]
#![allow(
    clippy::doc_lazy_continuation,
    clippy::let_underscore_future,
    clippy::collapsible_match,
    clippy::redundant_pattern_matching,
    clippy::needless_late_init,
    clippy::type_complexity
)]
mod ai_llm;
mod auth;
mod billing;
mod billing_instructions;
mod body_rejection;
mod branding;
mod compliance;
mod compliance_events;
mod config;
mod consent_check;
mod credential_watch;
// Per-tenant customer-agent runtime (ARCHITECTURE 4.21, kanban t_278dcf7d): same shipped skills,
// empty per-tenant memory, no path to our platform bots.
mod agent_worker;
mod customer_agent;
mod db;
mod email;
mod error;
mod execution;
mod execution_worker;
mod extension_bridge_watch;
mod features;
mod feedback;
mod handlers;
mod image_store;
// Fleet-canonical integration schema describe endpoint (shared byte-for-byte
// across sibling apps; the per-app config is `SCHEMA` below).
mod integration_schema;
mod lead_input;
// The product's own MCP door (kanban t_6364d995) — POST /mcp, built on the shared `mcp-door` crate.
mod mcp;
mod models;
mod n8n_converter;
mod n8n_provision;
mod notify;
mod outbound;
mod path_rejection;
// Three selectable payment-processor slots (Stripe/NMI/EPI) + one active per workspace
// (kanban t_4bdff519). Ported from CoreSwift t_4241f51d.
mod payment_processors;
// Fleet-standard mint surface `/api/personal-api-keys` (P1c, card t_29efde4c): thin wrappers over
// `handlers::api_key_handler`, mounted on the root router (outside the `/api/v1` nest) with the app's
// own auth middleware.
mod personal_api_keys;
// Private inbox + workspaces, ported from CoreSwift/ADASwift (kanban t_473a6895).
mod module_registry;
mod private_email;
// Attribution for a workspace a test harness mints through the public signup
// (`X-Swift-Harness`, kanban t_4a744754) — see `probe_harness`.
mod probe_harness;
mod probe_sweep;
mod rate_limit;
mod research_events;
mod research_worker;
mod routes;
mod secret_box;
mod security;
mod sms;
mod state;
mod workspaces;

use std::time::Duration;
use tokio::signal;
use tower_http::{cors::CorsLayer, trace::TraceLayer};
use tracing_subscriber::EnvFilter;

pub use error::AppError;
pub use state::AppState;

/// The ONE app-specific datum the fleet-canonical `integration_schema` module
/// reads (spec §2). Everything else — discovery, type mapping, exclusion,
/// masking, jsonb flattening — is the shared module, byte-identical fleet-wide.
pub const SCHEMA: &integration_schema::AppSchema = &integration_schema::AppSchema {
    app: "workflowswift",
    version: 1,
    entities: &[
        integration_schema::EntityConfig {
            key: "clients",
            label: "Clients",
            table: "clients",
        },
        integration_schema::EntityConfig {
            key: "leads",
            label: "Leads",
            table: "leads",
        },
        integration_schema::EntityConfig {
            key: "workflows",
            label: "Workflows",
            table: "workflows",
        },
    ],
};

#[tokio::main]
async fn main() {
    // Host-side applier mode (kanban t_0be214ec), checked BEFORE anything else: it needs only
    // DATABASE_URL, renders with the same code the server runs, and must never boot a second API
    // on the live port (no config load, no migrations, no worker, no listener).
    //
    //   workflowswift-api apply-site-settings            write only the files whose bytes change
    //   workflowswift-api apply-site-settings --check    render and report, write NOTHING
    //   workflowswift-api apply-site-settings --emit DIR also drop the rendered bytes under DIR
    if std::env::args().nth(1).as_deref() == Some("apply-site-settings") {
        apply_site_settings_mode().await;
        return;
    }

    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_target(true)
        .with_thread_ids(true)
        .init();

    let config = config::AppConfig::from_env();

    // -- DEPLOY GATE: prove the ROUTER GRAPH with NO database (kanban t_c69629b9) ---
    //   workflowswift-api check-routes
    //
    // An overlapping mount compiles clean and panics while axum CONSTRUCTS the router
    // ("Overlapping method route. Handler for PATCH /... already exists") -- the container then
    // restart-loops and answers 502 with every cargo gate green. This mode builds the exact graph
    // the server would serve and exits: no listener, no background worker, no outbound tick, NO
    // QUERY. It sits BEFORE the first `db::connect*` and before `run_migrations`, and builds the
    // state through `AppState::dbfree_for_route_proof` (lazy pools that dial nothing), so a probe
    // run can NEVER advance the live schema the way the 2026-12-09 boot did.
    // `rules/bootproof/workflowswift.sh` carries `# BOOTPROOF-CONTRACT: dbfree` and proves it with
    // `DATABASE_URL` pointed at an unreachable endpoint.
    if std::env::args().nth(1).as_deref() == Some("check-routes") {
        // POSITIVE CONTROL, on demand: mount the same path+method TWICE in a throwaway router and
        // let axum refuse it. `rules/bootproof/<app>.sh` runs this first and requires a NON-ZERO
        // exit: if axum ever stopped panicking on an overlap, the real-graph check below would be a
        // vacuous green. Nothing reaches here without the explicit flag, so the server path is
        // untouched.
        if std::env::args().any(|a| a == "--self-test-overlap") {
            let _overlap = axum::Router::<()>::new()
                .route(
                    "/bootproof-selftest/{id}",
                    axum::routing::patch(|| async { "a" }),
                )
                .route(
                    "/bootproof-selftest/{id}",
                    axum::routing::patch(|| async { "b" }),
                );
            println!("SELFTEST-DID-NOT-PANIC");
            std::process::exit(0);
        }
        // THE REAL GRAPH of the artifact about to be baked, built from a state that cannot reach
        // a socket: lazy pools (no dial until acquired, and nothing is acquired), run under the
        // synthetic install tenant (`Uuid::nil()`). A panic here is an unwind out of `main`, so the
        // process exits non-zero with the overlap on stderr -- what step 0f refuses.
        let proof_state = AppState::dbfree_for_route_proof(&config);
        let _graph = db::tenant_scope(uuid::Uuid::nil(), async {
            routes::create_router(proof_state)
        })
        .await;
        println!("ROUTES-OK");
        std::process::exit(0);
    }

    // ARCHITECTURE D4 (PART B step 3): the OWNING role (`MIGRATION_DATABASE_URL`) runs the
    // migration runner and the boot DDL guards, and nothing else. Customer queries run as the
    // non-owner app role (`DATABASE_URL`), which owns no table and cannot run DDL — so the RLS
    // guarantee shipped in a later step actually binds the role serving traffic (§6 trap #3).
    tracing::info!(
        runtime_role = %db::role_of(&config.database_url),
        migration_role = %db::role_of(&config.migration_database_url),
        "database roles: customer queries run as the non-owner app role; migrations run as the owner"
    );

    // The migration pool is dropped once the boot DDL is done, so no superuser connection lives
    // beyond startup.
    let migration_pool = db::connect(&config.migration_database_url, 1, 2).await;

    // Run migrations using sqlx::query (no macro), on the OWNING role
    tracing::info!("Running database migrations (as the owning role)...");
    db::run_migrations(&migration_pool).await;

    // Boot gate (kanban t_5da1d79a): refuse to serve if the tenant-isolation posture is broken —
    // the runtime role must be LOGIN/NOSUPERUSER/NOBYPASSRLS (a superuser or BYPASSRLS role makes
    // every RLS policy inert) and every tenant table ENABLE + FORCE RLS. Runs on the OWNER pool
    // (a pg_catalog census) before any customer query is possible.
    db::verify_tenant_isolation(&db::role_of(&config.database_url), &migration_pool).await;

    // PART-B step 8: converge every legacy `enc:v1:` credential row (pgp_sym under
    // PROVIDER_KEY_ENC_SECRET, and the JWT_SECRET-derived AES) onto the unified versioned envelope
    // (`enc:v2:<version>:`, AES-256-GCM under DATA_ENC_KEY_V<n>), then VALIDATE the at-rest guards.
    // Runs on the OWNER pool (BYPASSRLS) because it reads and writes across tenants. Never fatal: a
    // row that cannot be opened is left in place so the reader's legacy arm still resolves it.
    {
        let report = crate::security::data_key::converge_envelope(&migration_pool).await;
        if report.total() > 0 || report.failures > 0 {
            tracing::warn!(
                rewrapped = report.total(),
                failures = report.failures,
                "data-key envelope: legacy credential rows converged (see table breakdown in the log)"
            );
        }
    }

    let pool = db::connect(
        &config.database_url,
        config.db_min_connections,
        config.db_max_connections,
    )
    .await;

    // The four boot backfills below read and write ACROSS tenants (they converge every account's
    // keys and secrets), so they run in the SERVICE scope — the app role is now RLS-bound and an
    // unscoped (fail-closed) connection would see no accounts at all. The payment-provider seal
    // further down runs on the OWNER pool, which is BYPASSRLS and needs no scope.
    db::service_scope(async {
        // Kanban t_7863696b: every account that exists today holds a key it can view. One-time (a
        // `fleet_data_backfills` marker gates it) so an account whose keys were deliberately revoked is
        // never re-minted behind its back.
        match crate::handlers::integration_center_handler::backfill_missing_keys(&pool).await {
            Ok(n) => tracing::info!(minted = n, "account API keys: backfill complete"),
            Err(e) => tracing::warn!(error = ?e, "account API keys: backfill skipped"),
        }

        // Kanban t_6c39f2b6: every account also holds a PROGRAMMATIC key it can view — the
        // `workflowswift_…` row in `api_keys` that `auth::api_key_auth::authenticate` actually verifies.
        // One-time (its own `fleet_data_backfills` marker) so a deliberately revoked key is never
        // re-minted behind the account's back.
        match crate::handlers::api_key_handler::backfill_programmatic_keys(&pool).await {
            Ok(n) => tracing::info!(
                minted = n,
                "account programmatic API keys: backfill complete"
            ),
            Err(e) => tracing::warn!(error = ?e, "account programmatic API keys: backfill skipped"),
        }

        // CoreSwift hash contract (key_hash = sha256_hex) — converge every sealed legacy row in place,
        // once. Runs AFTER migrations (the partial unique index) and after the mint backfills; it only
        // rewrites key_hash, so it cannot interact with the index. The unsealed live key is left on
        // argon2 and still works through the dual-read resolver.
        match crate::handlers::api_key_handler::migrate_sha256_key_hashes(&pool).await {
            Ok(n) => tracing::info!(
                migrated = n,
                "api_keys sha256 hash contract: sealed rows migrated"
            ),
            Err(e) => tracing::warn!(error = ?e, "api_keys sha256 hash contract: migration skipped"),
        }

        // At-rest seal for the system-mail credential (kanban t_a794cb09). All three writers of the
        // `admin_settings.email` row seal before they store; this is what converges a row that arrives
        // plaintext from a database restored out of an older dump (or from a writer added later).
        // Never fatal: a broken credential row must not stop the app booting.
        match crate::email::seal_legacy_config_secrets(&pool).await {
            Ok(0) => {}
            Ok(n) => tracing::warn!(
                rows = n,
                "admin_settings.email: sealed legacy plaintext credential(s) at rest"
            ),
            Err(e) => tracing::error!(
                "admin_settings.email credential backfill failed (plaintext may remain at rest): {}",
                e
            ),
        }
    })
    .await;

    // At-rest seal for the payment-provider credentials (kanban t_6104de65). `payment_providers`
    // holds two money-bearing credentials — the provider's secret key and the endpoint's webhook
    // signing secret — in columns migration 041 named after an encryption promise the write path
    // never kept. The upsert now seals before it binds and the read path opens after it reads; THIS
    // is the half that converges a row arriving plaintext from an older dump, and (because the
    // migration that arms the guard is recorded in `_migrations` and never re-runs) the only path
    // that can re-arm a guard constraint a restore dropped. Never fatal: a credential row must not
    // stop the app booting.
    match crate::security::payment_provider_secrets::seal_legacy_payment_provider_secrets(
        &migration_pool,
    )
    .await
    {
        Ok(0) => {}
        Ok(n) => tracing::warn!(
            rows = n,
            "payment_providers: sealed legacy plaintext credential(s) at rest"
        ),
        Err(e) => tracing::error!(
            "payment_providers credential backfill failed (plaintext may remain at rest): {}",
            e
        ),
    }

    // At-rest seal for the per-tenant n8n credential (kanban t_76bdbd74, PART-B step 7).
    // `n8n_account_config.n8n_api_key` was the last live credential the PART-B audit found sitting
    // in the clear. The signup door now seals before it binds; THIS is the half that converges the
    // rows written before that change, and the only path that arms the guard constraint (there is
    // no migration file for it, so a restore that drops it is re-armed here). Never fatal: a
    // credential row must not stop the app booting.
    match crate::security::n8n_credential_secrets::seal_legacy_n8n_credentials(&migration_pool)
        .await
    {
        Ok(0) => {}
        Ok(n) => tracing::warn!(
            rows = n,
            "n8n_account_config: sealed legacy plaintext credential(s) at rest"
        ),
        Err(e) => tracing::error!(
            "n8n_account_config credential backfill failed (plaintext may remain at rest): {}",
            e
        ),
    }

    // Release the owning role's connections before serving — the app role must be the only one
    // holding a pool for the lifetime of the process.
    drop(migration_pool);

    // At-rest encryption posture for BYOK provider credentials. This belongs in the boot log:
    // without the DEK, provider key writes fail closed, and that must be visible before
    // a customer hits it (never silently fall back to plaintext).
    if crate::security::provider_key_crypto::is_configured() {
        let version = crate::security::data_key::active_version().unwrap_or_default();
        tracing::info!(
            version,
            "Provider key encryption: enabled (AES-256-GCM at rest, enc:v2:<version> envelope under DATA_ENC_KEY_V<n>)"
        );
    } else {
        tracing::warn!(
            "Provider key encryption: DISABLED — no DATA_ENC_KEY_V<n> is configured; BYOK provider key writes will fail closed"
        );
    }

    // Per-account budget: 30 requests/second SUSTAINED, with a burst large enough for one
    // console page load. The burst used to be 10, which is smaller than the number of reads a
    // single signed-in dashboard fires on first paint (industry, tabs, widgets, timeline,
    // workspace dashboard, stats, /auth/me, credits x3 — 9-12 parallel GETs, more on a tab
    // switch), so ordinary navigation answered some of its OWN reads with 429 and the panel
    // rendered an empty state plus "Rate limit exceeded" (measured live 2026-10-25: a fresh
    // account hit 429 after 7-11 sequential console reads; the log showed 17
    // "Rate limit exceeded for account" warnings for one account in a minute). 60 is the same
    // burst this file already gives the pre-auth bucket, and it leaves the sustained ceiling —
    // the part that actually bounds a runaway client — unchanged at 30/s.
    let rate_limiters = crate::rate_limit::RateLimiters::new(30, 60);
    // Pre-auth ceiling, per client identity, on API-key credentials: the per-account limit
    // above is applied only AFTER auth, so it cannot protect the Argon2 verification that
    // auth performs. Set deliberately above the per-account limit (30/s) so a legitimate
    // client always exhausts its own account budget first, and bounded at 10k buckets
    // because the key is a client-supplied header.
    let pre_auth_limiters = crate::rate_limit::RateLimiters::with_capacity(60, 60, 10_000);
    // Load-shedding ceiling on the unauthenticated password-auth routes. The Argon2 semaphore
    // bounds the hashing work a login flood can do; this bounds how many requests may be
    // waiting for it, so the queue cannot grow without limit and the box keeps answering.
    let auth_in_flight = crate::rate_limit::AuthInFlight::new(config.auth_in_flight_cap);
    tracing::info!(
        "Password-auth load shedding: {} concurrent requests on /auth/login|register|forgot-password|reset-password, 429 above that",
        auth_in_flight.cap()
    );
    // Body-read deadline (kanban t_e7cba83e): how long a request body may take to ARRIVE before
    // the request is answered 408 and its task, connection and partial body buffer are released.
    // In the boot log for the same reason as the ceiling above — the bound an operator relies on
    // has to be visible without reading the source.
    let body_read_deadline =
        crate::rate_limit::BodyReadDeadline::from_secs(config.body_read_deadline_secs);
    tracing::info!(
        "Request body-read deadline: {:?} on every route that reads a body, 408 above that (BODY_READ_DEADLINE_SECS)",
        body_read_deadline.duration()
    );

    // Stripe signature freshness (kanban t_72a4bcdf): how far a delivery's `t=` stamp may be from
    // this host's clock before the receiver refuses it even though its HMAC verified. In the boot
    // log for the same reason as the two bounds above — an operator diagnosing "every Stripe
    // delivery is being refused" has to be able to read the value in force, and it is also the value
    // that says whether THIS box's clock is the suspect.
    tracing::info!(
        "Stripe webhook signature tolerance: {}s from this host's clock; a correctly-signed delivery \
         further away is answered 503 stripe_signature_timestamp_out_of_tolerance and logged \
         (STRIPE_WEBHOOK_TOLERANCE_SECS, clamped 30..86400, default {})",
        config.stripe_signature_tolerance_secs,
        crate::handlers::checkout_handler::DEFAULT_STRIPE_SIGNATURE_TOLERANCE_SECS
    );
    let provider_key_cache = crate::rate_limit::ProviderKeyCache::new(300); // 5 min TTL

    // Per-tenant ingest ceiling on the research push (kanban t_a210cdb0): a collector floods the
    // ingest door, not the tenant's whole console budget. 10/s sustained with a 30-deep burst is
    // far above any real browser's capture cadence and still stops a runaway extension.
    let research_ingest_limiters = crate::rate_limit::RateLimiters::new(10, 30);
    let research_events = crate::research_events::ResearchEvents::new();

    let state = AppState {
        db: pool.clone(),
        pool: pool.clone(),
        config: config.clone(),
        rate_limiters,
        pre_auth_limiters,
        auth_in_flight,
        provider_key_cache,
        research_ingest_limiters,
        research_events,
    };

    // The background execution worker. Nothing else can advance a `delay`/`wait`
    // step, so without this a run that waits stays pending forever (kanban
    // t_1ff4b916). It only wakes steps whose due time has passed and hands them
    // to the same engine (src/execution.rs) — it is not a second executor.
    execution_worker::spawn(state.clone());

    // Customer-agent worker pool (kanban t_748fe88e, PHASE 2): settles queued agent_work_units —
    // claim → cost-gate → run under the tenant's own BYOK key + memory → result → release. Never
    // fatal, and never touches another tenant's rows (each unit runs in its own tenant_scope).
    crate::agent_worker::spawn(state.clone());

    // Research RECORDS worker (kanban t_a210cdb0): settles the research outbox (so the push's 202
    // is honest — the workflow runs here, not in the request) and runs retention (archive expired
    // gov_contracts, purge archived rows, drop old logs). Never fatal — a janitor must not take
    // the app down.
    crate::research_worker::spawn(state.clone());

    // CoreSwift lead-sync retry worker (kanban t_4b20c221): re-posts captures the hub refused or
    // missed, on a 60 s ticker. Never fatal — a janitor must not take the app down.
    crate::handlers::coreswift_external::spawn_push_retry_worker(state.clone());

    // Outbound delivery worker (fleet contract §4/§5): posts queued integration-target and webhook
    // deliveries on a 30 s tick with the fleet retry ladder. Never fatal — a janitor must not take
    // the app down, and a down destination must never block a request path.
    crate::outbound::spawn_worker(state.clone());

    // Retire harness-tagged workspaces older than the fleet's 14-day residue window (kanban cron
    // 2026-11-09). The signup door already stamps `accounts.probe_harness` from the harness header
    // and the operator lists already hide those rows as "not a customer" — but nothing ever DELETED
    // them, so they accumulated for ever. First tick is immediate, so the deploy retires the
    // backlog; never fatal, a janitor must not take the app down.
    probe_sweep::spawn_probe_sweeper(state.db.clone());

    // Tell the OPERATOR when a customer's first password never reached them (kanban t_177ac7ce).
    // `auth::register` latches `users.password_undelivered` and the console badges the row, but a
    // badge is only read by somebody who opens the Accounts screen — so until this worker existed a
    // customer could sit locked out of the product they had just signed up for with nobody told.
    // First tick is immediate, so a deploy reports the backlog instead of waiting a quarter of an
    // hour. Never fatal: an alerter must not take the app down.
    crate::credential_watch::spawn_credential_watch(state.clone());

    // Tell the OPERATOR when a customer's browser extension has stopped polling and its commands
    // are backing up (engine audit gap 4, 2026-12-11). The bridge is not load-bearing yet, so this
    // watch exists so a stopped browser becomes a pageable event instead of a silent stall. First
    // tick is immediate; never fatal — an alerter must not take the app down.
    crate::extension_bridge_watch::spawn_extension_bridge_watch(state.clone());

    let app = routes::create_router(state.clone())
        .layer(TraceLayer::new_for_http())
        // Default-deny credential boundary (kanban t_061a4e26). Mounted OUTSIDE the routing/nest
        // layers — so it is handed the FULL path (`/api/v1/...`, the form the committed allowlist
        // in `src/auth/route_policy.rs` is written in; axum strips a nest prefix below this layer,
        // which is why `auth_middleware` inside the nest sees the stripped form) — and INSIDE CORS,
        // so a 401 still carries the headers a browser needs to read it.
        //
        // It refuses only a caller that presents no credential at all; tenancy, roles and row scope
        // stay exactly where they were, in `auth::middleware::auth_middleware` and the handlers.
        // MOUNTED WITH `route_layer`, NOT `layer` (cron 2026-11-05). `Router::layer` wraps the
        // FALLBACK as well as the routes, so every path that matched no route answered
        // `401 {"error":"Authentication required"}` — measured live: `GET /api/v1/does-not-exist-xyz`
        // -> 401 here, while IncentiveSwift / ADASwift / MissedCall answer 404 for the same request.
        // A mistyped deep link or a stale console call therefore looked like an EXPIRED SESSION (the
        // console treats a 401 as "sign in again"), and an anonymous route census reads a
        // non-existent path as "present but gated". `route_layer` runs the SAME boundary on exactly
        // the mounted routes — a guarded request still answers 401 before any handler — while an
        // unmounted path falls through to axum's own 404. Same shape as
        // `missedcallrespondr/src/auth/boundary.rs`'s `require_credential`.
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::auth::boundary::require_credential,
        ))
        .layer(CorsLayer::permissive())
        // The OUTERMOST layer: stamp the database scope on the request before anything (including
        // the credential boundary and `auth_middleware`) touches the pool. `db_scope_middleware`
        // sets the SERVICE scope by default and `auth_middleware` narrows a customer request to its
        // tenant — see that function for the full contract.
        .layer(axum::middleware::from_fn(
            crate::auth::middleware::db_scope_middleware,
        ));

    let addr = format!("{}:{}", config.host, config.port);
    tracing::info!("Starting WorkflowSwift API server on {}", addr);

    let listener = match tokio::net::TcpListener::bind(&addr).await {
        Ok(l) => l,
        Err(e) => {
            tracing::error!(%addr, error = %e, "Failed to bind address");
            std::process::exit(1);
        }
    };

    if let Err(e) = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
    {
        tracing::error!("Server error: {}", e);
        std::process::exit(1);
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("failed to install signal handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {
            tracing::info!("Ctrl+C received, starting graceful shutdown");
        }
        _ = terminate => {
            tracing::info!("SIGTERM received, starting graceful shutdown");
        }
    }

    tokio::time::sleep(Duration::from_millis(500)).await;
    tracing::info!("Server shutdown complete");
}

/// The host-side applier (`workflowswift-api apply-site-settings`, driven by
/// /opt/swift/bin/ws-site-apply.sh from cron). It is the ONLY writer of
/// /opt/swift/nginx/www/workflowswift/*.html.
///
/// It prints one machine-readable summary line — `site artifacts: written=N skipped=M` — and one
/// line per file it touched or deliberately left alone, so the cron log and the card's proof can
/// both read what happened without a second probe.
///
/// `--check` renders and reports `state=unchanged|would-write` with both sha256s but writes
/// NOTHING, which is the instrument a reconciliation uses BEFORE the first real apply: the applier
/// is idempotent only once the DB and the served bytes agree, so a row holding stale copy would
/// rewrite the live homepage on the first run (the near-miss caught on ADASwift, card t_1f427190).
/// `--emit DIR` drops the rendered bytes elsewhere for a byte-for-byte diff.
async fn apply_site_settings_mode() {
    use sha2::{Digest, Sha256};

    let args: Vec<String> = std::env::args().collect();
    let check = args.iter().any(|a| a == "--check");
    let emit_dir = args
        .iter()
        .position(|a| a == "--emit")
        .and_then(|i| args.get(i + 1))
        .cloned();

    let url = match std::env::var("DATABASE_URL") {
        Ok(u) => u,
        Err(_) => {
            eprintln!("apply-site-settings: DATABASE_URL is not set");
            std::process::exit(2);
        }
    };

    // The site settings row (`admin_settings.key = 'workflowswift_site'`) is TENANTLESS and the
    // table is RLS-bound (tenant_id = app.tenant_id OR app.service = 'on'). This host-side applier
    // ran OUTSIDE any scope, so every pooled connection was stamped fail-closed (empty tenant,
    // service off), load_settings read NO row and rendered the hardcoded defaults — admin SEO
    // saves committed the row and never reached workflowswift.com (kanban t_e5ee8512). Read it in
    // the SERVICE scope, exactly like the API server's own boot path does (main.rs:220).
    let settings = match db::service_scope(async {
        let db = db::connect(&url, 1, 4).await;
        crate::handlers::site_handler::load_settings(&db).await
    })
    .await
    {
        Ok(s) => s,
        Err(e) => {
            eprintln!(
                "apply-site-settings: cannot read the site settings row: {:?}",
                e
            );
            std::process::exit(1);
        }
    };

    let (targets, skipped) = crate::handlers::site_handler::plan(&settings);

    // --emit: drop the rendered bytes somewhere else so they can be compared byte-for-byte with the
    // served file WITHOUT this process writing anything under SITE_ROOT.
    if let Some(dir) = emit_dir {
        if let Err(e) = std::fs::create_dir_all(&dir) {
            eprintln!(
                "apply-site-settings: cannot create --emit dir {}: {}",
                dir, e
            );
            std::process::exit(1);
        }
        for (path, rendered) in &targets {
            let name = std::path::Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "rendered".to_string());
            let dest = std::path::Path::new(&dir).join(name);
            if let Err(e) = std::fs::write(&dest, rendered.as_bytes()) {
                eprintln!(
                    "apply-site-settings: cannot write {}: {}",
                    dest.display(),
                    e
                );
                std::process::exit(1);
            }
            println!("emit {} -> {}", path, dest.display());
        }
    }

    if check {
        for (path, reason) in &skipped {
            println!("skip {} {}", path, reason);
        }
        for (path, rendered) in &targets {
            let now = std::fs::read_to_string(path).unwrap_or_default();
            let state = if now == *rendered {
                "unchanged"
            } else {
                "would-write"
            };
            println!(
                "check {} state={} sha256={} served_sha256={}",
                path,
                state,
                hex::encode(Sha256::digest(rendered.as_bytes())),
                hex::encode(Sha256::digest(now.as_bytes())),
            );
        }
        println!(
            "site artifacts (check, nothing written): targets={} skipped={}",
            targets.len(),
            skipped.len()
        );
        return;
    }

    let (written, skipped) = crate::handlers::site_handler::apply_to_disk(&settings);
    for path in &written {
        println!("write {} (the rendered bytes differ from the file)", path);
    }
    for (path, reason) in &skipped {
        println!("skip {} {}", path, reason);
    }
    // Exactly one machine-readable line for the cron log.
    println!(
        "site artifacts: written={} skipped={}",
        written.len(),
        skipped.len()
    );
}
