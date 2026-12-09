//! CoreSwift external push — the ONE CoreSwift code path for WorkflowSwift.
//!
//! Direction is INBOUND (spoke -> hub): WorkflowSwift is capture software (workflows
//! capture and qualify leads); CoreSwift is the hub and the single home for ALL leads.
//! Every captured lead is delivered to the hub's `POST /api/external/contacts` using the
//! account's own BYOK personal key (stored in `provider_keys`, provider = "coreswift").
//!
//! This replaces the legacy `handlers/coreswift_push.rs` anti-pattern (hardcoded
//! SwiftSoftware tenant UUID + a global `X-Internal-Key` read from env) which the
//! Integration Center standard rejects: keys are per-tenant, never env-only, never a
//! single admin-pasted key for everybody.
//!
//! Resolution is NOT re-implemented here: the base URL cascade (provider_keys.base_url ->
//! integration_provider_presets.base_url -> constant) and the API key lookup are the
//! existing `integration_center_handler` resolvers, so there is exactly one way to find
//! a CoreSwift connection in this crate.

use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::error::AppError;
use crate::handlers::integration_center_handler::{get_provider_api_key, get_provider_base_url};
use crate::state::AppState;

/// Canonical capture-app slug used for hub attribution ("leads by capture app").
pub const SOURCE_APP: &str = "workflowswift";

/// Fleet default when neither the tenant override nor the catalogue preset carries a URL.
pub const DEFAULT_CORESWIFT_URL: &str = "https://coreswiftcrm.com";

/// A lead captured by WorkflowSwift, normalised for the hub's contact payload.
#[derive(Debug, Clone, Default)]
pub struct CapturedLead {
    pub full_name: Option<String>,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub company: Option<String>,
    pub source: Option<String>,
    pub notes: Option<String>,
    /// Arbitrary form answers the capture door collected, keyed by answer key. The CoreSwift push
    /// folds these into the hub body's `fields` object, so a `field:<answer key>` mapping rule can
    /// read them. Defaults to empty; a door that collects no answers leaves it empty.
    pub custom_fields: serde_json::Map<String, Value>,
}

impl CapturedLead {
    /// Build from a single "name" field (the `leads` table keeps one name column).
    pub fn from_name(
        name: &str,
        email: Option<String>,
        phone: Option<String>,
        company: Option<String>,
        source: Option<String>,
    ) -> Self {
        let trimmed = name.trim();
        let (first, last) = match trimmed.split_once(' ') {
            Some((f, l)) => (f.to_string(), l.trim().to_string()),
            None => (trimmed.to_string(), String::new()),
        };
        Self {
            full_name: Some(trimmed.to_string()),
            first_name: Some(first),
            last_name: if last.is_empty() { None } else { Some(last) },
            email: email.filter(|s| !s.trim().is_empty()),
            phone: phone.filter(|s| !s.trim().is_empty()),
            company: company.filter(|s| !s.trim().is_empty()),
            source: source.filter(|s| !s.trim().is_empty()),
            notes: None,
            custom_fields: serde_json::Map::new(),
        }
    }

    /// Build from a decomposed contact (incoming HTTP ingest payload).
    #[allow(clippy::too_many_arguments)]
    pub fn from_parts(
        first_name: Option<String>,
        last_name: Option<String>,
        email: Option<String>,
        phone: Option<String>,
        company: Option<String>,
        source: Option<String>,
    ) -> Self {
        let clean = |v: Option<String>| v.filter(|s| !s.trim().is_empty());
        let first_name = clean(first_name);
        let last_name = clean(last_name);
        let full_name = match (&first_name, &last_name) {
            (Some(f), Some(l)) => Some(format!("{} {}", f, l)),
            (Some(f), None) => Some(f.clone()),
            (None, Some(l)) => Some(l.clone()),
            (None, None) => None,
        };
        Self {
            full_name,
            first_name,
            last_name,
            email: clean(email),
            phone: clean(phone),
            company: clean(company),
            source: clean(source),
            notes: None,
            custom_fields: serde_json::Map::new(),
        }
    }

    /// Copy arbitrary form answers into the lead, keeping only the entries of a JSON object.
    ///
    /// A non-object value (array/string/number) is ignored here — the capture doors refuse those
    /// before they reach this builder, so this never silently drops a value a door accepted. A
    /// door that collected no answers passes `None` and the lead keeps its empty map.
    pub fn with_custom_fields(mut self, v: Option<Value>) -> Self {
        if let Some(Value::Object(map)) = v {
            self.custom_fields.extend(map);
        }
        self
    }

    /// True when there is something worth delivering to the hub.
    pub fn is_pushable(&self) -> bool {
        self.email.is_some() || self.phone.is_some() || self.full_name.is_some()
    }
}

/// Resolve the account's CoreSwift connection as (api_key, base_url).
///
/// Returns `None` when the account has no active `coreswift` key -> the caller degrades
/// gracefully (capture still succeeds, lead stays local).
pub async fn get_coreswift_connection(state: &AppState, aid: Uuid) -> Option<(String, String)> {
    let api_key = get_provider_api_key(&state.db, aid, "coreswift").await?;
    if api_key.trim().is_empty() {
        return None;
    }

    let base_url = match get_provider_base_url(&state.db, aid, "coreswift").await {
        Some(u) if !u.trim().is_empty() => u,
        _ => {
            let cfg = state.config.coreswift_url.trim().to_string();
            if cfg.is_empty() {
                DEFAULT_CORESWIFT_URL.to_string()
            } else {
                cfg
            }
        }
    };

    Some((api_key, base_url.trim_end_matches('/').to_string()))
}

