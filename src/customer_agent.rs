//! Customer-agent runtime (ARCHITECTURE 4.21, kanban t_278dcf7d → t_dc4551ae).
//!
//! WorkflowSwift lets CUSTOMERS build automations. Those automations run on THIS tier, never on
//! the CEO bot, a dev lane, the deploy path or any internal tool. The pieces, and the rule that
//! binds them:
//!
//!   1. **A shipped, read-only, versioned skills library** ([`SKILLS`], a `const` in this binary).
//!      Every account gets the SAME skills, and changing a skill ships a new app that updates every
//!      tenant — touching nothing about their memories (which live in their own table). A skill IS a
//!      product step type: a capability a customer needs is `crate::execution`'s step vocabulary,
//!      not a call out to a platform tool.
//!   2. **Per-account agents + agent-scoped memory** (`agents`, `agent_memory`, migration 167).
//!      An account owns one or more `agents` (each with a `role` and a `status` — `disabled` is the
//!      kill switch). Memory is keyed `(tenant_id, agent_id, key)` under the SAME `tenant_isolation`
//!      RLS policy as every other tenant table: a query without the tenant scope returns nothing, a
//!      query scoped to account A can never see account B's row. A new account's memory is EMPTY.
//!   3. **A claim/lease for concurrent work** (`work_claims`, migration 167). A worker takes a
//!      `unit` for an `expires_at` lease; the UNIQUE(tenant_id, unit) index refuses a second claim,
//!      and expiry releases a dead worker's claim. The worker writes the step's result to
//!      `work_results` and deletes the lease on release.
//!   4. **Cost control** (`agent_limits`, migration 167): a per-account daily token cap and a kill
//!      switch, checked before any run and charged after.
//!
//! ## No bridge to platform agents
//!
//! There is deliberately NO route, queue, MCP tool or key here that lets a tenant workflow invoke
//! our bots, the build lock or the deploy path. The runtime's whole outbound surface is the fixed
//! [`crate::ai_llm::AI_PROVIDERS`] vocabulary; `RunRequest` has no `url`/`endpoint`/`target` field,
//! and `resolve_provider` accepts only a provider NAME from that vocabulary. A workflow that wants a
//! capability uses a step type; a workflow that points a `webhook`/`http-request` step at a
//! loopback/private/metadata address is refused by
//! [`crate::security::webhook_security::gate_step_destination`] before any socket opens.

use axum::{
    extract::{Path, Query, State},
    Extension, Json,
};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::{error::AppError, AppState};

// ── The shipped skills library (read-only, versioned) ───────────────────────────────────────────

/// The version of the whole skills library. Bumped when the catalogue changes; a new binary ships
/// the new library to every tenant at once (requirement 6).
pub const SKILLS_LIBRARY_VERSION: &str = "1";

/// One skill every account's agent holds. `key` names the product step type it maps to — a skill is
/// a capability the customer has, and a capability is a step type (requirement 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Skill {
    pub key: &'static str,
    pub name: &'static str,
    pub version: &'static str,
    pub description: &'static str,
}

/// The library. Read-only by construction (`&'static` const, no DB, no per-tenant copy). Every
/// account sees this exact list; no account's memory is in it.
pub const SKILLS: &[Skill] = &[
    Skill {
        key: "ai-action",
        name: "AI Action",
        version: "1",
        description: "Run one LLM prompt on the account's own provider key (OpenAI, Anthropic, DeepSeek or Gemini).",
    },
    Skill {
        key: "notify",
        name: "Notify",
        version: "1",
        description: "Send a notification through a configured channel (email, SMS, webhook).",
    },
    Skill {
        key: "webhook",
        name: "Webhook",
        version: "1",
        description: "POST data to an external URL — the destination is gated to public addresses only.",
    },
    Skill {
        key: "http-request",
        name: "HTTP request",
        version: "1",
        description: "Make one HTTP call to an external, public-address URL.",
    },
    Skill {
        key: "data-card",
        name: "Data card",
        version: "1",
        description: "Record structured data into the account's own store.",
    },
    Skill {
        key: "delay",
        name: "Delay",
        version: "1",
        description: "Wait a duration before the next step runs.",
    },
    Skill {
        key: "condition",
        name: "Condition",
        version: "1",
        description: "Route a run down a branch based on the data it has seen.",
    },
];

