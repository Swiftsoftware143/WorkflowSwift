//! At-rest encryption for BYOK provider credentials and other tenant/global secrets.
//!
//! This is the thin adapter over [`crate::security::data_key`] that keeps every existing call
//! site's signature intact. PART-B step 8 replaced the old pgp_sym scheme (pgcrypto inside the DB,
//! master key = `PROVIDER_KEY_ENC_SECRET`) with the unified versioned envelope: AES-256-GCM in the
//! app under a DEK from `DATA_ENC_KEY_V<n>`.
//!
//! Ciphertext format
//! -----------------
//!     enc:v2:<version>:<base64( nonce[12] || ciphertext )>
//!
//! See [`crate::security::data_key`] for the derivation and rotation contract. The `enc:v1:` legacy
//! rows are opened through the pgp_sym arm in `decrypt_from_storage`/`open_in` until the one-off
//! re-wrap converges them.
//!
//! Fail-closed rule
//! ----------------
//! A missing DEK makes `encrypt_for_storage` / `seal_in` return `NotConfigured`. They NEVER fall
//! back to storing the plaintext. Masking of read paths is unaffected: the ciphertext is never
//! returned to a client, only a `sk-...xyz` mask of the decrypted value.

use sqlx::PgPool;

use crate::security::data_key;

/// Marker that identifies a value sealed by the unified envelope.
pub const ENC_PREFIX: &str = data_key::ENC_PREFIX;

#[derive(Debug)]
pub enum CryptoError {
    /// No `DATA_ENC_KEY_V<n>` is configured — writes must fail rather than store a credential in
    /// the clear.
    NotConfigured,
    /// The database rejected the operation (e.g. legacy pgp_sym decrypt with a wrong master key).
    Database(sqlx::Error),
    /// The envelope module refused the operation (bad version, short ciphertext, …).
    Crypto(String),
}

impl std::fmt::Display for CryptoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CryptoError::NotConfigured => write!(
                f,
                "provider key encryption is not configured (no DATA_ENC_KEY_V<n> in the environment)"
            ),
            CryptoError::Database(e) => write!(f, "provider key crypto database error: {e}"),
            CryptoError::Crypto(s) => write!(f, "provider key crypto error: {s}"),
        }
    }
}

impl std::error::Error for CryptoError {}

impl From<sqlx::Error> for CryptoError {
    fn from(e: sqlx::Error) -> Self {
        CryptoError::Database(e)
    }
}

impl From<String> for CryptoError {
    fn from(s: String) -> Self {
        CryptoError::Crypto(s)
    }
}

impl From<CryptoError> for crate::error::AppError {
    fn from(e: CryptoError) -> Self {
        match e {
            CryptoError::NotConfigured => {
                crate::error::AppError::Internal(format!("cannot store provider key: {e}"))
            }
            CryptoError::Database(e) => crate::error::AppError::Database(e),
            CryptoError::Crypto(s) => {
                crate::error::AppError::Internal(format!("cannot store provider key: {s}"))
            }
        }
    }
}

/// Whether the unified envelope is configured (used for the boot-time log line).
pub fn is_configured() -> bool {
    data_key::is_configured()
}

/// Whether a stored value carries the encrypted marker (new `enc:v2:` OR legacy `enc:v1:`).
pub fn is_encrypted(stored: &str) -> bool {
    data_key::is_sealed(stored)
}

/// True when a submitted credential is really the MASKED PREVIEW of a value already saved, rather
/// than a new credential — the "masked round-trip".
///
/// Measured live 2026-11-07 on FunnelSwift: saving a key and then re-saving the value the panel
/// displays replaced a 38-character credential with the 15-byte preview (the encrypted column shrank
/// 143 -> 115 bytes) and the payment provider was then handed the DISPLAY STRING
/// (`Invalid API Key provided: sk_test_***0000`). The screen looks unchanged, so the only symptom is
/// a cryptic provider refusal at checkout.
///
/// Recognition is by MARKER, never by length: `provider_keys_handler::mask_key` emits `sk-...xyz`,
/// the payment pane's read-back emits an ellipsis, the mail-config panels use a bullet, and an
/// operator who copies a provider's own error text brings the provider's asterisks with it. A real
/// payment/integration credential is alphanumeric plus `_`/`-`, so none of these occur inside one.
pub fn is_mask_like(v: &str) -> bool {
    let t = v.trim();
    t.contains('…') || t.contains('•') || t.contains('*') || t.contains("...")
}

