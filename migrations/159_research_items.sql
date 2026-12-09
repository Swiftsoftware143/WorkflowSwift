-- 159 — research_items: the extension's collected-data store (kanban t_1012c99a).
--
-- DIRECTION (David 2026-12-09): browser automation must NOT run on our server. The customer
-- installs the Swift Market Intel extension and connects it to their account with a personal API
-- key; the EXTENSION does the browsing on its own schedule and PUSHES collected rows here. The
-- server is the store + engine: a row landing here fires the `research.item.collected` event, and
-- any workflow whose trigger is bound to that event runs immediately — no workflow ever waits on
-- a browser being open. If the extension is closed nothing breaks and nothing queues.
--
-- Shape (the comment's decisive table contract): tenant_id, source, url, captured_at, payload
-- (JSONB), a per-tenant dedupe key, and a nullable workflow_id link. `accounts` is the root tenant
-- table (`accounts.id` IS the fleet tenant id — migration 034 renamed `tenants`), so tenant_id
-- references it, exactly like `extension_commands`.
--
-- RLS: the boot gate (db::verify_tenant_isolation) refuses to serve any public table that carries
-- a `tenant_id` column without ENABLE + FORCE row-level security, so this table MUST carry the
-- same tenant_isolation policy as every other tenant table (migration 154) or the app will not
-- boot.

CREATE TABLE IF NOT EXISTS research_items (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    source VARCHAR(64) NOT NULL DEFAULT 'extension',
    url TEXT,
    captured_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    payload JSONB NOT NULL DEFAULT '{}',
    dedupe_key VARCHAR(255),
    workflow_id UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_research_items_tenant ON research_items(tenant_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_research_items_source ON research_items(source);

-- Dedupe: one collected item per tenant per dedupe_key. A NULL dedupe_key is never deduped
-- (Postgres unique indexes do not collide on NULL), so a collector that supplies no key still
-- lands every row, while one that does is idempotent.
CREATE UNIQUE INDEX IF NOT EXISTS idx_research_items_dedupe
    ON research_items(tenant_id, dedupe_key) WHERE dedupe_key IS NOT NULL;

-- RLS — required by the boot gate, same policy as every other tenant_id table.
ALTER TABLE research_items ENABLE ROW LEVEL SECURITY;
ALTER TABLE research_items FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON research_items;
CREATE POLICY tenant_isolation ON research_items
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- ── Extension presence ─────────────────────────────────────────────────────────────────────────
-- The extension polls GET /bridge/commands every ~30s when connected. That poll (and the one-shot
-- GET /bridge/status "Test Connection" press) is the heartbeat this column records. The workflow
-- console reads it to show "Extension: connected / offline" — a state that affects ONLY the
-- "Collect now" button, never a workflow run.
ALTER TABLE accounts ADD COLUMN IF NOT EXISTS extension_last_seen_at TIMESTAMPTZ DEFAULT NULL;
