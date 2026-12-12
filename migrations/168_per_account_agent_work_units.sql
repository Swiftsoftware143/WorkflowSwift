-- 168_per_account_agent_work_units.sql — the WORK SOURCE for the customer-agent worker pool
-- (kanban t_748fe88e, PHASE 2). `work_claims` (migration 167) is a LEASE, not a queue: a claim
-- row is deleted on release and expired rows are deleted before each new claim, so the lease
-- table cannot be the durable source of "what is left to do". This table is that source — the
-- outbox of instructions a customer's agent has been asked to work, one row per unit.
--
-- The worker (src/agent_worker.rs) polls rows in status='pending' (cross-tenant, service scope),
-- then for each row takes a `work_claims` lease keyed on the row's `id` (the claim `unit`), runs
-- the step under that tenant's scope, writes the outcome to `work_results` (167) and marks the
-- row settled. `id` IS the claim unit: unique per tenant by construction, so a second claim on
-- the same work unit is refused by the existing UNIQUE(tenant_id, unit) index in 167.
--
-- Same shape as every tenant table since 151/154: `tenant_id` scoping column, FK to accounts(id)
-- ON DELETE CASCADE (deleting an account deletes its queued work for free via the same erase
-- path as its agents and memories), ENABLE + FORCE RLS under the ONE tenant_isolation policy, and
-- a migration-local boot gate that refuses to land a half-protected table.

BEGIN;

CREATE TABLE IF NOT EXISTS agent_work_units (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    agent_id    UUID NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    instruction TEXT NOT NULL,
    status      TEXT NOT NULL DEFAULT 'pending'
                CHECK (status IN ('pending','running','completed','failed')),
    error       TEXT,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_agent_work_units_pending
    ON agent_work_units (status, created_at);
CREATE INDEX IF NOT EXISTS idx_agent_work_units_tenant ON agent_work_units (tenant_id);
CREATE INDEX IF NOT EXISTS idx_agent_work_units_agent ON agent_work_units (agent_id);

ALTER TABLE agent_work_units ENABLE ROW LEVEL SECURITY;
ALTER TABLE agent_work_units FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS tenant_isolation ON agent_work_units;
CREATE POLICY tenant_isolation ON agent_work_units
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- ── boot gate (migration-local): the new table is ENABLE + FORCE with the one policy ───────────
DO $$
DECLARE
    bad text;
BEGIN
    SELECT string_agg(c.relname, ', ' ORDER BY c.relname)
    INTO bad
    FROM pg_class c
    JOIN pg_namespace n ON n.oid = c.relnamespace
    WHERE n.nspname = 'public'
      AND c.relkind IN ('r', 'p')
      AND c.relname IN ('agent_work_units')
      AND (NOT c.relrowsecurity
           OR NOT c.relforcerowsecurity
           OR NOT EXISTS (SELECT 1 FROM pg_policies p
                          WHERE p.schemaname = 'public' AND p.tablename = c.relname
                            AND p.policyname = 'tenant_isolation'));

    IF bad IS NOT NULL THEN
        RAISE EXCEPTION '168: agent_work_units is NOT ENABLE+FORCE RLS with tenant_isolation: %', bad;
    END IF;
    RAISE NOTICE 'rls gate: agent_work_units is ENABLE + FORCE with the tenant_isolation policy';
END $$;

COMMIT;
