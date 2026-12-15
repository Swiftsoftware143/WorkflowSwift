//! Per-account Legal Library — the ONE resolver every surface calls at runtime (fleet standard
//! 2026-12-15, bus 6104).
//!
//! # The contract
//!
//! Each ACCOUNT stores its legal text ONCE (`legal_documents`, keyed `(tenant_id, doc_key)`).
//! A workflow (campaign) inherits the account default and may carry a per-item override
//! (`workflows.campaign_rules_override`, NULL = inherit). Editing the default updates every item
//! still pointing at it. Nothing ever writes a copy of the default into an item row.
//!
//! # The resolver
//!
//! `resolve()` is the ONE resolution order, and every consumer calls it AT RUNTIME:
//!
//!     surface → item override → account default → pre-populated sample → empty
//!
//! A surface stores a REFERENCE or an explicit override — never its own copy. If text is pasted into
//! a surface, editing the Library changes nothing and the surfaces disagree again.
//!
//! # The four doors
//!
//! * screen — the console "Library → Legal" tab (customer pop-up; admin/portfolio shared-page link)
//! * API — the routes below (tenant-scoped) plus the public shared page
//! * MCP — `workflowswift_list_legal_documents` / `workflowswift_get_legal_document` /
//!   `workflowswift_set_legal_document` (src/mcp/tools.rs)
//! * guide — the guide line the screen renders (www-app/guide.html, www-admin/admin-guide.html)

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{Html, IntoResponse},
    Extension, Json,
};
use serde::Deserialize;
use serde_json::json;
use sqlx::{PgPool, Row};
use std::collections::HashMap;
use uuid::Uuid;

use crate::auth::models::Claims;
use crate::error::{ApiResult, AppError};
use crate::AppState;

/// The doc kinds this app's Library carries. `reward_terms` is deliberately absent — WorkflowSwift
/// has no rewards module. A new kind is a new entry here plus a `slug`/`sample` mapping — no schema
/// migration (doc_key is free text).
pub const DOC_KEYS: &[&str] = &[
    "campaign_rules",
    "privacy_policy",
    "gdpr",
    "cookie_consent",
    "affiliate_disclosure",
];

/// doc_key → shared-page slug. The public shared page lives at `/api/v1/legal/{slug}`.
fn slug_to_doc_key(slug: &str) -> Option<&'static str> {
    Some(match slug {
        "campaign-rules" => "campaign_rules",
        "privacy" => "privacy_policy",
        "gdpr" => "gdpr",
        "cookies" => "cookie_consent",
        "affiliate-disclosure" => "affiliate_disclosure",
        _ => return None,
    })
}

pub fn doc_key_to_slug(doc_key: &str) -> &'static str {
    match doc_key {
        "campaign_rules" => "campaign-rules",
        "privacy_policy" => "privacy",
        "gdpr" => "gdpr",
        "cookie_consent" => "cookies",
        "affiliate_disclosure" => "affiliate-disclosure",
        _ => "",
    }
}

pub fn default_title(doc_key: &str) -> &'static str {
    match doc_key {
        "campaign_rules" => "Campaign Rules & Terms",
        "privacy_policy" => "Privacy Policy",
        "gdpr" => "GDPR & Data Rights",
        "cookie_consent" => "Cookie Consent",
        "affiliate_disclosure" => "Affiliate Disclosure",
        _ => "Legal",
    }
}