/// The catalogue as the list endpoint answers it (with the library version).
pub fn skills_payload() -> serde_json::Value {
    json!({
        "library_version": SKILLS_LIBRARY_VERSION,
        "skills": SKILLS
            .iter()
            .map(|s| json!({
                "key": s.key,
                "name": s.name,
                "version": s.version,
                "description": s.description,
            }))
            .collect::<Vec<_>>(),
    })
}

/// GET /api/v1/agent/skills — the shipped library. Read-only; no tenant data, no DB.
pub async fn list_skills() -> Result<impl axum::response::IntoResponse, AppError> {
    Ok(Json(skills_payload()))
}

// ── Agents (per account) ─────────────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
pub struct CreateAgentRequest {
    pub name: String,
    pub role: Option<String>,
}

/// GET /api/v1/agent/agents — this account's agents, and ONLY this account's. RLS + explicit
/// `tenant_id = $1` are two independent guards.
pub async fn list_agents(
    State(s): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let aid = tenant_of(&claims)?;
    let rows: Vec<(Uuid, String, String, String)> = sqlx::query_as(
        r#"SELECT id, name, role, status
             FROM agents
            WHERE tenant_id = $1
            ORDER BY created_at"#,
    )
    .bind(aid)
    .fetch_all(&s.db)
    .await?;

    let agents: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|(id, name, role, status)| {
            json!({ "id": id, "name": name, "role": role, "status": status })
        })
        .collect();
    Ok(Json(json!({ "agents": agents, "count": agents.len() })))
}

/// POST /api/v1/agent/agents — create an agent for THIS account. Memory starts EMPTY (requirement 6)
/// and stays empty until this account's agent remembers a fact.
pub async fn create_agent(
    State(s): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<CreateAgentRequest>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let aid = tenant_of(&claims)?;
    let name = req.name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest(
            "An agent needs a non-empty name".into(),
        ));
    }
    let role = req
        .role
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .unwrap_or("worker")
        .to_string();

    let row: (Uuid, String, String, String) = sqlx::query_as(
        r#"INSERT INTO agents (tenant_id, name, role)
           VALUES ($1, $2, $3)
           ON CONFLICT (tenant_id, name) DO UPDATE SET role = EXCLUDED.role, updated_at = NOW()
           RETURNING id, name, role, status"#,
    )
    .bind(aid)
    .bind(name)
    .bind(&role)
    .fetch_one(&s.db)
    .await?;

    Ok(Json(json!({
        "id": row.0, "name": row.1, "role": row.2, "status": row.3,
        "memory_empty": true
    })))
}

// ── Agent-scoped memory store ────────────────────────────────────────────────────────────────────

/// One row of an agent's memory.
#[derive(Debug, Clone, serde::Serialize)]
pub struct MemoryRow {
    pub id: Uuid,
    pub agent_id: Uuid,
    pub key: String,
    pub value: String,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Deserialize)]
pub struct RememberRequest {
    pub agent_id: Uuid,
    pub key: String,
    pub value: String,
}

#[derive(Deserialize)]
pub struct MemoryQuery {
    pub agent_id: Option<Uuid>,
}

