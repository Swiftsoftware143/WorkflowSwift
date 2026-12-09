//! Unified versioned envelope encryption for every credential column in the app.
//!
//! This is PART-B step 8: it replaces the two ad-hoc schemes the audit flagged —
//!
//!   * `provider_key_crypto` — `pgp_sym_encrypt` under `PROVIDER_KEY_ENC_SECRET`, with the
//!     encrypt run *inside* the DB (the key is passed as a bind, so a dump + the env var is
//!     plaintext; the D5-rejected pattern), and
//!   * `secret_box` / `private_email::encryption` — AES-256-GCM whose master is *derived from*
//!     `JWT_SECRET` (a single, un-versioned master).
//!
//! with ONE scheme: AES-256-GCM in the application, under a **versioned data-encryption key (DEK)**
//! that lives only in the process environment (`DATA_ENC_KEY_V<n>`, 64 hex chars = 32 bytes),
//! never in the database. Rotation is a version bump + re-encrypt, not a re-derive.
//!
//! # Ciphertext format
//!
//! ```text
//! enc:v2:<version>:<base64( nonce[12] || ciphertext )>
//! ```
//!
//! * `<version>` is the `SMALLINT` DEK version and mirrors the `key_version` column the migration
//!   adds to each credential table. It rides *inside* the value so a read is self-describing
//!   (the reader never has to fetch `key_version` separately).
//! * Key derivation is **tenant-scoped** when a tenant is supplied:
//!   `key = SHA256(dek_bytes || ":" || tenant_id)`, so a row copied into another tenant's row
//!   cannot be opened. The unscoped form (`key = SHA256(dek_bytes)`) is reserved for the global
//!   config that has no tenant (`admin_settings`, the platform-level `payment_providers` keys).
//! * An `enc:v1:` value is a LEGACY row (pgp_sym or the old JWT_SECRET-derived AES). [`rewrap_legacy`]
//!   converges those to `enc:v2:` before the app serves; the runtime readers in the adapters also
//!   keep a legacy arm so a not-yet-converged row never 500s.

use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use rand::Rng;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::collections::BTreeMap;
use uuid::Uuid;

/// Prefix for the NEW unified envelope.
pub const ENC_PREFIX: &str = "enc:v2:";
/// Prefix for every legacy scheme (pgp_sym and JWT_SECRET-derived AES both used it).
pub const LEGACY_PREFIX: &str = "enc:v1:";

/// Env var naming a specific DEK version. `DATA_ENC_KEY_V1`, `DATA_ENC_KEY_V2`, …
const KEY_ENV_PREFIX: &str = "DATA_ENC_KEY_V";
/// Env var naming the version new writes seal under (defaults to the highest configured `V<n>`).
const ACTIVE_ENV: &str = "DATA_ENC_KEY_ACTIVE";
/// A DEK must decode to exactly 32 bytes (64 hex chars).
const DEK_HEX_LEN: usize = 64;

/// Read the version -> raw DEK bytes map from the environment. Re-parsed on each call so the
/// registry never goes stale (and so tests can install a DEK by setting an env var).
fn parse_deks() -> BTreeMap<i16, [u8; 32]> {
    let mut map = BTreeMap::new();
    for (key, value) in std::env::vars() {
        let Some(suffix) = key.strip_prefix(KEY_ENV_PREFIX) else {
            continue;
        };
        let Ok(version) = suffix.parse::<i16>() else {
            continue;
        };
        let value = value.trim();
        if value.len() != DEK_HEX_LEN {
            tracing::error!(
                version,
                len = value.len(),
                "DATA_ENC_KEY_V{} is not 64 hex chars — ignoring it (credential writes fail closed until it is)",
                version
            );
            continue;
        }
        let Some(bytes) = decode_hex(value) else {
            tracing::error!(
                version,
                "DATA_ENC_KEY_V{} is not valid hex — ignoring it",
                version
            );
            continue;
        };
        map.insert(version, bytes);
    }
    map
}

fn decode_hex(s: &str) -> Option<[u8; 32]> {
    let bytes = hex::decode(s).ok()?;
    if bytes.len() != 32 {
        return None;
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Some(out)
}

/// The raw DEK bytes for a version, or `None` if that version is not configured.
pub fn dek_for(version: i16) -> Option<[u8; 32]> {
    parse_deks().get(&version).copied()
}

/// The version new writes seal under: `DATA_ENC_KEY_ACTIVE`, else the highest configured `V<n>`.
pub fn active_version() -> Option<i16> {
    if let Ok(raw) = std::env::var(ACTIVE_ENV) {
        if let Ok(v) = raw.trim().parse::<i16>() {
            if dek_for(v).is_some() {
                return Some(v);
            }
        }
    }
    parse_deks().keys().next_back().copied()
}

/// Is at least one DEK configured? Writes fail closed when this is false.
pub fn is_configured() -> bool {
    active_version().is_some()
}

/// Is this value sealed by ANY of the app's envelopes (new or legacy)?
pub fn is_sealed(stored: &str) -> bool {
    stored.starts_with(ENC_PREFIX) || stored.starts_with(LEGACY_PREFIX)
}

/// The DEK version a stored value was sealed under (from its prefix), if it is a new-envelope value.
pub fn version_of(stored: &str) -> Option<i16> {
    let body = stored.strip_prefix(ENC_PREFIX)?;
    let (v, _) = body.split_once(':')?;
    v.parse::<i16>().ok()
}

fn derive_key(dek: &[u8; 32], tenant: Option<Uuid>) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(dek);
    if let Some(t) = tenant {
        hasher.update(b":");
        hasher.update(t.as_bytes());
    }
    let hash = hasher.finalize();
    let mut key = [0u8; 32];
    key.copy_from_slice(&hash);
    key
}