/// Why an upstream CoreSwift call produced no answer. `upstream` separates "the PROVIDER is at
/// fault" (reached and refused, or unreachable — a 424) from "the caller has not set this up"
/// (no key stored, nothing pushable — a 400).
#[derive(Debug)]
pub struct UpstreamError {
    pub upstream: bool,
    pub reason: String,
}

impl UpstreamError {
    /// The local setup is the problem: a client-fixable 400.
    fn client(reason: impl Into<String>) -> Self {
        Self {
            upstream: false,
            reason: reason.into(),
        }
    }
    /// CoreSwift was reached and refused, or could not be reached: a 424.
    fn provider(reason: impl Into<String>) -> Self {
        Self {
            upstream: true,
            reason: reason.into(),
        }
    }
}

/// THE shared inbound helper, in its operator-facing form: it says WHY nothing landed, in the
/// hub's own words, so the manual push endpoint can report the real reason instead of a bare
/// `bool`. The automatic capture paths use the `bool` face below.
#[allow(clippy::too_many_arguments)]
pub async fn push_lead_to_coreswift_detailed(
    state: &AppState,
    aid: Uuid,
    lead: &CapturedLead,
    list_id: Option<String>,
    tags: &[String],
    fields: Value,
    context_label: &str,
) -> Result<(), UpstreamError> {
    if !lead.is_pushable() {
        tracing::debug!("CoreSwift push skipped ({context_label}): nothing to push");
        return Err(UpstreamError::client(
            "nothing to push: the lead has no name, email or phone",
        ));
    }

    let (api_key, base_url) = match get_coreswift_connection(state, aid).await {
        Some(c) => c,
        None => {
            tracing::debug!(
                "CoreSwift push skipped ({context_label}): account {aid} not connected"
            );
            return Err(UpstreamError::client(
                "CoreSwift is not connected — store your csk_ key in the Integration Center first",
            ));
        }
    };

    let mut body = Map::new();
    if let Some(v) = lead.first_name.as_ref() {
        body.insert("first_name".into(), json!(v));
    }
    if let Some(v) = lead.last_name.as_ref() {
        body.insert("last_name".into(), json!(v));
    }
    if let Some(v) = lead.full_name.as_ref() {
        body.insert("name".into(), json!(v));
    }
    if let Some(v) = lead.email.as_ref() {
        body.insert("email".into(), json!(v));
    }
    if let Some(v) = lead.phone.as_ref() {
        body.insert("phone".into(), json!(v));
    }
    if let Some(v) = lead.company.as_ref() {
        body.insert("company".into(), json!(v));
    }
    if let Some(v) = lead.notes.as_ref() {
        body.insert("notes".into(), json!(v));
    }
    // Attribution: the hub canonicalises and records this as source / metadata.source_app.
    body.insert("source".into(), json!(SOURCE_APP));
    body.insert("source_app".into(), json!(SOURCE_APP));
    if let Some(s) = lead.source.as_ref() {
        body.insert("capture_source".into(), json!(s));
    }
    if let Some(lid) = list_id.as_ref().filter(|l| !l.trim().is_empty()) {
        body.insert("list_id".into(), json!(lid));
    }
    if !tags.is_empty() {
        body.insert("tags".into(), json!(tags));
    }
    if !fields.is_null() {
        body.insert("fields".into(), fields);
    }

    // The account's Zapier-style field mapping applies to the MANUAL push too, not only to the
    // automatic capture doors: an operator who tests a mapping from the Integration Center must see
    // the same fold the captures do. The fold only fills gaps, so a value the caller supplied wins.
    let settings = load_sync_settings(state, aid).await;
    apply_mapping(&mut body, &settings);

    let url = format!("{base_url}/api/external/contacts");
    let resp = match reqwest::Client::new()
        .post(&url)
        .bearer_auth(&api_key)
        .json(&Value::Object(body))
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("CoreSwift push failed (network) for aid {aid} ({context_label}): {e}");
            return Err(UpstreamError::provider(format!(
                "CoreSwift unreachable at {base_url}: {e}"
            )));
        }
    };

    let status = resp.status();
    if status.is_success() {
        tracing::info!("CoreSwift push OK for aid {aid} ({context_label})");
        Ok(())
    } else {
        let text: String = resp
            .text()
            .await
            .unwrap_or_default()
            .chars()
            .take(300)
            .collect();
        tracing::warn!("CoreSwift push returned {status} for aid {aid} ({context_label}): {text}");
        Err(UpstreamError::provider(format!(
            "CoreSwift returned {status}: {text}"
        )))
    }
}

/// GET {base}{path} with the account's key, returning the hub's JSON body on success. One shared
/// dial for every read proxy (lists, contact-fields, whoami), so the error vocabulary cannot drift.
async fn hub_get_json(state: &AppState, aid: Uuid, path: &str) -> Result<Value, UpstreamError> {
    let (api_key, base_url) = get_coreswift_connection(state, aid).await.ok_or_else(|| {
        UpstreamError::client("CoreSwift is not connected — store your csk_ key first")
    })?;

    let resp = reqwest::Client::new()
        .get(format!("{base_url}{path}"))
        .bearer_auth(&api_key)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| {
            UpstreamError::provider(format!("CoreSwift unreachable at {base_url}: {e}"))
        })?;

    let status = resp.status();
    if !status.is_success() {
        let text: String = resp
            .text()
            .await
            .unwrap_or_default()
            .chars()
            .take(300)
            .collect();
        return Err(UpstreamError::provider(format!(
            "CoreSwift returned {status}: {text}"
        )));
    }

    resp.json::<Value>().await.map_err(|e| {
        UpstreamError::provider(format!(
            "CoreSwift answered {status} but its body was not JSON: {e}"
        ))
    })
}

