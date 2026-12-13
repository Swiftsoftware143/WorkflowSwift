use axum::{
    extract::{Json, Path, State},
    response::IntoResponse,
    Extension,
};
use serde_json::json;
use sqlx::Row;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::error::{ApiResult, AppError};
use crate::models::instance::*;
use crate::AppState;

pub async fn list_instances(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let instances = sqlx::query_as::<_, WorkflowInstance>(
        "SELECT * FROM workflow_instances WHERE tenant_id = $1 ORDER BY created_at DESC",
    )
    .bind(aid)
    .fetch_all(&state.db)
    .await?;

    Ok(Json(json!({"instances": instances})))
}

pub async fn get_instance(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let instance = sqlx::query_as::<_, WorkflowInstance>(
        "SELECT * FROM workflow_instances WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(aid)
    .fetch_optional(&state.db)
    .await?
    .ok_or(AppError::NotFound(
        "Workflow instance not found".to_string(),
    ))?;

    let steps = sqlx::query_as::<_, WorkflowInstanceStep>(
        "SELECT * FROM workflow_instance_steps WHERE instance_id = $1 ORDER BY sort_order ASC",
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;

    Ok(Json(json!({"instance": instance, "steps": steps})))
}

pub async fn update_instance(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let _existing = sqlx::query_as::<_, WorkflowInstance>(
        "SELECT * FROM workflow_instances WHERE id = $1 AND tenant_id = $2",
    )
    .bind(id)
    .bind(aid)
    .fetch_optional(&state.db)
    .await?
    .ok_or(AppError::NotFound("Instance not found".to_string()))?;

    if let Some(status) = req.get("status").and_then(|v| v.as_str()) {
        sqlx::query("UPDATE workflow_instances SET status = $1, updated_at = NOW() WHERE id = $2")
            .bind(status)
            .bind(id)
            .execute(&state.db)
            .await?;
    }

    Ok(Json(json!({"message": "Instance updated"})))
}

/// Advance a workflow instance to the next step.
/// Optionally dispatches the current step through its bound integration target.
/// POST /api/v1/instances/{id}/callback
/// Called by n8n after workflow execution completes.
/// Updates instance status and stores n8n results.
/// Accepts: { status: "completed"|"failed", result: {...}, error?: string }
///
/// AUTH: this handler sits on the public router and authenticates itself, because
/// the caller it exists for — n8n — has no user JWT. Two credentials are accepted:
///
///   * `X-Internal-Key: <INTERNAL_SYNC_KEY>` — machine callers (n8n's HTTP node,
///     the same header `POST /api/v1/incoming` uses);
///   * `Authorization: Bearer <user JWT>` — the app itself, scoped to the caller's
///     own account (the instance must belong to `claims.aid`).
///
/// Before this, the handler's own comment claimed "no auth required — this is
/// called by n8n internally" while the route was mounted behind the JWT
/// middleware: n8n got a 401 on every callback, so no execution result could ever
/// be written back (kanban t_a6a1b299 item 4).
pub async fn instance_callback(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Path(id): Path<Uuid>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    let internal_key = headers
        .get("x-internal-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    let internal_ok = !state.config.internal_sync_key.is_empty()
        && internal_key == state.config.internal_sync_key;

    if !internal_ok {
        // Not a machine caller — require a user token and tenant scope.
        let token = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(|v| v.strip_prefix("Bearer ").unwrap_or(v))
            .unwrap_or("");
        let claims = crate::auth::middleware::verify_token(token, &state.config.jwt_secret)
            .map_err(|_| AppError::Unauthorized)?;
        // This route is reachable without the middleware, so the boundary's session checks do not
        // run on their own: apply them here (kanban t_80787a0f) or a session revoked by a password
        // change could keep writing instance results through this door.
        crate::auth::middleware::refuse_revoked_session(&state.db, &claims).await?;
        let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

        let owned: bool = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM workflow_instances WHERE id = $1 AND tenant_id = $2)",
        )
        .bind(id)
        .bind(aid)
        .fetch_one(&state.db)
        .await
        .unwrap_or(false);

        if !owned {
            return Err(AppError::NotFound("Instance not found".to_string()));
        }
    }

    let status = req
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("completed");

    let result = req.get("result");
    let error_msg = req.get("error").and_then(|v| v.as_str());

    // Verify instance exists
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM workflow_instances WHERE id = $1)")
            .bind(id)
            .fetch_one(&state.db)
            .await
            .unwrap_or(false);

    if !exists {
        return Err(AppError::NotFound("Instance not found".to_string()));
    }

    // Update instance — store result and error directly on the row
    if let Some(result_val) = result {
        sqlx::query(
            r#"UPDATE workflow_instances SET status = $1, completed_at = NOW(), updated_at = NOW(), result = $2::jsonb WHERE id = $3"#
        )
        .bind(status)
        .bind(result_val)
        .bind(id)
        .execute(&state.db)
        .await?;
    } else {
        sqlx::query(
            r#"UPDATE workflow_instances SET status = $1, completed_at = NOW(), updated_at = NOW() WHERE id = $2"#
        )
        .bind(status)
        .bind(id)
        .execute(&state.db)
        .await?;
    }

    if let Some(err) = error_msg {
        let _ = sqlx::query("UPDATE workflow_instances SET error_text = $1 WHERE id = $2")
            .bind(err)
            .bind(id)
            .execute(&state.db)
            .await;
    }

    if let Some(err) = error_msg {
        tracing::warn!(instance_id = %id, error = %err, "Workflow instance completed with error");
    }

    Ok(Json(json!({
        "received": true,
        "instance_id": id.to_string(),
        "status": status
    })))
}