fn aes_seal(dek: &[u8; 32], tenant: Option<Uuid>, plaintext: &[u8]) -> Result<String, String> {
    let key = derive_key(dek, tenant);
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| format!("cipher init: {e}"))?;
    let mut nonce_bytes = [0u8; 12];
    rand::thread_rng().fill(&mut nonce_bytes);
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce_bytes), plaintext)
        .map_err(|e| format!("encrypt: {e}"))?;
    let mut combined = nonce_bytes.to_vec();
    combined.extend_from_slice(&ciphertext);
    Ok(BASE64.encode(&combined))
}

fn aes_open(dek: &[u8; 32], tenant: Option<Uuid>, body_b64: &str) -> Result<String, String> {
    let key = derive_key(dek, tenant);
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| format!("cipher init: {e}"))?;
    let combined = BASE64
        .decode(body_b64)
        .map_err(|e| format!("base64 decode: {e}"))?;
    if combined.len() < 12 {
        return Err("ciphertext too short".into());
    }
    let (nonce_bytes, ciphertext) = combined.split_at(12);
    let plaintext = cipher
        .decrypt(Nonce::from_slice(nonce_bytes), ciphertext)
        .map_err(|e| format!("decrypt: {e}"))?;
    String::from_utf8(plaintext).map_err(|e| format!("utf8: {e}"))
}

/// Seal a credential under the ACTIVE version. Returns the sealed value and the version it used
/// (callers that stamp a `key_version` column bind the returned version).
pub fn seal(tenant: Option<Uuid>, plaintext: &str) -> Result<(String, i16), String> {
    if plaintext.is_empty() {
        return Ok((String::new(), active_version().unwrap_or(1)));
    }
    let version = active_version().ok_or_else(|| {
        "no DATA_ENC_KEY_V<n> is configured: refusing to encrypt a credential".to_string()
    })?;
    let dek = dek_for(version).ok_or_else(|| {
        format!("DATA_ENC_KEY_V{version} is not configured: refusing to encrypt a credential")
    })?;
    let body = aes_seal(&dek, tenant, plaintext.as_bytes())?;
    Ok((format!("{ENC_PREFIX}{version}:{body}"), version))
}

/// Seal a credential under a SPECIFIC version (used by the rotation drill to re-encrypt under N+1).
pub fn seal_with(tenant: Option<Uuid>, version: i16, plaintext: &str) -> Result<String, String> {
    if plaintext.is_empty() {
        return Ok(String::new());
    }
    let dek =
        dek_for(version).ok_or_else(|| format!("DATA_ENC_KEY_V{version} is not configured"))?;
    let body = aes_seal(&dek, tenant, plaintext.as_bytes())?;
    Ok(format!("{ENC_PREFIX}{version}:{body}"))
}

/// Open a new-envelope (`enc:v2:`) value, using the version embedded in the prefix. A value with
/// no `enc:v2:` prefix is returned unchanged (the caller's legacy/plaintext arm decides the rest).
pub fn open(tenant: Option<Uuid>, stored: &str) -> Result<String, String> {
    let Some(body) = stored.strip_prefix(ENC_PREFIX) else {
        return Ok(stored.to_string());
    };
    let (v, b64) = body
        .split_once(':')
        .ok_or_else(|| "malformed enc:v2 value (no version separator)".to_string())?;
    let version = v
        .parse::<i16>()
        .map_err(|_| format!("malformed enc:v2 version: {v}"))?;
    let dek = dek_for(version).ok_or_else(|| {
        format!("DATA_ENC_KEY_V{version} is not configured — cannot open a value sealed under it")
    })?;
    aes_open(&dek, tenant, b64)
}

// ── Legacy decryptors (used ONLY by the re-wrap, and by the adapter readers as a fallback) ──────

/// Decrypt a LEGACY `enc:v1:` value that was sealed with pgcrypto `pgp_sym_encrypt` under
/// `PROVIDER_KEY_ENC_SECRET`. This is the pre-step-8 `provider_key_crypto` scheme.
pub async fn legacy_pgp_sym_open<'e, E>(exec: E, stored: &str) -> Result<String, String>
where
    E: sqlx::Executor<'e, Database = sqlx::Postgres>,
{
    let key = std::env::var("PROVIDER_KEY_ENC_SECRET").map_err(|_| {
        "PROVIDER_KEY_ENC_SECRET is not set — cannot open a legacy pgp_sym row".to_string()
    })?;
    let b64 = stored.strip_prefix(LEGACY_PREFIX).unwrap_or(stored);
    let plaintext: String =
        sqlx::query_scalar("SELECT pgp_sym_decrypt(decode($1, 'base64'), $2::text)")
            .bind(b64)
            .bind(key)
            .fetch_one(exec)
            .await
            .map_err(|e| format!("legacy pgp_sym decrypt: {e}"))?;
    Ok(plaintext)
}

