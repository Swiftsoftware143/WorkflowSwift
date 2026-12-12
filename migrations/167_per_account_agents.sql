-- 167_per_account_agents.sql — per-account customer agents: the DATA, ISOLATION and CLAIM layer
-- (kanban t_dc4551ae, ARCHITECTURE 4.21 follow-on). This is the "code first" half of the card:
-- the schema and its isolation guarantees, with no model / no Hermes involved.
--
-- WHY EACH TABLE IS SHAPED THE WAY IT IS (each clause maps to a card requirement):
--
--   `agents` — requirement 1. One row per customer-owned automation agent. `tenant_id` is the
--     scoping column (the SAME column every tenant table carries since 151/154); `role` and
--     `status` are the card's columns; `status IN ('idle','running','paused','disabled')` gives
--     the kill switch its durable form (`disabled` = this account's agents are stopped).
--
--   `agent_memory` — requirement 1 + the PROOF. Memory is keyed (tenant_id, agent_id, key) so a
--     fact told to one agent is a DIFFERENT slot from the same key told to another agent, and —
--     because every tenant table is ENABLE + FORCE RLS under the `tenant_isolation` policy — a
--     query scoped to account A can never see account B's row. `value` is the card's column name.
--     `ON DELETE CASCADE` on BOTH FKs means deleting an agent deletes its memories, and deleting
--     an account deletes its agents AND their memories (the `erase_tenant` census in 134/151 also
--     child-first deletes every BASE TABLE carrying a `tenant_id`, so this table is erased for
--     free with the rest of the account's data — the PROOF's third leg).
--
--   `work_claims` — requirement 2. A LEASE, not a queue row: the worker takes a `unit` (one step
--     of a run) for `expires_at`. The UNIQUE(tenant_id, unit) index is what refuses a second claim
--     on the same unit — two agents cannot hold the same step. `expires_at` releases a dead
--     worker's claim: the claim function deletes rows past `expires_at` before inserting, so an
--     expired lease no longer blocks. (Composite tenant_id+unit, not bare unit, so one account
--     cannot squat another account's step id — the card's "unique constraint on the unit" is the
--     same-step-within-a-tenant refusal, made multi-tenant safe.)
--
--   `work_results` — Phase 2 requirement 5's "writes the result". One row per completed unit:
--     the worker writes the step's output here (tenant-scoped, RLS) and then releases the claim
--     (deletes the lease row). Keeping the result out of the lease table keeps the lease ephemeral,
--     which is what makes UNIQUE + expiry a correct lock.
--
--   `agent_limits` — Phase 2 requirement 7 (cost control). Per-ACCOUNT: a daily token cap and a
--     kill switch. The worker refuses to start a step when `kill_switch` is on or the day's spend
--     has hit `daily_cap`, and it adds the step's cost to `tokens_today`. `usage_date` lets the
--     worker reset the day's counter once per calendar day.
--
--   `customer_agent_memories` (migration 166, the earlier tenant-keyed-only memory) is DROPPED:
--     it was shipped the same day with ZERO rows, and this migration replaces it with the
--     agent-keyed `agent_memory` the card specifies. No data to carry; no dual memory store.
--
--   ALL FOUR new tenant tables carry `tenant_id`, are ENABLE + FORCE RLS under the ONE
--   `tenant_isolation` policy, and are FK'd to `accounts(id) ON DELETE CASCADE`. The boot gate
--   (`db::verify_tenant_isolation`) refuses to serve any `tenant_id` table without ENABLE + FORCE,
--   so a half-protected table cannot ship; the trailing DO block re-asserts it inside this
--   migration so a half-applied migration also cannot land.
--
--   The SKILLS library is NOT a table: skills are versioned and shipped in the BINARY
--   (src/customer_agent.rs `SKILLS` + `SKILLS_LIBRARY_VERSION`), read-only, identical for every
--   account (requirement 6). Changing a skill ships a new app and updates every tenant without
--   touching their memories.

BEGIN;

-- ── 1. agents — one customer-owned automation agent per row ─────────────────────────────────────
CREATE TABLE IF NOT EXISTS agents (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name        TEXT NOT NULL,
    role        TEXT NOT NULL DEFAULT 'worker',
    status      TEXT NOT NULL DEFAULT 'idle'
                CHECK (status IN ('idle','running','paused','disabled')),
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_agents_tenant ON agents (tenant_id);
CREATE UNIQUE INDEX IF NOT EXISTS idx_agents_tenant_name ON agents (tenant_id, name);

-- ── 2. agent_memory — a named slot per (tenant, agent, key) ─────────────────────────────────────
CREATE TABLE IF NOT EXISTS agent_memory (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    agent_id    UUID NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    key         TEXT NOT NULL,
    value       TEXT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_agent_memory_tenant ON agent_memory (tenant_id, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_agent_memory_agent ON agent_memory (agent_id);
CREATE UNIQUE INDEX IF NOT EXISTS idx_agent_memory_tenant_agent_key
    ON agent_memory (tenant_id, agent_id, key);

-- ── 3. work_claims — the lease: who holds which step until when ─────────────────────────────────
CREATE TABLE IF NOT EXISTS work_claims (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    agent_id    UUID NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    unit        TEXT NOT NULL,
    claimed_at  TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    expires_at  TIMESTAMPTZ NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_work_claims_tenant ON work_claims (tenant_id);
CREATE INDEX IF NOT EXISTS idx_work_claims_expires ON work_claims (expires_at);
-- The refusal: one agent can hold a unit; a second claim on the same unit is a UNIQUE violation.
CREATE UNIQUE INDEX IF NOT EXISTS idx_work_claims_tenant_unit ON work_claims (tenant_id, unit);

-- ── 4. work_results — the durable output of a completed unit ────────────────────────────────────
CREATE TABLE IF NOT EXISTS work_results (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id   UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    agent_id    UUID NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    unit        TEXT NOT NULL,
    result      JSONB NOT NULL,
    finished_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_work_results_tenant ON work_results (tenant_id);
CREATE INDEX IF NOT EXISTS idx_work_results_unit ON work_results (tenant_id, unit);

-- ── 5. agent_limits — per-account cost control: daily cap + kill switch ────────────────────────
CREATE TABLE IF NOT EXISTS agent_limits (
    tenant_id    UUID PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    daily_cap    INTEGER NOT NULL DEFAULT 100000,
    tokens_today INTEGER NOT NULL DEFAULT 0,
    usage_date   DATE NOT NULL DEFAULT CURRENT_DATE,
    kill_switch  BOOLEAN NOT NULL DEFAULT false,
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- ── 6. replace the earlier tenant-keyed-only memory store (zero rows, shipped the same day) ─────
DROP TABLE IF EXISTS customer_agent_memories;

-- ── 7. RLS — ENABLE + FORCE on every new tenant table, the ONE tenant_isolation policy ──────────
ALTER TABLE agents        ENABLE ROW LEVEL SECURITY;
ALTER TABLE agents        FORCE ROW LEVEL SECURITY;
ALTER TABLE agent_memory  ENABLE ROW LEVEL SECURITY;
ALTER TABLE agent_memory  FORCE ROW LEVEL SECURITY;
ALTER TABLE work_claims   ENABLE ROW LEVEL SECURITY;
ALTER TABLE work_claims   FORCE ROW LEVEL SECURITY;
ALTER TABLE work_results  ENABLE ROW LEVEL SECURITY;
ALTER TABLE work_results  FORCE ROW LEVEL SECURITY;
ALTER TABLE agent_limits  ENABLE ROW LEVEL SECURITY;
ALTER TABLE agent_limits  FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS tenant_isolation ON agents;
CREATE POLICY tenant_isolation ON agents
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

DROP POLICY IF EXISTS tenant_isolation ON agent_memory;
CREATE POLICY tenant_isolation ON agent_memory
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

DROP POLICY IF EXISTS tenant_isolation ON work_claims;
CREATE POLICY tenant_isolation ON work_claims
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

DROP POLICY IF EXISTS tenant_isolation ON work_results;
CREATE POLICY tenant_isolation ON work_results
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

DROP POLICY IF EXISTS tenant_isolation ON agent_limits;
CREATE POLICY tenant_isolation ON agent_limits
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- ── 8. boot gate (migration-local): every new tenant table is ENABLE + FORCE with the policy ───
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
      AND c.relname IN ('agents', 'agent_memory', 'work_claims', 'work_results', 'agent_limits')
      AND (NOT c.relrowsecurity
           OR NOT c.relforcerowsecurity
           OR NOT EXISTS (SELECT 1 FROM pg_policies p
                          WHERE p.schemaname = 'public' AND p.tablename = c.relname
                            AND p.policyname = 'tenant_isolation'));

    IF bad IS NOT NULL THEN
        RAISE EXCEPTION '167: these agent tables are NOT ENABLE+FORCE RLS with tenant_isolation: %', bad;
    END IF;
    RAISE NOTICE 'rls gate: every per-account agent table is ENABLE + FORCE with the tenant_isolation policy';
END $$;

COMMIT;
