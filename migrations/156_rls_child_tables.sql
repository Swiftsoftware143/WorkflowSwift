-- 156 — close the RLS gap on the tenant-scoped CHILD tables (kanban t_7d012d78 item 1).
--
-- Migration 154 ENABLEd + FORCEd RLS on every table that already carried `tenant_id`, and
-- deliberately DEFERRED the child tables that carry a tenant's data only through their parent
-- FK. That deferral is the leak this card closes: a cross-tenant read of `workflow_steps`,
-- `workflow_instance_steps`, `workflow_execution_logs` or `dashboard_widgets` returns EVERY
-- tenant's rows because the table has no `tenant_id` of its own and no policy.
--
-- The tables here are exactly the ones the blueprint's item 1 names that 154 left unprotected:
--   * `workflow_steps`            — "steps"          (parent: workflows.tenant_id)
--   * `workflow_instance_steps`   — "steps"          (parent: workflow_instances.tenant_id)
--   * `workflow_execution_logs`   — "execution logs" (parent: workflow_instances.tenant_id)
--   * `dashboard_widgets`         — "dashboards"     (parent: dashboards.tenant_id)
--
-- Mechanism: add `tenant_id`, backfill it from the parent, and stamp every future write with a
-- BEFORE INSERT/UPDATE trigger that resolves the parent's tenant — so no INSERT-site sweep is
-- needed and a service-scoped write cannot stamp NULL and vanish from the tenant's view (the
-- exact risk migration 154 flagged). Then SET NOT NULL, ENABLE + FORCE RLS, and reuse the one
-- `tenant_isolation` policy.
--
-- Remaining deferred child tables (workflow_template_steps, tag_assignments, ticket_steps,
-- client_contacts, automation_runs, compliance_*, payment_webhook_events, user_avatars,
-- password_resets, email_changes, account_erasures, erasure_billing_retention, onboarding_*,
-- private_email_message_labels, integration_destinations, account_template_versions,
-- api_key_events, email_send_log) are a separate follow-up card; they were not in this card's
-- named list ("workflows, steps, instances, execution logs, research data, credentials,
-- dashboards"). "research data" has no table (the `research` step type was retired);
-- "credentials" and "instances"/"workflows" were already covered by 154.

-- ── workflow_steps: tenant_id = workflows.tenant_id via workflow_id ─────────────────────────────
ALTER TABLE workflow_steps ADD COLUMN IF NOT EXISTS tenant_id UUID;

CREATE OR REPLACE FUNCTION public.stamp_workflow_steps_tenant() RETURNS trigger AS $$
BEGIN
    SELECT tenant_id INTO NEW.tenant_id FROM workflows WHERE id = NEW.workflow_id;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_workflow_steps_tenant ON workflow_steps;
CREATE TRIGGER trg_workflow_steps_tenant
    BEFORE INSERT OR UPDATE OF workflow_id ON workflow_steps
    FOR EACH ROW EXECUTE FUNCTION stamp_workflow_steps_tenant();

-- ── workflow_instance_steps: tenant_id = workflow_instances.tenant_id via instance_id ───────────
ALTER TABLE workflow_instance_steps ADD COLUMN IF NOT EXISTS tenant_id UUID;

CREATE OR REPLACE FUNCTION public.stamp_instance_steps_tenant() RETURNS trigger AS $$
BEGIN
    SELECT tenant_id INTO NEW.tenant_id FROM workflow_instances WHERE id = NEW.instance_id;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_instance_steps_tenant ON workflow_instance_steps;
CREATE TRIGGER trg_instance_steps_tenant
    BEFORE INSERT OR UPDATE OF instance_id ON workflow_instance_steps
    FOR EACH ROW EXECUTE FUNCTION stamp_instance_steps_tenant();

-- ── workflow_execution_logs: tenant_id = workflow_instances.tenant_id via instance_id ───────────
ALTER TABLE workflow_execution_logs ADD COLUMN IF NOT EXISTS tenant_id UUID;

CREATE OR REPLACE FUNCTION public.stamp_execution_logs_tenant() RETURNS trigger AS $$
BEGIN
    SELECT tenant_id INTO NEW.tenant_id FROM workflow_instances WHERE id = NEW.instance_id;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_execution_logs_tenant ON workflow_execution_logs;
CREATE TRIGGER trg_execution_logs_tenant
    BEFORE INSERT OR UPDATE OF instance_id ON workflow_execution_logs
    FOR EACH ROW EXECUTE FUNCTION stamp_execution_logs_tenant();

-- ── dashboard_widgets: tenant_id = dashboards.tenant_id via dashboard_id ────────────────────────
ALTER TABLE dashboard_widgets ADD COLUMN IF NOT EXISTS tenant_id UUID;

CREATE OR REPLACE FUNCTION public.stamp_dashboard_widgets_tenant() RETURNS trigger AS $$
BEGIN
    SELECT tenant_id INTO NEW.tenant_id FROM dashboards WHERE id = NEW.dashboard_id;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_dashboard_widgets_tenant ON dashboard_widgets;
CREATE TRIGGER trg_dashboard_widgets_tenant
    BEFORE INSERT OR UPDATE OF dashboard_id ON dashboard_widgets
    FOR EACH ROW EXECUTE FUNCTION stamp_dashboard_widgets_tenant();

-- ── Backfill existing rows from their parent (parents are NOT NULL + ON DELETE CASCADE, so no
--    legitimate orphan can exist; any leftover NULL would mean a broken FK and must abort). ──────
UPDATE workflow_steps s SET tenant_id = w.tenant_id FROM workflows w WHERE w.id = s.workflow_id;
UPDATE workflow_instance_steps s SET tenant_id = i.tenant_id FROM workflow_instances i WHERE i.id = s.instance_id;
UPDATE workflow_execution_logs l SET tenant_id = i.tenant_id FROM workflow_instances i WHERE i.id = l.instance_id;
UPDATE dashboard_widgets d SET tenant_id = dd.tenant_id FROM dashboards dd WHERE dd.id = d.dashboard_id;

DO $$
DECLARE bad BIGINT;
BEGIN
    SELECT count(*) INTO bad FROM workflow_steps WHERE tenant_id IS NULL;
    IF bad > 0 THEN RAISE EXCEPTION '156: % workflow_steps rows failed tenant backfill', bad; END IF;
    SELECT count(*) INTO bad FROM workflow_instance_steps WHERE tenant_id IS NULL;
    IF bad > 0 THEN RAISE EXCEPTION '156: % workflow_instance_steps rows failed tenant backfill', bad; END IF;
    SELECT count(*) INTO bad FROM workflow_execution_logs WHERE tenant_id IS NULL;
    IF bad > 0 THEN RAISE EXCEPTION '156: % workflow_execution_logs rows failed tenant backfill', bad; END IF;
    SELECT count(*) INTO bad FROM dashboard_widgets WHERE tenant_id IS NULL;
    IF bad > 0 THEN RAISE EXCEPTION '156: % dashboard_widgets rows failed tenant backfill', bad; END IF;
END $$;

ALTER TABLE workflow_steps ALTER COLUMN tenant_id SET NOT NULL;
ALTER TABLE workflow_instance_steps ALTER COLUMN tenant_id SET NOT NULL;
ALTER TABLE workflow_execution_logs ALTER COLUMN tenant_id SET NOT NULL;
ALTER TABLE dashboard_widgets ALTER COLUMN tenant_id SET NOT NULL;

CREATE INDEX IF NOT EXISTS idx_workflow_steps_tenant ON workflow_steps(tenant_id);
CREATE INDEX IF NOT EXISTS idx_instance_steps_tenant ON workflow_instance_steps(tenant_id);
CREATE INDEX IF NOT EXISTS idx_execution_logs_tenant ON workflow_execution_logs(tenant_id);
CREATE INDEX IF NOT EXISTS idx_dashboard_widgets_tenant ON dashboard_widgets(tenant_id);

-- ── The same tenant_isolation policy 154 installed everywhere else. ─────────────────────────────
DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['workflow_steps','workflow_instance_steps','workflow_execution_logs','dashboard_widgets'] LOOP
        EXECUTE format('ALTER TABLE public.%I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE public.%I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format('DROP POLICY IF EXISTS tenant_isolation ON public.%I', t);
        EXECUTE format(
            $fmt$CREATE POLICY tenant_isolation ON public.%I
                 USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                        OR current_setting('app.service', true) = 'on')
                 WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
                        OR current_setting('app.service', true) = 'on')$fmt$, t);
    END LOOP;
END $$;

-- ── Gate: every one of the four is now ENABLE + FORCE with the policy (a miss aborts). ──────────
DO $$
DECLARE bad text;
BEGIN
    SELECT string_agg(c.relname, ', ') INTO bad
      FROM pg_class c
      JOIN pg_namespace n ON n.oid = c.relnamespace
     WHERE n.nspname = 'public'
       AND c.relname IN ('workflow_steps','workflow_instance_steps','workflow_execution_logs','dashboard_widgets')
       AND NOT (c.relrowsecurity AND c.relforcerowsecurity);
    IF bad IS NOT NULL THEN
        RAISE EXCEPTION '156: these child tables are NOT ENABLE+FORCE RLS: %', bad;
    END IF;
END $$;
