-- 162_validate_envelope_constraints.sql
--
-- 155_key_version_envelope.sql flips every credential at-rest guard onto the unified
-- `enc:v2:<version>:` envelope by DROP + re-ADD, each re-ADD `NOT VALID`. The VALIDATE half was
-- left to the boot re-wrap (src/security/data_key.rs::validate_envelope_constraints), which only
-- runs when there are legacy `enc:v1:` rows to converge. A from-zero install has none, so that
-- boot path never fires and the guards stay NOT VALID forever — while live carries all 8 as
-- VALID (`convalidated = true`), so a from-zero schema dump differs from production on exactly
-- the property each guard exists to assert.
--
-- A recorded migration file must never be edited after it is applied (the runner refuses to
-- serve on a checksum drift, src/db.rs), so the VALIDATE half cannot be folded back into 155 —
-- it lands here as a NEW file, the runner's own prescribed shape. Each statement is idempotent
-- in both directions: validating an empty table (fresh install) is instant, and validating an
-- already-validated constraint (live, where this file is new and applies exactly once) is a
-- no-op. `NOT VALID` remains what 155 creates for pre-existing rows; validation happens here,
-- which is the state production carries.
--
-- ROLLBACK: none needed — VALIDATE only flips `convalidated`; the guard predicate is unchanged.

ALTER TABLE accounts            VALIDATE CONSTRAINT accounts_hexomatic_key_sealed;
ALTER TABLE provider_keys       VALIDATE CONSTRAINT provider_keys_api_key_encrypted;
ALTER TABLE payment_providers   VALIDATE CONSTRAINT payment_providers_api_key_encrypted;
ALTER TABLE payment_providers   VALIDATE CONSTRAINT payment_providers_webhook_secret_encrypted;
ALTER TABLE integration_targets VALIDATE CONSTRAINT integration_targets_api_key_encrypted;
ALTER TABLE n8n_account_config  VALIDATE CONSTRAINT n8n_account_config_n8n_api_key_sealed;
ALTER TABLE api_keys            VALIDATE CONSTRAINT api_keys_key_encrypted_envelope;
ALTER TABLE user_api_keys       VALIDATE CONSTRAINT user_api_keys_key_encrypted_envelope;