/// The pre-populated SAMPLE — the resolver's last tier before empty. The migration seeds these same
/// samples into every account's own rows (so they are editable); this constant is the fallback that
/// keeps a doc kind added later (or a row deleted by hand) from ever rendering a blank page.
fn sample(doc_key: &str) -> Option<(&'static str, &'static str, Option<&'static str>)> {
    Some(match doc_key {
        "campaign_rules" => (
            "Campaign Rules & Terms",
            "Messages sent through this account go to contacts who have asked to hear from us. We honour every opt-out within one business day. We do not sell or share our contact lists, and message content is our own — our offers, our news.",
            Some("By remaining subscribed you agree to these campaign rules."),
        ),
        "privacy_policy" => (
            "Privacy Policy",
            "We collect the contact details you give us and use them to send the messages you asked for. We keep your details only while we need them, and we never sell them. You can ask us at any time what we hold about you, and we will correct or remove it.",
            None,
        ),
        "gdpr" => (
            "GDPR & Data Rights",
            "Where the GDPR applies, you have the right to access, correct, export and erase the personal data we hold about you, and to withdraw consent at any time. To use any of these rights, reply to any message we sent you or contact the sender directly.",
            None,
        ),
        "cookie_consent" => (
            "Cookie Consent",
            "This site uses essential cookies to keep you signed in and to remember your preferences. We do not use advertising cookies.",
            None,
        ),
        "affiliate_disclosure" => (
            "Affiliate Disclosure",
            "Some links we send may be affiliate links. If you buy through them we may earn a commission, at no extra cost to you.",
            None,
        ),
        _ => return None,
    })
}

/// A resolved legal document, as returned to every consumer.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ResolvedLegal {
    pub doc_key: String,
    pub title: String,
    pub body: String,
    pub ack_line: Option<String>,
    /// One of `override` | `account_default` | `sample` | `empty`.
    pub source: &'static str,
    pub overridden: bool,
    pub version: i32,
}

impl ResolvedLegal {
    pub fn empty(doc_key: &str) -> Self {
        ResolvedLegal {
            doc_key: doc_key.to_string(),
            title: default_title(doc_key).to_string(),
            body: String::new(),
            ack_line: None,
            source: "empty",
            overridden: false,
            version: 0,
        }
    }
}

/// THE resolver. Order: item override → account default → pre-populated sample → empty.
pub async fn resolve(
    db: &PgPool,
    tenant_id: Uuid,
    doc_key: &str,
    item_override: Option<&str>,
) -> Result<ResolvedLegal, AppError> {
    // 1. Item override — a surface's own explicit text (e.g. workflows.campaign_rules_override).
    if let Some(ov) = item_override {
        if !ov.trim().is_empty() {
            return Ok(ResolvedLegal {
                doc_key: doc_key.to_string(),
                title: default_title(doc_key).to_string(),
                body: ov.to_string(),
                ack_line: None,
                source: "override",
                overridden: true,
                version: 0,
            });
        }
    }

    // 2. Account default — the account's own row.
    if let Some(row) = sqlx::query(
        "SELECT title, body, ack_line, version FROM legal_documents \
         WHERE tenant_id = $1 AND doc_key = $2",
    )
    .bind(tenant_id)
    .bind(doc_key)
    .fetch_optional(db)
    .await?
    {
        let title: String = row.try_get("title")?;
        let body: String = row.try_get("body")?;
        let ack_line: Option<String> = row.try_get("ack_line")?;
        let version: i32 = row.try_get("version")?;
        return Ok(ResolvedLegal {
            doc_key: doc_key.to_string(),
            title,
            body,
            ack_line,
            source: "account_default",
            overridden: false,
            version,
        });
    }

    // 3. Pre-populated sample.
    if let Some((title, body, ack_line)) = sample(doc_key) {
        return Ok(ResolvedLegal {
            doc_key: doc_key.to_string(),
            title: title.to_string(),
            body: body.to_string(),
            ack_line: ack_line.map(|s| s.to_string()),
            source: "sample",
            overridden: false,
            version: 0,
        });
    }

    Ok(ResolvedLegal::empty(doc_key))
}

