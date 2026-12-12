-- 166_customer_agent_memory.sql — per-tenant customer-agent memory (ARCHITECTURE 4.21, kanban
-- t_278dcf7d). WorkflowSwift will let CUSTOMERS build automations; those automations run on the
-- customer-agent tier, never on our platform bots. This is that tier's memory store.
--
-- WHY IT IS SHAPED THIS WAY (each clause maps to a card requirement):
--   * `tenant_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE` — requirement 5: deleting
--     an account deletes its agent memory. Two paths do it: the FK CASCADE when the account row
--     goes, AND the `erase_tenant(uuid,uuid,text)` census in migration 134 (which child-first
--     deletes every BASE TABLE carrying a `tenant_id` column) — the SAME erasure path as every
--     other piece of customer data.
--   * ENABLE + FORCE row-level security with the `tenant_isolation` policy — requirement 3: the
--     memory store is tenant-scoped by the SAME policy as `clients` (the contacts table). The boot
--     gate (`db::verify_tenant_isolation`) REFUSES to serve any public table carrying a `tenant_id`
--     column without ENABLE + FORCE, so this table cannot ship without the policy.
--   * NO seed rows — requirement 2: a new account gets skills available and memory EMPTY. There is
--     deliberately nothing here to insert; the only writer is the customer-agent runtime itself.
--   * `(tenant_id, key)` unique — a memory is a named slot per tenant, so `remember` is an upsert
--     and a re-told fact replaces the old one rather than piling up.
--
-- The SKILLS library is NOT here: skills are versioned and shipped in the BINARY (src/customer_agent.rs),
-- read-only, so changing a skill ships a new app and updates every tenant without touching their
-- memories (requirement 6).

CREATE TABLE IF NOT EXISTS customer_agent_memories (
    id         UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id  UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    key        TEXT NOT NULL,
    content    TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_customer_agent_memories_tenant
    ON customer_agent_memories (tenant_id, updated_at DESC);
CREATE UNIQUE INDEX IF NOT EXISTS idx_customer_agent_memories_tenant_key
    ON customer_agent_memories (tenant_id, key);

-- RLS — required by the boot gate, the SAME tenant_isolation policy as every other tenant_id table.
ALTER TABLE customer_agent_memories ENABLE ROW LEVEL SECURITY;
ALTER TABLE customer_agent_memories FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON customer_agent_memories;
CREATE POLICY tenant_isolation ON customer_agent_memories
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');