// NOTE (kanban t_afccb1a8): `POST /api/v1/instances/{id}/advance` and its handler `advance_instance`
// used to live here. The route and the handler were REMOVED, not repaired. Three measured reasons:
//
//   1. The only caller in the shipped product was the tenant shell's Instances row button, and that
//      call was malformed: the shell's `API.post(p, b)` omits the body when `b` is undefined but
//      still sends `Content-Type: application/json`, while this handler's extractor was a REQUIRED
//      `Json` — so every click answered 400 "Failed to parse the request body as JSON: EOF while
//      parsing a value at line 1 column 0" (reproduced in real Chromium against
//      app.workflowswift.com). The control was dead from the day it shipped.
//   2. Even a well-formed body advanced nothing. The handler read `current_step_order` from the
//      REQUEST and wrote that same value straight back, so the served body-less call carried 0 ->
//      no UPDATE; `completed` was absent -> no status change. The gesture was a no-op by
//      construction; it also could not settle a step, because settling needs the step's own id.
//   3. Progress is owned by the engine, not by a client-supplied index: `execution::walk` moves
//      `current_step_order` as it executes and a parked run is settled per step by
//      `decide_instance_step` (POST /instances/{id}/steps/{step_id}/decision) or by the background
//      worker for a due delay. Incrementing a pointer would have skipped a step without running it.
//
// Removing it also closes a write path: any tenant could have written an arbitrary
// `current_step_order` (and `completed: true`) onto its own instance, both of which only the engine
// should ever set. The former fan-out to `workflow_step_integrations` was retired in t_fa169e94;
// this removes the route that hosted it.