/// The email-footer surface: resolves the account's `campaign_rules` acknowledgement line and
/// `privacy_policy` pointer into a small text/html block appended to every sent message. Called at
/// SEND time so editing the Library changes the next message with no redeploy.
pub async fn resolve_legal_footer(db: &PgPool, tenant_id: Uuid) -> Option<(String, String)> {
    let rules = resolve(db, tenant_id, "campaign_rules", None).await.ok()?;
    let ack = rules.ack_line.clone().unwrap_or_default();
    let privacy = resolve(db, tenant_id, "privacy_policy", None).await.ok()?;
    // The shared legal page is public; the link is absolute because a mail client has no base.
    let privacy_url =
        format!("https://app.workflowswift.com/api/v1/legal/privacy?account_id={tenant_id}");

    let text = if ack.is_empty() {
        format!("\n\nPrivacy policy: {privacy_url}\n")
    } else {
        format!("\n\n{ack}\nPrivacy policy: {privacy_url}\n")
    };
    let html = format!(
        "<hr style=\"border:0;border-top:1px solid #e5e7eb;margin:24px 0 8px\">\
         <p style=\"font:12px/1.6 system-ui,sans-serif;color:#9ca3af;margin:0\">\
         {ack}{ack_br}<a href=\"{privacy_url}\" style=\"color:#6b7280\">Privacy policy</a></p>",
        ack = ack,
        ack_br = if ack.is_empty() { "" } else { "<br>" },
    );
    Some((text, html))
}

/// A portfolio account is one whose `accounts.id` or `account_slug` matches a `portfolio_companies`
/// row (the same badge the admin console renders). Admin/portfolio accounts get a LINK to the shared
/// legal page; every other account opens the text as a POP-UP at the point of use.
pub async fn is_portfolio(db: &PgPool, tenant_id: Uuid) -> bool {
    let row: Option<bool> = sqlx::query_scalar(
        "SELECT EXISTS (\
           SELECT 1 FROM portfolio_companies p \
            LEFT JOIN accounts a ON a.id = $1 \
           WHERE p.id = $1 OR p.slug = a.account_slug)",
    )
    .bind(tenant_id)
    .fetch_optional(db)
    .await
    .unwrap_or(None);
    row.unwrap_or(false)
}

// ────────────────────────────────────────────────────────────────────────────────────────────────
// API doors
// ────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct SetLegalDocumentRequest {
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub ack_line: Option<String>,
}

/// `GET /api/v1/legal-library` — the account's whole library: every doc kind, resolved (default or
/// sample) with its source and whether it is stored (vs. still on the sample). The console renders
/// this as the Legal tab.
pub async fn list_legal_library(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let portfolio = is_portfolio(&state.db, aid).await;

    let stored: HashMap<String, (String, String, Option<String>, i32)> = sqlx::query(
        "SELECT doc_key, title, body, ack_line, version FROM legal_documents WHERE tenant_id = $1",
    )
    .bind(aid)
    .fetch_all(&state.db)
    .await?
    .into_iter()
    .map(|row| {
        (
            row.try_get::<String, _>("doc_key").unwrap_or_default(),
            (
                row.try_get::<String, _>("title").unwrap_or_default(),
                row.try_get::<String, _>("body").unwrap_or_default(),
                row.try_get::<Option<String>, _>("ack_line").unwrap_or(None),
                row.try_get::<i32, _>("version").unwrap_or(0),
            ),
        )
    })
    .collect();

    let mut items = Vec::new();
    for doc_key in DOC_KEYS {
        let (title, body, ack_line, version, source, stored_here) = match stored.get(*doc_key) {
            Some((t, b, a, v)) => (t.clone(), b.clone(), a.clone(), *v, "account_default", true),
            None => {
                let (t, b, a) = sample(doc_key).unwrap_or((default_title(doc_key), "", None));
                (
                    t.to_string(),
                    b.to_string(),
                    a.map(|s| s.to_string()),
                    0,
                    "sample",
                    false,
                )
            }
        };
        items.push(json!({
            "doc_key": doc_key,
            "slug": doc_key_to_slug(doc_key),
            "title": title,
            "body": body,
            "ack_line": ack_line,
            "version": version,
            "source": source,
            "stored": stored_here,
        }));
    }

    Ok(Json(json!({
        "account_id": aid,
        "is_portfolio": portfolio,
        "items": items
    })))
}

