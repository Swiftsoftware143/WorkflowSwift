use sqlx::PgPool;

use crate::config::AppConfig;
use crate::rate_limit::{AuthInFlight, ProviderKeyCache, RateLimiters};
use crate::research_events::ResearchEvents;

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    /// The same pool under the name the fleet-canonical `integration_schema`
    /// module addresses it by (`state.pool`). Both fields share one connection
    /// pool; `db` is this app's historical spelling, `pool` is the shared one.
    pub pool: PgPool,
    pub config: AppConfig,
    pub rate_limiters: RateLimiters,
    /// Same machinery, different key and purpose: layered OUTSIDE auth so a credential is
    /// throttled before it is verified (an API key costs an Argon2 check to verify). Keyed
    /// by client identity, never by an account id — there are no claims to key on yet.
    pub pre_auth_limiters: RateLimiters,
    /// Load-shedding bound on the unauthenticated password-auth routes. The semaphore inside
    /// bounds *how much work* a password flood can do; this bounds *how many requests* may be
    /// waiting for that work at once. Keyed by nothing — it counts the process, not a caller.
    pub auth_in_flight: AuthInFlight,
    pub provider_key_cache: ProviderKeyCache,
    /// Per-tenant ingest ceiling on `POST /bridge/research` (kanban t_a210cdb0), SEPARATE from
    /// the global per-account middleware: a collector pushing captured pages must not be able to
    /// starve the tenant's own console reads of their budget. Keyed by account id, like the
    /// global limiter, but with its own (larger-burst) quota.
    pub research_ingest_limiters: RateLimiters,
    /// Per-tenant broadcast for live research arrivals — the push publishes a PII-free summary
    /// and the dashboard's SSE subscription repaints without a reload.
    pub research_events: ResearchEvents,
}

impl AppState {
    /// The state the ROUTE PROOF builds the graph with (kanban t_c69629b9).
    ///
    /// Real config, LAZY pools (sqlx dials nothing until the first acquire, and `create_router`
    /// acquires nothing), and the synthetic install tenant (`Uuid::nil()`) as the only tenant this
    /// state could ever name — a host running a deploy proof has no customer workspace to act as.
    /// Constructing the graph through this state runs no query and opens no listener, which is what
    /// lets `bin/deploy-app.sh` step 0f run the boot proof with `DATABASE_URL` pointed at an
    /// UNREACHABLE endpoint: a graph that panics is refused BEFORE any migration has touched the
    /// live schema, so the previous image can still start (the rollback path this card keeps open).
    pub fn dbfree_for_route_proof(config: &AppConfig) -> Self {
        let pool = crate::db::lazy_pool(&config.database_url, config.db_max_connections);
        Self {
            db: pool.clone(),
            pool,
            config: config.clone(),
            rate_limiters: RateLimiters::new(30, 60),
            pre_auth_limiters: RateLimiters::with_capacity(60, 60, 10_000),
            auth_in_flight: AuthInFlight::new(config.auth_in_flight_cap),
            provider_key_cache: ProviderKeyCache::new(300),
            research_ingest_limiters: RateLimiters::new(10, 30),
            research_events: ResearchEvents::new(),
        }
    }
}
