//! Customer-agent runtime (ARCHITECTURE 4.21, kanban t_278dcf7d).
//!
//! WorkflowSwift will let CUSTOMERS build automations. Those automations run on THIS tier, never
//! on the CEO bot, a dev lane, the deploy path or any internal tool. Three pieces, and the rule
//! that binds them:
//!
//!   1. **A shipped, read-only, versioned skills library** ([`SKILLS`], a `const` in this binary).
//!      Every account gets the SAME skills, and changing a skill ships a new app that updates every
//!      tenant — touching nothing about their memories (which live in their own table). A skill IS a
//!      product step type: a capability a customer needs is `crate::execution`'s step vocabulary,
//!      not a call out to a platform tool.
//!   2. **A tenant-scoped memory store** (`customer_agent_memories`, migration 166). Keyed by
//!      `tenant_id`, under the SAME `tenant_isolation` RLS policy as `clients` (the contacts table):
//!      a query without the tenant scope returns nothing. A new account's memory is EMPTY — there is
//!      no seed and nothing is carried over from another account.
//!   3. **The run** ([`run`]) — the one execution path. It reads the shipped skills, reads THIS
//!      tenant's memories, and makes exactly ONE outbound call: the tenant's OWN BYOK provider key
//!      through [`crate::ai_llm::generate`]. The destination is a CONSTANT per provider (the same
//!      four the `ai-action` step serves), never a value a tenant supplies, so this tier adds no
//!      SSRF surface and no path to our platform.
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
    extract::{Path, State},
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

// ── Tenant-scoped memory store ──────────────────────────────────────────────────────────────────

/// One row of a tenant's agent memory.
#[derive(Debug, Clone, serde::Serialize)]
pub struct MemoryRow {
    pub id: Uuid,
    pub key: String,
    pub content: String,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Deserialize)]
pub struct RememberRequest {
    pub key: String,
    pub content: String,
}

/// GET /api/v1/agent/skills — the shipped library. Read-only; no tenant data, no DB.
pub async fn list_skills() -> Result<impl axum::response::IntoResponse, AppError> {
    Ok(Json(skills_payload()))
}

/// GET /api/v1/agent/memory — this tenant's memories, and ONLY this tenant's. The handler binds
/// `tenant_id = $1` explicitly AND the connection is already in the tenant scope (auth middleware),
/// so RLS is the second of two independent guards.
pub async fn list_memories(
    State(s): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let aid = tenant_of(&claims)?;
    let rows = sqlx::query_as::<_, (Uuid, String, String, chrono::DateTime<chrono::Utc>)>(
        r#"SELECT id, key, content, updated_at
             FROM customer_agent_memories
            WHERE tenant_id = $1
            ORDER BY updated_at DESC"#,
    )
    .bind(aid)
    .fetch_all(&s.db)
    .await?;

    let memories: Vec<MemoryRow> = rows
        .into_iter()
        .map(|(id, key, content, updated_at)| MemoryRow {
            id,
            key,
            content,
            updated_at,
        })
        .collect();
    let count = memories.len();
    Ok(Json(json!({ "memories": memories, "count": count })))
}

/// POST /api/v1/agent/memory — remember a fact for THIS tenant (an upsert by `key`).
pub async fn remember(
    State(s): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<RememberRequest>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let aid = tenant_of(&claims)?;
    let key = req.key.trim();
    let content = req.content.trim();
    if key.is_empty() {
        return Err(AppError::BadRequest(
            "A memory needs a non-empty key".into(),
        ));
    }
    if content.is_empty() {
        return Err(AppError::BadRequest(
            "A memory needs non-empty content".into(),
        ));
    }

    sqlx::query(
        r#"INSERT INTO customer_agent_memories (tenant_id, key, content)
           VALUES ($1, $2, $3)
           ON CONFLICT (tenant_id, key)
           DO UPDATE SET content = EXCLUDED.content, updated_at = NOW()"#,
    )
    .bind(aid)
    .bind(key)
    .bind(content)
    .execute(&s.db)
    .await?;

    Ok(Json(json!({ "status": "remembered", "key": key })))
}

/// DELETE /api/v1/agent/memory/{id} — forget one memory. 404 (not a silent success) when the id is
/// absent or belongs to another tenant.
pub async fn forget(
    State(s): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> Result<impl axum::response::IntoResponse, AppError> {
    let aid = tenant_of(&claims)?;
    let deleted =
        sqlx::query("DELETE FROM customer_agent_memories WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(aid)
            .execute(&s.db)
            .await?;
    if deleted.rows_affected() == 0 {
        return Err(AppError::NotFound("Memory not found".into()));
    }
    Ok(Json(json!({ "status": "forgotten" })))
}

// ── The customer-agent run ──────────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
pub struct RunRequest {
    pub instruction: String,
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

/// POST /api/v1/agent/run — the customer agent's one execution path.
///
/// Assembles a prompt from the SHIPPED skills (read-only) + THIS tenant's memories (RLS-scoped),
/// then makes exactly ONE outbound call: the tenant's own BYOK provider. There is no platform
/// credential, no queue, no MCP tool and no deploy path reachable from here.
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

    // This tenant's memories — the ONLY data the agent may recall. RLS + explicit tenant_id.
    let memories: Vec<(String, String)> =
        sqlx::query_as("SELECT key, content FROM customer_agent_memories WHERE tenant_id = $1")
            .bind(aid)
            .fetch_all(&s.db)
            .await?;

    // Resolve the provider: a named one must be in the vocabulary; otherwise the first connected.
    let (provider, api_key) = match req.provider.as_deref() {
        Some(named) => {
            let Some(provider) = resolve_provider(named) else {
                return Ok(Json(json!({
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
                })));
            };
            let stored =
                crate::handlers::provider_keys_handler::get_provider_key(&s.db, aid, provider.key)
                    .await?;
            match stored {
                Some((api_key, _base_url, _metadata)) if !api_key.is_empty() => (provider, api_key),
                _ => {
                    return Ok(Json(json!({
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
                    })));
                }
            }
        }
        None => match first_connected_provider(&s.db, aid).await? {
            Some((provider, api_key)) => (provider, api_key),
            None => {
                return Ok(Json(json!({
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
                })));
            }
        },
    };

    let model = req
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or(provider.default_model);

    // The prompt: shipped skills + this tenant's memories + the instruction. Nothing else.
    let prompt = build_prompt(&instruction, &memories);

    let call = crate::ai_llm::generate(provider, model, &api_key, &prompt).await;

    match call {
        Ok((status, body)) => {
            let answer = if (200..300).contains(&status) {
                crate::ai_llm::extract_content(provider, &body)
            } else {
                None
            };
            match answer {
                Some(text) => Ok(Json(json!({
                    "status": "completed",
                    "answer": text,
                    "provider": provider.key,
                    "model": model,
                    "reason": null,
                    "memory_recalled": memories.len(),
                    "skills_library_version": SKILLS_LIBRARY_VERSION,
                }))),
                None => Ok(Json(json!({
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
                }))),
            }
        }
        Err(e) => Ok(Json(json!({
            "status": "error",
            "answer": null,
            "provider": provider.key,
            "model": model,
            "reason": e,
            "memory_recalled": memories.len(),
            "skills_library_version": SKILLS_LIBRARY_VERSION,
        }))),
    }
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
}