/// GET /api/v1/agent/memory — this tenant's memories (optionally one agent's), and ONLY this
/// tenant's. RLS + explicit `tenant_id = $1`; an agent filter is a second tenant-scoped predicate.
pub async fn list_memories(
    State(s): State<AppState>,
    Extension(claims): Extension<Claims>,
    Query(q): Query<MemoryQuery>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let aid = tenant_of(&claims)?;
    let rows: Vec<(Uuid, Uuid, String, String, chrono::DateTime<chrono::Utc>)> = match q.agent_id {
        Some(agent_id) => {
            sqlx::query_as(
                r#"SELECT id, agent_id, key, value, updated_at
                     FROM agent_memory
                    WHERE tenant_id = $1 AND agent_id = $2
                    ORDER BY updated_at DESC"#,
            )
            .bind(aid)
            .bind(agent_id)
            .fetch_all(&s.db)
            .await?
        }
        None => {
            sqlx::query_as(
                r#"SELECT id, agent_id, key, value, updated_at
                     FROM agent_memory
                    WHERE tenant_id = $1
                    ORDER BY updated_at DESC"#,
            )
            .bind(aid)
            .fetch_all(&s.db)
            .await?
        }
    };

    let memories: Vec<MemoryRow> = rows
        .into_iter()
        .map(|(id, agent_id, key, value, updated_at)| MemoryRow {
            id,
            agent_id,
            key,
            value,
            updated_at,
        })
        .collect();
    let count = memories.len();
    Ok(Json(json!({ "memories": memories, "count": count })))
}

/// POST /api/v1/agent/memory — remember a fact for THIS tenant's agent (an upsert by
/// `(tenant_id, agent_id, key)`). The agent must belong to this tenant — a cross-tenant agent_id is
/// refused by the RLS-scoped `EXISTS` guard before the write.
pub async fn remember(
    State(s): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<RememberRequest>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let aid = tenant_of(&claims)?;
    let key = req.key.trim();
    let value = req.value.trim();
    if key.is_empty() {
        return Err(AppError::BadRequest(
            "A memory needs a non-empty key".into(),
        ));
    }
    if value.is_empty() {
        return Err(AppError::BadRequest(
            "A memory needs non-empty value".into(),
        ));
    }

    // The agent must be this tenant's — otherwise a forged agent_id could write into another
    // tenant's memory slot (RLS would still refuse it, but fail closed and loudly instead).
    let owns_agent: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agents WHERE id = $1 AND tenant_id = $2)")
            .bind(req.agent_id)
            .bind(aid)
            .fetch_one(&s.db)
            .await?;
    if !owns_agent {
        return Err(AppError::NotFound("Agent not found".into()));
    }

    sqlx::query(
        r#"INSERT INTO agent_memory (tenant_id, agent_id, key, value)
           VALUES ($1, $2, $3, $4)
           ON CONFLICT (tenant_id, agent_id, key)
           DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()"#,
    )
    .bind(aid)
    .bind(req.agent_id)
    .bind(key)
    .bind(value)
    .execute(&s.db)
    .await?;

    Ok(Json(
        json!({ "status": "remembered", "agent_id": req.agent_id, "key": key }),
    ))
}

/// DELETE /api/v1/agent/memory/{id} — forget one memory. 404 (not a silent success) when the id is
/// absent or belongs to another tenant.
pub async fn forget(
    State(s): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let aid = tenant_of(&claims)?;
    let deleted = sqlx::query("DELETE FROM agent_memory WHERE id = $1 AND tenant_id = $2")
        .bind(id)
        .bind(aid)
        .execute(&s.db)
        .await?;
    if deleted.rows_affected() == 0 {
        return Err(AppError::NotFound("Memory not found".into()));
    }
    Ok(Json(json!({ "status": "forgotten" })))
}

// ── Work claims: the lease that refuses a second claimant ───────────────────────────────────────

/// The default lease TTL for a work claim (seconds). A dead worker's claim expires and is released
/// on the next claim attempt, so a crashed worker cannot hold a unit forever.
pub const DEFAULT_CLAIM_TTL_SECONDS: i64 = 60;

#[derive(Deserialize)]
pub struct ClaimRequest {
    pub agent_id: Uuid,
    pub unit: String,
    pub ttl_seconds: Option<i64>,
}

#[derive(Deserialize)]
pub struct ReleaseRequest {
    pub agent_id: Uuid,
    pub unit: String,
}