/// Decrypt a LEGACY `enc:v1:` value that was sealed by `secret_box` (AES-256-GCM under
/// `SHA256(master || ":" || tenant_id)`, master = `ADASWIFT_SECRET` or the `JWT_SECRET` domain
/// derivation). Delegates to the existing `private_email::encryption` module, which is the one
/// place that derivation has always lived.
pub fn legacy_aes_open(tenant: Option<Uuid>, stored: &str) -> Result<String, String> {
    let body = stored.strip_prefix(LEGACY_PREFIX).unwrap_or(stored);
    // The old reader was tenant-scoped and required a tenant; the global config never used this
    // scheme, so a missing tenant is an error rather than a wrong-key guess.
    let tenant = tenant.ok_or_else(|| "legacy AES value requires a tenant scope".to_string())?;
    crate::private_email::encryption::decrypt_api_key(tenant, body)
}

// ── One-time re-wrap: converge every legacy row onto the new envelope ──────────────────────────

/// Result of a re-wrap pass.
#[derive(Debug, Default)]
pub struct RewrapReport {
    /// (table, rows rewritten) in deterministic order.
    pub tables: Vec<(String, usize)>,
    /// Rows that could not be re-wrapped (decrypt or round-trip failed). These are left untouched
    /// so the app keeps reading them through the legacy arm instead of destroying a credential.
    pub failures: usize,
}

impl RewrapReport {
    pub fn total(&self) -> usize {
        self.tables.iter().map(|(_, n)| *n).sum()
    }
    fn record(&mut self, table: &str, n: usize) {
        if n > 0 {
            self.tables.push((table.to_string(), n));
        }
    }
}

/// Re-wrap a single text credential column (unscoped pgp_sym scheme) under the active version.
/// The SQL is assembled at COMPILE TIME (`concat!`) from literal identifiers — the gate-sanctioned
/// shape — never built at run time.
macro_rules! rewrap_pgp_text {
    ($pool:expr, $table:literal, $id:literal, $col:literal, $report:expr) => {{
        let sel: &str = concat!(
            "SELECT ",
            $id,
            ", ",
            $col,
            " FROM ",
            $table,
            " WHERE ",
            $col,
            " LIKE 'enc:v1:%'"
        );
        let upd: &str = concat!(
            "UPDATE ",
            $table,
            " SET ",
            $col,
            " = $1, key_version = $2 WHERE ",
            $id,
            " = $3"
        );
        rewrap_pgp_text_impl($pool, $table, sel, upd, $report).await
    }};
}

async fn rewrap_pgp_text_impl(
    pool: &PgPool,
    table: &str,
    select_sql: &str,
    update_sql: &str,
    report: &mut RewrapReport,
) -> Result<(), String> {
    let rows: Vec<(Uuid, String)> = sqlx::query_as(select_sql)
        .fetch_all(pool)
        .await
        .map_err(|e| format!("{table}: select {e}"))?;
    let mut n = 0usize;
    for (id, stored) in rows {
        let plain = match legacy_pgp_sym_open(pool, &stored).await {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(table, id = %id, error = %e, "re-wrap: legacy pgp_sym open failed; leaving row");
                report.failures += 1;
                continue;
            }
        };
        let (new_val, version) = seal(None, &plain).map_err(|e| format!("{table}: seal {e}"))?;
        let roundtrip = open(None, &new_val).map_err(|e| format!("{table}: roundtrip {e}"))?;
        if roundtrip != plain {
            report.failures += 1;
            tracing::warn!(table, id = %id, "re-wrap: round-trip mismatch; leaving row");
            continue;
        }
        sqlx::query(update_sql)
            .bind(&new_val)
            .bind(version)
            .bind(id)
            .execute(pool)
            .await
            .map_err(|e| format!("{table}: update {e}"))?;
        n += 1;
    }
    report.record(table, n);
    Ok(())
}

/// Re-wrap a single text credential column (tenant-scoped AES scheme) under the active version.
/// SQL assembled at compile time (`concat!`), same as [`rewrap_pgp_text`].
macro_rules! rewrap_aes_text {
    ($pool:expr, $table:literal, $id:literal, $tenant:literal, $col:literal, $report:expr) => {{
        let sel: &str = concat!(
            "SELECT ",
            $id,
            ", ",
            $tenant,
            ", ",
            $col,
            " FROM ",
            $table,
            " WHERE ",
            $col,
            " LIKE 'enc:v1:%'"
        );
        let upd: &str = concat!(
            "UPDATE ",
            $table,
            " SET ",
            $col,
            " = $1, key_version = $2 WHERE ",
            $id,
            " = $3"
        );
        rewrap_aes_text_impl($pool, $table, sel, upd, $report).await
    }};
}

async fn rewrap_aes_text_impl(
    pool: &PgPool,
    table: &str,
    select_sql: &str,
    update_sql: &str,
    report: &mut RewrapReport,
) -> Result<(), String> {
    let rows: Vec<(Uuid, Uuid, String)> = sqlx::query_as(select_sql)
        .fetch_all(pool)
        .await
        .map_err(|e| format!("{table}: select {e}"))?;
    let mut n = 0usize;
    for (id, tenant, stored) in rows {
        let plain = match legacy_aes_open(Some(tenant), &stored) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(table, id = %id, error = %e, "re-wrap: legacy AES open failed; leaving row");
                report.failures += 1;
                continue;
            }
        };
        let (new_val, version) =
            seal(Some(tenant), &plain).map_err(|e| format!("{table}: seal {e}"))?;
        let roundtrip =
            open(Some(tenant), &new_val).map_err(|e| format!("{table}: roundtrip {e}"))?;
        if roundtrip != plain {
            report.failures += 1;
            tracing::warn!(table, id = %id, "re-wrap: round-trip mismatch; leaving row");
            continue;
        }
        sqlx::query(update_sql)
            .bind(&new_val)
            .bind(version)
            .bind(id)
            .execute(pool)
            .await
            .map_err(|e| format!("{table}: update {e}"))?;
        n += 1;
    }
    report.record(table, n);
    Ok(())
}