/// Proxy the hub's list picker: GET {base}/api/external/lists.
pub async fn hub_get_lists(state: &AppState, aid: Uuid) -> Result<Value, UpstreamError> {
    hub_get_json(state, aid, "/api/external/lists").await
}

/// Proxy the hub's contact field catalogue: GET {base}/api/external/contact-fields.
/// This is the right-hand column of the two-column field mapper (kanban t_addbe2d6).
pub async fn hub_get_contact_fields(state: &AppState, aid: Uuid) -> Result<Value, UpstreamError> {
    hub_get_json(state, aid, "/api/external/contact-fields").await
}

/// Proxy the hub's workspace identity: GET {base}/api/external/whoami. The mapper shows
/// "Connected to <workspace>" from this, instead of a bare URL.
pub async fn hub_get_whoami(state: &AppState, aid: Uuid) -> Result<Value, UpstreamError> {
    hub_get_json(state, aid, "/api/external/whoami").await
}

/// Live connection probe used by "Test connection" — hits the hub with the stored key.
pub async fn hub_probe(state: &AppState, aid: Uuid) -> Result<(u16, String), String> {
    let (api_key, base_url) = get_coreswift_connection(state, aid)
        .await
        .ok_or_else(|| "Not connected: store a CoreSwift key first".to_string())?;

    let resp = reqwest::Client::new()
        .get(format!("{base_url}/api/external/lists"))
        .bearer_auth(&api_key)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| format!("CoreSwift unreachable at {base_url}: {e}"))?;

    let code = resp.status().as_u16();
    let body: String = resp
        .text()
        .await
        .unwrap_or_default()
        .chars()
        .take(300)
        .collect();
    Ok((code, body))
}

// ───────────────── per-account sync switch (kanban t_4b20c221) ─────────────────
//
// Port of FunnelSwift's CoreSwift lead-sync switch. Every workspace (account) says FOR ITSELF
// whether its captured leads flow into CoreSwift, into which list, and with which tags. The
// document lives in `accounts.settings` (jsonb) under key `coreswift_sync` — this app has no
// `tenant_settings` table:
//
//     {"enabled": true, "list_id": "<hub list uuid>", "tags": ["vip", "webinar"]}
//
// ABSENT MEANS OFF. A capture is the customer's data, so the default is the quiet one; no backfill
// opts anyone in (see migration 137 for why).

/// The `accounts.settings` key holding an account's automatic-sync switch.
pub const SYNC_SETTINGS_KEY: &str = "coreswift_sync";
/// A workspace may map a handful of tags, not a taxonomy: the hub's tag name is varchar(100).
pub const SYNC_MAX_TAGS: usize = 25;
pub const SYNC_MAX_TAG_CHARS: usize = 100;
/// A workspace maps a handful of fields, not a schema.
pub const SYNC_MAX_MAPPINGS: usize = 30;
pub const SYNC_MAX_FIELD_CHARS: usize = 80;

/// One Zapier-shaped rule: take this value from the WorkflowSwift lead, land it on that CoreSwift
/// field. `from` is `name`/`full_name`, `email`, `phone`, `company`, or `field:<capture answer
/// key>`; `to` is a contact column (`first_name`/`last_name`/`email`/`phone`/`company`) or any
/// other name, which the hub provisions as a custom field on first push.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FieldMapping {
    pub from: String,
    pub to: String,
}

/// An account's automatic lead-sync configuration.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SyncSettings {
    pub enabled: bool,
    /// Hub list every synced lead joins (`GET /api/external/lists` ids).
    pub list_id: Option<String>,
    /// Extra tags applied to every synced lead, on top of the capture's own tags.
    pub tags: Vec<String>,
    /// Field-by-field mapping applied on every push, in order. Empty = the built-in mapping.
    pub mapping: Vec<FieldMapping>,
}

/// Parse the `list_id` arm of a `coreswift_sync` write — the ONE reader the door uses.
///
/// THE DEFECT THIS CLOSES (the trap FunnelSwift closed in t_a5150a75, still open here): the
/// console's list picker's default option is `<option value="">No list — into the CRM only</option>`,
/// so choosing "No list" submits `list_id:""`. The door read every empty string as a malformed id
/// and answered 400, so a workspace that had picked a list could never return to "no list" — a
/// set-only door. Absent / null / empty / whitespace all mean NONE; a non-uuid string is refused,
/// because silently storing one would put every future lead outside the list the customer chose.
pub fn parse_list_id(raw: Option<&Value>) -> Result<Option<String>, String> {
    let Some(v) = raw.filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let text = v.as_str().map(str::trim).ok_or_else(|| {
        "coreswift_sync: `list_id` must be a CoreSwift list id (\"\" for none)".to_string()
    })?;
    if text.is_empty() {
        return Ok(None);
    }
    if Uuid::parse_str(text).is_err() {
        return Err("coreswift_sync: `list_id` must be a CoreSwift list id (uuid)".to_string());
    }
    Ok(Some(text.to_string()))
}