/// Claim a `unit` for an agent, atomically, with expiry releasing a dead worker's claim.
///
/// Returns `true` when this caller now holds the unit, `false` when another live claim holds it.
/// The two steps are one transaction:
///   1. delete any claim on this unit whose lease has expired (a dead worker's stale claim);
///   2. insert the new claim; a UNIQUE(tenant_id, unit) violation means a LIVE claim exists, and
///      the `ON CONFLICT DO NOTHING` reports `false` (refused) instead of erroring.
pub async fn claim_unit(
    db: &PgPool,
    tenant_id: Uuid,
    agent_id: Uuid,
    unit: &str,
    ttl_seconds: i64,
) -> Result<bool, AppError> {
    let expires_at = chrono::Utc::now() + chrono::Duration::seconds(ttl_seconds);

    let mut tx = db.begin().await?;
    sqlx::query(
        "DELETE FROM work_claims WHERE tenant_id = $1 AND unit = $2 AND expires_at <= NOW()",
    )
    .bind(tenant_id)
    .bind(unit)
    .execute(&mut *tx)
    .await?;

    let inserted = sqlx::query(
        r#"INSERT INTO work_claims (tenant_id, agent_id, unit, claimed_at, expires_at)
           VALUES ($1, $2, $3, NOW(), $4)
           ON CONFLICT (tenant_id, unit) DO NOTHING"#,
    )
    .bind(tenant_id)
    .bind(agent_id)
    .bind(unit)
    .bind(expires_at)
    .execute(&mut *tx)
    .await?;

    if inserted.rows_affected() == 0 {
        tx.rollback().await?;
        return Ok(false);
    }
    tx.commit().await?;
    Ok(true)
}

/// Release a claim: the worker deletes the lease row once the step is done. Returns `true` when a
/// live claim was held by this agent and released.
pub async fn release_unit(
    db: &PgPool,
    tenant_id: Uuid,
    agent_id: Uuid,
    unit: &str,
) -> Result<bool, AppError> {
    let deleted =
        sqlx::query("DELETE FROM work_claims WHERE tenant_id = $1 AND agent_id = $2 AND unit = $3")
            .bind(tenant_id)
            .bind(agent_id)
            .bind(unit)
            .execute(db)
            .await?;
    Ok(deleted.rows_affected() > 0)
}

/// POST /api/v1/agent/claim — take a lease on a unit. `status: "claimed"` or `status: "refused"`.
pub async fn claim(
    State(s): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<ClaimRequest>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let aid = tenant_of(&claims)?;
    let unit = req.unit.trim();
    if unit.is_empty() {
        return Err(AppError::BadRequest(
            "A claim needs a non-empty unit".into(),
        ));
    }

    let owns_agent: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agents WHERE id = $1 AND tenant_id = $2)")
            .bind(req.agent_id)
            .bind(aid)
            .fetch_one(&s.db)
            .await?;
    if !owns_agent {
        return Err(AppError::NotFound("Agent not found".into()));
    }

    let ttl = req.ttl_seconds.unwrap_or(DEFAULT_CLAIM_TTL_SECONDS);
    let held = claim_unit(&s.db, aid, req.agent_id, unit, ttl).await?;

    if held {
        Ok(Json(
            json!({ "status": "claimed", "unit": unit, "agent_id": req.agent_id, "ttl_seconds": ttl }),
        ))
    } else {
        Ok(Json(
            json!({ "status": "refused", "unit": unit, "reason": "another live claim holds this unit" }),
        ))
    }
}

/// POST /api/v1/agent/release — release a lease. `status: "released"` or `status: "not_found"`.
pub async fn release(
    State(s): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<ReleaseRequest>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let aid = tenant_of(&claims)?;
    let unit = req.unit.trim();
    if unit.is_empty() {
        return Err(AppError::BadRequest(
            "A release needs a non-empty unit".into(),
        ));
    }
    let released = release_unit(&s.db, aid, req.agent_id, unit).await?;
    Ok(Json(json!({
        "status": if released { "released" } else { "not_found" },
        "unit": unit,
    })))
}

