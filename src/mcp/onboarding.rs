//! WorkflowSwift MCP door — onboarding questionnaire tools (kanban t_dbdeab02).
//!
//! Two reads (the published form + this account's answers, both tenant-safe) and four
//! ADMIN writes (create/update/reorder/publish) that manage the platform form. The admin
//! writes are gated by `Role::Admin` — a role the door's resolver only grants to a
//! write-scoped key whose OWNING USER is `perm_is_super_admin` (see
//! [`super::resolve_role`]), so a regular customer's key is refused before the tool body
//! runs. A key is still never an admin SESSION: this role is DB-derived, not a claim.
//!
//! Every statement is a fixed literal (no `format!`), and the tenant filter is inside the
//! statement for the account-scoped read.

use mcp_door::{Registry, Role, ToolError, ToolSpec};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::AppState;

use super::tools::{list_schema, opt_str, scope_id, write_schema};

fn db_err(what: &str, e: sqlx::Error) -> ToolError {
    ToolError::Internal(format!("{what}: {e}"))
}

/// The single platform form id + version.
async fn form(pool: &PgPool) -> Result<(Uuid, i32), ToolError> {
    sqlx::query_as::<_, (Uuid, i32)>(
        "SELECT id, version FROM onboarding_forms ORDER BY created_at LIMIT 1",
    )
    .fetch_optional(pool)
    .await
    .map_err(|e| db_err("onboarding form", e))?
    .ok_or_else(|| ToolError::Internal("no onboarding form configured".into()))
}

/// The full question list as the payload every tool reads.
async fn questions_json(pool: &PgPool, active_only: bool) -> Result<Value, ToolError> {
    let (form_id, version) = form(pool).await?;
    let rows: Vec<(
        Uuid,
        String,
        String,
        Option<String>,
        String,
        Value,
        bool,
        i32,
        Option<Value>,
        Option<Value>,
        Option<String>,
        bool,
    )> = sqlx::query_as(
        "SELECT id, key, label, help_text, type, options, required, sort_order, validation, conditional, maps_to, is_active
         FROM onboarding_questions
         WHERE form_id = $1 AND ($2 = false OR is_active = true)
         ORDER BY sort_order, created_at",
    )
    .bind(form_id)
    .bind(active_only)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("onboarding questions", e))?;

    let questions: Vec<Value> = rows
        .into_iter()
        .map(
            |(
                id,
                key,
                label,
                help_text,
                type_,
                options,
                required,
                sort_order,
                validation,
                conditional,
                maps_to,
                is_active,
            )| {
                json!({
                    "id": id, "key": key, "label": label, "help_text": help_text,
                    "type": type_, "options": options, "required": required,
                    "sort_order": sort_order, "validation": validation,
                    "conditional": conditional, "maps_to": maps_to, "is_active": is_active,
                })
            },
        )
        .collect();

    Ok(json!({
        "form": { "id": form_id, "version": version },
        "questions": questions,
    }))
}

/// The write schema's property set, shared by create and update.
fn question_props(_required: bool) -> Value {
    json!({
        "key": { "type": "string", "description": "Stable question key, e.g. 'industry' or 'business.name'." },
        "label": { "type": "string", "description": "The question text shown to the customer." },
        "help_text": { "type": "string", "description": "Optional helper line under the question." },
        "type": { "type": "string", "description": "text | url | phone | select | multiselect | toggle | number" },
        "options": { "type": "array", "description": "Choice list for select/multiselect." },
        "required": { "type": "boolean", "description": "Required minimum (industry, business name, website) blocks the wizard; optional never blocks activation." },
        "sort_order": { "type": "integer", "description": "Display order." },
        "validation": { "type": "object", "description": "e.g. {\"format\":\"url\"}." },
        "conditional": { "type": "object", "description": "show_if: {\"key\":\"booking_link\",\"operator\":\"is_empty\",\"value\":null}." },
        "maps_to": { "type": "string", "description": "The merge token / account field: 'industry_slug' or 'business.name' etc." },
        "is_active": { "type": "boolean", "description": "false retires the question." }
    })
}