/// Encrypt a provider credential for storage (unscoped — these tables predate tenant-scoped
/// derivation). Fail-closed: without a DEK this errors instead of returning the plaintext.
pub async fn encrypt_for_storage(_db: &PgPool, plaintext: &str) -> Result<String, CryptoError> {
    let (sealed, _version) = data_key::seal(None, plaintext).map_err(map_seal_err)?;
    Ok(sealed)
}

fn map_seal_err(e: String) -> CryptoError {
    if e.contains("not configured") || e.contains("no DATA_ENC_KEY") {
        CryptoError::NotConfigured
    } else {
        CryptoError::Crypto(e)
    }
}

/// Decrypt a stored provider credential.
///
/// An `enc:v2:` value opens through the unified envelope; an `enc:v1:` value opens through the
/// legacy pgp_sym arm; anything else is a legacy plaintext row and is returned unchanged.
pub async fn decrypt_from_storage(db: &PgPool, stored: &str) -> Result<String, CryptoError> {
    if stored.is_empty() {
        return Ok(String::new());
    }
    if stored.starts_with(data_key::ENC_PREFIX) {
        return data_key::open(None, stored).map_err(CryptoError::Crypto);
    }
    if stored.starts_with(data_key::LEGACY_PREFIX) {
        return data_key::legacy_pgp_sym_open(db, stored)
            .await
            .map_err(CryptoError::Crypto);
    }
    Ok(stored.to_string())
}

// ── Executor-generic halves (kanban t_7863696b) ──────────────────────────────────────────────
//
// The signup path mints an account's API key INSIDE the transaction that creates the account, so
// the seal has to run on the transaction, not on the pool. Same envelope, same fail-closed rule as
// `encrypt_for_storage`; only the executor differs.

/// Seal a secret on ANY executor (pool or transaction). The executor is unused now that sealing is
/// app-side; it is kept so call sites need not change.
pub async fn seal_in<'e, E>(_exec: E, plaintext: &str) -> Result<String, CryptoError>
where
    E: sqlx::Executor<'e, Database = sqlx::Postgres>,
{
    let (sealed, _version) = data_key::seal(None, plaintext).map_err(map_seal_err)?;
    Ok(sealed)
}

/// Open a sealed value on ANY executor. An `enc:v2:` value opens through the unified envelope; an
/// `enc:v1:` value opens through the legacy pgp_sym arm; anything else is returned unchanged.
pub async fn open_in<'e, E>(exec: E, stored: &str) -> Result<String, CryptoError>
where
    E: sqlx::Executor<'e, Database = sqlx::Postgres>,
{
    if stored.is_empty() {
        return Ok(String::new());
    }
    if stored.starts_with(data_key::ENC_PREFIX) {
        return data_key::open(None, stored).map_err(CryptoError::Crypto);
    }
    if stored.starts_with(data_key::LEGACY_PREFIX) {
        return data_key::legacy_pgp_sym_open(exec, stored)
            .await
            .map_err(CryptoError::Crypto);
    }
    Ok(stored.to_string())
}

#[cfg(test)]
mod masked_round_trip_tests {
    use super::*;

    #[test]
    fn the_displayed_masks_are_recognised() {
        assert!(is_mask_like("sk-...xyz"));
        assert!(is_mask_like("sk_test_***0000"));
        assert!(is_mask_like("sk_test_…0000"));
        assert!(is_mask_like("••••••••"));
        assert!(is_mask_like("****"));
    }

    #[test]
    fn real_credentials_and_blanks_are_not_masks() {
        assert!(!is_mask_like("key-1a2b3c4d5e6f7a8b9c0d"));
        assert!(!is_mask_like(""));
        assert!(!is_mask_like("   "));
    }

    #[test]
    fn is_encrypted_recognises_both_envelopes() {
        assert!(is_encrypted("enc:v1:Y2lwaGVy"));
        assert!(is_encrypted("enc:v2:1:Y2lwaGVy"));
        assert!(!is_encrypted("sk-live-plaintext"));
    }
}