// ── Cost control: per-account daily cap + kill switch ───────────────────────────────────────────

/// What the cost gate decided about a prospective run.
pub enum CostGate {
    Allowed,
    KillSwitch,
    CapReached,
}

/// Check the per-account gate before a run: ensure a limits row exists, roll the day's counter
/// forward, then read the kill switch and the daily cap. This runs on the tenant-scoped connection
/// (RLS), so it can only ever read the caller's own `agent_limits` row.
pub async fn cost_gate(db: &PgPool, tenant_id: Uuid) -> Result<CostGate, AppError> {
    sqlx::query(
        "INSERT INTO agent_limits (tenant_id) VALUES ($1) ON CONFLICT (tenant_id) DO NOTHING",
    )
    .bind(tenant_id)
    .execute(db)
    .await?;
    sqlx::query(
        r#"UPDATE agent_limits
              SET tokens_today = 0, usage_date = CURRENT_DATE, updated_at = NOW()
            WHERE tenant_id = $1 AND usage_date < CURRENT_DATE"#,
    )
    .bind(tenant_id)
    .execute(db)
    .await?;

    let (kill_switch, daily_cap, tokens_today): (bool, i32, i32) = sqlx::query_as(
        "SELECT kill_switch, daily_cap, tokens_today FROM agent_limits WHERE tenant_id = $1",
    )
    .bind(tenant_id)
    .fetch_one(db)
    .await?;

    if kill_switch {
        Ok(CostGate::KillSwitch)
    } else if tokens_today >= daily_cap {
        Ok(CostGate::CapReached)
    } else {
        Ok(CostGate::Allowed)
    }
}

/// Charge the account's daily counter after a run.
pub async fn record_usage(db: &PgPool, tenant_id: Uuid, tokens: i64) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE agent_limits SET tokens_today = tokens_today + $2, updated_at = NOW() WHERE tenant_id = $1",
    )
    .bind(tenant_id)
    .bind(tokens)
    .execute(db)
    .await?;
    Ok(())
}

// ── The customer-agent run ──────────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
pub struct RunRequest {
    pub instruction: String,
    /// OPTIONAL: which agent's memory namespace this run recalls. When absent, the account's whole
    /// memory is recalled (still tenant-scoped, never another account's).
    pub agent_id: Option<Uuid>,
    /// OPTIONAL: which BYOK provider to call. When absent, the first provider with a connected key
    /// is used. Always one of the fixed [`crate::ai_llm::AI_PROVIDERS`] — never a URL.
    pub provider: Option<String>,
    /// OPTIONAL: model override; falls back to the provider's pinned default.
    pub model: Option<String>,
}

/// Resolve a named provider against the FIXED vocabulary. `None` for anything else — the outbound
/// destination is always a constant per provider, never a tenant-supplied value.
pub fn resolve_provider(named: &str) -> Option<&'static crate::ai_llm::AiProvider> {
    crate::ai_llm::provider_by_key(named)
}

/// The first provider (in the fixed vocabulary order) with a connected key, or `None` when none is
/// connected. The order is the [`crate::ai_llm::AI_PROVIDERS`] list — deterministic, not tenant data.
async fn first_connected_provider(
    db: &PgPool,
    aid: Uuid,
) -> Result<Option<(&'static crate::ai_llm::AiProvider, String)>, AppError> {
    for provider in crate::ai_llm::AI_PROVIDERS {
        match crate::handlers::provider_keys_handler::get_provider_key(db, aid, provider.key).await
        {
            Ok(Some((api_key, _base_url, _metadata))) if !api_key.is_empty() => {
                return Ok(Some((provider, api_key)));
            }
            Ok(_) => continue,
            Err(e) => return Err(AppError::Database(e)),
        }
    }
    Ok(None)
}

