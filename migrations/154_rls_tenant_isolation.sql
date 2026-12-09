-- 154 — tenant isolation at the DATABASE level: ENABLE + FORCE ROW LEVEL SECURITY on every
-- tenant-scoped table, a per-table `tenant_isolation` policy keyed on `tenant_id`, and the
-- `app.tenant_id` / `app.service` session contract the app sets on every connection checkout.
--
-- WHY (PART B step 5, ARCHITECTURE.md rules 1-17): isolation is app-layer `WHERE tenant_id = $1`
-- clauses only. One forgotten predicate is a cross-tenant breach. RLS is the second, independent
-- layer that cannot be forgotten, because a query that does not name a tenant reads NOTHING.
--
-- THE CONTRACT, written by `db::apply_scope` on every pooled-connection checkout (src/db.rs):
--     app.tenant_id = '<uuid>'  — an authenticated tenant request: only that tenant's rows exist
--     app.service   = 'on'      — system work (boot backfills, background workers, the public
--                                 auth door, platform-admin reads) is cross-tenant BY DESIGN
--     neither                    — matches NOTHING (fail closed)
--
--   `nullif(current_setting('app.tenant_id', true), '')::uuid` is NULL when the GUC is unset or
--   empty, so an unscoped request reads and writes NOTHING. The `app.service = 'on'` arm is the
--   ONLY widening, and it is set exclusively by code that is already cross-tenant by design.
--
-- The application role is `workflowswift_app` (LOGIN NOSUPERUSER NOBYPASSRLS, owns 0 tables —
-- PART B step 3), so RLS is enforced on every app query. The owner `swift` is a superuser with
-- BYPASSRLS and is unaffected (migrations and the erasure DDL keep working).
--
-- TABLES TOUCHED:
--   * 76 tables already carry `tenant_id` (step 4) → ENABLE + FORCE + policy (section 2).
--   * `accounts` is the root tenant table (`accounts.id` IS the fleet tenant id) → id-keyed policy.
--   * 25 genuinely-global catalogue/config/audit tables AND 15 tenant-scoped CHILD tables get an
--     explicit documented exemption (`COMMENT ON TABLE`) naming the reason — never a silent skip.
--     The 15 children are tenant-scoped through a `tenant_id` parent FK (workflow_steps →
--     workflows, password_resets → users, …) but carry no scoping column of their own; adding one
--     means backfilling AND updating every INSERT site to bind it (a service-scoped INSERT would
--     otherwise stamp NULL and vanish from the tenant's view) — that is a dedicated follow-up card,
--     not this step.

BEGIN;

-- ────────────────────────────────────────────────────────────────────────────────────────────────
-- SECTION 2 — ENABLE + FORCE RLS on EVERY table that carries `tenant_id` (76), each with the ONE
-- `tenant_isolation` policy. A single dynamic pass keeps the census honest: whatever has a
-- tenant_id column is protected, with no hand-maintained list to drift.
-- ────────────────────────────────────────────────────────────────────────────────────────────────
DO $$
DECLARE
    t record;
    n int := 0;
BEGIN
    FOR t IN
        SELECT c.relname AS table_name
        FROM pg_class c
        JOIN pg_namespace ns ON ns.oid = c.relnamespace
        WHERE ns.nspname = 'public'
          AND c.relkind IN ('r', 'p')
          AND EXISTS (SELECT 1 FROM information_schema.columns ic
                      WHERE ic.table_schema = 'public' AND ic.table_name = c.relname
                        AND ic.column_name = 'tenant_id')
        ORDER BY c.relname
    LOOP
        EXECUTE format('ALTER TABLE public.%I ENABLE ROW LEVEL SECURITY', t.table_name);
        EXECUTE format('ALTER TABLE public.%I FORCE ROW LEVEL SECURITY', t.table_name);
        EXECUTE format('DROP POLICY IF EXISTS tenant_isolation ON public.%I', t.table_name);
        EXECUTE format(
            $fmt$CREATE POLICY tenant_isolation ON public.%I
                    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                           OR current_setting('app.service', true) = 'on')
                    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                           OR current_setting('app.service', true) = 'on')$fmt$,
            t.table_name);
        n := n + 1;
    END LOOP;
    RAISE NOTICE 'rls: % tenant table(s) now ENABLE + FORCE with the tenant_isolation policy', n;