/// Register the onboarding tools.
pub fn register(mut reg: Registry, state: AppState) -> Registry {
    let pool = state.db.clone();

    // ── list_questions (read, tenant-safe: the form is platform config) ────────────────────────
    let p = pool.clone();
    reg = reg.with_fn(
        ToolSpec::read(
            "workflowswift_onboarding_list_questions",
            "Read the published onboarding questionnaire definition: the form (id, version) and its \
             questions in order, each with key, label, help_text, type, options, required, \
             sort_order, validation, conditional, maps_to and is_active. The wizard serves this \
             same config, so an admin edit reaches customers with no deploy. Read-only; returns \
             platform config, never another account's data.",
        )
        .min_role(Role::ReadOnly)
        .schema(list_schema(json!({}))),
        move |_ctx, _args| {
            let pool = p.clone();
            Box::pin(async move { questions_json(&pool, true).await })
        },
    );

    // ── get_answers (read, tenant-scoped) ───────────────────────────────────────────────────────
    let p = pool.clone();
    reg = reg.with_fn(
        ToolSpec::read(
            "workflowswift_onboarding_get_answers",
            "Read THIS account's onboarding answers: { answers: {key: value}, industry_slug, \
             needs_onboarding, required_missing }. answers is keyed by question key; industry_slug \
             is the account's applied industry (null until the industry question is answered). \
             needs_onboarding is true while the account has no industry or a required answer is \
             missing — the persistent 'choose your industry' prompt. Read-only; another account's \
             answers are never returned.",
        )
        .min_role(Role::ReadOnly)
        .schema(list_schema(json!({}))),
        move |ctx, _args| {
            let pool = p.clone();
            Box::pin(async move {
                let aid = scope_id(&ctx)?;
                let qs = questions_json(&pool, true).await?;
                let questions = qs.get("questions").cloned().unwrap_or_else(|| json!([]));

                let ans_rows: Vec<(String, Value)> = sqlx::query_as(
                    "SELECT question_key, value FROM onboarding_answers WHERE tenant_id = $1",
                )
                .bind(aid)
                .fetch_all(&pool)
                .await
                .map_err(|e| db_err("onboarding answers", e))?;
                let mut answers = serde_json::Map::new();
                for (k, v) in ans_rows {
                    answers.insert(k, v);
                }

                let industry: Option<String> =
                    sqlx::query_scalar("SELECT industry_slug FROM accounts WHERE id = $1")
                        .bind(aid)
                        .fetch_optional(&pool)
                        .await
                        .map_err(|e| db_err("account industry", e))?
                        .flatten();

                let has_industry = industry.is_some();
                let mut required_missing: Vec<String> = Vec::new();
                if let Some(arr) = questions.as_array() {
                    for q in arr {
                        let required = q.get("required").and_then(|v| v.as_bool()).unwrap_or(false);
                        if !required {
                            continue;
                        }
                        let key = q.get("key").and_then(|v| v.as_str()).unwrap_or_default();
                        if key == "industry" {
                            if !has_industry {
                                required_missing.push(key.to_string());
                            }
                        } else {
                            let empty = answers
                                .get(key)
                                .map(|v| match v {
                                    Value::Null => true,
                                    Value::String(s) => s.trim().is_empty(),
                                    Value::Array(a) => a.is_empty(),
                                    _ => false,
                                })
                                .unwrap_or(true);
                            if empty {
                                required_missing.push(key.to_string());
                            }
                        }
                    }
                }

                Ok(json!({
                    "answers": Value::Object(answers),
                    "industry_slug": industry,
                    "needs_onboarding": !has_industry || !required_missing.is_empty(),
                    "required_missing": required_missing,
                }))
            })
        },
    );

    // ── create_question (admin write) ───────────────────────────────────────────────────────────
    let p = pool.clone();
    reg = reg.with_fn(
        ToolSpec::write(
            "workflowswift_onboarding_create_question",
            "Add a question to the platform onboarding form (operator only). Takes key (required), \
             label (required), plus optional help_text, type (text|url|phone|select|multiselect|toggle|number, \
             default text), options (array), required (bool), sort_order (int), validation (object), \
             conditional (object), maps_to (merge token) and is_active (bool). Returns the new \
             question id. A key that already exists is refused.",
        )
        .min_role(Role::Admin)
        .schema(write_schema(question_props(true), &["key", "label"])),
        move |ctx, args| {
            let pool = p.clone();
            Box::pin(async move {
                ctx.require_admin()?;
                let (form_id, _version) = form(&pool).await?;
                let key = ctx.str_arg(&args, "key")?;
                let label = ctx.str_arg(&args, "label")?;
                let type_ = opt_str(&args, "type").unwrap_or_else(|| "text".to_string());
                let next_order: i32 = sqlx::query_scalar(
                    "SELECT COALESCE(MAX(sort_order), 0) + 1 FROM onboarding_questions WHERE form_id = $1",
                )
                .bind(form_id)
                .fetch_one(&pool)
                .await
                .map_err(|e| db_err("sort order", e))?;

                let id = Uuid::new_v4();
                let res = sqlx::query(
                    "INSERT INTO onboarding_questions
                        (id, form_id, key, label, help_text, type, options, required, sort_order, validation, conditional, maps_to, is_active)
                     VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)",
                )
                .bind(id)
                .bind(form_id)
                .bind(key)
                .bind(label)
                .bind(opt_str(&args, "help_text"))
                .bind(&type_)
                .bind(args.get("options").cloned().unwrap_or_else(|| json!([])))
                .bind(args.get("required").and_then(|v| v.as_bool()).unwrap_or(false))
                .bind(args.get("sort_order").and_then(|v| v.as_i64()).map(|v| v as i32).unwrap_or(next_order))
                .bind(args.get("validation").cloned())
                .bind(args.get("conditional").cloned())
                .bind(opt_str(&args, "maps_to"))
                .bind(args.get("is_active").and_then(|v| v.as_bool()).unwrap_or(true))
                .execute(&pool)
                .await;
                match res {
                    Ok(_) => Ok(json!({ "id": id, "status": "created" })),
                    Err(sqlx::Error::Database(db)) if db.is_unique_violation() => {
                        Err(ToolError::Invalid(format!("a question with key `{key}` already exists")))
                    }
                    Err(e) => Err(db_err("create_question", e)),
                }
            })
        },
    );

    // ── update_question (admin write) ───────────────────────────────────────────────────────────
    let p = pool.clone();
    reg = reg.with_fn(
        ToolSpec::write(
            "workflowswift_onboarding_update_question",
            "Update ONE platform onboarding question by id (operator only). Any omitted field is \
             left unchanged. Takes id (required) plus any of the create_question fields. Returns \
             the id. A foreign or missing id answers not_found.",
        )
        .min_role(Role::Admin)
        .schema(write_schema(
            json!({
                "id": { "type": "string", "description": "The question uuid (required)." },
                "key": { "type": "string", "description": "New stable key." },
                "label": { "type": "string", "description": "New question text." },
                "help_text": { "type": "string", "description": "New helper line." },
                "type": { "type": "string", "description": "text | url | phone | select | multiselect | toggle | number" },
                "options": { "type": "array", "description": "New choice list." },
                "required": { "type": "boolean", "description": "Required minimum?" },
                "sort_order": { "type": "integer", "description": "New display order." },
                "validation": { "type": "object", "description": "e.g. {\"format\":\"url\"}." },
                "conditional": { "type": "object", "description": "show_if." },
                "maps_to": { "type": "string", "description": "Merge token / account field." },
                "is_active": { "type": "boolean", "description": "Retire/reactivate." },
            }),
            &["id"],
        )),
        move |ctx, args| {
            let pool = p.clone();
            Box::pin(async move {
                ctx.require_admin()?;
                let (form_id, _version) = form(&pool).await?;
                let id = ctx.uuid_arg(&args, "id")?;
                let res = sqlx::query(
                    "UPDATE onboarding_questions SET
                        key = COALESCE($3, key),
                        label = COALESCE($4, label),
                        help_text = COALESCE($5, help_text),
                        type = COALESCE($6, type),
                        options = COALESCE($7, options),
                        required = COALESCE($8, required),
                        sort_order = COALESCE($9, sort_order),
                        validation = COALESCE($10, validation),
                        conditional = COALESCE($11, conditional),
                        maps_to = COALESCE($12, maps_to),
                        is_active = COALESCE($13, is_active),
                        updated_at = NOW()
                     WHERE id = $1 AND form_id = $2",
                )
                .bind(id)
                .bind(form_id)
                .bind(opt_str(&args, "key"))
                .bind(opt_str(&args, "label"))
                .bind(opt_str(&args, "help_text"))
                .bind(opt_str(&args, "type"))
                .bind(args.get("options").cloned())
                .bind(args.get("required").and_then(|v| v.as_bool()))
                .bind(args.get("sort_order").and_then(|v| v.as_i64()).map(|v| v as i32))
                .bind(args.get("validation").cloned())
                .bind(args.get("conditional").cloned())
                .bind(opt_str(&args, "maps_to"))
                .bind(args.get("is_active").and_then(|v| v.as_bool()))
                .execute(&pool)
                .await
                .map_err(|e| db_err("update_question", e))?;

                if res.rows_affected() == 0 {
                    return Err(ToolError::NotFound);
                }
                Ok(json!({ "id": id, "status": "updated" }))
            })
        },
    );

    // ── reorder_questions (admin write) ─────────────────────────────────────────────────────────
    let p = pool.clone();
    reg = reg.with_fn(
        ToolSpec::write(
            "workflowswift_onboarding_reorder_questions",
            "Reorder the platform onboarding questions (operator only) by passing `order` — an \
             array of question KEYS in the desired display order. Keys not named keep their \
             relative position after the named ones. Returns the count reordered.",
        )
        .min_role(Role::Admin)
        .schema(write_schema(
            json!({
                "order": { "type": "array", "items": { "type": "string" }, "description": "Question keys in display order (required)." }
            }),
            &["order"],
        )),
        move |ctx, args| {
            let pool = p.clone();
            Box::pin(async move {
                ctx.require_admin()?;
                let (form_id, _version) = form(&pool).await?;
                let order = args
                    .get("order")
                    .and_then(|v| v.as_array())
                    .ok_or_else(|| ToolError::Invalid("`order` must be an array of keys".into()))?;
                let mut count: i64 = 0;
                for (idx, key) in order.iter().enumerate() {
                    let Some(key) = key.as_str() else { continue };
                    let res = sqlx::query(
                        "UPDATE onboarding_questions SET sort_order = $1, updated_at = NOW() WHERE form_id = $2 AND key = $3",
                    )
                    .bind(idx as i32 + 1)
                    .bind(form_id)
                    .bind(key)
                    .execute(&pool)
                    .await
                    .map_err(|e| db_err("reorder_questions", e))?;
                    count += res.rows_affected() as i64;
                }
                Ok(json!({ "status": "reordered", "count": count }))
            })
        },
    );

    // ── publish_form (admin write) ──────────────────────────────────────────────────────────────
    let p = pool.clone();
    reg = reg.with_fn(
        ToolSpec::write(
            "workflowswift_onboarding_publish_form",
            "Explicitly publish the platform onboarding form (operator only): bump the version and \
             stamp published_at. The wizard always serves the live questions; publishing advances \
             the version an account's next answers are stamped with, so changing the form never \
             rewrites an existing account's stored answers. Returns the new version.",
        )
        .min_role(Role::Admin)
        .schema(write_schema(json!({}), &[])),
        move |ctx, _args| {
            let pool = p.clone();
            Box::pin(async move {
                ctx.require_admin()?;
                let (form_id, version) = form(&pool).await?;
                let new_version = version + 1;
                sqlx::query(
                    "UPDATE onboarding_forms SET version = $2, status = 'published', published_at = NOW(), updated_at = NOW() WHERE id = $1",
                )
                .bind(form_id)
                .bind(new_version)
                .execute(&pool)
                .await
                .map_err(|e| db_err("publish_form", e))?;
                Ok(json!({ "status": "published", "version": new_version }))
            })
        },
    );

    reg
}