/// GET /api/v1/instances/{id}/logs — the run history of one instance.
///
/// `workflow_execution_logs` existed since migration 039 and was never written
/// nor read by anything: the spec asks for "execution logs / full run history"
/// and there was none (kanban t_a6a1b299 item 2). The engine now writes one row
/// per step attempt; this is the surface that reads them back, tenant-scoped.
pub async fn list_instance_logs(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let owned: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM workflow_instances WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(aid)
            .fetch_optional(&state.db)
            .await?;

    if owned.is_none() {
        return Err(AppError::NotFound("Instance not found".to_string()));
    }

    // `instance_step_id` is what the decision endpoint takes (the log row's own
    // `step_id` is the workflow_steps definition, not the instance step), and
    // `due_date`/`instance_step_status` are what the UI needs to show a wait or a
    // gate as actionable instead of a dead end (kanban t_1ff4b916).
    let rows = sqlx::query(
        r#"SELECT l.id, l.step_id, l.step_type, l.step_name, l.sort_order, l.status, l.provider,
                  l.input_data, l.output_data, l.error_message, l.duration_ms, l.started_at, l.completed_at,
                  s.id AS instance_step_id, s.status AS instance_step_status, s.due_date
           FROM workflow_execution_logs l
           LEFT JOIN LATERAL (
               SELECT id, status, due_date
               FROM workflow_instance_steps
               WHERE instance_id = l.instance_id AND sort_order = l.sort_order
               ORDER BY created_at DESC
               LIMIT 1
           ) s ON TRUE
           WHERE l.instance_id = $1
           ORDER BY l.sort_order ASC, l.started_at ASC"#,
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;

    let logs: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            let step_id: Option<Uuid> = r.get("step_id");
            let provider: Option<String> = r.get("provider");
            let input_data: Option<serde_json::Value> = r.get("input_data");
            let output_data: Option<serde_json::Value> = r.get("output_data");
            let error_message: Option<String> = r.get("error_message");
            let duration_ms: Option<i32> = r.get("duration_ms");
            let started_at: Option<chrono::DateTime<chrono::Utc>> = r.get("started_at");
            let completed_at: Option<chrono::DateTime<chrono::Utc>> = r.get("completed_at");
            let instance_step_id: Option<Uuid> = r.get("instance_step_id");
            let instance_step_status: Option<String> = r.get("instance_step_status");
            let due_date: Option<chrono::DateTime<chrono::Utc>> = r.get("due_date");
            json!({
                "id": r.get::<Uuid, _>("id"),
                "step_id": step_id,
                "instance_step_id": instance_step_id,
                "instance_step_status": instance_step_status,
                "due_date": due_date,
                "step_type": r.get::<String, _>("step_type"),
                "step_name": r.get::<String, _>("step_name"),
                "sort_order": r.get::<i32, _>("sort_order"),
                "status": r.get::<String, _>("status"),
                "provider": provider,
                "input_data": input_data,
                "output_data": output_data,
                "error_message": error_message,
                "duration_ms": duration_ms,
                "started_at": started_at,
                "completed_at": completed_at,
            })
        })
        .collect();

    Ok(Json(json!({
        "instance_id": id.to_string(),
        "count": logs.len(),
        "logs": logs,
    })))
}

/// POST /api/v1/instances/{id}/steps/{step_id}/decision
///
/// The explicit advance path for the steps the engine cannot run by itself
/// (kanban t_1ff4b916 item 2). Before this, a `manual`/`approval` gate was a dead
/// end: the run stopped, said `pending`, and nothing could ever move it.
///
///   {"decision": "approve"}  -> the gate is settled as completed and the run
///                               continues with the steps behind it
///   {"decision": "reject"}   -> the gate is settled as failed and the run stops
///
/// Tenant-scoped: the step must belong to an instance of the caller's account;
/// anything else answers 404 (never "exists but forbidden").
///
/// It does NOT bill. The run was charged once at trigger time — settling a step
/// advances the existing instance and never creates a second billed run (item 3).
pub async fn decide_instance_step(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path((id, step_id)): Path<(Uuid, Uuid)>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let actor = format!("user:{}", claims.sub);
    Ok(Json(
        decide_step_as(&state, aid, id, step_id, req, &actor).await?,
    ))
}

