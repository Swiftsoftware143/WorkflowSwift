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