/// Read a stored `coreswift_sync` document. `enabled` accepts either the object form above or a
/// bare boolean, so a hand-written row still reads.
pub fn sync_settings_from_value(v: &Value) -> SyncSettings {
    let enabled = v
        .get("enabled")
        .and_then(|e| e.as_bool())
        .or_else(|| v.as_bool())
        .unwrap_or(false);
    let list_id = v
        .get("list_id")
        .and_then(|l| l.as_str())
        .map(str::trim)
        .filter(|l| !l.is_empty())
        // A list id the hub cannot parse is not a list: it is dropped here rather than sent as a
        // body field, where CoreSwift would ignore it and the lead would silently miss the list.
        .filter(|l| Uuid::parse_str(l).is_ok())
        .map(str::to_string);
    let mut tags: Vec<String> = Vec::new();
    if let Some(arr) = v.get("tags").and_then(|t| t.as_array()) {
        for tag in arr {
            let Some(tag) = tag.as_str().map(str::trim).filter(|t| !t.is_empty()) else {
                continue;
            };
            let tag = tag.chars().take(SYNC_MAX_TAG_CHARS).collect::<String>();
            if !tags.contains(&tag) {
                tags.push(tag);
            }
            if tags.len() >= SYNC_MAX_TAGS {
                break;
            }
        }
    }
    // Zapier-shaped field mapping (David: "they should have zapier like mapping"). Accepts
    // [{"from":"field:company_size","to":"Company Size"}, ...]. A rule missing either side, or one
    // naming a source no door can produce, is dropped here rather than shipped — a half-rule would
    // push a CoreSwift field with no value and read to the operator as "the mapping does nothing".
    let mut mappings: Vec<FieldMapping> = Vec::new();
    if let Some(arr) = v.get("mapping").and_then(|m| m.as_array()) {
        for rule in arr {
            let from = rule
                .get("from")
                .and_then(|s| s.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(SYNC_MAX_FIELD_CHARS).collect::<String>());
            let to = rule
                .get("to")
                .and_then(|s| s.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(SYNC_MAX_FIELD_CHARS).collect::<String>());
            let (Some(from), Some(to)) = (from, to) else {
                continue;
            };
            let known = matches!(
                from.as_str(),
                "name" | "full_name" | "email" | "phone" | "company"
            ) || from.starts_with("field:");
            if !known {
                continue;
            }
            if mappings.iter().any(|m| m.from == from && m.to == to) {
                continue;
            }
            mappings.push(FieldMapping { from, to });
            if mappings.len() >= SYNC_MAX_MAPPINGS {
                break;
            }
        }
    }
    SyncSettings {
        enabled,
        list_id,
        tags,
        mapping: mappings,
    }
}

/// Load an account's sync switch. A read error is treated as OFF and logged: an unreadable switch
/// must never ship an account's leads somewhere the account did not ask for.
pub async fn load_sync_settings(state: &AppState, aid: Uuid) -> SyncSettings {
    // The SCALAR is `Option<Value>`, not `Value`: `settings -> 'coreswift_sync'` is SQL NULL both for
    // an account with no settings document and for one that simply has not connected yet, and a
    // non-Option scalar fails the decode ("unexpected null; try decoding as an `Option`"). Measured
    // live 2026-12-01: every lead capture on a fresh account logged that warning and the CoreSwift
    // key save answered 500 "Database error" (kanban t_26a98918) — the trap is that the annotation
    // `Result<Option<Value>>` around `fetch_optional` types the ROW as Option<Value>, leaving the
    // COLUMN as Value. The turbofish below types the column, so the outer Option is the row.
    let stored: Result<Option<Option<Value>>, sqlx::Error> =
        sqlx::query_scalar::<_, Option<Value>>("SELECT settings -> $2 FROM accounts WHERE id = $1")
            .bind(aid)
            .bind(SYNC_SETTINGS_KEY)
            .fetch_optional(&state.db)
            .await;
    match stored {
        Ok(Some(Some(v))) => sync_settings_from_value(&v),
        Ok(Some(None)) | Ok(None) => SyncSettings::default(),
        Err(e) => {
            tracing::warn!(%aid, "coreswift sync setting unreadable, treating as off: {e}");
            SyncSettings::default()
        }
    }
}

/// Write the NORMALISED switch document into `accounts.settings` under `coreswift_sync`, on the
/// SAME jsonb-merge shape the branding writer uses — so this app has exactly one settings document
/// and one way to write a key of it.
pub async fn write_sync_settings(state: &AppState, aid: Uuid, doc: &Value) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE accounts SET settings = \
         jsonb_set(COALESCE(settings, '{}'::jsonb), ARRAY[$2], $3::jsonb, true) WHERE id = $1",
    )
    .bind(aid)
    .bind(SYNC_SETTINGS_KEY)
    .bind(doc)
    .execute(&state.db)
    .await?;
    Ok(())
}

