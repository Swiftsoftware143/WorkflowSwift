//! At-rest encryption for the per-tenant n8n credential (`n8n_account_config.n8n_api_key`).
//!
//! Threat model
//! ------------
//! `n8n_account_config.n8n_api_key` holds the `ws-…` API key the signup door mints for a tenant's
//! n8n webhook instance. It is the only live credential in this app the PART-B audit
//! (`/opt/swift/audits/ws-partb-arch_*/ARCHITECTURE-PARTB-AUDIT.md`) found still sitting in the
//! clear: a database dump, a leaked backup or a read-only SQL grant hands over a usable n8n key for
//! every fleet tenant. The master key lives ONLY in the app environment
//! (`PROVIDER_KEY_ENC_SECRET`), so the ciphertext is useless without the process environment.
//!
//! Format, master key and the fail-closed rule are `crate::security::provider_key_crypto`'s — the
//! SAME envelope (`enc:v1:` + base64 AES-256 via pgcrypto) the rest of this app already uses for
//! `provider_keys`, `integration_targets`, `admin_settings.email`, `admin_settings.sms` and
//! `payment_providers`. There is deliberately no second scheme to keep honest.
//!
//! Two halves, both required
//! -------------------------
//! * **Seal / open** at the call sites: `seal_for_write` before every bind into the column,
//!   `open_for_use` after every read of it. A stored value WITHOUT the envelope is a legacy
//!   plaintext row and is passed through unchanged, so nothing breaks before the backfill runs.
//! * **The boot half** (`seal_legacy_n8n_credentials`, called from `main.rs`): arm the DB guard if
//!   it is missing, seal every legacy plaintext row in place, then VALIDATE the guard. There is no
//!   migration file for the guard, so this half is the ONLY path that arms it — a restore that
//!   omits the constraint has the boot half re-arm it, and a row that arrives plaintext from a dump
//!   is sealed in place before the guard flips to fully enforced.
//!
//! Rotation is deliberately OUT OF SCOPE here (PART-B step 8): this card seals, it does not rotate.

use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::security::provider_key_crypto::{self, CryptoError};

/// The credential column. Named here so no call site spells it twice.
pub const N8N_API_KEY_COLUMN: &str = "n8n_api_key";

/// The DB guard that makes a future unsealed write FAIL CLOSED for [`N8N_API_KEY_COLUMN`].
pub const N8N_API_KEY_CONSTRAINT: &str = "n8n_account_config_n8n_api_key_sealed";

// The DDL the boot half applies when the guard is missing. Gate rule 5d forbids BUILDING a statement
// at run time, so each one is a compile-time literal and nothing but the CHOICE of literal is
// decided at run time.
const DDL_ADD: &str = "ALTER TABLE n8n_account_config ADD CONSTRAINT n8n_account_config_n8n_api_key_sealed CHECK (n8n_api_key = '' OR n8n_api_key LIKE 'enc:v2:%') NOT VALID";
const DDL_VALIDATE: &str =
    "ALTER TABLE n8n_account_config VALIDATE CONSTRAINT n8n_account_config_n8n_api_key_sealed";

/// Seal a credential that arrived from the mint, before it is bound into the column.
///
/// * an empty value stays empty — that is "no credential", never a ciphertext of nothing;
/// * an ALREADY sealed value is returned unchanged (re-sealing would wrap the envelope twice);
/// * a missing / too-short master key makes this FAIL. A plaintext credential is never a fallback.
pub async fn seal_for_write(pool: &PgPool, value: &str) -> Result<String, CryptoError> {
    if value.is_empty() || provider_key_crypto::is_encrypted(value) {
        return Ok(value.to_string());
    }
    provider_key_crypto::encrypt_for_storage(pool, value).await
}

/// Open a stored credential for USE (an outbound call to the tenant's n8n instance).
///
/// A value without the envelope is a legacy plaintext row and is returned unchanged, so a row
/// written before this change keeps working.
///
/// A value that carries the envelope but cannot be OPENED by this deployment (a restore under a
/// different `PROVIDER_KEY_ENC_SECRET`) is never handed on: the envelope would be used as if it were
/// the key, which fails as "n8n rejected our key" rather than "this row is unreadable". Instead the
/// credential is reported as absent — loud in the log — leaving the caller on its not-configured arm.
pub async fn open_for_use(pool: &PgPool, stored: &str) -> String {
    if stored.is_empty() {
        return String::new();
    }
    match provider_key_crypto::decrypt_from_storage(pool, stored).await {
        Ok(opened) => opened,
        Err(e) => {
            tracing::error!(
                field = N8N_API_KEY_COLUMN,
                "stored n8n credential cannot be opened by this deployment ({}); refusing to use it \
                 — that key counts as not configured until it is re-provisioned",
                e
            );
            String::new()
        }
    }
}

/// The boot half: arm the guard, seal every legacy plaintext row in place, then VALIDATE.
///
/// Idempotent. Returns the number of rows it had to rewrite. Never fatal to the boot — the caller
/// logs and continues, because a credential row must not stop the app serving.
pub async fn seal_legacy_n8n_credentials(pool: &PgPool) -> Result<u64, CryptoError> {
    ensure_constraint(pool).await?;

    let sealed = seal_plaintext_rows(pool).await?;

    match count_unsealed_rows(pool).await? {
        0 => validate_constraint(pool).await?,
        left => tracing::warn!(
            values = left,
            "n8n_account_config: {} credential value(s) are still plaintext at rest — the CHECK \
             constraint stays NOT VALID (new writes are still refused) until every row is sealed",
            left
        ),
    }

    Ok(sealed)
}