/// Re-wrap the per-field sealed strings inside `provider_keys.secrets`. Every `enc:v1:` string field
/// is opened with the pgp_sym legacy path, re-sealed, round-trip-verified, and written back.
/// The SQL is a compile-time literal (the only jsonb credential map in the app).
async fn rewrap_jsonb_fields(pool: &PgPool, report: &mut RewrapReport) -> Result<(), String> {
    const SEL: &str = "SELECT id, secrets FROM provider_keys WHERE secrets IS NOT NULL";
    const UPD: &str = "UPDATE provider_keys SET secrets = $1 WHERE id = $2";
    const TABLE: &str = "provider_keys";
    let rows: Vec<(Uuid, serde_json::Value)> = sqlx::query_as(SEL)
        .fetch_all(pool)
        .await
        .map_err(|e| format!("{TABLE}: select {e}"))?;
    let mut n = 0usize;
    for (id, mut value) in rows {
        let Some(obj) = value.as_object_mut() else {
            continue;
        };
        let mut changed = false;
        let mut failed = false;
        for (field, val) in obj.iter_mut() {
            let Some(stored) = val.as_str() else { continue };
            if !stored.starts_with(LEGACY_PREFIX) {
                continue;
            }
            let plain = match legacy_pgp_sym_open(pool, stored).await {
                Ok(p) => p,
                Err(e) => {
                    tracing::warn!(table = TABLE, id = %id, field, error = %e, "re-wrap: legacy open failed");
                    failed = true;
                    continue;
                }
            };
            let (new_val, _) = seal(None, &plain).map_err(|e| format!("{TABLE}: seal {e}"))?;
            let roundtrip = open(None, &new_val).map_err(|e| format!("{TABLE}: roundtrip {e}"))?;
            if roundtrip != plain {
                tracing::warn!(table = TABLE, id = %id, field, "re-wrap: round-trip mismatch");
                failed = true;
                continue;
            }
            *val = serde_json::Value::String(new_val);
            changed = true;
        }
        if failed {
            report.failures += 1;
        }
        if changed {
            sqlx::query(UPD)
                .bind(&value)
                .bind(id)
                .execute(pool)
                .await
                .map_err(|e| format!("{TABLE}: update {e}"))?;
            n += 1;
        }
    }
    report.record(TABLE, n);
    Ok(())
}

/// Re-wrap the `admin_settings` `email` and `sms` objects (key/value rows, global, no key_version
/// column). Each secret field that is still `enc:v1:` is opened, re-sealed and verified.
async fn rewrap_admin_settings(pool: &PgPool, report: &mut RewrapReport) -> Result<(), String> {
    // (key, secret fields) pairs for the two credential-bearing settings rows.
    let keys: [(&str, &[&str]); 2] = [
        ("email", crate::email::CONFIG_SECRET_FIELDS.as_slice()),
        ("sms", crate::sms::CONFIG_SECRET_FIELDS.as_slice()),
    ];
    let mut n = 0usize;
    for (key, fields) in keys {
        let row: Option<serde_json::Value> =
            sqlx::query_scalar("SELECT value FROM admin_settings WHERE key = $1")
                .bind(key)
                .fetch_optional(pool)
                .await
                .map_err(|e| format!("admin_settings.{key}: select {e}"))?;
        let Some(mut value) = row else { continue };
        let Some(obj) = value.as_object_mut() else {
            continue;
        };
        let mut changed = false;
        for field in fields.iter() {
            let Some(v) = obj.get_mut(*field) else {
                continue;
            };
            let Some(stored) = v.as_str().map(str::to_owned) else {
                continue;
            };
            if !stored.starts_with(LEGACY_PREFIX) {
                continue;
            }
            let plain = legacy_pgp_sym_open(pool, &stored)
                .await
                .map_err(|e| format!("admin_settings.{key}.{field}: {e}"))?;
            let (new_val, _) =
                seal(None, &plain).map_err(|e| format!("admin_settings.{key}.{field}: {e}"))?;
            let roundtrip =
                open(None, &new_val).map_err(|e| format!("admin_settings.{key}.{field}: {e}"))?;
            if roundtrip != plain {
                return Err(format!(
                    "admin_settings.{key}.{field}: round-trip mismatch — refusing to rewrite"
                ));
            }
            *v = serde_json::Value::String(new_val);
            changed = true;
        }
        if changed {
            sqlx::query("UPDATE admin_settings SET value = $1, updated_at = NOW() WHERE key = $2")
                .bind(&value)
                .bind(key)
                .execute(pool)
                .await
                .map_err(|e| format!("admin_settings.{key}: update {e}"))?;
            n += 1;
        }
    }
    report.record("admin_settings", n);
    Ok(())
}

