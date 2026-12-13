use std::str::FromStr;

use axum::{
    extract::{Json, Path, State},
    http::StatusCode,
    response::IntoResponse,
    Extension,
};
use serde_json::json;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::error::{ApiResult, AppError};
use crate::features;
use crate::models::automation::*;
use crate::AppState;

/// The roles that may act as the account OWNER — the person who set the workspace up and can
/// start/stop the operator agents. A plain `user` (team member), `agency_admin` or `api_key` is
/// NOT the owner and is refused 403 from `POST /automations/{id}/run` (kanban t_1a57e128).
fn is_account_owner(claims: &Claims) -> bool {
    claims.perm_is_super_admin.unwrap_or(false)
        || matches!(
            claims.role.as_str(),
            "super_admin" | "company_admin" | "admin"
        )
}

pub async fn list_automations(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let automations = sqlx::query_as::<_, Automation>(
        "SELECT * FROM automations WHERE tenant_id = $1 ORDER BY name ASC",
    )
    .bind(aid)
    .fetch_all(&state.db)
    .await?;

    // last run + 24h counts for every automation of this account, in two queries (never one per
    // automation). Both carry the tenant predicate the isolation gate audits for.
    let last_runs: Vec<(
        Uuid,
        String,
        Option<String>,
        Option<String>,
        Option<chrono::DateTime<chrono::Utc>>,
        Option<chrono::DateTime<chrono::Utc>>,
    )> = sqlx::query_as(
        r#"SELECT DISTINCT ON (automation_id)
                   automation_id, status, result, error, started_at, completed_at
               FROM automation_runs
               WHERE tenant_id = $1
               ORDER BY automation_id, COALESCE(started_at, created_at) DESC"#,
    )
    .bind(aid)
    .fetch_all(&state.db)
    .await?;

    let counts: Vec<(Uuid, i64, i64, i64, i64)> = sqlx::query_as(
        r#"SELECT automation_id,
                  COUNT(*) FILTER (WHERE COALESCE(started_at, created_at) >= NOW() - INTERVAL '24 hours') AS runs_24h,
                  COUNT(*) FILTER (WHERE COALESCE(started_at, created_at) >= NOW() - INTERVAL '24 hours' AND status = 'success') AS success_24h,
                  COUNT(*) FILTER (WHERE COALESCE(started_at, created_at) >= NOW() - INTERVAL '24 hours' AND status = 'failed') AS failed_24h,
                  COUNT(*) FILTER (WHERE status = 'running') AS running
           FROM automation_runs
           WHERE tenant_id = $1
           GROUP BY automation_id"#,
    )
    .bind(aid)
    .fetch_all(&state.db)
    .await?;

    let last_by_auto: std::collections::HashMap<Uuid, _> =
        last_runs.into_iter().map(|r| (r.0, r)).collect();
    let count_by_auto: std::collections::HashMap<Uuid, _> =
        counts.into_iter().map(|c| (c.0, c)).collect();

    let mut out = Vec::with_capacity(automations.len());
    for a in automations {
        let mut v = serde_json::to_value(&a).unwrap_or(json!({}));
        // Human-facing schedule label + the raw cron, and the computed next run in the tenant's tz.
        let next_run = compute_next_run(&a.trigger_config);
        v["next_run"] = next_run.clone().into();
        v["schedule"] = a
            .trigger_config
            .as_ref()
            .and_then(|c| c.get("schedule_label").and_then(|s| s.as_str()))
            .unwrap_or("")
            .into();

        let last_run = last_by_auto.get(&a.id).cloned().map(
            |(_, status, result, error, started, completed)| {
                let duration_ms = completed
                    .zip(started)
                    .map(|(c, s)| (c - s).num_milliseconds());
                json!({
                    "at": started.map(|s| s.to_rfc3339()),
                    "status": status,
                    "result": result,
                    "error": error,
                    "duration_ms": duration_ms,
                })
            },
        );
        v["last_run"] = last_run.into();

        let runs = count_by_auto
            .get(&a.id)
            .copied()
            .map(|(_, r24, s24, f24, running)| {
                json!({ "last_24h": r24, "success": s24, "failed": f24, "running": running })
            })
            .unwrap_or_else(|| json!({ "last_24h": 0, "success": 0, "failed": 0, "running": 0 }));
        v["runs"] = runs;

        out.push(v);
    }

    Ok(Json(json!({ "automations": out })))
}