/// CONNECTING IS THE SWITCH (David's rule, 2026-11-28): when a `coreswift` connection is saved,
/// the account's lead sync defaults ON unless it has already expressed a preference. Called from
/// the provider-key save path, because storing the key IS the enabling event — there is no separate
/// "turn on sync" the customer must find.
///
/// The default fills an ABSENT preference only: no `coreswift_sync` document, or one without an
/// explicit boolean `enabled`. A deliberate `{"enabled": false}` (or a bare boolean `false`) is
/// NEVER reversed — otherwise the next key re-save would silently resume shipping a workspace's
/// leads. Any `list_id`/`tags` already stored are preserved.
pub async fn ensure_coreswift_sync_default(state: &AppState, aid: Uuid) -> Result<(), AppError> {
    // Column typed `Option<Value>` through the turbofish (see load_sync_settings): an account with
    // no `coreswift_sync` key holds SQL NULL there, and decoding that into `Value` failed the
    // whole key save with a 500 (kanban t_26a98918).
    let current: Option<Value> =
        sqlx::query_scalar::<_, Option<Value>>("SELECT settings -> $2 FROM accounts WHERE id = $1")
            .bind(aid)
            .bind(SYNC_SETTINGS_KEY)
            .fetch_optional(&state.db)
            .await?
            .flatten();

    // An explicit boolean `enabled` — the object form `{"enabled": false}` or a hand-written bare
    // boolean — is the account's stated preference; the default must never reverse it.
    if let Some(v) = &current {
        let explicit = v
            .get("enabled")
            .and_then(|e| e.as_bool())
            .or_else(|| v.as_bool());
        if explicit.is_some() {
            return Ok(());
        }
    }

    // No explicit choice: default ON, preserving whatever else is already there.
    let mut doc = match current {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    };
    doc.insert("enabled".to_string(), json!(true));
    write_sync_settings(state, aid, &Value::Object(doc)).await
}

/// True when `email` sits on a reserved/harness domain that must never enter the hub. The fleet's
/// own harness classifier (`probe_addr::harness_domain`) covers the RFC 2606/6761 names plus the
/// swiftsoftware dev domains; `localhost` and `local.coreswift` are the two the mail layer
/// deliberately keeps open (they never resolve) and are added here for the hub boundary.
pub fn is_reserved_test_email(email: &str) -> bool {
    if crate::security::probe_addr::harness_domain(email).is_some() {
        return true;
    }
    let lowered = email.trim().to_ascii_lowercase();
    let Some((_, domain)) = lowered.rsplit_once('@') else {
        return false;
    };
    domain == "localhost"
        || domain == "local.coreswift"
        || domain.ends_with(".localhost")
        || domain.ends_with(".local.coreswift")
}

/// Fold the account's list + extra tags into a hub contact body. A list the CALLER named wins.
fn apply_sync_settings(body: &mut Value, settings: &SyncSettings) {
    let Some(obj) = body.as_object_mut() else {
        return;
    };
    if !obj.contains_key("list_id") {
        if let Some(list_id) = settings.list_id.as_deref() {
            obj.insert("list_id".to_string(), json!(list_id));
        }
    }
    if !settings.tags.is_empty() {
        let mut merged: Vec<Value> = obj
            .get("tags")
            .and_then(|t| t.as_array())
            .cloned()
            .unwrap_or_default();
        for tag in &settings.tags {
            if !merged.iter().any(|t| t.as_str() == Some(tag.as_str())) {
                merged.push(json!(tag));
            }
        }
        obj.insert("tags".to_string(), Value::Array(merged));
    }
    // AFTER list/tags, never behind an early return: a workspace with no extra tags is the normal
    // case, and an early return here would silently disable the mapping for almost everyone.
    apply_mapping(obj, settings);
}

/// Fold the account's Zapier-shaped field mapping into the hub contact body.
///
/// Destinations that are contact columns are written top-level; anything else becomes a CoreSwift
/// custom field, which the hub provisions on first sight. A rule never overwrites a value the
/// capture itself supplied — it fills gaps, so a mapping cannot silently replace a customer's
/// email or the company the form collected.
fn apply_mapping(obj: &mut Map<String, Value>, settings: &SyncSettings) {
    if settings.mapping.is_empty() {
        return;
    }
    let mut fields = obj
        .get("fields")
        .and_then(|f| f.as_object())
        .cloned()
        .unwrap_or_default();
    for rule in &settings.mapping {
        let value: Option<String> = match rule.from.as_str() {
            "name" | "full_name" => {
                let first = obj.get("first_name").and_then(|v| v.as_str()).unwrap_or("");
                let last = obj.get("last_name").and_then(|v| v.as_str()).unwrap_or("");
                let joined = format!("{} {}", first, last).trim().to_string();
                if joined.is_empty() {
                    obj.get("name")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                        .or_else(|| {
                            fields
                                .get("name")
                                .and_then(|v| v.as_str())
                                .map(str::to_string)
                        })
                } else {
                    Some(joined)
                }
            }
            "email" => obj
                .get("email")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            "phone" => obj
                .get("phone")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            "company" => obj
                .get("company")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            src if src.starts_with("field:") => {
                let key = &src["field:".len()..];
                fields.get(key).and_then(|v| match v {
                    Value::String(s) => Some(s.clone()),
                    Value::Null => None,
                    other => Some(other.to_string().trim_matches('"').to_string()),
                })
            }
            _ => None,
        };
        let Some(value) = value.filter(|v| !v.trim().is_empty()) else {
            continue;
        };
        match rule.to.as_str() {
            "first_name" | "last_name" | "email" | "phone" | "company" => {
                let occupied = obj
                    .get(rule.to.as_str())
                    .map(|v| {
                        !v.is_null() && v.as_str().map(|s| !s.trim().is_empty()).unwrap_or(true)
                    })
                    .unwrap_or(false);
                if !occupied {
                    obj.insert(rule.to.clone(), Value::String(value));
                }
            }
            _ => {
                fields.insert(rule.to.clone(), Value::String(value));
            }
        }
    }
    if !fields.is_empty() {
        obj.insert("fields".to_string(), Value::Object(fields));
    }
}