/// Add the guard only when it is ABSENT. `ALTER TABLE … VALIDATE CONSTRAINT` against a name that
/// does not exist errors, so a missing guard has to be re-created before it can be validated —
/// otherwise a restore that omitted the constraint leaves the column unguarded for ever.
async fn ensure_constraint(pool: &PgPool) -> Result<(), CryptoError> {
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = $1)")
            .bind(N8N_API_KEY_CONSTRAINT)
            .fetch_one(pool)
            .await?;
    if !exists {
        sqlx::query(DDL_ADD).execute(pool).await?;
        tracing::warn!(
            constraint = N8N_API_KEY_CONSTRAINT,
            "n8n_account_config: guard constraint was missing — re-armed NOT VALID"
        );
    }
    Ok(())
}

/// Seal every row that still holds a plaintext credential, one UPDATE per row.
async fn seal_plaintext_rows(pool: &PgPool) -> Result<u64, CryptoError> {
    const SELECT_ROWS: &str = "SELECT id, tenant_id, n8n_api_key FROM n8n_account_config";
    const SEAL_ROW: &str =
        "UPDATE n8n_account_config SET n8n_api_key = $1, updated_at = NOW() WHERE id = $2";

    let rows = sqlx::query(SELECT_ROWS).fetch_all(pool).await?;
    let mut sealed = 0u64;

    for row in rows {
        let id: Uuid = row.try_get("id")?;
        let key: Option<String> = row.try_get(N8N_API_KEY_COLUMN)?;

        let Some(key) = key else {
            continue;
        };
        if key.is_empty() || provider_key_crypto::is_encrypted(&key) {
            continue;
        }

        let sealed_key = provider_key_crypto::encrypt_for_storage(pool, &key).await?;

        sqlx::query(SEAL_ROW)
            .bind(sealed_key)
            .bind(id)
            .execute(pool)
            .await?;
        sealed += 1;
    }

    Ok(sealed)
}

/// How many credential values are still readable without the master key. Zero is what licenses
/// [`validate_constraint`].
async fn count_unsealed_rows(pool: &PgPool) -> Result<i64, CryptoError> {
    const COUNT_UNSEALED: &str = "SELECT count(*) FROM n8n_account_config \
         WHERE n8n_api_key IS NOT NULL AND n8n_api_key <> '' AND n8n_api_key NOT LIKE 'enc:v1:%' AND n8n_api_key NOT LIKE 'enc:v2:%'";
    Ok(sqlx::query_scalar(COUNT_UNSEALED).fetch_one(pool).await?)
}

/// Flip the guard to fully enforced. Only meaningful once [`count_unsealed_rows`] is 0.
async fn validate_constraint(pool: &PgPool) -> Result<(), CryptoError> {
    let validated: bool = sqlx::query_scalar(
        "SELECT coalesce((SELECT convalidated FROM pg_constraint WHERE conname = $1), false)",
    )
    .bind(N8N_API_KEY_CONSTRAINT)
    .fetch_one(pool)
    .await?;
    if validated {
        return Ok(());
    }
    if let Err(e) = sqlx::query(DDL_VALIDATE).execute(pool).await {
        tracing::error!(
            constraint = N8N_API_KEY_CONSTRAINT,
            error = %e,
            "n8n_account_config: could not VALIDATE the guard constraint — new writes are still \
             refused, but a plaintext row may exist"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pool that is never connected to anything. Only usable for the branches that short-circuit
    /// before the database (the empty / already-sealed / legacy-passthrough paths), which is exactly
    /// what these tests are about — the SQL halves are proven live, not here.
    fn unconnected_pool() -> PgPool {
        PgPool::connect_lazy("postgres://unused:***@127.0.0.1:1/unused")
            .expect("connect_lazy never dials")
    }

    #[test]
    fn the_ddl_literals_name_their_own_constraint_and_column() {
        // Gate rule 5d: the DDL is a compile-time literal, so the only thing that can drift is the
        // NAME inside it. Pin each literal to its constraint and to the column it guards.
        for (ddl, constraint, column) in [
            (DDL_ADD, N8N_API_KEY_CONSTRAINT, N8N_API_KEY_COLUMN),
            (DDL_VALIDATE, N8N_API_KEY_CONSTRAINT, N8N_API_KEY_COLUMN),
        ] {
            assert!(
                ddl.contains(constraint),
                "DDL does not name {constraint}: {ddl}"
            );
            assert!(
                ddl.contains(column),
                "DDL does not name column {column}: {ddl}"
            );
        }
        assert!(
            DDL_ADD.contains("NOT VALID"),
            "guard must be armed NOT VALID: {DDL_ADD}"
        );
        assert!(
            DDL_ADD.contains(&format!("'{}%'", provider_key_crypto::ENC_PREFIX)),
            "guard predicate drifts from the envelope prefix: {DDL_ADD}"
        );
    }

    #[tokio::test]
    async fn an_empty_or_already_sealed_value_never_reaches_the_cipher() {
        let pool = unconnected_pool();
        // Empty: "no credential" — kept empty.
        assert_eq!(seal_for_write(&pool, "").await.unwrap(), "");
        // Already sealed: returned byte-identical, never double-wrapped.
        let sealed = format!("{}ciphertext-bytes", provider_key_crypto::ENC_PREFIX);
        assert_eq!(seal_for_write(&pool, &sealed).await.unwrap(), sealed);
    }

    #[tokio::test]
    async fn a_legacy_plaintext_row_is_read_through_and_an_empty_slot_is_empty() {
        let pool = unconnected_pool();
        // No envelope => legacy plaintext => handed on unchanged, so a pre-change row keeps working.
        assert_eq!(
            open_for_use(&pool, "ws-legacy-still-honoured").await,
            "ws-legacy-still-honoured"
        );
        assert_eq!(open_for_use(&pool, "").await, "");
    }
}