/// `PUT /api/v1/legal-library/{doc_key}` — create/update the account default for one doc kind.
pub async fn set_legal_document(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(doc_key): Path<String>,
    Json(req): Json<SetLegalDocumentRequest>,
) -> ApiResult<impl IntoResponse> {
    if !DOC_KEYS.contains(&doc_key.as_str()) {
        return Err(AppError::Validation(format!(
            "unknown doc_key '{doc_key}'; expected one of {}",
            DOC_KEYS.join(", ")
        )));
    }
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let updated_by = Uuid::parse_str(&claims.sub).ok();

    let row = sqlx::query(
        "INSERT INTO legal_documents (tenant_id, doc_key, title, body, ack_line, version, updated_by, updated_at) \
         VALUES ($1, $2, $3, $4, $5, 1, $6, NOW()) \
         ON CONFLICT (tenant_id, doc_key) DO UPDATE \
           SET title = EXCLUDED.title, body = EXCLUDED.body, ack_line = EXCLUDED.ack_line, \
               version = legal_documents.version + 1, updated_by = EXCLUDED.updated_by, updated_at = NOW() \
         RETURNING doc_key, title, body, ack_line, version",
    )
    .bind(aid)
    .bind(&doc_key)
    .bind(&req.title)
    .bind(&req.body)
    .bind(&req.ack_line)
    .bind(updated_by)
    .fetch_one(&state.db)
    .await?;

    Ok(Json(json!({
        "doc_key": row.try_get::<String, _>("doc_key")?,
        "title": row.try_get::<String, _>("title")?,
        "body": row.try_get::<String, _>("body")?,
        "ack_line": row.try_get::<Option<String>, _>("ack_line")?,
        "version": row.try_get::<i32, _>("version")?,
        "source": "account_default",
    })))
}

/// `GET /api/v1/legal-library/{doc_key}/resolved?override=...` — resolve one doc kind for the
/// caller's own account, honouring an optional per-item override. This is the pop-up's read.
pub async fn resolved_legal(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(doc_key): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult<impl IntoResponse> {
    let aid = Uuid::parse_str(&claims.aid).map_err(|_| AppError::Unauthorized)?;
    let r = resolve(
        &state.db,
        aid,
        &doc_key,
        params.get("override").map(|s| s.as_str()),
    )
    .await?;
    Ok(Json(json!({
        "doc_key": r.doc_key,
        "slug": doc_key_to_slug(&doc_key),
        "title": r.title,
        "body": r.body,
        "ack_line": r.ack_line,
        "source": r.source,
        "overridden": r.overridden,
    })))
}

// ────────────────────────────────────────────────────────────────────────────────────────────────
// The shared legal page (PUBLIC read) — admin/portfolio accounts link here instead of a pop-up.
// ────────────────────────────────────────────────────────────────────────────────────────────────

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `GET /api/v1/legal/{slug}?account_id=<uuid>` — the ONE shared legal page per doc kind. Public by
/// design (the text is published legal text, and a mail footer links here with no session). Narrow
/// by design: it reads exactly one account's one legal doc and returns only the resolved title/body.
pub async fn shared_legal_page(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Html<String>, (StatusCode, &'static str)> {
    let Some(doc_key) = slug_to_doc_key(&slug) else {
        return Err((StatusCode::NOT_FOUND, "not found"));
    };

    let Some(account_id) = params
        .get("account_id")
        .and_then(|s| Uuid::parse_str(s).ok())
    else {
        return Err((
            StatusCode::BAD_REQUEST,
            "account_id query parameter required",
        ));
    };

    let r = resolve(&state.db, account_id, doc_key, None)
        .await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "internal error"))?;

    let body_html = if r.body.is_empty() {
        "<p style=\"color:#6b7280\">This page has not been set up yet.</p>".to_string()
    } else {
        format!(
            "<div style=\"white-space:pre-wrap;font:16px/1.7 system-ui,sans-serif;color:#111\">{}</div>",
            html_escape(&r.body)
        )
    };

    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <meta name=\"robots\" content=\"noindex,nofollow\"><title>{title}</title></head>\
         <body style=\"margin:0;background:#fff\"><div style=\"max-width:640px;margin:8vh auto;padding:0 20px\">\
         <h1 style=\"font:600 1.5rem/1.3 system-ui,sans-serif;color:#111;margin:0 0 16px\">{title}</h1>\
         {body}</div></body></html>",
        title = html_escape(&r.title),
        body = body_html,
    );

    Ok(Html(html))
}