/// Converge every legacy credential row onto the new `enc:v2:` envelope. Idempotent (only rows
/// still carrying `enc:v1:` are touched), round-trip-verified per row, and never fatal at the
/// call site: a row that cannot be opened is left in place so the reader's legacy arm still
/// resolves it rather than losing a credential.
pub async fn rewrap_legacy(pool: &PgPool) -> RewrapReport {
    let mut report = RewrapReport::default();

    // pgp_sym (unscoped) columns. The macros assemble each statement from these literals at
    // compile time (`concat!`), so no SQL is ever built at run time.
    for r in [
        rewrap_pgp_text!(pool, "accounts", "id", "hexomatic_key", &mut report),
        rewrap_pgp_text!(pool, "provider_keys", "id", "api_key", &mut report),
        rewrap_pgp_text!(
            pool,
            "payment_providers",
            "id",
            "api_key_encrypted",
            &mut report
        ),
        rewrap_pgp_text!(
            pool,
            "payment_providers",
            "id",
            "webhook_secret_encrypted",
            &mut report
        ),
        rewrap_pgp_text!(pool, "integration_targets", "id", "api_key", &mut report),
        rewrap_pgp_text!(pool, "n8n_account_config", "id", "n8n_api_key", &mut report),
        rewrap_pgp_text!(pool, "api_keys", "id", "key_encrypted", &mut report),
        rewrap_pgp_text!(pool, "user_api_keys", "id", "key_encrypted", &mut report),
    ] {
        if let Err(e) = r {
            tracing::error!(error = %e, "re-wrap: table failed");
            report.failures += 1;
        }
    }

    // JWT_SECRET-derived AES (tenant-scoped) columns.
    for r in [
        rewrap_aes_text!(
            pool,
            "private_email_api_keys",
            "id",
            "tenant_id",
            "api_key_encrypted",
            &mut report
        ),
        rewrap_aes_text!(
            pool,
            "private_email_domains",
            "id",
            "tenant_id",
            "mailgun_api_key",
            &mut report
        ),
        rewrap_aes_text!(
            pool,
            "private_email_domains",
            "id",
            "tenant_id",
            "smtp_password_encrypted",
            &mut report
        ),
        rewrap_aes_text!(
            pool,
            "private_email_domains",
            "id",
            "tenant_id",
            "webhook_signing_key_encrypted",
            &mut report
        ),
        rewrap_aes_text!(
            pool,
            "workspace_webhook_secrets",
            "tenant_id",
            "tenant_id",
            "secret",
            &mut report
        ),
    ] {
        if let Err(e) = r {
            tracing::error!(error = %e, "re-wrap: table failed");
            report.failures += 1;
        }
    }

    // jsonb-held secrets: provider_keys.secrets (per-field) and admin_settings.email/sms.
    if let Err(e) = rewrap_jsonb_fields(pool, &mut report).await {
        tracing::error!(error = %e, "re-wrap: provider_keys.secrets failed");
        report.failures += 1;
    }
    if let Err(e) = rewrap_admin_settings(pool, &mut report).await {
        tracing::error!(error = %e, "re-wrap: admin_settings failed");
        report.failures += 1;
    }

    report
}

/// The 8 at-rest guard constraints the migration flips to `enc:v2:`. Validated only after the
/// re-wrap has converged every `enc:v1:` row, so a restored pre-step-8 dump still boots (NOT VALID)
/// and then converges + validates here.
const ENVELOPE_CONSTRAINTS: &[(&str, &str)] = &[
    ("accounts", "accounts_hexomatic_key_sealed"),
    ("provider_keys", "provider_keys_api_key_encrypted"),
    ("payment_providers", "payment_providers_api_key_encrypted"),
    (
        "payment_providers",
        "payment_providers_webhook_secret_encrypted",
    ),
    (
        "integration_targets",
        "integration_targets_api_key_encrypted",
    ),
    (
        "n8n_account_config",
        "n8n_account_config_n8n_api_key_sealed",
    ),
    ("api_keys", "api_keys_key_encrypted_envelope"),
    ("user_api_keys", "user_api_keys_key_encrypted_envelope"),
];

/// VALIDATE every `enc:v2:` guard. Called once the re-wrap has run, so every row now satisfies the
/// predicate. A constraint that cannot be validated is logged, never fatal — it stays NOT VALID
/// (new writes are still refused) and a human can fix it later.
async fn validate_envelope_constraints(pool: &PgPool) {
    for (table, name) in ENVELOPE_CONSTRAINTS {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = $1)")
                .bind(name)
                .fetch_one(pool)
                .await
                .unwrap_or(false);
        if !exists {
            continue;
        }
        let validated: bool = sqlx::query_scalar(
            "SELECT coalesce((SELECT convalidated FROM pg_constraint WHERE conname = $1), false)",
        )
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap_or(false);
        if validated {
            continue;
        }
        let ddl = format!("ALTER TABLE {table} VALIDATE CONSTRAINT {name}");
        if let Err(e) = sqlx::query(&ddl).execute(pool).await {
            tracing::error!(
                constraint = name,
                error = %e,
                "data-key envelope: could not VALIDATE a guard — it stays NOT VALID (new writes are still refused)"
            );
        } else {
            tracing::info!(constraint = name, "data-key envelope: guard VALIDATED");
        }
    }
}

/// Boot-time convergence: re-wrap every legacy `enc:v1:` credential row onto the unified `enc:v2:`
/// envelope (round-trip-verified per row), then VALIDATE the at-rest guards. Never fatal — a row
/// that cannot be opened is left in place so the reader's legacy arm still resolves it.
pub async fn converge_envelope(pool: &PgPool) -> RewrapReport {
    let report = rewrap_legacy(pool).await;
    validate_envelope_constraints(pool).await;
    report
}