/// The ONE decision path, shared by the REST route and the MCP `workflowswift_decide_run_step`
/// tool: the same tenant-scoped step lookup (the step must belong to an instance of the caller's
/// account, anything else answers NotFound), the same vocabulary, the same atomic claim and the
/// same `resume_instance` advance. It does not bill — the run was charged once at trigger time.
pub(crate) async fn decide_step_as(
    state: &AppState,
    aid: Uuid,
    id: Uuid,
    step_id: Uuid,
    req: serde_json::Value,
    actor: &str,
) -> Result<serde_json::Value, AppError> {
    let raw = req
        .get("decision")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    let decision = match raw.as_str() {
        "approve" | "approved" => crate::execution::Decision::Approve,
        "reject" | "rejected" | "deny" | "denied" => crate::execution::Decision::Reject,
        _ => {
            return Err(AppError::Validation(
                "decision must be 'approve' or 'reject'".to_string(),
            ))
        }
    };

    let step = sqlx::query_as::<_, (Uuid, String, String)>(
        r#"SELECT s.id, s.step_type, s.status
           FROM workflow_instance_steps s
           JOIN workflow_instances i ON i.id = s.instance_id
           WHERE s.id = $1 AND s.instance_id = $2 AND i.tenant_id = $3"#,
    )
    .bind(step_id)
    .bind(id)
    .bind(aid)
    .fetch_optional(&state.db)
    .await?;

    let (_, step_type, status) =
        step.ok_or_else(|| AppError::NotFound("Instance step not found".to_string()))?;

    if status != "pending" && status != "in_progress" {
        return Err(AppError::Validation(format!(
            "step is already '{}' — only a waiting step can be decided",
            status
        )));
    }

    match step_type.as_str() {
        "manual" | "approval" | "delay" | "wait" => {}
        other => {
            return Err(AppError::Validation(format!(
                "step type '{}' is not a human gate or a wait — it is settled by the engine",
                other
            )))
        }
    }

    // A wait can be fast-forwarded (that is an approve) but "rejecting" a timer
    // means nothing: refuse it rather than fail a run on a meaningless call.
    if decision == crate::execution::Decision::Reject
        && (step_type == "delay" || step_type == "wait")
    {
        return Err(AppError::Validation(
            "a delay/wait step can only be approved (run now) — reject applies to manual/approval steps"
                .to_string(),
        ));
    }

    // Atomic claim: a concurrent worker or a second click cannot double-settle.
    let claimed = sqlx::query(
        "UPDATE workflow_instance_steps SET status = 'in_progress' WHERE id = $1 AND status IN ('pending', 'in_progress')",
    )
    .bind(step_id)
    .execute(&state.db)
    .await?
    .rows_affected();

    if claimed == 0 {
        return Err(AppError::Validation(
            "step was settled by another caller — reload the run history".to_string(),
        ));
    }

    let advance = crate::execution::AdvanceRequest {
        step_instance_id: step_id,
        decision,
    };

    let outcome = match crate::execution::resume_instance(state, id, Some(advance), actor).await {
        Ok(o) => o,
        Err(e) => {
            // Hand the step back so the caller can retry; do not leave it stranded
            // in 'in_progress' on a transient failure.
            let _ = sqlx::query(
                "UPDATE workflow_instance_steps SET status = 'pending' WHERE id = $1 AND status = 'in_progress'",
            )
            .bind(step_id)
            .execute(&state.db)
            .await;
            return Err(e);
        }
    };

    // The decision settled this step; any OTHER step still waiting is normal
    // progress (its own timer or its own decision) and is reported through
    // `status: "in_progress"` + `pending_steps`, not as a warning.
    let warnings: Vec<String> = Vec::new();

    tracing::info!(
        instance_id = %id, step_id = %step_id, decision = %raw,
        instance_status = %outcome.status, actor = %actor,
        "instance step decided"
    );

    Ok(json!({
        "instance_id": id.to_string(),
        "step_id": step_id.to_string(),
        "decision": raw,
        "status": outcome.status,
        "pending_steps": outcome.pending_steps,
        "failed_steps": outcome.failed_steps,
        "steps": outcome.steps,
        "warnings": warnings,
    }))
}

