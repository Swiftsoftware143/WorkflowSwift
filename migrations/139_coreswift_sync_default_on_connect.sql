-- CONNECTING IS THE SWITCH (David's rule, 2026-11-28): storing a CoreSwift key defaults the
-- account's lead sync ON. This is the BACKFILL half for accounts that already hold a `coreswift`
-- key but have expressed no preference — the same rule the new provider-key save path applies at
-- write time (`coreswift_external::ensure_coreswift_sync_default`).
--
-- The switch document lives in `accounts.settings` (jsonb) under `coreswift_sync`; ABSENT means
-- OFF today (migration 137). Before this app ships a gate that defaults OFF onto a push that must
-- run by default once connected, the accounts whose key WAS the opt-in get their switch ON here.
--
-- Guarded: only accounts that hold an ACTIVE `coreswift` key AND have no explicit boolean
-- `enabled` (no document, no `enabled` key, or a non-boolean `enabled`). A deliberate
-- `{"enabled": false}` — or a bare boolean — is never reversed. Any `list_id`/`tags` already
-- stored are preserved by the `||` merge.
--
-- Idempotent: once `enabled` is a boolean, the guard matches nothing on a re-run.
UPDATE accounts a
   SET settings = jsonb_set(
         COALESCE(a.settings, '{}'::jsonb),
         ARRAY['coreswift_sync'],
         COALESCE(a.settings -> 'coreswift_sync', '{}'::jsonb) || '{"enabled": true}'::jsonb,
         true
       )
 WHERE a.id IN (
       SELECT COALESCE(pk.aid, pk.tenant_id)
         FROM provider_keys pk
        WHERE pk.provider = 'coreswift'
          AND pk.is_active = true
          AND COALESCE(pk.aid, pk.tenant_id) IS NOT NULL
       )
   -- The value must be NULL or an object: a bare boolean is an explicit preference and is left
   -- alone (mirrors the helper's read).
   AND (a.settings -> 'coreswift_sync' IS NULL
        OR jsonb_typeof(a.settings -> 'coreswift_sync') = 'object')
   -- No explicit boolean `enabled` yet: absent, NULL, or a non-boolean value.
   AND jsonb_typeof((a.settings -> 'coreswift_sync') -> 'enabled') IS DISTINCT FROM 'boolean';