/// The prompt handed to the tenant's provider: the agent's identity, the shipped capabilities, and
/// THIS tenant's memories. Deliberately small and fixed — no platform context, no other tenant's
/// data, and no instruction to reach any internal tool.
fn build_prompt(instruction: &str, memories: &[(String, String)]) -> String {
    let mut skills = String::new();
    for s in SKILLS {
        skills.push_str(&format!("- {}: {}\n", s.name, s.description));
    }
    let mut memory = String::new();
    if memories.is_empty() {
        memory.push_str("(none — this account's memory is empty)\n");
    } else {
        for (k, v) in memories {
            memory.push_str(&format!("- {}: {}\n", k, v));
        }
    }
    format!(
        "You are this account's automation agent. You may only use these capabilities, each a \
         step type in the product:\n{skills}\nYou remember these facts about this account:\n\
         {memory}\nInstruction: {instruction}"
    )
}

/// POST /api/v1/agent/run — the customer agent's synchronous execution path. Validates the
/// instruction, then delegates to [`execute`] (the one shared run the worker also uses).
pub async fn run(
    State(s): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<RunRequest>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let aid = tenant_of(&claims)?;
    let instruction = req.instruction.trim().to_string();
    if instruction.is_empty() {
        return Err(AppError::BadRequest("An instruction is required".into()));
    }
    let outcome = execute(
        &s.db,
        aid,
        &instruction,
        req.agent_id,
        req.provider.as_deref(),
        req.model.as_deref(),
    )
    .await?;
    Ok(Json(outcome))
}