/// POST /api/v1/n8n/run-outcome
///
/// The MIRROR's own failure report (kanban t_07c33d98, arm (b)).
///
/// A generated `WFS …` graph is triggered by whoever the tenant pointed at its webhook, so the
/// caller is not this app and no tenant token exists on the failure path. n8n's webhook trigger
/// answers `200 {"message":"Workflow was started"}` in `onReceived` mode, and the app wrote
/// nothing — a failed run of a mirrored workflow was visible only inside n8n. The graph now
/// carries an `Error Trigger → Report Failure` arm (`n8n_converter::failure_arm_nodes`); n8n
/// re-runs that same workflow in `mode: "error"` on any failure and this route is what the
/// report node calls, so the failure lands as a row in `workflow_instances` — the list
/// `GET /api/v1/instances` serves and the console's Instances view renders.
///
/// AUTH: machine caller only — `X-Internal-Key: <INTERNAL_SYNC_KEY>`, the same header
/// `POST /api/v1/incoming` and the `internal/*` routes use. Deliberately NOT a JWT: the run was
/// triggered externally, so there is no user token to present. An unset key refuses every
/// caller (fail closed) rather than accepting an empty header.
///
/// Body — n8n's own `workflowErrorData`, forwarded verbatim by the report node:
/// ```json
/// { "execution": { "id": "52", "url": "…",
///                  "error": { "message": "…", "httpCode": "ECONNREFUSED",
///                             "node": { "name": "Deduct Credit" } },
///                  "lastNodeExecuted": "Deduct Credit", "mode": "webhook" },
///   "workflow": { "id": "<n8n workflow id>", "name": "WFS <workflow uuid>" } }
/// ```
///
/// Idempotent per (workflow, n8n execution id): n8n can deliver the same failure twice (a retry,
/// or a re-run of the error arm), and a second delivery must not add a second run row.
pub async fn n8n_run_outcome(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    let presented = headers
        .get("x-internal-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if state.config.internal_sync_key.is_empty() || presented != state.config.internal_sync_key {
        return Err(AppError::Unauthorized);
    }

    // Automation runs (kanban t_1a57e128) report back with a `run_id` — an `automation_runs` id —
    // rather than a mirrored-workflow name. Land it on the automation's run row and stop; the
    // workflow-mirror path below keys off `workflow/name = "WFS <uuid>"` and must never guess.
    if body.get("run_id").is_some() {
        return crate::handlers::automation_handler::land_automation_outcome(&state, &body).await;
    }

    let n8n_workflow_id = body
        .pointer("/workflow/id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let n8n_name = body
        .pointer("/workflow/name")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let execution_id = body
        .pointer("/execution/id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let execution_url = body
        .pointer("/execution/url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let failing_node = body
        .pointer("/execution/error/node/name")
        .and_then(|v| v.as_str())
        .or_else(|| {
            body.pointer("/execution/lastNodeExecuted")
                .and_then(|v| v.as_str())
        })
        .unwrap_or("")
        .to_string();
    let mode = body
        .pointer("/execution/mode")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    // n8n's NodeApiError carries TWO sentences: its own `message` ("Bad request - please check
    // your parameters") and `description`, which is what the failing node's HTTP response body
    // actually said. The tenant needs the second one — measured live: the failing
    // `/credits/deduct` answered `Insufficient credits. Need 2, have 1. Purchase more credits.`
    // into `description` while `message` stayed generic.
    let message = body
        .pointer("/execution/error/description")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            body.pointer("/execution/error/message")
                .and_then(|v| v.as_str())
        })
        .unwrap_or("n8n reported a failed run without a message")
        .to_string();
    let n8n_message = body
        .pointer("/execution/error/message")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let http_code = body
        .pointer("/execution/error/httpCode")
        .map(|v| {
            v.as_str()
                .map(|s| s.to_string())
                .unwrap_or_else(|| v.to_string())
        })
        .unwrap_or_default();

    // The mirror names its copy `WFS <workflow uuid>` (n8n has no natural key for an import),
    // so the uuid in the name is the app's own workflow id. A name that does not parse is a
    // graph the app did not generate in its current shape — record nothing rather than guess.
    let wf_id = n8n_name
        .strip_prefix("WFS ")
        .and_then(|s| Uuid::parse_str(s.trim()).ok())
        .ok_or_else(|| {
            AppError::NotFound(format!(
                "no WorkflowSwift workflow is named by this n8n run ({})",
                n8n_name
            ))
        })?;

    let workflow: Option<(Uuid, String, Uuid)> =
        sqlx::query_as("SELECT id, name, tenant_id FROM workflows WHERE id = $1")
            .bind(wf_id)
            .fetch_optional(&state.db)
            .await?;
    let (workflow_id, workflow_name, aid) = workflow.ok_or_else(|| {
        AppError::NotFound(format!(
            "workflow {} has no row in this app (the n8n mirror outlived its source)",
            wf_id
        ))
    })?;

    // Idempotence: n8n can deliver the same failure more than once.
    if !execution_id.is_empty() {
        let existing: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM workflow_instances WHERE workflow_id = $1 AND n8n_execution_id = $2",
        )
        .bind(workflow_id)
        .bind(&execution_id)
        .fetch_optional(&state.db)
        .await?;
        if let Some(instance_id) = existing {
            return Ok(Json(json!({
                "recorded": false,
                "already_recorded": true,
                "instance_id": instance_id.to_string(),
                "status": "failed"
            })));
        }
    }

    // `client_id` is NOT NULL with an FK to `clients`, and a webhook-triggered run has no
    // client. Reuse the same system-client pattern the in-process path uses
    // (`find_or_create_system_client`) with source "n8n".
    let client_id = crate::execution::find_or_create_system_client(&state.db, aid, "n8n").await?;

    // One transaction: the run row and the log row that explains it either both land or neither.
    let mut tx = state.db.begin().await?;

    let instance_id = Uuid::new_v4();
    let label = if execution_id.is_empty() {
        format!("{} (n8n)", workflow_name)
    } else {
        format!("{} (n8n run {})", workflow_name, execution_id)
    };
    let label: String = label.chars().take(255).collect();
    let error_text = if failing_node.is_empty() {
        message.clone()
    } else {
        format!("{} (node: {})", message, failing_node)
    };
    let detail = trim_workflow_error(&body);
    let context = json!({
        "runner": "n8n",
        "trigger": "external webhook",
        "n8n_workflow_id": n8n_workflow_id,
        "n8n_execution_id": execution_id,
    });

    sqlx::query(
        r#"INSERT INTO workflow_instances
             (id, workflow_id, client_id, tenant_id, name, status, current_step_order,
              started_at, completed_at, result, error_text, n8n_execution_id, context)
           VALUES ($1, $2, $3, $4, $5, 'failed', 0, NOW(), NOW(), $6::jsonb, $7, $8, $9::jsonb)"#,
    )
    .bind(instance_id)
    .bind(workflow_id)
    .bind(client_id)
    .bind(aid)
    .bind(&label)
    .bind(json!({
        "runner": "n8n",
        "outcome": "failed",
        "n8n_workflow_id": n8n_workflow_id,
        "n8n_execution_id": execution_id,
        "n8n_execution_url": execution_url,
        "failing_node": failing_node,
        "mode": mode,
        "http_code": http_code,
        "error": message,
        "n8n_message": n8n_message,
        "reported": detail,
    }))
    .bind(&error_text)
    .bind(&execution_id)
    .bind(&context)
    .execute(&mut *tx)
    .await?;

    // The run row alone would leave the console's own "Logs" modal empty for this run —
    // `GET /api/v1/instances/{id}/logs` reads `workflow_execution_logs` — so the failing node
    // and its reason are recorded as the run's single log row, the same place the in-process
    // engine records every step it walks. Both writes are one transaction: a run row whose
    // explanation is missing is the half-answer this card exists to remove.
    let log_step_name: String = if failing_node.is_empty() {
        "n8n run".to_string()
    } else {
        failing_node.chars().take(255).collect()
    };
    sqlx::query(
        r#"INSERT INTO workflow_execution_logs
             (instance_id, workflow_id, step_type, step_name, sort_order, status,
              error_message, started_at, completed_at)
           VALUES ($1, $2, 'n8n-failure', $3, 0, 'failed', $4, NOW(), NOW())"#,
    )
    .bind(instance_id)
    .bind(workflow_id)
    .bind(&log_step_name)
    .bind(&error_text)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    tracing::warn!(
        aid = %aid, workflow_id = %workflow_id, instance_id = %instance_id,
        n8n_workflow_id = %n8n_workflow_id, n8n_execution_id = %execution_id,
        failing_node = %failing_node, "n8n mirror reported a failed run; instance recorded"
    );

    Ok(Json(json!({
        "recorded": true,
        "instance_id": instance_id.to_string(),
        "workflow_id": workflow_id.to_string(),
        "status": "failed",
        "failing_node": failing_node,
        "error": message,
    })))
}