END $$;

-- ────────────────────────────────────────────────────────────────────────────────────────────────
-- SECTION 3a — `accounts` is the ROOT tenant table: `accounts.id` IS the fleet tenant id, so the
-- policy keys on `id`, not `tenant_id`. A customer request sees exactly its own account row; the
-- service scope (register, admin console, background workers) sees them all.
-- ────────────────────────────────────────────────────────────────────────────────────────────────
ALTER TABLE accounts ENABLE ROW LEVEL SECURITY;
ALTER TABLE accounts FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON accounts;
CREATE POLICY tenant_isolation ON accounts
    USING (id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- ────────────────────────────────────────────────────────────────────────────────────────────────
-- SECTION 3b — tables LEFT OUTSIDE RLS, each with an EXPLICIT, documented exemption naming the
-- reason. Two classes:
--   * genuinely GLOBAL — catalogue/config/operator-audit tables with no per-tenant customer data;
--   * tenant-scoped CHILDREN — reachable only through a `tenant_id` parent FK; they need a
--     `tenant_id` backfill + INSERT-site updates (a dedicated follow-up), not a half-measure that
--     would stamp NULL on service-scoped writes.
-- ────────────────────────────────────────────────────────────────────────────────────────────────
COMMENT ON TABLE account_erasures           IS 'RLS exempt: operator audit trail of tenant erasures, written by erase_tenant (service scope) and read only by the admin console; no live tenant FK by design';
COMMENT ON TABLE api_key_events             IS 'RLS exempt: operator audit log of api-key lifecycle events; written tenant-scoped, read only by the admin console (no customer read route)';
COMMENT ON TABLE auth_attempt_guards        IS 'RLS exempt: cross-tenant credential throttle keyed by caller identity, not by tenant';
COMMENT ON TABLE available_providers        IS 'RLS exempt: global provider catalogue shared by every workspace';
COMMENT ON TABLE compliance_items           IS 'RLS exempt: global compliance item template catalogue';
COMMENT ON TABLE credit_packages            IS 'RLS exempt: global billing catalogue (credit packages)';
COMMENT ON TABLE email_send_log             IS 'RLS exempt: cross-tenant operational mail send log';
COMMENT ON TABLE erasure_billing_retention  IS 'RLS exempt: tax-retention mirror of erased tenants, admin-only';
COMMENT ON TABLE fleet_data_backfills       IS 'RLS exempt: fleet boot backfill markers, no tenant';
COMMENT ON TABLE industries                 IS 'RLS exempt: global industry catalogue';
COMMENT ON TABLE industry_data_sources      IS 'RLS exempt: global industry data source catalogue';
COMMENT ON TABLE industry_widget_sources    IS 'RLS exempt: global industry widget source catalogue';
COMMENT ON TABLE industry_widgets           IS 'RLS exempt: global industry widget catalogue';
COMMENT ON TABLE integration_destinations   IS 'RLS exempt: global integration destination catalogue (per plan); per-workspace targets live in integration_targets.tenant_id';
COMMENT ON TABLE integration_provider_presets IS 'RLS exempt: global integration provider preset catalogue';
COMMENT ON TABLE onboarding_forms           IS 'RLS exempt: global onboarding form template catalogue';
COMMENT ON TABLE onboarding_questions       IS 'RLS exempt: global onboarding question catalogue';
COMMENT ON TABLE payment_providers          IS 'RLS exempt: platform-level payment provider slots; per-workspace activation lives in payment_processor_settings.tenant_id';
COMMENT ON TABLE payment_webhook_events     IS 'RLS exempt: cross-tenant operational webhook event log';
COMMENT ON TABLE plan_capabilities          IS 'RLS exempt: global plan capability catalogue';
COMMENT ON TABLE plan_feature_definitions   IS 'RLS exempt: global plan feature catalogue';
COMMENT ON TABLE plan_tiers                 IS 'RLS exempt: global plan tier catalogue';
COMMENT ON TABLE provider_categories        IS 'RLS exempt: global provider category catalogue';
COMMENT ON TABLE step_types                 IS 'RLS exempt: global workflow step type catalogue';
COMMENT ON TABLE template_categories        IS 'RLS exempt: global template category catalogue';

-- Tenant-scoped CHILD tables: protected THROUGH their parent's tenant_id, but carrying no
-- scoping column of their own. Follow-up: add `tenant_id` (backfill + every INSERT site).
COMMENT ON TABLE account_template_versions   IS 'RLS exempt (deferred): tenant-scoped via account_templates.tenant_id; needs tenant_id backfill + INSERT-site updates';
COMMENT ON TABLE automation_runs             IS 'RLS exempt (deferred): tenant-scoped via automations.tenant_id; needs tenant_id backfill + INSERT-site updates';
COMMENT ON TABLE client_contacts             IS 'RLS exempt (deferred): tenant-scoped via clients.tenant_id; needs tenant_id backfill + INSERT-site updates';
COMMENT ON TABLE compliance_checks           IS 'RLS exempt (deferred): tenant-scoped via workflow_instances.tenant_id; needs tenant_id backfill + INSERT-site updates';
COMMENT ON TABLE dashboard_widgets           IS 'RLS exempt (deferred): tenant-scoped via dashboards.tenant_id; needs tenant_id backfill + INSERT-site updates';
COMMENT ON TABLE email_changes               IS 'RLS exempt (deferred): tenant-scoped via users.tenant_id; needs tenant_id backfill + INSERT-site updates';
COMMENT ON TABLE password_resets             IS 'RLS exempt (deferred): tenant-scoped via users.tenant_id; needs tenant_id backfill + INSERT-site updates';
COMMENT ON TABLE private_email_message_labels IS 'RLS exempt (deferred): tenant-scoped via private_email_messages.tenant_id; needs tenant_id backfill + INSERT-site updates';
COMMENT ON TABLE tag_assignments             IS 'RLS exempt (deferred): tenant-scoped via tags.tenant_id; needs tenant_id backfill + INSERT-site updates';
COMMENT ON TABLE ticket_steps                IS 'RLS exempt (deferred): tenant-scoped via agent_tickets.tenant_id; needs tenant_id backfill + INSERT-site updates';
COMMENT ON TABLE user_avatars                IS 'RLS exempt (deferred): tenant-scoped via users.tenant_id; needs tenant_id backfill + INSERT-site updates';
COMMENT ON TABLE workflow_execution_logs     IS 'RLS exempt (deferred): tenant-scoped via workflow_instances.tenant_id; needs tenant_id backfill + INSERT-site updates';
COMMENT ON TABLE workflow_instance_steps     IS 'RLS exempt (deferred): tenant-scoped via workflow_instances.tenant_id; needs tenant_id backfill + INSERT-site updates';
COMMENT ON TABLE workflow_steps              IS 'RLS exempt (deferred): tenant-scoped via workflows.tenant_id; needs tenant_id backfill + INSERT-site updates';
COMMENT ON TABLE workflow_template_steps     IS 'RLS exempt (deferred): tenant-scoped via workflow_templates.tenant_id; needs tenant_id backfill + INSERT-site updates';

-- ────────────────────────────────────────────────────────────────────────────────────────────────
-- SECTION 4 — boot gate: the census that PROVES the posture. Every table carrying `tenant_id`
-- (plus `accounts`) must be ENABLE + FORCE with a policy; a miss aborts the migration so a
-- half-protected tenant graph can never deploy.
-- ────────────────────────────────────────────────────────────────────────────────────────────────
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
      AND (c.relname = 'accounts'
           OR EXISTS (SELECT 1 FROM information_schema.columns ic
                      WHERE ic.table_schema = 'public' AND ic.table_name = c.relname
                        AND ic.column_name = 'tenant_id'))
      AND (NOT c.relrowsecurity
           OR NOT c.relforcerowsecurity
           OR NOT EXISTS (SELECT 1 FROM pg_policies p
                          WHERE p.schemaname = 'public' AND p.tablename = c.relname
                            AND p.policyname = 'tenant_isolation'));

    IF bad IS NOT NULL THEN
        RAISE EXCEPTION '154: these tenant tables are NOT ENABLE+FORCE RLS with tenant_isolation: %', bad;
    END IF;
    RAISE NOTICE 'rls gate: every tenant table is ENABLE + FORCE with the tenant_isolation policy';
END $$;

COMMIT;