/// The hub contact body for a captured lead (`POST /api/external/contacts`): first/last name,
/// email, phone, company, `source_app`, the derived tags, and `fields` for the extra data points.
fn capture_sync_body(lead: &CapturedLead, tags: Vec<String>, fields: Value) -> Value {
    let mut body = Map::new();
    if let Some(f) = lead
        .first_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        body.insert("first_name".into(), json!(f));
    }
    if let Some(l) = lead
        .last_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        body.insert("last_name".into(), json!(l));
    }
    if let Some(n) = lead
        .full_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        body.insert("name".into(), json!(n));
    }
    if let Some(v) = lead
        .email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        body.insert("email".into(), json!(v));
    }
    if let Some(v) = lead
        .phone
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        body.insert("phone".into(), json!(v));
    }
    if let Some(v) = lead
        .company
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        body.insert("company".into(), json!(v));
    }
    body.insert("source_app".into(), json!(SOURCE_APP));
    body.insert("tags".into(), json!(tags));
    if !fields.is_null() {
        body.insert("fields".into(), fields);
    }
    Value::Object(body)
}

/// POST an already-built hub contact body. The connection is resolved HERE, per attempt, so a
/// retried row honours a rotated key or a corrected base URL instead of the one it was queued
/// with. `Ok(false)` = the account has no usable CoreSwift credential (nothing to post to).
async fn push_body_to_hub(state: &AppState, aid: Uuid, body: &Value) -> Result<bool, String> {
    let Some((api_key, base_url)) = get_coreswift_connection(state, aid).await else {
        tracing::debug!("[coreswift] lead push skipped: CoreSwift not connected for account {aid}");
        return Ok(false);
    };

    let resp = reqwest::Client::new()
        .post(format!("{base_url}/api/external/contacts"))
        .bearer_auth(&api_key)
        .json(body)
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| format!("CoreSwift contact push failed: {e}"))?;

    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(format!("CoreSwift contact push returned {status}: {text}"));
    }
    tracing::info!("[coreswift] lead pushed to hub {base_url} (account {aid})");
    Ok(true)
}

// ───────────────────────── durable retry ─────────────────────────
//
// The capture push is fire-and-forget. A hub that answers 502 during a deploy window leaves the
// lead local with a log line and nothing that ever tries again. A failed push is queued in
// `coreswift_push_queue` (migration 137) and this worker re-posts it.

/// How often the worker looks for due rows.
const PUSH_SWEEP_INTERVAL_SECS: u64 = 60;
/// Rows claimed per sweep, so one sweep cannot sit in the request path for minutes.
const PUSH_SWEEP_BATCH: usize = 20;
/// A credential the hub REFUSED is not a hub outage: retry at the hour ceiling without spending
/// the attempt budget, and say what to do.
const REJECTED_RETRY_SECS: i64 = 3600;
/// Outbound contract §5 — the fleet retry ladder: 1m, 5m, 30m, 2h, 6h. Five attempts, then the row
/// is `failed` and stays visible; nothing is retried forever. (Same ladder as the IncentiveSwift
/// reference `quiz_delivery.rs`.)
const PUSH_RETRY_SECONDS: [i64; 5] = [60, 300, 1800, 7200, 21600];
/// The hub's own refusal sentence, recorded on the lead so the customer knows what to do.
const REJECTED_PLAIN: &str = "CoreSwift refused this workspace's key - reconnect CoreSwift in Settings > Integrations; this lead stays queued and syncs once the new key is accepted";

fn push_backoff_secs(attempt: i32) -> i64 {
    PUSH_RETRY_SECONDS[(attempt - 1).clamp(0, PUSH_RETRY_SECONDS.len() as i32 - 1) as usize]
}

fn credential_rejection(err: &str) -> bool {
    err.contains("returned 401") || err.contains("returned 403")
}

fn push_reason(err: &str) -> String {
    if credential_rejection(err) {
        REJECTED_PLAIN.to_string()
    } else {
        err.to_string()
    }
}

fn push_delay_secs(attempt: i32, reason: &str) -> i64 {
    if reason == REJECTED_PLAIN {
        REJECTED_RETRY_SECS
    } else {
        push_backoff_secs(attempt)
    }
}

/// Record what happened to ONE lead's sync, on the lead itself (migration 137). The customer opens
/// the lead, not the app log. Best effort: failing to record an outcome must never fail the capture.
async fn record_sync(db: &sqlx::PgPool, lead_id: Option<Uuid>, status: &str, detail: Option<&str>) {
    let Some(lead_id) = lead_id else {
        return;
    };
    let detail: Option<String> = detail.map(|d| d.chars().take(500).collect());
    let written = sqlx::query(
        "UPDATE leads SET coreswift_sync_status = $2, coreswift_sync_detail = $3, \
         coreswift_synced_at = CASE WHEN $2 = 'pushed' THEN now() ELSE coreswift_synced_at END \
         WHERE id = $1",
    )
    .bind(lead_id)
    .bind(status)
    .bind(detail)
    .execute(db)
    .await;
    if let Err(e) = written {
        tracing::warn!(%lead_id, "coreswift sync outcome not recorded: {e}");
    }
}