/// POST /api/v1/n8n/ai-action
///
/// A mirrored workflow's AI Action step calling back into the app (kanban t_9f556c5c).
///
/// The mirror is executed by the n8n container, which holds no LLM provider credential, so the
/// step cannot run there. The converter emits this app callback in its place
/// (`n8n_converter`'s ai-action arm): an externally-triggered copy — or one the tenant activated
/// in its own n8n — runs the SAME step, through the SAME code the in-process engine uses
/// (`crate::execution::ai_action_outcome`), and the node's own output is the provider's reply.
///
/// AUTH: the caller's own bearer, exactly like every other step callback the mirror emits
/// (`credits/balance`, `credits/deduct`, `dashboard/push-widget-data`, `renditions`) —
/// `n8n_converter::harden_callback_nodes` attaches it, plus `onError: stopWorkflow`. So the
/// account is the BEARER's and never a value in the body, and the workflow must belong to it: a
/// graph holder cannot spend another tenant's provider key.
///
/// Body: `{ "workflow_id": "<uuid>", "step_index": N }` — the step's place among the workflow's
/// stored, ordered steps (`crate::execution::load_steps::<StepRow>` order, the same index the
/// engine reports as `step`). The step's own config (prompt, provider, model) is read HERE, so an
/// edited graph cannot make the app run a call the workflow does not hold.
///
/// Status: 200 with the step's own result JSON (`status` is the provider's HTTP status when it
/// answered, or `skipped`/`error`) — except when the call could not be delivered (a transport
/// failure, or a non-2xx from the provider), which answers 424 so n8n stops the run and its
/// failure arm reports it through `POST /api/v1/n8n/run-outcome` instead of the run being
/// recorded as a completion.
///
/// 424 (`Failed Dependency`) and NOT 502 on purpose: this callback reaches the app through the
/// public edge, and Cloudflare replaces an ORIGIN 5xx body with its own error page (measured
/// 2026-10-02: origin answers `502` + the provider's own `Authentication Fails, Your api key:
/// ****-000 is invalid (request_id …)`, while the edge answers `502 The origin web server returned
/// an invalid or incomplete response to Cloudflare`). A 4xx body passes through byte-for-byte, so
/// the provider's own message is what the run's failure row carries — which is the whole point of
/// signalling the failure at all.
pub async fn n8n_ai_action(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<serde_json::Value>,
) -> ApiResult<(axum::http::StatusCode, Json<serde_json::Value>)> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let workflow_id = body
        .get("workflow_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| AppError::Validation("workflow_id must be a workflow uuid".to_string()))?;
    // n8n's keypair body parameters can carry a number or its string form, so accept both: the
    // node is generated by this app (`n8n_converter`), but the value must survive n8n's own
    // expression/body handling unchanged in spirit.
    let step_index = body
        .get("step_index")
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
        })
        .ok_or_else(|| AppError::Validation("step_index is required".to_string()))?
        as usize;

    // The workflow must be the caller's own and live: the account comes from the bearer, never the
    // body.
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM workflows WHERE id = $1 AND tenant_id = $2 AND is_active = true",
    )
    .bind(workflow_id)
    .bind(aid)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("Workflow not found".to_string()))?;

    let steps = crate::execution::load_steps(&state.db, workflow_id).await?;
    let step = steps.get(step_index).ok_or_else(|| {
        AppError::Validation(format!(
            "this workflow has {} step(s); step_index {} is out of range",
            steps.len(),
            step_index
        ))
    })?;
    if !matches!(step.step_type.as_str(), "ai-action" | "ai_action") {
        return Err(AppError::Validation(format!(
            "step {} is '{}', not an AI Action step",
            step_index, step.step_type
        )));
    }

    let config = step.config.clone().unwrap_or_else(|| json!({}));
    let prompt = config.get("prompt").and_then(|v| v.as_str()).unwrap_or("");
    let provider = config
        .get("provider")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let model = config
        .get("model")
        .and_then(|v| v.as_str())
        .filter(|m| !m.trim().is_empty());

    let result =
        crate::execution::ai_action_outcome(&state.db, aid, step_index, prompt, provider, model)
            .await;

    // The step result's own `status` decides the transport status: the provider's numeric HTTP
    // status when it answered, else `skipped`/`error`. Only an undelivered call is a non-2xx here:
    // a `skipped` step did nothing and SAYS so (the engine reports it the same way), while a
    // provider refusal or a transport failure must fail the mirrored run, not complete it.
    let mut result = result;
    let failed = match result.get("status") {
        Some(serde_json::Value::Number(n)) => !(200..300).contains(&n.as_u64().unwrap_or(0)),
        Some(serde_json::Value::String(s)) => s != "skipped",
        _ => true,
    };
    // An undelivered call must NAME its reason in `message`: n8n builds its own error
    // `description` out of the response body, the failure arm forwards that, and the app records
    // it as the run's error — measured on the 424 leg, where a body without `message` made the
    // tenant's run row read "ai-action" (n8n's fallback key) instead of the provider's refusal.
    if failed {
        let why = result
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let why = if why.is_empty() {
            format!(
                "AI Action failed: {} answered HTTP {} — {}",
                result
                    .get("provider")
                    .and_then(|v| v.as_str())
                    .unwrap_or("the provider"),
                result
                    .get("status")
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "?".to_string()),
                result
                    .get("response")
                    .and_then(|v| v.as_str())
                    .unwrap_or("(no response body)")
            )
        } else {
            why
        };
        result["message"] = json!(why);
    }
    let status = match result.get("status") {
        Some(serde_json::Value::Number(n)) => {
            if (200..300).contains(&n.as_u64().unwrap_or(0)) {
                axum::http::StatusCode::OK
            } else {
                axum::http::StatusCode::FAILED_DEPENDENCY
            }
        }
        _ if !failed => axum::http::StatusCode::OK,
        _ => axum::http::StatusCode::FAILED_DEPENDENCY,
    };
    Ok((status, Json(result)))
}