/// The next fire time of an automation's cron, in the timezone stored alongside it
/// (`trigger_config.timezone`). `None` when the cron is missing or unparseable — a malformed seed
/// must show "no schedule", never panic the list.
fn compute_next_run(cfg: &Option<serde_json::Value>) -> Option<String> {
    let cron_expr = cfg.as_ref()?.get("cron")?.as_str()?;
    let tz_name = cfg
        .as_ref()?
        .get("timezone")
        .and_then(|v| v.as_str())
        .unwrap_or("America/New_York");
    let tz: chrono_tz::Tz = tz_name.parse().ok()?;
    // Two normalisations before the `cron` crate can parse the stored expression:
    //   * the crate parses a SECONDS-leading 6/7-field form (sec min hour dom mon dow [year]); the
    //     stored cron is the standard 5-field form, so prepend the seconds.
    //   * the crate numbers days-of-week 1=Sunday..7=Saturday, while the stored (n8n-standard) form
    //     is 0/7=Sunday, 1=Monday..6=Saturday, so shift the day-of-week field.
    let schedule = cron::Schedule::from_str(&crate_cron_expr(cron_expr)).ok()?;
    let next = schedule.upcoming(tz).next()?;
    Some(next.to_rfc3339())
}

/// Convert a standard 5-field cron (min hour dom mon dow, 0/7=Sunday) into the form the `cron`
/// crate parses: a seconds-leading 6-field expression with days-of-week 1=Sunday..7=Saturday.
fn crate_cron_expr(cron_expr: &str) -> String {
    let parts: Vec<&str> = cron_expr.split_whitespace().collect();
    if parts.len() < 5 {
        return format!("0 {cron_expr}");
    }
    let dow = shift_dow_field(parts[4]);
    let mut out = String::from("0 ");
    for (i, f) in parts.iter().enumerate() {
        if i == 4 {
            out.push_str(&dow);
        } else {
            out.push_str(f);
        }
        if i < 4 {
            out.push(' ');
        }
    }
    out
}