// ── Key rotation (the operator drill, PART-B step 8) ─────────────────────────────────────────

/// Rotate one UNscoped text credential column to `target`. SQL assembled at compile time.
macro_rules! rotate_unscoped {
    ($pool:expr, $table:literal, $id:literal, $col:literal, $target:expr, $report:expr) => {{
        let sel: &str = concat!(
            "SELECT ",
            $id,
            ", ",
            $col,
            " FROM ",
            $table,
            " WHERE ",
            $col,
            " LIKE 'enc:v2:%'"
        );
        let upd: &str = concat!(
            "UPDATE ",
            $table,
            " SET ",
            $col,
            " = $1, key_version = $2 WHERE ",
            $id,
            " = $3"
        );
        rotate_unscoped_impl($pool, $table, sel, upd, $target, $report).await
    }};
}

/// Rotate one tenant-scoped text credential column to `target`. SQL assembled at compile time.
macro_rules! rotate_scoped {
    ($pool:expr, $table:literal, $id:literal, $tenant:literal, $col:literal, $target:expr, $report:expr) => {{
        let sel: &str = concat!(
            "SELECT ",
            $id,
            ", ",
            $tenant,
            ", ",
            $col,
            " FROM ",
            $table,
            " WHERE ",
            $col,
            " LIKE 'enc:v2:%'"
        );
        let upd: &str = concat!(
            "UPDATE ",
            $table,
            " SET ",
            $col,
            " = $1, key_version = $2 WHERE ",
            $id,
            " = $3"
        );
        rotate_scoped_impl($pool, $table, sel, upd, $target, $report).await
    }};
}

/// Re-encrypt every `enc:v2:` credential row whose embedded version is not `target`, under
/// `DATA_ENC_KEY_V<target>`, and stamp `key_version = target`. Used by the rotation drill (a scratch
/// copy first, then production once the drill is recorded). Round-trip-verified per row; a row that
/// does not round-trip is left untouched and counted as a failure.
pub async fn rotate_to(pool: &PgPool, target: i16) -> RewrapReport {
    let mut report = RewrapReport::default();

    for r in [
        rotate_unscoped!(pool, "accounts", "id", "hexomatic_key", target, &mut report),
        rotate_unscoped!(pool, "provider_keys", "id", "api_key", target, &mut report),
        rotate_unscoped!(
            pool,
            "payment_providers",
            "id",
            "api_key_encrypted",
            target,
            &mut report
        ),
        rotate_unscoped!(
            pool,
            "payment_providers",
            "id",
            "webhook_secret_encrypted",
            target,
            &mut report
        ),
        rotate_unscoped!(
            pool,
            "integration_targets",
            "id",
            "api_key",
            target,
            &mut report
        ),
        rotate_unscoped!(
            pool,
            "n8n_account_config",
            "id",
            "n8n_api_key",
            target,
            &mut report
        ),
        rotate_unscoped!(pool, "api_keys", "id", "key_encrypted", target, &mut report),
        rotate_unscoped!(
            pool,
            "user_api_keys",
            "id",
            "key_encrypted",
            target,
            &mut report
        ),
    ] {
        if let Err(e) = r {
            tracing::error!(error = %e, "rotate: table failed");
            report.failures += 1;
        }
    }

    for r in [
        rotate_scoped!(
            pool,
            "private_email_api_keys",
            "id",
            "tenant_id",
            "api_key_encrypted",
            target,
            &mut report
        ),
        rotate_scoped!(
            pool,
            "private_email_domains",
            "id",
            "tenant_id",
            "mailgun_api_key",
            target,
            &mut report
        ),
        rotate_scoped!(
            pool,
            "private_email_domains",
            "id",
            "tenant_id",
            "smtp_password_encrypted",
            target,
            &mut report
        ),
        rotate_scoped!(
            pool,
            "private_email_domains",
            "id",
            "tenant_id",
            "webhook_signing_key_encrypted",
            target,
            &mut report
        ),
        rotate_scoped!(
            pool,
            "workspace_webhook_secrets",
            "tenant_id",
            "tenant_id",
            "secret",
            target,
            &mut report
        ),
    ] {
        if let Err(e) = r {
            tracing::error!(error = %e, "rotate: table failed");
            report.failures += 1;
        }
    }

    if let Err(e) = rotate_jsonb_fields(pool, target, &mut report).await {
        tracing::error!(error = %e, "rotate: provider_keys.secrets failed");
        report.failures += 1;
    }
    if let Err(e) = rotate_admin_settings(pool, target, &mut report).await {
        tracing::error!(error = %e, "rotate: admin_settings failed");
        report.failures += 1;
    }

    report
}

async fn rotate_unscoped_impl(
    pool: &PgPool,
    table: &str,
    select_sql: &str,
    update_sql: &str,
    target: i16,
    report: &mut RewrapReport,
) -> Result<(), String> {
    let rows: Vec<(Uuid, String)> = sqlx::query_as(select_sql)
        .fetch_all(pool)
        .await
        .map_err(|e| format!("{table}: select {e}"))?;
    let mut n = 0usize;
    for (id, stored) in rows {
        if version_of(&stored) == Some(target) {
            continue;
        }
        if let Err(e) = rotate_one(pool, table, update_sql, None, id, &stored, target).await {
            tracing::warn!(table, id = %id, error = %e, "rotate: leaving row");
            report.failures += 1;
        } else {
            n += 1;
        }
    }
    report.record(table, n);
    Ok(())
}