/// The ONE shared customer-agent run, used by the synchronous `/run` handler AND the background
/// worker pool (src/agent_worker.rs) so the two paths cannot drift apart.
///
/// Assembles a prompt from the SHIPPED skills (read-only) + THIS tenant's memories (RLS-scoped),
/// then makes exactly ONE outbound call: the tenant's own BYOK provider. The per-account cost gate
/// (kill switch + daily cap) is checked first and a completed run is charged after. There is no
/// platform credential, no queue, no MCP tool and no deploy path reachable from here.
pub async fn execute(
    db: &PgPool,
    aid: Uuid,
    instruction: &str,
    agent_id: Option<Uuid>,
    provider_named: Option<&str>,
    model_named: Option<&str>,
) -> Result<serde_json::Value, AppError> {
    // Cost gate first: a killed or capped account does no work at all.
    match cost_gate(db, aid).await? {
        CostGate::KillSwitch => {
            return Ok(json!({
                "status": "skipped",
                "answer": null,
                "provider": null,
                "model": null,
                "reason": "this account's agents are switched off",
                "memory_recalled": 0,
                "skills_library_version": SKILLS_LIBRARY_VERSION,
            }));
        }
        CostGate::CapReached => {
            return Ok(json!({
                "status": "skipped",
                "answer": null,
                "provider": null,
                "model": null,
                "reason": "this account's daily agent allowance is used up",
                "memory_recalled": 0,
                "skills_library_version": SKILLS_LIBRARY_VERSION,
            }));
        }
        CostGate::Allowed => {}
    }

    // This tenant's memories — the ONLY data the agent may recall. RLS + explicit tenant_id
    // (and an optional agent filter, still within this tenant).
    let memories: Vec<(String, String)> = match agent_id {
        Some(agent_id) => {
            sqlx::query_as(
                "SELECT key, value FROM agent_memory WHERE tenant_id = $1 AND agent_id = $2",
            )
            .bind(aid)
            .bind(agent_id)
            .fetch_all(db)
            .await?
        }
        None => {
            sqlx::query_as("SELECT key, value FROM agent_memory WHERE tenant_id = $1")
                .bind(aid)
                .fetch_all(db)
                .await?
        }
    };

    // Resolve the provider: a named one must be in the vocabulary; otherwise the first connected.
    let (provider, api_key) = match provider_named {
        Some(named) => {
            let Some(provider) = resolve_provider(named) else {
                return Ok(json!({
                    "status": "skipped",
                    "answer": null,
                    "provider": named,
                    "model": null,
                    "reason": format!(
                        "'{}' is not an LLM provider this app calls. Valid providers: {}.",
                        named,
                        crate::ai_llm::provider_key_list()
                    ),
                    "memory_recalled": memories.len(),
                    "skills_library_version": SKILLS_LIBRARY_VERSION,
                }));
            };
            let stored =
                crate::handlers::provider_keys_handler::get_provider_key(db, aid, provider.key)
                    .await?;
            match stored {
                Some((api_key, _base_url, _metadata)) if !api_key.is_empty() => (provider, api_key),
                _ => {
                    return Ok(json!({
                        "status": "skipped",
                        "answer": null,
                        "provider": provider.key,
                        "model": null,
                        "reason": format!(
                            "no '{}' key is connected for this account — this agent runs on your \
                             own provider key (0 credits). Add one under Provider Keys, then re-run.",
                            provider.key
                        ),
                        "memory_recalled": memories.len(),
                        "skills_library_version": SKILLS_LIBRARY_VERSION,
                    }));
                }
            }
        }
        None => match first_connected_provider(db, aid).await? {
            Some((provider, api_key)) => (provider, api_key),
            None => {
                return Ok(json!({
                    "status": "skipped",
                    "answer": null,
                    "provider": null,
                    "model": null,
                    "reason": format!(
                        "no provider key is connected for this account — this agent runs on your \
                         own provider key (0 credits). Add one under Provider Keys ({}), then re-run.",
                        crate::ai_llm::provider_key_list()
                    ),
                    "memory_recalled": memories.len(),
                    "skills_library_version": SKILLS_LIBRARY_VERSION,
                }));
            }
        },
    };

    let model = model_named
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or(provider.default_model);

    let prompt = build_prompt(instruction, &memories);

    let call = crate::ai_llm::generate(provider, model, &api_key, &prompt).await;

    match call {
        Ok((status, body)) => {
            let answer = if (200..300).contains(&status) {
                crate::ai_llm::extract_content(provider, &body)
            } else {
                None
            };
            // A completed run charges the account's daily counter a nominal amount.
            record_usage(db, aid, 1).await?;
            match answer {
                Some(text) => Ok(json!({
                    "status": "completed",
                    "answer": text,
                    "provider": provider.key,
                    "model": model,
                    "reason": null,
                    "memory_recalled": memories.len(),
                    "skills_library_version": SKILLS_LIBRARY_VERSION,
                })),
                None => Ok(json!({
                    "status": "error",
                    "answer": null,
                    "provider": provider.key,
                    "model": model,
                    "reason": format!(
                        "{} answered HTTP {} without a message, so the agent produced nothing",
                        provider.label, status
                    ),
                    "memory_recalled": memories.len(),
                    "skills_library_version": SKILLS_LIBRARY_VERSION,
                })),
            }
        }
        Err(e) => Ok(json!({
            "status": "error",
            "answer": null,
            "provider": provider.key,
            "model": model,
            "reason": e,
            "memory_recalled": memories.len(),
            "skills_library_version": SKILLS_LIBRARY_VERSION,
        })),
    }
}

/// POST /api/v1/agent/work — enqueue one instruction for the background worker pool. INTERNAL:
/// this is the automation tier's door (no human screen); the row lands in `agent_work_units`
/// (migration 168) as 'pending' and `src/agent_worker.rs` claims, runs and settles it on its next
/// tick. The instruction itself is never executed here.
#[derive(Deserialize)]
pub struct EnqueueRequest {
    pub agent_id: Uuid,
    pub instruction: String,
}

pub async fn enqueue(
    State(s): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<EnqueueRequest>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let aid = tenant_of(&claims)?;
    let instruction = req.instruction.trim();
    if instruction.is_empty() {
        return Err(AppError::BadRequest("An instruction is required".into()));
    }
    let owns_agent: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agents WHERE id = $1 AND tenant_id = $2)")
            .bind(req.agent_id)
            .bind(aid)
            .fetch_one(&s.db)
            .await?;
    if !owns_agent {
        return Err(AppError::NotFound("Agent not found".into()));
    }
    let row: (Uuid, String) = sqlx::query_as(
        r#"INSERT INTO agent_work_units (tenant_id, agent_id, instruction)
           VALUES ($1, $2, $3)
           RETURNING id, status"#,
    )
    .bind(aid)
    .bind(req.agent_id)
    .bind(instruction)
    .fetch_one(&s.db)
    .await?;

    Ok(Json(
        json!({ "id": row.0, "status": "queued", "queue_status": row.1 }),
    ))
}

