-- Every provider credential in this app was written under the LEGACY `provider_keys.tenant_id`
-- column with `aid` NULL (measured 2026-11-28: 4 rows, 4 legacy, 4 matching an accounts.id exactly),
-- because the tenant->account rename (migration 034) kept mirroring the old column but the console's
-- list/read/delete paths still scoped on `aid` alone.
--
-- CONSEQUENCE (measured in a real browser, 2026-11-28): the Integration Center listed ZERO keys, so
-- every provider — CoreSwift included — rendered as "Not connected" while a working credential sat
-- in the table. The CoreSwift lead-sync switch is only rendered once a key is on file, so the owner
-- could not reach the feature at all; Disconnect deleted nothing; and pasting the key again inserted
-- a SECOND row (ON CONFLICT (aid, provider) cannot match a NULL aid), leaving two credentials for
-- one provider.
--
-- FIX: claim the legacy rows into the column the code reads. `aid` and `tenant_id` are the SAME
-- account id (that is why the writer mirrors them), so this copies an existing value into an empty
-- one and changes no meaning. Idempotent: a second run matches nothing.
UPDATE provider_keys
   SET aid = tenant_id
 WHERE aid IS NULL
   AND tenant_id IS NOT NULL;

-- The reader/delete paths are widened to COALESCE(aid, tenant_id) in the same change, so a row that
-- still lands with a NULL aid (an older tool, a restored dump) is visible instead of invisible.
