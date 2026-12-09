-- 152: drop the provider_keys aid/tenant_id mirror
-- After 151 converged every other table's scoping column to `tenant_id`, provider_keys was left
-- carrying BOTH `aid` and `tenant_id` (the legacy mirror from migration 138, where readers used
-- COALESCE(aid, tenant_id)). Every reader now scopes on `tenant_id` alone (COALESCE removed in src).
-- Measured pre-drop: 4 rows, 0 aid-NULL, 0 tenant-NULL, 0 diverged — the two columns are
-- byte-identical, so dropping `aid` loses nothing.
ALTER TABLE provider_keys DROP COLUMN IF EXISTS aid;
-- Re-establish the unique guarantee the upsert's ON CONFLICT (tenant_id, provider) depends on
-- (the old provider_keys_aid_provider_key constraint died with the column).
ALTER TABLE provider_keys ADD CONSTRAINT provider_keys_tenant_id_provider_key UNIQUE (tenant_id, provider);