/// n8n's error object carries a `stack` and the failed request's `headers` (including the
/// caller's `authorization`). Neither belongs in the tenant's run row, and the stack is large;
/// keep the message, the code and the failing node.
fn trim_workflow_error(body: &serde_json::Value) -> serde_json::Value {
    let mut v = body.clone();
    if let Some(err) = v
        .pointer_mut("/execution/error")
        .and_then(|e| e.as_object_mut())
    {
        err.remove("stack");
        err.remove("context");
    }
    if let Some(exec) = v.get_mut("execution").and_then(|e| e.as_object_mut()) {
        exec.remove("executionContext");
    }
    v
}

/// One RFC-4180 field: quote it when it carries the delimiter, a quote or a line break, and double
/// any embedded quote. A run is named by whoever started it, so one typed comma in a name must not
/// shift every later column of that row.
fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

/// Query of the run-history export. `format` is optional and only `csv` is served — an unknown
/// value is a 400 that names the valid set rather than a silent JSON body saved as `.csv`.
#[derive(Debug, serde::Deserialize)]
pub struct ExportInstancesQuery {
    pub format: Option<String>,
}

/// `GET /api/v1/instances/export?format=csv` — this account's WHOLE run history as a CSV file.
///
/// The Instances panel lists runs but offers no way to obtain them: `GET /instances` answers JSON
/// and the panel shows one screen of it. A customer asked by an auditor, a client or their own
/// bookkeeper for "every run you did" had nothing to hand over. This is that read — one row per
/// run, newest first, scoped by the caller's OWN `aid` from the token (never a payload id), exactly
/// the ownership rule `list_instances` uses. The workflow NAME is joined in because a reader of the
/// file cannot resolve a uuid; a run whose workflow row is gone still exports, with an empty name.
pub async fn export_instances(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    axum::extract::Query(q): axum::extract::Query<ExportInstancesQuery>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    if let Some(f) = q.format.as_deref() {
        if !f.eq_ignore_ascii_case("csv") {
            return Err(AppError::BadRequest(format!(
                "format '{f}' is not supported — this export serves csv"
            )));
        }
    }

    let rows = sqlx::query_as::<
        _,
        (
            String,
            Option<String>,
            String,
            Option<chrono::DateTime<chrono::Utc>>,
            Option<chrono::DateTime<chrono::Utc>>,
            Option<String>,
        ),
    >(
        "SELECT i.name, w.name, i.status, i.started_at, i.completed_at, i.error_text \
           FROM workflow_instances i \
           LEFT JOIN workflows w ON w.id = i.workflow_id \
          WHERE i.tenant_id = $1 \
          ORDER BY i.created_at DESC",
    )
    .bind(aid)
    .fetch_all(&state.db)
    .await?;

    let mut out = String::with_capacity(rows.len() * 96 + 96);
    out.push_str("Run,Workflow,Status,Started,Completed,Duration (min),Error\n");
    for (name, workflow, status, started, completed, error) in &rows {
        // Only a FINISHED run has a duration. A running one would otherwise print a number that
        // grows every time the file is regenerated, which reads as a measured fact and is not.
        let duration = match (started, completed) {
            (Some(s), Some(c)) => {
                let mins = (*c - *s).num_minutes();
                if mins < 0 {
                    String::new()
                } else {
                    mins.to_string()
                }
            }
            _ => String::new(),
        };
        let row = [
            csv_field(name),
            csv_field(workflow.as_deref().unwrap_or("")),
            csv_field(status),
            csv_field(&started.map(|d| d.to_rfc3339()).unwrap_or_default()),
            csv_field(&completed.map(|d| d.to_rfc3339()).unwrap_or_default()),
            duration,
            csv_field(error.as_deref().unwrap_or("")),
        ];
        out.push_str(&row.join(","));
        out.push('\n');
    }

    let filename = format!(
        "workflowswift-run-history-{}.csv",
        chrono::Utc::now().format("%Y-%m-%d")
    );
    Ok((
        [
            (
                axum::http::header::CONTENT_TYPE,
                "text/csv; charset=utf-8".to_string(),
            ),
            (
                axum::http::header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{filename}\""),
            ),
            (axum::http::header::CACHE_CONTROL, "no-store".to_string()),
        ],
        out,
    ))
}
