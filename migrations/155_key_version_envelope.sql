-- 155_key_version_envelope.sql
--
-- PART-B step 8: add `key_version` to every credential-bearing table and flip the at-rest guards
-- from the legacy `enc:v1:` schemes (pgp_sym under PROVIDER_KEY_ENC_SECRET, and AES-256-GCM derived
-- from JWT_SECRET) to the ONE unified versioned envelope `enc:v2:<version>:<base64(nonce||ct)>` —
-- AES-256-GCM in the app under a versioned DEK (`DATA_ENC_KEY_V<n>`, env only, never the DB).
--
-- This file changes SCHEMA and the guards only. The DATA re-wrap (enc:v1: -> enc:v2:) runs at boot
-- in src/security/data_key.rs::converge_envelope, which is also the only path that VALIDATEs the
-- guards below (it waits until every enc:v1: row has been re-sealed, so a restored pre-step-8 dump
-- still boots). Nothing here is destructive: every statement is additive / idempotent, and a
-- `key_version` column is a mirror of the version already embedded in each value's prefix.
--
-- ROLLBACK: revert this file's migration row (DELETE FROM _migrations WHERE filename = ...), drop
-- the key_version columns, and re-run the prior migrations' enc:v1: guard DDL. The boot re-wrap is
-- the data-transform half; see docs/data-key-rotation.md for the full rotation + rollback procedure.

-- key_version columns. DEFAULT 1 = the version active at migration time.
ALTER TABLE accounts                ADD COLUMN IF NOT EXISTS key_version smallint NOT NULL DEFAULT 1;
ALTER TABLE provider_keys           ADD COLUMN IF NOT EXISTS key_version smallint NOT NULL DEFAULT 1;
ALTER TABLE payment_providers       ADD COLUMN IF NOT EXISTS key_version smallint NOT NULL DEFAULT 1;
ALTER TABLE integration_targets     ADD COLUMN IF NOT EXISTS key_version smallint NOT NULL DEFAULT 1;
ALTER TABLE n8n_account_config      ADD COLUMN IF NOT EXISTS key_version smallint NOT NULL DEFAULT 1;
ALTER TABLE api_keys                ADD COLUMN IF NOT EXISTS key_version smallint NOT NULL DEFAULT 1;
ALTER TABLE user_api_keys           ADD COLUMN IF NOT EXISTS key_version smallint NOT NULL DEFAULT 1;
ALTER TABLE private_email_api_keys  ADD COLUMN IF NOT EXISTS key_version smallint NOT NULL DEFAULT 1;
ALTER TABLE private_email_domains   ADD COLUMN IF NOT EXISTS key_version smallint NOT NULL DEFAULT 1;
ALTER TABLE workspace_webhook_secrets ADD COLUMN IF NOT EXISTS key_version smallint NOT NULL DEFAULT 1;

-- Flip each at-rest guard to the new envelope, NOT VALID (the boot re-wrap VALIDATEs once every
-- legacy row is converged). A future writer that regresses to the OLD pgp_sym scheme (enc:v1:) is
-- now refused at the database, not just silently storing a credential under the rejected scheme.
ALTER TABLE accounts            DROP CONSTRAINT IF EXISTS accounts_hexomatic_key_sealed;
ALTER TABLE accounts            ADD CONSTRAINT accounts_hexomatic_key_sealed CHECK (hexomatic_key IS NULL OR hexomatic_key = '' OR hexomatic_key LIKE 'enc:v2:%') NOT VALID;

ALTER TABLE provider_keys       DROP CONSTRAINT IF EXISTS provider_keys_api_key_encrypted;
ALTER TABLE provider_keys       ADD CONSTRAINT provider_keys_api_key_encrypted CHECK (api_key = '' OR api_key LIKE 'enc:v2:%') NOT VALID;

ALTER TABLE payment_providers   DROP CONSTRAINT IF EXISTS payment_providers_api_key_encrypted;
ALTER TABLE payment_providers   ADD CONSTRAINT payment_providers_api_key_encrypted CHECK (api_key_encrypted = '' OR api_key_encrypted LIKE 'enc:v2:%') NOT VALID;
ALTER TABLE payment_providers   DROP CONSTRAINT IF EXISTS payment_providers_webhook_secret_encrypted;
ALTER TABLE payment_providers   ADD CONSTRAINT payment_providers_webhook_secret_encrypted CHECK (webhook_secret_encrypted = '' OR webhook_secret_encrypted LIKE 'enc:v2:%') NOT VALID;

ALTER TABLE integration_targets DROP CONSTRAINT IF EXISTS integration_targets_api_key_encrypted;
ALTER TABLE integration_targets ADD CONSTRAINT integration_targets_api_key_encrypted CHECK (api_key IS NULL OR api_key = '' OR api_key LIKE 'enc:v2:%') NOT VALID;

ALTER TABLE n8n_account_config  DROP CONSTRAINT IF EXISTS n8n_account_config_n8n_api_key_sealed;
ALTER TABLE n8n_account_config  ADD CONSTRAINT n8n_account_config_n8n_api_key_sealed CHECK (n8n_api_key = '' OR n8n_api_key LIKE 'enc:v2:%') NOT VALID;

ALTER TABLE api_keys            DROP CONSTRAINT IF EXISTS api_keys_key_encrypted_envelope;
ALTER TABLE api_keys            ADD CONSTRAINT api_keys_key_encrypted_envelope CHECK (key_encrypted IS NULL OR key_encrypted LIKE 'enc:v2:%') NOT VALID;

ALTER TABLE user_api_keys       DROP CONSTRAINT IF EXISTS user_api_keys_key_encrypted_envelope;
ALTER TABLE user_api_keys       ADD CONSTRAINT user_api_keys_key_encrypted_envelope CHECK (key_encrypted IS NULL OR key_encrypted LIKE 'enc:v2:%') NOT VALID;