fn tenant_of(claims: &Claims) -> Result<Uuid, AppError> {
    Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Requirement 6: the library is fixed, versioned and non-empty, and every skill names a REAL
    /// product step type (requirement 4 — a capability a customer needs is a step type, never a
    /// platform tool).
    #[test]
    fn skills_are_fixed_versioned_and_are_product_step_types() {
        assert!(!SKILLS.is_empty(), "the library ships at least one skill");
        assert!(!SKILLS_LIBRARY_VERSION.is_empty());
        let mut seen = std::collections::HashSet::new();
        for s in SKILLS {
            assert!(!s.key.is_empty());
            assert!(!s.name.is_empty());
            assert!(!s.version.is_empty());
            assert!(!s.description.is_empty());
            assert!(
                seen.insert(s.key),
                "skill key '{}' is duplicated in the library",
                s.key
            );
            assert!(
                crate::execution::is_executable_step_type(s.key),
                "skill '{}' must map to an executable step type, not a platform tool",
                s.key
            );
        }
    }

    /// Requirement 4: the run request carries NO destination. A crafted payload with a `url` field
    /// cannot inject one — serde ignores the unknown field, and the struct has no such field.
    #[test]
    fn run_request_carries_no_destination() {
        let req: RunRequest = serde_json::from_str(
            r#"{"instruction":"hi","url":"http://127.0.0.1:8085/platform","provider":"deepseek"}"#,
        )
        .expect("a crafted payload with a url field still deserialises");
        assert_eq!(req.instruction, "hi");
        assert_eq!(req.provider.as_deref(), Some("deepseek"));
        assert_eq!(req.model, None);
        assert_eq!(req.agent_id, None);
        // The only outbound is the provider vocabulary; there is no url/endpoint/target to read.
    }

    /// Requirement 4: the outbound destination is always a provider from the FIXED vocabulary.
    #[test]
    fn provider_resolution_is_the_fixed_vocabulary_only() {
        assert!(resolve_provider("deepseek").is_some());
        assert!(resolve_provider("openai").is_some());
        assert!(resolve_provider("mystery").is_none());
        assert!(resolve_provider("").is_none());
        assert!(resolve_provider("http://127.0.0.1").is_none());
        assert!(resolve_provider("build-lock").is_none());
        assert!(resolve_provider("deploy").is_none());
    }

    /// The prompt names this tenant's memories and the shipped skills, and states an empty memory
    /// as empty rather than inventing a fact.
    #[test]
    fn the_prompt_includes_skills_and_this_tenants_memories_only() {
        let empty = build_prompt("do the thing", &[]);
        assert!(empty.contains("do the thing"));
        assert!(empty.contains("this account's memory is empty"));
        assert!(!empty.contains("remembered from another account"));

        let with_mem = build_prompt(
            "do the thing",
            &[("favourite_colour".to_string(), "blue".to_string())],
        );
        assert!(with_mem.contains("favourite_colour: blue"));
        assert!(!with_mem.contains("this account's memory is empty"));
    }

    /// Requirement 1: memory is keyed by agent — a memory request names an agent id, and a run can
    /// be scoped to one agent's namespace.
    #[test]
    fn memory_request_names_an_agent() {
        let agent_id = Uuid::new_v4();
        let payload = serde_json::json!({
            "agent_id": agent_id.to_string(),
            "key": "colour",
            "value": "red",
        })
        .to_string();
        let req: RememberRequest =
            serde_json::from_str(&payload).expect("a memory request carries an agent id");
        assert_eq!(req.key, "colour");
        assert_eq!(req.value, "red");
        assert_eq!(req.agent_id, agent_id);
    }
}
