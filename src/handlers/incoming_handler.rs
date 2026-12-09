//! Incoming webhook handler — the single endpoint all Swift tools push to.
//!
//! POST /api/v1/incoming
//!
//! Any internal Swift tool (IncentiveSwift, FunnelSwift, MissedCallRespondr,
//! ADASwift, etc.) pushes its lead data here. WorkflowSwift matches the
//! incoming data to an active workflow (by configured trigger), creates a
//! workflow instance, and steps through each step — dispatching to integration
//! targets using stored API keys, triggering n8n workflows, etc.
//!
//! Users configure everything in WorkflowSwift — this is the hands-off layer.

use axum::{extract::State, http::HeaderMap, Json};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::error::{ApiResult, AppError};
use crate::handlers::coreswift_external::{spawn_capture_push, CapturedLead};
use crate::state::AppState;

/// Payload that any Swift tool sends to WorkflowSwift.
#[derive(Debug, Deserialize)]
pub struct IncomingPayload {
    /// Source tool: "incentiveswift", "funnelswift", "missedcallrespondr", "adaswift", etc.
    pub source: String,
    /// Campaign or workflow slug to match against workflow config.
    pub campaign_slug: Option<String>,
    /// Contact information.
    pub contact: IncomingContact,
    /// Arbitrary data / form answers / metadata from the source.
    pub data: Option<Value>,
    /// Arbitrary form answers, keyed by answer key. When present it must be a JSON object; its
    /// entries are merged OVER `data`'s (also object-only) for the CoreSwift `field:<key>` mapping.
    pub custom_fields: Option<Value>,
    /// Entry ID from the source system (for traceability).
    pub source_entry_id: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct IncomingContact {
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub business_name: Option<String>,
}

/// POST /api/v1/incoming
/// Receives lead data from any Swift tool, matches to an active workflow,
/// creates an instance, and steps through the workflow steps.
pub async fn receive_incoming(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<IncomingPayload>,
) -> ApiResult<Json<Value>> {
    // Internal auth: if server has an internal_sync_key configured,
    // the request MUST provide the matching X-Internal-Key header.
    // If no key is configured on the server, the endpoint is open.
    if !state.config.internal_sync_key.is_empty() {
        let internal_key = headers
            .get("x-internal-key")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if internal_key != state.config.internal_sync_key {
            return Err(AppError::Unauthorized);
        }
    }
    let source = &payload.source;
    let slug = payload.campaign_slug.as_deref().unwrap_or("default");

    tracing::info!(
        "Incoming lead from {} (slug: {}) - {} {} <{}>",
        source,
        slug,
        payload.contact.first_name.as_deref().unwrap_or("?"),
        payload.contact.last_name.as_deref().unwrap_or("?"),
        payload.contact.email.as_deref().unwrap_or("no-email"),
    );

    // Find the first active workflow this source is BOUND to. Three binding mechanisms,
    // in precedence order (rank 0 wins), all of them scoped to a single workflow row:
    //
    //   1. an explicit trigger — `trigger_type = 'incoming'` with the source slug (and, when
    //      the workflow names one, the campaign slug) in `trigger_config`. This is what the
    //      customer console's "Trigger source" field writes (www-app/index.html, WfModal);
    //   2. a step config naming the source (`workflow_steps.config->>'source'` /
    //      `'campaign_slug'`) — the pre-existing arm, unchanged;
    //   3. the legacy naming convention: the workflow's NAME or DESCRIPTION containing the
    //      source slug. Kept so rows bound before the console grew the field keep matching.
    //
    // `trigger_config->>'campaign_slug'` is honoured only when the workflow actually sets one,
    // so a workflow bound to a source without a campaign accepts every push from that source,
    // while one bound to a specific campaign does not answer a different campaign's push.
    let workflow = sqlx::query_as::<_, WorkflowRow>(
        r#"SELECT id, tenant_id, name, description, category
           FROM workflows
           WHERE is_active = true
           AND (
               (
                   trigger_type = 'incoming'
                   AND trigger_config->>'source' = $2
                   AND (
                       COALESCE(trigger_config->>'campaign_slug', '') = ''
                       OR trigger_config->>'campaign_slug' = $3
                   )
               )
               OR id IN (
                   SELECT ws.workflow_id FROM workflow_steps ws
                   WHERE ws.config->>'source' = $2
                      OR ws.config->>'campaign_slug' = $3
               )
               OR name ILIKE $1
               OR description ILIKE $1
           )
           ORDER BY
               CASE
                   WHEN trigger_type = 'incoming' AND trigger_config->>'source' = $2 THEN 0
                   ELSE 1
               END,
               created_at DESC
           LIMIT 1"#,
    )
    .bind(format!("%{}%", source))
    .bind(source)
    .bind(slug)
    .fetch_optional(&state.db)
    .await
    .map_err(|e| AppError::Internal(format!("DB error: {}", e)))?;

    let workflow = match workflow {
        Some(w) => w,
        None => {
            tracing::info!(
                "No active workflow matched for source={}, slug={}",
                source,
                slug
            );
            return Ok(Json(json!({
                "status": "accepted",
                "matched": false,
                "message": format!("No active workflow matches source '{}' / slug '{}'", source, slug),
                "note": format!(
                    "No workflow is bound to this source yet. In WorkflowSwift open Workflows, \
                     create a workflow, set its Trigger source to '{}' and save — pushes from '{}' \
                     then start it. (Putting '{}' in the workflow name also binds it.)",
                    source, source, source
                )
            })));
        }
    };

    // Use the workflow's account
    let aid = workflow.aid;

    // Build the context that gets stored with the instance
    let context = json!({
        "source": source,
        "campaign_slug": slug,
        "contact": {
            "first_name": payload.contact.first_name,
            "last_name": payload.contact.last_name,
            "email": payload.contact.email,
            "phone": payload.contact.phone,
            "business_name": payload.contact.business_name,
        },
        "data": payload.data,
        "source_entry_id": payload.source_entry_id,
        "captured_at": Utc::now().to_rfc3339(),
    });

    // Create a workflow instance. We need a client_id — use a system/placeholder one
    let placeholder_client_id =
        crate::execution::find_or_create_system_client(&state.db, aid, source).await?;
    let instance_id = Uuid::new_v4();

    sqlx::query(
        r#"INSERT INTO workflow_instances (id, workflow_id, client_id, tenant_id, name, status, current_step_order, context)
           VALUES ($1, $2, $3, $4, $5, 'active', 0, $6)"#,
    )
    .bind(instance_id)
    .bind(workflow.id)
    .bind(placeholder_client_id)
    .bind(aid)
    .bind(format!("Incoming: {} from {}", 
        payload.contact.email.as_deref().unwrap_or("lead"), source))
    .bind(&context)
    .execute(&state.db)
    .await
    .map_err(|e| AppError::Internal(format!("Failed to create workflow instance: {}", e)))?;

    // ── INBOUND CORE SWIFT PUSH (fleet standard R2, kanban t_231534ac) ──
    // A real capture just happened: the person is recorded locally as a workflow instance. Deliver
    // it through the SAME gated, queued push every other capture door uses — the account's
    // `coreswift_sync` switch decides (OFF/absent = the capture stays local), a hub 5xx is queued
    // and retried instead of dropped, and neither can fail the run. This door keeps no `leads` row,
    // so there is no row for the outcome to land on (`lead_id: None`).
    {
        // Arbitrary form answers: `data` (when it is a JSON object) overlaid by `custom_fields`
        // (when it is a JSON object), so a `field:<key>` mapping reads the merged answers. A
        // non-object `custom_fields` is refused in words — the caller typed an answer object and
        // something else cannot be mapped. A non-object `data` stays accepted and ignored, exactly
        // as today (it has always been free-form).
        let mut merged: Option<Value> = match payload.data.as_ref() {
            Some(Value::Object(map)) => Some(Value::Object(map.clone())),
            _ => None,
        };
        if let Some(cf) = payload.custom_fields.as_ref() {
            match cf {
                Value::Object(cfmap) => {
                    let m = merged.get_or_insert_with(|| Value::Object(serde_json::Map::new()));
                    if let Value::Object(map) = m {
                        for (k, v) in cfmap {
                            map.insert(k.clone(), v.clone());
                        }
                    }
                }
                _ => {
                    return Err(AppError::BadRequest(
                        "custom_fields must be a JSON object of answers".into(),
                    ));
                }
            }
        }
        let lead = CapturedLead::from_parts(
            payload.contact.first_name.clone(),
            payload.contact.last_name.clone(),
            payload.contact.email.clone(),
            payload.contact.phone.clone(),
            payload.contact.business_name.clone(),
            Some(source.to_string()),
        )
        .with_custom_fields(merged);
        spawn_capture_push(state.clone(), aid, lead, Some(workflow.id), None, None);
    }

    // Execute every step IN THIS PROCESS via the shared engine (src/execution.rs).
    // Same engine the user-facing Run button uses — one implementation, two entrances.
    let ctx = crate::execution::StepContext {
        source: source.to_string(),
        campaign_slug: slug.to_string(),
        contact: json!(payload.contact),
        data: payload.data.clone(),
        source_entry_id: payload.source_entry_id.clone(),
        context: context.clone(),
    };

    let outcome =
        crate::execution::execute_steps(&state, aid, workflow.id, instance_id, &ctx).await?;

    Ok(Json(json!({
        "status": outcome.status,
        "instance_id": instance_id.to_string(),
        "workflow": workflow.name,
        "matched": true,
        "steps_total": outcome.steps.len(),
        "steps": outcome.steps,
    })))
}

// ── Internal helper types ──

#[derive(Debug, sqlx::FromRow)]
struct WorkflowRow {
    id: Uuid,
    #[sqlx(rename = "tenant_id")]
    aid: Uuid,
    name: String,
    description: Option<String>,
    category: Option<String>,
}