/// Record a push the hub refused, so it is retried instead of dropped.
async fn enqueue_push(
    db: &sqlx::PgPool,
    aid: Uuid,
    lead_id: Option<Uuid>,
    body: &Value,
    error: &str,
    delay_secs: i64,
) {
    let reason: String = error.chars().take(500).collect();
    // Outbound contract §2: mint the idempotency key when the delivery event is queued, so a
    // re-enqueue of the same failure can never mint two deliveries (the UNIQUE column enforces it).
    let event_id = Uuid::new_v4();
    let inserted = sqlx::query(
        "INSERT INTO coreswift_push_queue (tenant_id, event_id, payload, last_error, next_retry_at, lead_id) \
         VALUES ($1, $2, $3, $4, now() + make_interval(secs => $5), $6)",
    )
    .bind(aid)
    .bind(event_id)
    .bind(body)
    .bind(&reason)
    .bind(delay_secs as f64)
    .bind(lead_id)
    .execute(db)
    .await;
    match inserted {
        Ok(_) => tracing::warn!(%aid, "coreswift push queued for retry after: {reason}"),
        Err(e) => tracing::error!(
            %aid,
            "coreswift push NOT queued ({e}) — the hub refused with: {reason}"
        ),
    }
}

/// Fire-and-forget wrapper for the capture door: the customer's submission must never fail or slow
/// down because the hub is missing, slow or broken. A real failure is queued AND recorded on the
/// lead. A workspace whose switch is OFF (or absent — the default) does nothing at all here, not
/// even a settings write.
#[allow(clippy::too_many_arguments)]
pub fn spawn_lead_push(
    state: AppState,
    aid: Uuid,
    lead_id: Uuid,
    lead: CapturedLead,
    workflow_id: Option<Uuid>,
    surface_id: Option<Uuid>,
    status: Option<String>,
) {
    spawn_capture_push_inner(
        state,
        aid,
        Some(lead_id),
        lead,
        workflow_id,
        surface_id,
        status,
    );
}

/// A capture door that keeps no `leads` row of its own — the inbound `/api/v1/incoming` webhook
/// records a workflow instance, not a lead. Same switch, same queue, same retry as every other
/// capture; there is simply no row to stamp the outcome on (`lead_id: None`).
pub fn spawn_capture_push(
    state: AppState,
    aid: Uuid,
    lead: CapturedLead,
    workflow_id: Option<Uuid>,
    surface_id: Option<Uuid>,
    status: Option<String>,
) {
    spawn_capture_push_inner(state, aid, None, lead, workflow_id, surface_id, status);
}

#[allow(clippy::too_many_arguments)]
fn spawn_capture_push_inner(
    state: AppState,
    aid: Uuid,
    lead_id: Option<Uuid>,
    lead: CapturedLead,
    workflow_id: Option<Uuid>,
    surface_id: Option<Uuid>,
    status: Option<String>,
) {
    tokio::spawn(async move {
        crate::db::tenant_scope(aid, async move {
            let settings = load_sync_settings(&state, aid).await;
            if !settings.enabled {
                tracing::debug!(%aid, "coreswift sync off for this account; capture stays local");
                return;
            }

            if !lead.is_pushable() {
                record_sync(
                    &state.db,
                    lead_id,
                    "skipped",
                    Some("nothing to identify the lead"),
                )
                .await;
                return;
            }
            if let Some(email) = lead.email.as_deref() {
                if is_reserved_test_email(email) {
                    record_sync(
                        &state.db,
                        lead_id,
                        "skipped",
                        Some("reserved test address stays out of the hub"),
                    )
                    .await;
                    return;
                }
            }

            // The interest is what the customer actually responded to — the workflow's own name —
            // carried verbatim as a tag, never renamed into a marketing vocabulary. Extra data points
            // go in `fields` (the hub auto-provisions them as custom fields).
            let workflow_name: Option<String> = match workflow_id {
                Some(ws) => {
                    sqlx::query_scalar::<_, String>("SELECT name FROM workflows WHERE id = $1")
                        .bind(ws)
                        .fetch_optional(&state.db)
                        .await
                        .ok()
                        .flatten()
                        .map(|n| n.trim().to_string())
                        .filter(|n| !n.is_empty())
                }
                None => None,
            };
            let mut fields = serde_json::Map::new();
            // Arbitrary form answers go in FIRST, so a configured `field:<answer key>` mapping rule
            // finds them in `fields`. The synthetic keys below are inserted AFTER, so they stay
            // authoritative over any answer that happens to share their name.
            for (key, value) in &lead.custom_fields {
                fields.insert(key.clone(), value.clone());
            }
            if let Some(ws) = workflow_id {
                fields.insert("workflow_id".into(), json!(ws.to_string()));
            }
            if let Some(name) = workflow_name.as_deref() {
                fields.insert("workflow".into(), json!(name));
            }
            if let Some(s) = surface_id {
                fields.insert("surface_id".into(), json!(s.to_string()));
            }
            if let Some(s) = status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                fields.insert("status".into(), json!(s));
            }
            if let Some(n) = lead
                .notes
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                fields.insert("notes".into(), json!(n));
            }

            let mut tags: Vec<String> = vec![
                "workflowswift-lead".to_string(),
                "source:workflowswift".to_string(),
            ];
            if let Some(src) = lead
                .source
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                tags.push(format!("workflowswift:{src}"));
            }
            // The workflow name is the interest tag.
            if let Some(name) = workflow_name.as_deref() {
                tags.push(name.to_string());
            }
            // The lead's own tag names, verbatim, if any are assigned (tag_assignments -> tags).
            if let Ok(rows) = sqlx::query_as::<_, (String,)>(
                "SELECT t.name FROM tags t JOIN tag_assignments ta ON ta.tag_id = t.id \
             WHERE ta.entity_type = 'lead' AND ta.entity_id = $1",
            )
            .bind(lead_id)
            .fetch_all(&state.db)
            .await
            {
                for (name,) in rows {
                    tags.push(name);
                }
            }

            // Copy trimmed, non-empty, first-seen-wins (dedup only collapses consecutive repeats).
            let mut unique: Vec<String> = Vec::new();
            for tag in tags {
                let tag = tag.trim().to_string();
                if !tag.is_empty() && !unique.contains(&tag) {
                    unique.push(tag);
                }
            }

            let mut body = capture_sync_body(&lead, unique, Value::Object(fields));
            apply_sync_settings(&mut body, &settings);

            match push_body_to_hub(&state, aid, &body).await {
                Ok(true) => record_sync(&state.db, lead_id, "pushed", None).await,
                Ok(false) => {
                    record_sync(
                        &state.db,
                        lead_id,
                        "skipped",
                        Some("CoreSwift is not connected for this account"),
                    )
                    .await
                }
                Err(e) => {
                    let reason = push_reason(&e);
                    enqueue_push(
                        &state.db,
                        aid,
                        lead_id,
                        &body,
                        &reason,
                        push_delay_secs(1, &reason),
                    )
                    .await;
                    record_sync(&state.db, lead_id, "failed", Some(&reason)).await;
                }
            }
        })
        .await
    });
}