/// Shift one day-of-week field from the n8n-standard convention (0/7=Sunday, 1=Monday..6=Saturday)
/// to the `cron` crate's (1=Sunday, 2=Monday..7=Saturday): each number `n` becomes `n % 7 + 1`.
/// Handles `*`, single numbers, ranges and comma lists; a step (`/n`) is carried through unchanged.
fn shift_dow_field(field: &str) -> String {
    field
        .split(',')
        .map(|part| {
            let part = part.trim();
            if part == "*" {
                return "*".to_string();
            }
            let (base, step) = match part.split_once('/') {
                Some((b, s)) => (b, Some(s)),
                None => (part, None),
            };
            let shifted = match base.split_once('-') {
                Some((a, b)) => {
                    let a = a.parse::<u32>().map(|n| n % 7 + 1).unwrap_or(1);
                    let b = b.parse::<u32>().map(|n| n % 7 + 1).unwrap_or(7);
                    format!("{a}-{b}")
                }
                None => base
                    .parse::<u32>()
                    .map(|n| (n % 7 + 1).to_string())
                    .unwrap_or_else(|_| base.to_string()),
            };
            match step {
                Some(s) => format!("{shifted}/{s}"),
                None => shifted,
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

pub async fn create_automation(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    features::enforce_feature_limit(&state.db, aid, "max_automations", "Automations").await?;

    let name = req
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let description = req
        .get("description")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let trigger_type = req
        .get("trigger_type")
        .and_then(|v| v.as_str())
        .unwrap_or("manual")
        .to_string();
    let trigger_config = req.get("trigger_config").cloned();
    let action_type = req
        .get("action_type")
        .and_then(|v| v.as_str())
        .unwrap_or("webhook")
        .to_string();
    let action_config = req.get("action_config").cloned();

    if name.is_empty() {
        return Err(AppError::Validation(
            "Automation name is required".to_string(),
        ));
    }

    let automation = sqlx::query_as::<_, Automation>(
        r#"INSERT INTO automations (id, tenant_id, name, description, trigger_type, trigger_config, action_type, action_config)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
           RETURNING *"#,
    )
    .bind(Uuid::new_v4())
    .bind(aid)
    .bind(&name)
    .bind(&description)
    .bind(&trigger_type)
    .bind(&trigger_config)
    .bind(&action_type)
    .bind(&action_config)
    .fetch_one(&state.db)
    .await?;

    Ok((StatusCode::CREATED, Json(json!({"automation": automation}))))
}

/// `POST /api/v1/automations/{id}/run` — "Start now".
///
/// The OWNER gate lives here (the REST door), where the caller's role is in the claims; the MCP
/// `workflowswift_run_automation` tool has its own role-filtered door and so reaches
/// [`run_automation_as`] directly. A non-owner (a `user`/`agency_admin`/`api_key`) is refused 403.
pub async fn run_automation(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
    Json(req): Json<serde_json::Value>,
) -> ApiResult<impl IntoResponse> {
    if !is_account_owner(&claims) {
        return Err(AppError::Forbidden(
            "Only the account owner can start an automation".to_string(),
        ));
    }
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    Ok(Json(run_automation_as(&state, aid, id, req).await?))
}

/// The ONE automation-run path, shared by the REST route and the MCP `workflowswift_run_automation`
/// tool. The automation is looked up in the caller's OWN account (`id = $1 AND tenant_id = $2`), so a
/// foreign id answers NotFound and can never trigger another tenant's automation — before this the
/// route read `WHERE id = $1` with the caller's `aid` parsed and then unused, so any authenticated
/// key could run any account's automation (a foreign-row leak).
///
/// The run row is written FIRST (`running`, `started_at` now) and the answer returned immediately;
/// the configured n8n webhook is fired in a background task so the request never blocks on the
/// run's outcome. The fire task records the n8n execution id on acceptance, or the run row's
/// `error` when n8n is off/unregistered — never a silent 200 (kanban t_1a57e128).
pub(crate) async fn run_automation_as(
    state: &AppState,
    aid: Uuid,
    id: Uuid,
    trigger_data: serde_json::Value,
) -> Result<serde_json::Value, AppError> {
    let owned: Option<(Uuid, bool, String, String, Option<serde_json::Value>)> = sqlx::query_as(
        r#"SELECT id, is_active, name, action_type, action_config
           FROM automations WHERE id = $1 AND tenant_id = $2"#,
    )
    .bind(id)
    .bind(aid)
    .fetch_optional(&state.db)
    .await?;
    let (automation_id, is_active, name, action_type, action_config) =
        owned.ok_or_else(|| AppError::NotFound("Automation not found".to_string()))?;

    if !is_active {
        return Err(AppError::BadRequest(format!(
            "Automation \"{name}\" is inactive — activate it before starting a run."
        )));
    }

    let run_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO automation_runs (id, automation_id, status, trigger_data, started_at)
           VALUES ($1, $2, 'running', $3, NOW())"#,
    )
    .bind(run_id)
    .bind(automation_id)
    .bind(&trigger_data)
    .execute(&state.db)
    .await?;

    // Fire the configured webhook in the background. Only an n8n_webhook action with a path is
    // fireable; anything else still records the run and leaves the outcome to its own runner.
    let path = if action_type == "n8n_webhook" {
        action_config
            .as_ref()
            .and_then(|c| c.get("path").and_then(|p| p.as_str()))
            .map(|s| s.to_string())
    } else {
        None
    };
    let fired = path.is_some();
    if let Some(path) = path {
        let bg_state = state.clone();
        crate::db::spawn_scoped(async move {
            fire_automation_webhook(bg_state, run_id, automation_id, name, path).await;
        });
    }

    Ok(json!({
        "run_id": run_id.to_string(),
        "status": "running",
        "message": "Automation triggered",
        "webhook_fired": fired,
    }))
}

/// The run history of ONE automation, newest first. Tenant-scoped and ownership-checked so a
/// foreign automation id answers 404 rather than an empty (or worse, cross-tenant) list.
pub async fn list_automation_runs(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<Uuid>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;

    let owned: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM automations WHERE id = $1 AND tenant_id = $2")
            .bind(id)
            .bind(aid)
            .fetch_optional(&state.db)
            .await?;
    if owned.is_none() {
        return Err(AppError::NotFound("Automation not found".to_string()));
    }

    let runs = sqlx::query_as::<_, AutomationRun>(
        r#"SELECT id, automation_id, status, trigger_data, result, error, started_at, completed_at, created_at
           FROM automation_runs
           WHERE automation_id = $1 AND tenant_id = $2
           ORDER BY COALESCE(started_at, created_at) DESC
           LIMIT 50"#,
    )
    .bind(id)
    .bind(aid)
    .fetch_all(&state.db)
    .await?;

    Ok(Json(json!({ "runs": runs })))
}

/// The automation-outcome half of `POST /api/v1/n8n/run-outcome`. Called when the internal-key
/// body carries a `run_id` (an `automation_runs` id) rather than a mirrored-workflow name. Flips
/// the run row to `success`/`failed` with its result text, idempotently — a duplicate delivery
/// never overwrites a terminal outcome (kanban t_1a57e128).
pub(crate) async fn land_automation_outcome(
    state: &AppState,
    body: &serde_json::Value,
) -> ApiResult<Json<serde_json::Value>> {
    let run_id = body
        .get("run_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| {
            AppError::BadRequest("run_id (an automation_runs id) is required".to_string())
        })?;

    let current: Option<String> =
        sqlx::query_scalar("SELECT status FROM automation_runs WHERE id = $1")
            .bind(run_id)
            .fetch_optional(&state.db)
            .await?;
    let current =
        current.ok_or_else(|| AppError::NotFound(format!("automation run {run_id} has no row")))?;

    if current == "success" || current == "failed" {
        return Ok(Json(json!({
            "recorded": false,
            "already_recorded": true,
            "run_id": run_id.to_string(),
        })));
    }

    let status = body
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("failed");
    let success = status == "success";
    let result = body
        .get("result")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let error = body
        .get("error")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let execution_id = body
        .get("execution_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let final_status = if success { "success" } else { "failed" };
    // Success -> the result text; failure -> the error (falling back to the result when the
    // workflow sent no error field, so a failed row never lands empty).
    let result_text = result.clone();
    let error_text = if success {
        None
    } else {
        error
            .or_else(|| result_text.clone().filter(|s| !s.trim().is_empty()))
            .or_else(|| Some("n8n reported a failed run without a message".to_string()))
    };

    let updated = sqlx::query(
        r#"UPDATE automation_runs
           SET status = $2,
               result = $3,
               error = $4,
               completed_at = NOW(),
               trigger_data = COALESCE(trigger_data, '{}'::jsonb) || jsonb_build_object('n8n_execution_id', $5::text)
           WHERE id = $1 AND status IN ('running', 'pending')"#,
    )
    .bind(run_id)
    .bind(final_status)
    .bind(&result_text)
    .bind(&error_text)
    .bind(&execution_id)
    .execute(&state.db)
    .await?;

    Ok(Json(json!({
        "recorded": updated.rows_affected() > 0,
        "run_id": run_id.to_string(),
        "status": final_status,
    })))
}

/// Fire the automation's n8n webhook off the request path, then record the immediate result on the
/// run row. On a transport failure or an n8n refusal the run row is flipped to `failed` with an
/// `error` that names the webhook URL — the "never a silent 200" guarantee. On acceptance the n8n
/// execution id (when present) is stashed in `trigger_data` and the row stays `running` for the
/// outcome callback to settle.
async fn fire_automation_webhook(
    state: AppState,
    run_id: Uuid,
    automation_id: Uuid,
    name: String,
    path: String,
) {
    let n8n_url = format!(
        "{}/webhook/{}",
        state.config.n8n_webhook_url.trim_end_matches('/'),
        path.trim_start_matches('/')
    );

    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            mark_run_failed(
                &state,
                run_id,
                format!("could not build the n8n client: {e}"),
            )
            .await;
            return;
        }
    };

    let fire_body = json!({
        "run_id": run_id.to_string(),
        "automation": { "id": automation_id.to_string(), "name": name },
        "trigger": "manual",
        "source": "workflowswift",
    });

    let resp = match client.post(&n8n_url).json(&fire_body).send().await {
        Ok(r) => r,
        Err(e) => {
            mark_run_failed(
                &state,
                run_id,
                format!(
                    "n8n is unreachable at {n8n_url} ({e}); the run was recorded but nothing executed"
                ),
            )
            .await;
            return;
        }
    };

    let status = resp.status();
    let raw = resp.text().await.unwrap_or_default();
    let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap_or_else(|_| {
        json!({ "note": "n8n responded without a JSON body", "raw": raw.chars().take(300).collect::<String>() })
    });

    if !status.is_success() {
        mark_run_failed(
            &state,
            run_id,
            format!(
                "n8n refused the trigger at {n8n_url} (HTTP {}): {}",
                status.as_u16(),
                n8n_reason(&parsed).trim_end_matches(|c: char| c == '.' || c.is_whitespace())
            ),
        )
        .await;
        return;
    }

    let execution_id = parsed
        .get("executionId")
        .and_then(|v| v.as_str())
        .or_else(|| parsed.pointer("/execution/id").and_then(|v| v.as_str()))
        .unwrap_or("")
        .to_string();

    let _ = sqlx::query(
        r#"UPDATE automation_runs
           SET trigger_data = COALESCE(trigger_data, '{}'::jsonb)
               || jsonb_build_object('n8n_status', $2::int, 'n8n_execution_id', $3::text)
           WHERE id = $1 AND status = 'running'"#,
    )
    .bind(run_id)
    .bind(status.as_u16() as i32)
    .bind(&execution_id)
    .execute(&state.db)
    .await;
}

/// Flip a still-`running` run row to `failed` with the given sentence. The `status = 'running'`
/// guard means a slow fire can never overwrite an outcome the callback already landed.
async fn mark_run_failed(state: &AppState, run_id: Uuid, error: String) {
    let _ = sqlx::query(
        "UPDATE automation_runs SET status = 'failed', error = $2, completed_at = NOW() WHERE id = $1 AND status = 'running'",
    )
    .bind(run_id)
    .bind(&error)
    .execute(&state.db)
    .await;
}

/// n8n's reason for refusing, in a form a human can read (same extraction as the workflow mirror's
/// fire path): prefer the machine-readable `message`, then `hint`, then a bounded blob.
fn n8n_reason(body: &serde_json::Value) -> String {
    for key in ["message", "hint"] {
        if let Some(text) = body.get(key).and_then(|v| v.as_str()) {
            if !text.is_empty() {
                return text.to_string();
            }
        }
    }
    body.to_string().chars().take(300).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Datelike;
    use serde_json::json;

    #[test]
    fn dow_shift_maps_standard_to_crate_convention() {
        assert_eq!(shift_dow_field("*"), "*");
        assert_eq!(shift_dow_field("1"), "2"); // Monday
        assert_eq!(shift_dow_field("1-5"), "2-6"); // Mon-Fri
        assert_eq!(shift_dow_field("2,4"), "3,5"); // Tue,Thu
        assert_eq!(shift_dow_field("0"), "1"); // Sunday
        assert_eq!(shift_dow_field("6"), "7"); // Saturday
        assert_eq!(shift_dow_field("7"), "1"); // Sunday alias
    }

    #[test]
    fn crate_cron_expr_prepends_seconds_and_shifts_dow() {
        assert_eq!(crate_cron_expr("30 7 * * 1-5"), "0 30 7 * * 2-6");
        assert_eq!(crate_cron_expr("0 9 * * 1"), "0 0 9 * * 2");
        assert_eq!(crate_cron_expr("0 10 * * 2,4"), "0 0 10 * * 3,5");
    }

    #[test]
    fn next_run_lands_on_the_right_weekday() {
        let cfg = |cron: &str| Some(json!({ "cron": cron, "timezone": "America/New_York" }));
        let dow_of = |rfc: &str| chrono::DateTime::parse_from_rfc3339(rfc).unwrap().weekday();

        // "0 9 * * 1" = Mondays
        let mon = compute_next_run(&cfg("0 9 * * 1")).expect("next Monday");
        assert_eq!(dow_of(&mon), chrono::Weekday::Mon);
        // "0 10 * * 2,4" = Tue/Thu
        let tue_thu = compute_next_run(&cfg("0 10 * * 2,4")).expect("next Tue/Thu");
        assert!(matches!(
            dow_of(&tue_thu),
            chrono::Weekday::Tue | chrono::Weekday::Thu
        ));
        // "30 7 * * 1-5" = weekdays
        let wd = compute_next_run(&cfg("30 7 * * 1-5")).expect("next weekday");
        assert!(matches!(
            dow_of(&wd),
            chrono::Weekday::Mon
                | chrono::Weekday::Tue
                | chrono::Weekday::Wed
                | chrono::Weekday::Thu
                | chrono::Weekday::Fri
        ));
    }
}