async fn rotate_scoped_impl(
    pool: &PgPool,
    table: &str,
    select_sql: &str,
    update_sql: &str,
    target: i16,
    report: &mut RewrapReport,
) -> Result<(), String> {
    let rows: Vec<(Uuid, Uuid, String)> = sqlx::query_as(select_sql)
        .fetch_all(pool)
        .await
        .map_err(|e| format!("{table}: select {e}"))?;
    let mut n = 0usize;
    for (id, tenant, stored) in rows {
        if version_of(&stored) == Some(target) {
            continue;
        }
        if let Err(e) = rotate_one(pool, table, update_sql, Some(tenant), id, &stored, target).await
        {
            tracing::warn!(table, id = %id, error = %e, "rotate: leaving row");
            report.failures += 1;
        } else {
            n += 1;
        }
    }
    report.record(table, n);
    Ok(())
}

/// Open, re-seal under `target`, round-trip-verify, and update one row.
async fn rotate_one(
    pool: &PgPool,
    table: &str,
    update_sql: &str,
    tenant: Option<Uuid>,
    id: Uuid,
    stored: &str,
    target: i16,
) -> Result<(), String> {
    let plain = open(tenant, stored).map_err(|e| format!("open {e}"))?;
    let new_val = seal_with(tenant, target, &plain).map_err(|e| format!("seal {e}"))?;
    if open(tenant, &new_val).map_err(|e| format!("round-trip {e}"))? != plain {
        return Err(format!("{table}: round-trip mismatch"));
    }
    sqlx::query(update_sql)
        .bind(&new_val)
        .bind(target)
        .bind(id)
        .execute(pool)
        .await
        .map_err(|e| format!("update {e}"))?;
    Ok(())
}

/// Rotate the per-field sealed strings inside `provider_keys.secrets`.
async fn rotate_jsonb_fields(
    pool: &PgPool,
    target: i16,
    report: &mut RewrapReport,
) -> Result<(), String> {
    const SEL: &str = "SELECT id, secrets FROM provider_keys WHERE secrets IS NOT NULL";
    const UPD: &str = "UPDATE provider_keys SET secrets = $1 WHERE id = $2";
    const TABLE: &str = "provider_keys";
    let rows: Vec<(Uuid, serde_json::Value)> = sqlx::query_as(SEL)
        .fetch_all(pool)
        .await
        .map_err(|e| format!("{TABLE}: select {e}"))?;
    let mut n = 0usize;
    for (id, mut value) in rows {
        let Some(obj) = value.as_object_mut() else {
            continue;
        };
        let mut changed = false;
        let mut failed = false;
        for (field, val) in obj.iter_mut() {
            let Some(stored) = val.as_str().map(str::to_owned) else {
                continue;
            };
            if !stored.starts_with(ENC_PREFIX) || version_of(&stored) == Some(target) {
                continue;
            }
            let plain = open(None, &stored).map_err(|e| format!("{TABLE}.{field}: open {e}"))?;
            let new_val = seal_with(None, target, &plain)
                .map_err(|e| format!("{TABLE}.{field}: seal {e}"))?;
            if open(None, &new_val).map_err(|e| format!("{TABLE}.{field}: rt {e}"))? != plain {
                failed = true;
                continue;
            }
            *val = serde_json::Value::String(new_val);
            changed = true;
        }
        if failed {
            report.failures += 1;
        }
        if changed {
            sqlx::query(UPD)
                .bind(&value)
                .bind(id)
                .execute(pool)
                .await
                .map_err(|e| format!("{TABLE}: update {e}"))?;
            n += 1;
        }
    }
    report.record(TABLE, n);
    Ok(())
}

