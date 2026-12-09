//! Secret-at-rest for tenant-supplied credentials (ported with ADASwift's private inbox).
//!
//! PART-B step 8 replaced the old single-master scheme (AES-256-GCM under
//! `SHA256(master || ":" || tenant_id)`, master derived from `JWT_SECRET`) with the unified
//! versioned envelope in [`crate::security::data_key`]. The tenant-scoped property is preserved:
//! the same plaintext under two tenants is two different keys, so a row copied into another
//! tenant's row cannot be opened.
//!
//! Ciphertext format: `enc:v2:<version>:<base64(nonce || ciphertext)>`, where `<version>` is the
//! DEK version (`DATA_ENC_KEY_V<n>`). See [`crate::security::data_key`] for the derivation and the
//! rotation contract. A legacy `enc:v1:` value (the old JWT_SECRET-derived AES) is still opened via
//! [`crate::security::data_key::legacy_aes_open`] until the one-off re-wrap converges it.
//!
//! Two halves, both required: writes FAIL CLOSED when no DEK is configured, and reads never fail
//! (a legacy plaintext row still resolves) so the rollout cannot lock a customer out.

use crate::error::AppError;
use crate::security::data_key;
use uuid::Uuid;

/// Is this value already sealed (new `enc:v2:` OR legacy `enc:v1:`)?
pub fn is_sealed(stored: &str) -> bool {
    data_key::is_sealed(stored)
}

/// Encrypt a credential for storage. An EMPTY value stays empty: callers use
/// `api_key <> ''` to mean "no credential configured", and sealing the empty string would turn
/// every empty slot into a configured one.
pub fn seal(tenant_id: Uuid, plaintext: &str) -> Result<String, AppError> {
    data_key::seal(Some(tenant_id), plaintext)
        .map(|(value, _version)| value)
        .map_err(|e| {
            AppError::Internal(format!(
                "Refusing to store a credential: the server's encryption key is not configured ({e})."
            ))
        })
}

/// Decrypt a stored credential. Never fails: a `enc:v2:` value opens, a legacy `enc:v1:` value
/// opens through the legacy AES arm, a plaintext value is passed through, and an un-authenticatable
/// ciphertext reads as empty so the caller reports "no credential" instead of a 500.
pub fn open(tenant_id: Uuid, stored: &str) -> String {
    if stored.is_empty() {
        return String::new();
    }
    if stored.starts_with(data_key::ENC_PREFIX) {
        return data_key::open(Some(tenant_id), stored).unwrap_or_default();
    }
    if stored.starts_with(data_key::LEGACY_PREFIX) {
        return data_key::legacy_aes_open(Some(tenant_id), stored).unwrap_or_default();
    }
    stored.to_string()
}

/// Is the stored value effectively missing (empty, or a ciphertext this deployment cannot open)?
pub fn open_is_empty(tenant_id: Uuid, stored: &str) -> bool {
    open(tenant_id, stored).trim().is_empty()
}
