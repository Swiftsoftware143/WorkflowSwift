-- 160 — research RECORDS table: blueprint-adapted schema + transactional outbox + retention
--       (kanban t_a210cdb0).
--
-- t_1012c99a shipped `research_items` as a free-form (source, url, payload, dedupe_key) store and
-- fired `research.item.collected` IN-PROCESS. This card adopts the Google-AI blueprint's RECORDS
-- shape and the collection half it was missing:
--
--   1. a typed record: record_type ENUM (contact_lead | gov_contract | generic_page),
--      source_domain, external_ref_id (the canonical dedupe key), and indexable_meta (a small,
--      queryable JSONB — company/title/naics/due_date/agency) kept separate from the full payload;
--   2. a transactional outbox (`research_outbox`) so the push commits BOTH the record and a job
--      row in one transaction and answers 202 — the extension never waits on a workflow;
--   3. retention columns (archived_at / pinned) so an expired gov_contract can archive and leave
--      the active view, and archived rows can later be purged.
--
-- The dedupe guard becomes UNIQUE (tenant_id, record_type, external_ref_id): the SAME external ref
-- collected under a DIFFERENT record_type is a different record. The pre-blueprint
-- `idx_research_items_dedupe` (tenant_id, dedupe_key — no record_type) is dropped; `dedupe_key`
-- stays as a legacy DATA column the handler still accepts (an alias for external_ref_id).
--
-- RLS: the boot gate (db::verify_tenant_isolation) refuses any tenant_id table without ENABLE +
-- FORCE, so the new outbox table carries the same tenant_isolation policy as every other table.

-- record_type enum (idempotent: CREATE TYPE has no IF NOT EXISTS).
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'research_record_type') THEN
        CREATE TYPE research_record_type AS ENUM ('contact_lead', 'gov_contract', 'generic_page');
    END IF;
END
$$;

ALTER TABLE research_items
    ADD COLUMN IF NOT EXISTS record_type research_record_type NOT NULL DEFAULT 'generic_page';
ALTER TABLE research_items
    ADD COLUMN IF NOT EXISTS source_domain TEXT;
ALTER TABLE research_items
    ADD COLUMN IF NOT EXISTS external_ref_id TEXT;
ALTER TABLE research_items
    ADD COLUMN IF NOT EXISTS indexable_meta JSONB NOT NULL DEFAULT '{}';
ALTER TABLE research_items
    ADD COLUMN IF NOT EXISTS archived_at TIMESTAMPTZ;
ALTER TABLE research_items
    ADD COLUMN IF NOT EXISTS pinned BOOLEAN NOT NULL DEFAULT false;

-- Replace the pre-blueprint dedupe index with the blueprint's (tenant_id, record_type,
-- external_ref_id) partial-unique guard. A NULL external_ref_id is never deduped.
DROP INDEX IF EXISTS idx_research_items_dedupe;

CREATE INDEX IF NOT EXISTS idx_research_items_record
    ON research_items(tenant_id, record_type, captured_at DESC);
CREATE INDEX IF NOT EXISTS idx_research_items_meta
    ON research_items USING GIN (indexable_meta);
CREATE UNIQUE INDEX IF NOT EXISTS idx_research_items_ref
    ON research_items(tenant_id, record_type, external_ref_id)
    WHERE external_ref_id IS NOT NULL;

-- ── Transactional outbox ────────────────────────────────────────────────────────────────────────
-- Written in the SAME transaction as the research_items row, so a committed record can never be
-- lost to the workflow engine. `summary` is the SSE-publishable id/title/company/agency — never
-- the decrypted payload (PII stays in research_items.payload and never crosses the broadcast).
CREATE TABLE IF NOT EXISTS research_outbox (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    research_item_id UUID NOT NULL REFERENCES research_items(id) ON DELETE CASCADE,
    source VARCHAR(64) NOT NULL DEFAULT 'extension',
    summary JSONB NOT NULL DEFAULT '{}',
    status VARCHAR(32) NOT NULL DEFAULT 'pending',  -- pending, processing, done, failed
    attempts INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    claimed_at TIMESTAMPTZ,
    processed_at TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_research_outbox_pending
    ON research_outbox(status, created_at) WHERE status = 'pending';
CREATE INDEX IF NOT EXISTS idx_research_outbox_tenant
    ON research_outbox(tenant_id, created_at DESC);

ALTER TABLE research_outbox ENABLE ROW LEVEL SECURITY;
ALTER TABLE research_outbox FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON research_outbox;
CREATE POLICY tenant_isolation ON research_outbox
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');
