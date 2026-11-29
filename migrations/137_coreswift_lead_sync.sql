-- Automatic lead sync into CoreSwift: per-workspace switch + a visible outcome per lead + a
-- durable retry queue (kanban t_4b20c221, port of FunnelSwift's CoreSwift lead-sync switch).
--
-- WHY (David, 2026-11-28): "that's the same flow you're supposed to have for people that's
-- interested in certain software." Every capture app must give its workspace the SAME switch and
-- push the captured person into CoreSwift with the list id and the captured tags, record the
-- outcome on the row, and retry failures. No n8n hop.
--
-- WHERE THE SWITCH LIVES: this app has no `tenant_settings` table; its per-account settings
-- document is `accounts.settings` (jsonb), key `coreswift_sync`:
--      {"enabled": true, "list_id": "<hub list uuid>", "tags": ["tag", "..."]}
-- ABSENT means OFF. No backfill is written: this app's pre-switch push resolved the account's
-- CoreSwift key by `provider_keys.aid`, and every live coreswift key was written under the legacy
-- `provider_keys.tenant_id` column with `aid` NULL (measured 2026-11-28), so the push was
-- effectively dormant — there is no running push to preserve, so the quiet default is correct.
-- The resolver is made dual-read (aid OR tenant_id) in the same change so the keys that DO exist
-- are found and those accounts can switch sync on.
--
-- 1. The durable retry queue (the row IS the queue; the worker claims with FOR UPDATE SKIP LOCKED).
--    The tenant column is `aid` (this app's account key), not the spec's generic `tenant_id`.
CREATE TABLE IF NOT EXISTS coreswift_push_queue (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    aid UUID NOT NULL,
    payload JSONB NOT NULL,
    -- pending | sending | sent | failed | cancelled
    status TEXT NOT NULL DEFAULT 'pending',
    attempt INT NOT NULL DEFAULT 0,
    max_attempts INT NOT NULL DEFAULT 6,
    last_error TEXT,
    next_retry_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    sent_at TIMESTAMPTZ,
    lead_id UUID                              -- the row the customer opens
);

-- The sweep's own query: due pending rows, oldest first.
CREATE INDEX IF NOT EXISTS coreswift_push_queue_due
    ON coreswift_push_queue (status, next_retry_at);

CREATE INDEX IF NOT EXISTS coreswift_push_queue_aid
    ON coreswift_push_queue (aid, created_at DESC);

-- 2. The outcome of each lead's push, recorded on the lead itself so a failure is visible on the
--    row the customer opens rather than only in a log line:
--      coreswift_sync_status  pushed | failed | skipped   (NULL = sync was off, never attempted)
--      coreswift_sync_detail  the hub's own words when it refused
--      coreswift_synced_at    when it last succeeded
ALTER TABLE leads ADD COLUMN IF NOT EXISTS coreswift_sync_status TEXT;
ALTER TABLE leads ADD COLUMN IF NOT EXISTS coreswift_sync_detail TEXT;
ALTER TABLE leads ADD COLUMN IF NOT EXISTS coreswift_synced_at TIMESTAMPTZ;

-- The console's "which captures did not reach my CRM" read.
CREATE INDEX IF NOT EXISTS idx_leads_coreswift_sync_failed
    ON leads (aid, created_at DESC)
    WHERE coreswift_sync_status = 'failed';