/// Rotate the `admin_settings` email/sms objects (global, version embedded in the value only).
async fn rotate_admin_settings(
    pool: &PgPool,
    target: i16,
    report: &mut RewrapReport,
) -> Result<(), String> {
    let keys: [(&str, &[&str]); 2] = [
        ("email", crate::email::CONFIG_SECRET_FIELDS.as_slice()),
        ("sms", crate::sms::CONFIG_SECRET_FIELDS.as_slice()),
    ];
    let mut n = 0usize;
    for (key, fields) in keys {
        let row: Option<serde_json::Value> =
            sqlx::query_scalar("SELECT value FROM admin_settings WHERE key = $1")
                .bind(key)
                .fetch_optional(pool)
                .await
                .map_err(|e| format!("admin_settings.{key}: select {e}"))?;
        let Some(mut value) = row else { continue };
        let Some(obj) = value.as_object_mut() else {
            continue;
        };
        let mut changed = false;
        for field in fields.iter() {
            let Some(stored) = obj.get(*field).and_then(|v| v.as_str()).map(str::to_owned) else {
                continue;
            };
            if !stored.starts_with(ENC_PREFIX) || version_of(&stored) == Some(target) {
                continue;
            }
            let plain = open(None, &stored)
                .map_err(|e| format!("admin_settings.{key}.{field}: open {e}"))?;
            let new_val = seal_with(None, target, &plain)
                .map_err(|e| format!("admin_settings.{key}.{field}: seal {e}"))?;
            if open(None, &new_val).map_err(|e| format!("admin_settings.{key}.{field}: rt {e}"))?
                != plain
            {
                return Err(format!("admin_settings.{key}.{field}: round-trip mismatch"));
            }
            obj.insert(field.to_string(), serde_json::Value::String(new_val));
            changed = true;
        }
        if changed {
            sqlx::query("UPDATE admin_settings SET value = $1, updated_at = NOW() WHERE key = $2")
                .bind(&value)
                .bind(key)
                .execute(pool)
                .await
                .map_err(|e| format!("admin_settings.{key}: update {e}"))?;
            n += 1;
        }
    }
    report.record("admin_settings", n);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install_dek(version: i16) -> [u8; 32] {
        let mut dek = [0u8; 32];
        rand::thread_rng().fill(&mut dek);
        std::env::set_var(format!("{KEY_ENV_PREFIX}{version}"), hex::encode(dek));
        std::env::remove_var(ACTIVE_ENV);
        dek
    }

    #[test]
    fn round_trip_scoped_and_unscoped() {
        let _dek = install_dek(1);
        let tenant = Uuid::new_v4();
        let plain = "test-plaintext-credential";

        // Unscoped.
        let (sealed, ver) = seal(None, plain).expect("seal unscoped");
        assert!(sealed.starts_with("enc:v2:"));
        assert_eq!(version_of(&sealed), Some(ver));
        assert_eq!(open(None, &sealed).unwrap(), plain);

        // Scoped.
        let (sealed2, ver2) = seal(Some(tenant), plain).expect("seal scoped");
        assert!(sealed2.starts_with("enc:v2:"));
        assert_eq!(version_of(&sealed2), Some(ver2));
        assert_eq!(open(Some(tenant), &sealed2).unwrap(), plain);

        // A scoped value cannot be opened under a different tenant.
        assert!(open(Some(Uuid::new_v4()), &sealed2).is_err());
    }

    #[test]
    fn empty_stays_empty() {
        let (sealed, _) = seal(None, "").expect("empty seal");
        assert!(sealed.is_empty());
    }

    #[test]
    fn legacy_prefix_is_not_versioned() {
        assert_eq!(version_of("enc:v1:AAAA"), None);
        assert!(is_sealed("enc:v1:AAAA"));
        assert!(is_sealed("enc:v2:1:AAAA"));
        assert!(!is_sealed("plaintext"));
    }

    /// The rotation drill, run manually against a SCRATCH copy (never production) by
    /// `scripts/rotate-data-keys.sh --scratch`. Requires `DATABASE_URL` (scratch) plus
    /// `DATA_ENC_KEY_V1` and `DATA_ENC_KEY_V2` in the environment.
    #[tokio::test]
    #[ignore = "run against a scratch DB copy via scripts/rotate-data-keys.sh"]
    async fn rotation_drill_scratch_copy() {
        let url = std::env::var("DATABASE_URL").expect("DATABASE_URL (scratch copy)");
        let v1 = dek_for(1).expect("DATA_ENC_KEY_V1 not set");
        let v2 = dek_for(2).expect("DATA_ENC_KEY_V2 not set");
        assert_ne!(v1, v2, "V1 and V2 must be different keys");

        // Pure-crypto proof that the OLD key is inert: a value sealed under V2 cannot be opened
        // with V1's raw DEK (AES-GCM auth fails), only with V2.
        let tenant = Uuid::new_v4();
        let plain = "drill-plaintext-credential";
        let v2val = seal_with(Some(tenant), 2, plain).expect("seal V2");
        let body = v2val.strip_prefix("enc:v2:2:").expect("V2 prefix");
        assert!(
            aes_open(&v2, Some(tenant), body).is_ok(),
            "V2 key must open V2 ciphertext"
        );
        assert!(
            aes_open(&v1, Some(tenant), body).is_err(),
            "V1 (old) key must NOT open V2 ciphertext"
        );

        let pool = sqlx::PgPool::connect(&url).await.expect("connect scratch");

        // Re-encrypt every credential row under V2.
        let report = rotate_to(&pool, 2).await;
        assert_eq!(report.failures, 0, "rotation failures: {report:?}");
        assert!(
            report.total() > 0,
            "no rows rotated — scratch copy is empty"
        );

        // Every credential row must now carry version 2 and round-trip under V2. We assert on the
        // tables that actually hold credentials (accounts.hexomatic_key is empty in production —
        // 0 rows — so it is not a witness here).
        for (table, rows) in [
            (
                "api_keys",
                sqlx::query_scalar::<_, String>(
                    "SELECT key_encrypted FROM api_keys WHERE key_encrypted LIKE 'enc:v2:%'",
                )
                .fetch_all(&pool)
                .await
                .unwrap(),
            ),
            (
                "provider_keys",
                sqlx::query_scalar::<_, String>(
                    "SELECT api_key FROM provider_keys WHERE api_key LIKE 'enc:v2:%'",
                )
                .fetch_all(&pool)
                .await
                .unwrap(),
            ),
            (
                "n8n_account_config",
                sqlx::query_scalar::<_, String>(
                    "SELECT n8n_api_key FROM n8n_account_config WHERE n8n_api_key LIKE 'enc:v2:%'",
                )
                .fetch_all(&pool)
                .await
                .unwrap(),
            ),
        ] {
            assert!(!rows.is_empty(), "{table}: no enc:v2 rows");
            for stored in rows {
                assert_eq!(version_of(&stored), Some(2), "{table}: not at version 2");
                assert!(
                    !open(None, &stored).unwrap_or_default().is_empty(),
                    "{table}: does not open"
                );
            }
        }
    }
}