/// Boot-time worker: retries queued pushes. Started from `main` next to the other background
/// tasks; a failure inside one sweep is logged and the loop continues.
pub fn spawn_push_retry_worker(state: AppState) {
    tokio::spawn(async move {
        crate::db::service_scope(async move {
            let mut ticker =
                tokio::time::interval(std::time::Duration::from_secs(PUSH_SWEEP_INTERVAL_SECS));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                match sweep_pushes_once(&state).await {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(retried = n, "coreswift push sweep"),
                    Err(e) => tracing::warn!(error = %e, "coreswift push sweep failed"),
                }
            }
        })
        .await
    });
}

/// Claims and re-sends at most `PUSH_SWEEP_BATCH` due rows. The claim is a `FOR UPDATE SKIP
/// LOCKED` select plus a conditional status update, so two workers never take the same row.
async fn sweep_pushes_once(state: &AppState) -> Result<usize, sqlx::Error> {
    let mut handled = 0usize;
    while handled < PUSH_SWEEP_BATCH {
        let mut tx = state.db.begin().await?;
        let claimed: Option<(Uuid, Uuid, Value, i32, i32, Option<Uuid>)> = sqlx::query_as(
            "SELECT id, tenant_id, payload, attempt, max_attempts, lead_id FROM coreswift_push_queue \
             WHERE status = 'pending' AND attempt < max_attempts \
               AND (next_retry_at IS NULL OR next_retry_at <= now()) \
             ORDER BY created_at ASC LIMIT 1 FOR UPDATE SKIP LOCKED",
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some((id, aid, payload, attempt, max_attempts, lead_id)) = claimed else {
            tx.commit().await?;
            break;
        };
        let taken = sqlx::query(
            "UPDATE coreswift_push_queue SET status = 'sending', attempt = attempt + 1 \
             WHERE id = $1 AND status = 'pending'",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        if taken.rows_affected() == 0 {
            continue;
        }

        let attempted = attempt + 1;

        // A QUEUED CAPTURE FOR AN ACCOUNT THAT NO LONGER EXISTS HAS NOWHERE TO GO. Retire the row
        // once with the true reason.
        let account_alive: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM accounts WHERE id = $1)")
                .bind(aid)
                .fetch_one(&state.db)
                .await?;
        if !account_alive {
            sqlx::query(
                "UPDATE coreswift_push_queue SET status = 'cancelled', last_error = $2 \
                 WHERE id = $1",
            )
            .bind(id)
            .bind("the account was deleted, so this capture has nowhere to go")
            .execute(&state.db)
            .await?;
            handled += 1;
            continue;
        }

        let reason: Option<String> = match push_body_to_hub(state, aid, &payload).await {
            Ok(true) => None,
            Ok(false) => Some("CoreSwift is not connected for this account".to_string()),
            Err(e) => Some(push_reason(&e)),
        };
        // A rejected credential keeps retrying (hourly) after the customer reconnects; resetting
        // the counter stops a revoked key from exhausting max_attempts and parking live contacts.
        let rejected = reason.as_deref() == Some(REJECTED_PLAIN);
        if rejected {
            let _ = sqlx::query("UPDATE coreswift_push_queue SET attempt = 0 WHERE id = $1")
                .bind(id)
                .execute(&state.db)
                .await;
        }

        match reason {
            None => {
                sqlx::query(
                    "UPDATE coreswift_push_queue SET status = 'sent', sent_at = now(), \
                     last_error = NULL WHERE id = $1",
                )
                .bind(id)
                .execute(&state.db)
                .await?;
                record_sync(&state.db, lead_id, "pushed", None).await;
            }
            Some(reason) => {
                let exhausted = attempted >= max_attempts && !rejected;
                let delay = push_delay_secs(attempted, &reason);
                sqlx::query(
                    "UPDATE coreswift_push_queue \
                     SET status = CASE WHEN $2 THEN 'failed' ELSE 'pending' END, \
                         last_error = $3, next_retry_at = now() + make_interval(secs => $4) \
                     WHERE id = $1",
                )
                .bind(id)
                .bind(exhausted)
                .bind(reason.chars().take(500).collect::<String>())
                .bind(delay as f64)
                .execute(&state.db)
                .await?;
                record_sync(&state.db, lead_id, "failed", Some(&reason)).await;
            }
        }
        handled += 1;
    }
    Ok(handled)
}
