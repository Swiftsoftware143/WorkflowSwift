-- 161 — close the RLS gap on the REMAINING tenant-scoped CHILD tables (kanban t_2f4da08c, PART B step 5b).
--
-- Migration 156 closed the four child tables its card named (workflow_steps, workflow_instance_steps,
-- workflow_execution_logs, dashboard_widgets). This migration closes the other eleven tables that carry
-- a tenant's data only through a parent FK and so were left OUTSIDE the RLS sweep (each still carries the
-- stale "RLS exempt (deferred)" COMMENT from 154). The leak is identical to 156's: a cross-tenant read of
-- any of these tables returns EVERY tenant's rows because the table has no `tenant_id` of its own and no policy.
--
--   account_template_versions   parent: account_templates.tenant_id      (via account_template_id)
--   automation_runs             parent: automations.tenant_id            (via automation_id)
--   client_contacts             parent: clients.tenant_id                (via client_id)
--   compliance_checks           parent: workflow_instances.tenant_id     (via instance_id)
--   email_changes               parent: users.tenant_id                  (via user_id)
--   password_resets             parent: users.tenant_id                  (via user_id)
--   private_email_message_labels parent: private_email_messages.tenant_id (via message_id)
--   tag_assignments             parent: tags.tenant_id                   (via tag_id)
--   ticket_steps                parent: agent_tickets.tenant_id          (via ticket_id)
--   user_avatars                parent: users.tenant_id                  (via user_id)
--   workflow_template_steps     parent: workflow_templates.tenant_id     (via template_id)
--
-- Mechanism (same as 156): add `tenant_id`, backfill it from the parent, and stamp every future write with
-- a BEFORE INSERT/UPDATE trigger that resolves the parent's tenant — so NO INSERT-site sweep is needed and a
-- service-scoped write (the private-email webhook writes private_email_message_labels, the execution worker
-- has no write path here) cannot stamp NULL and vanish from the tenant's view. Then SET NOT NULL, ENABLE +
-- FORCE RLS, and reuse the one `tenant_isolation` policy.
--
-- ONE DELIBERATE EXCEPTION — `workflow_template_steps`:
--   Its parent `workflow_templates` is a GLOBAL catalogue (tenant_id NULLABLE, migration 158 exemption:
--   "tenant_id NULL = the global / default row"). Today all 11 workflow_templates are platform-seeded
--   blueprints with `tenant_id IS NULL`, and all 69 workflow_template_steps belong to them. A `SET NOT NULL`
--   would therefore be UNSAFE (the backfill would leave 69 NULL rows). This table mirrors its parent exactly:
--   `tenant_id` stays NULLABLE, backfilled from the parent (NULL for global blueprints, the tenant's id for a
--   tenant-created template), and the same `tenant_isolation` policy applies — which already hides a NULL-tenant
--   row from every tenant request, the same behaviour 154 gave `workflow_templates` itself. No new gap: the
--   parent is already RLS-hidden from tenants, so its global steps were never tenant-reachable anyway.

-- ── account_template_versions: tenant_id = account_templates.tenant_id via account_template_id ────────────
ALTER TABLE account_template_versions ADD COLUMN IF NOT EXISTS tenant_id UUID;

CREATE OR REPLACE FUNCTION public.stamp_account_template_versions_tenant() RETURNS trigger AS $$
BEGIN
    SELECT tenant_id INTO NEW.tenant_id FROM account_templates WHERE id = NEW.account_template_id;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_account_template_versions_tenant ON account_template_versions;
CREATE TRIGGER trg_account_template_versions_tenant
    BEFORE INSERT OR UPDATE OF account_template_id ON account_template_versions
    FOR EACH ROW EXECUTE FUNCTION stamp_account_template_versions_tenant();

-- ── automation_runs: tenant_id = automations.tenant_id via automation_id ──────────────────────────────────
ALTER TABLE automation_runs ADD COLUMN IF NOT EXISTS tenant_id UUID;

CREATE OR REPLACE FUNCTION public.stamp_automation_runs_tenant() RETURNS trigger AS $$
BEGIN
    SELECT tenant_id INTO NEW.tenant_id FROM automations WHERE id = NEW.automation_id;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_automation_runs_tenant ON automation_runs;
CREATE TRIGGER trg_automation_runs_tenant
    BEFORE INSERT OR UPDATE OF automation_id ON automation_runs
    FOR EACH ROW EXECUTE FUNCTION stamp_automation_runs_tenant();

-- ── client_contacts: tenant_id = clients.tenant_id via client_id ──────────────────────────────────────────
ALTER TABLE client_contacts ADD COLUMN IF NOT EXISTS tenant_id UUID;

CREATE OR REPLACE FUNCTION public.stamp_client_contacts_tenant() RETURNS trigger AS $$
BEGIN
    SELECT tenant_id INTO NEW.tenant_id FROM clients WHERE id = NEW.client_id;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_client_contacts_tenant ON client_contacts;
CREATE TRIGGER trg_client_contacts_tenant
    BEFORE INSERT OR UPDATE OF client_id ON client_contacts
    FOR EACH ROW EXECUTE FUNCTION stamp_client_contacts_tenant();

-- ── compliance_checks: tenant_id = workflow_instances.tenant_id via instance_id ───────────────────────────
ALTER TABLE compliance_checks ADD COLUMN IF NOT EXISTS tenant_id UUID;

CREATE OR REPLACE FUNCTION public.stamp_compliance_checks_tenant() RETURNS trigger AS $$
BEGIN
    SELECT tenant_id INTO NEW.tenant_id FROM workflow_instances WHERE id = NEW.instance_id;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_compliance_checks_tenant ON compliance_checks;
CREATE TRIGGER trg_compliance_checks_tenant
    BEFORE INSERT OR UPDATE OF instance_id ON compliance_checks
    FOR EACH ROW EXECUTE FUNCTION stamp_compliance_checks_tenant();

-- ── email_changes: tenant_id = users.tenant_id via user_id ─────────────────────────────────────────────────
ALTER TABLE email_changes ADD COLUMN IF NOT EXISTS tenant_id UUID;

CREATE OR REPLACE FUNCTION public.stamp_email_changes_tenant() RETURNS trigger AS $$
BEGIN
    SELECT tenant_id INTO NEW.tenant_id FROM users WHERE id = NEW.user_id;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_email_changes_tenant ON email_changes;
CREATE TRIGGER trg_email_changes_tenant
    BEFORE INSERT OR UPDATE OF user_id ON email_changes
    FOR EACH ROW EXECUTE FUNCTION stamp_email_changes_tenant();

-- ── password_resets: tenant_id = users.tenant_id via user_id ───────────────────────────────────────────────
ALTER TABLE password_resets ADD COLUMN IF NOT EXISTS tenant_id UUID;

CREATE OR REPLACE FUNCTION public.stamp_password_resets_tenant() RETURNS trigger AS $$
BEGIN
    SELECT tenant_id INTO NEW.tenant_id FROM users WHERE id = NEW.user_id;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_password_resets_tenant ON password_resets;
CREATE TRIGGER trg_password_resets_tenant
    BEFORE INSERT OR UPDATE OF user_id ON password_resets
    FOR EACH ROW EXECUTE FUNCTION stamp_password_resets_tenant();

-- ── private_email_message_labels: tenant_id = private_email_messages.tenant_id via message_id ─────────────
ALTER TABLE private_email_message_labels ADD COLUMN IF NOT EXISTS tenant_id UUID;

CREATE OR REPLACE FUNCTION public.stamp_private_email_message_labels_tenant() RETURNS trigger AS $$
BEGIN
    SELECT tenant_id INTO NEW.tenant_id FROM private_email_messages WHERE id = NEW.message_id;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_private_email_message_labels_tenant ON private_email_message_labels;
CREATE TRIGGER trg_private_email_message_labels_tenant
    BEFORE INSERT OR UPDATE OF message_id ON private_email_message_labels
    FOR EACH ROW EXECUTE FUNCTION stamp_private_email_message_labels_tenant();

-- ── tag_assignments: tenant_id = tags.tenant_id via tag_id ─────────────────────────────────────────────────
ALTER TABLE tag_assignments ADD COLUMN IF NOT EXISTS tenant_id UUID;

CREATE OR REPLACE FUNCTION public.stamp_tag_assignments_tenant() RETURNS trigger AS $$
BEGIN
    SELECT tenant_id INTO NEW.tenant_id FROM tags WHERE id = NEW.tag_id;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_tag_assignments_tenant ON tag_assignments;
CREATE TRIGGER trg_tag_assignments_tenant
    BEFORE INSERT OR UPDATE OF tag_id ON tag_assignments
    FOR EACH ROW EXECUTE FUNCTION stamp_tag_assignments_tenant();

-- ── ticket_steps: tenant_id = agent_tickets.tenant_id via ticket_id ───────────────────────────────────────
ALTER TABLE ticket_steps ADD COLUMN IF NOT EXISTS tenant_id UUID;

CREATE OR REPLACE FUNCTION public.stamp_ticket_steps_tenant() RETURNS trigger AS $$
BEGIN
    SELECT tenant_id INTO NEW.tenant_id FROM agent_tickets WHERE id = NEW.ticket_id;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_ticket_steps_tenant ON ticket_steps;
CREATE TRIGGER trg_ticket_steps_tenant
    BEFORE INSERT OR UPDATE OF ticket_id ON ticket_steps
    FOR EACH ROW EXECUTE FUNCTION stamp_ticket_steps_tenant();

-- ── user_avatars: tenant_id = users.tenant_id via user_id ──────────────────────────────────────────────────
ALTER TABLE user_avatars ADD COLUMN IF NOT EXISTS tenant_id UUID;

CREATE OR REPLACE FUNCTION public.stamp_user_avatars_tenant() RETURNS trigger AS $$
BEGIN
    SELECT tenant_id INTO NEW.tenant_id FROM users WHERE id = NEW.user_id;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_user_avatars_tenant ON user_avatars;
CREATE TRIGGER trg_user_avatars_tenant
    BEFORE INSERT OR UPDATE OF user_id ON user_avatars
    FOR EACH ROW EXECUTE FUNCTION stamp_user_avatars_tenant();

-- ── workflow_template_steps: tenant_id = workflow_templates.tenant_id via template_id (NULLABLE parent) ───
ALTER TABLE workflow_template_steps ADD COLUMN IF NOT EXISTS tenant_id UUID;

CREATE OR REPLACE FUNCTION public.stamp_workflow_template_steps_tenant() RETURNS trigger AS $$
BEGIN
    SELECT tenant_id INTO NEW.tenant_id FROM workflow_templates WHERE id = NEW.template_id;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_workflow_template_steps_tenant ON workflow_template_steps;
CREATE TRIGGER trg_workflow_template_steps_tenant
    BEFORE INSERT OR UPDATE OF template_id ON workflow_template_steps
    FOR EACH ROW EXECUTE FUNCTION stamp_workflow_template_steps_tenant();

-- ── Backfill existing rows from their parent. The ten NOT-NULL tables have NOT NULL parents and 0 NULL-parent
--    rows (verified 2026-12-09), so any leftover NULL means a broken FK and must abort. workflow_template_steps
--    is EXEMPT: its parent is the NULLABLE global catalogue, so its 69 rows legitimately backfill to NULL. ───
UPDATE account_template_versions v SET tenant_id = p.tenant_id FROM account_templates p WHERE p.id = v.account_template_id;
UPDATE automation_runs r SET tenant_id = p.tenant_id FROM automations p WHERE p.id = r.automation_id;
UPDATE client_contacts c SET tenant_id = p.tenant_id FROM clients p WHERE p.id = c.client_id;
UPDATE compliance_checks c SET tenant_id = p.tenant_id FROM workflow_instances p WHERE p.id = c.instance_id;
UPDATE email_changes c SET tenant_id = p.tenant_id FROM users p WHERE p.id = c.user_id;
UPDATE password_resets r SET tenant_id = p.tenant_id FROM users p WHERE p.id = r.user_id;
UPDATE private_email_message_labels l SET tenant_id = p.tenant_id FROM private_email_messages p WHERE p.id = l.message_id;
UPDATE tag_assignments a SET tenant_id = p.tenant_id FROM tags p WHERE p.id = a.tag_id;
UPDATE ticket_steps s SET tenant_id = p.tenant_id FROM agent_tickets p WHERE p.id = s.ticket_id;
UPDATE user_avatars a SET tenant_id = p.tenant_id FROM users p WHERE p.id = a.user_id;
UPDATE workflow_template_steps s SET tenant_id = p.tenant_id FROM workflow_templates p WHERE p.id = s.template_id;

DO $$
DECLARE bad BIGINT;
BEGIN
    SELECT count(*) INTO bad FROM account_template_versions WHERE tenant_id IS NULL;
    IF bad > 0 THEN RAISE EXCEPTION '161: % account_template_versions rows failed tenant backfill', bad; END IF;
    SELECT count(*) INTO bad FROM automation_runs WHERE tenant_id IS NULL;
    IF bad > 0 THEN RAISE EXCEPTION '161: % automation_runs rows failed tenant backfill', bad; END IF;
    SELECT count(*) INTO bad FROM client_contacts WHERE tenant_id IS NULL;
    IF bad > 0 THEN RAISE EXCEPTION '161: % client_contacts rows failed tenant backfill', bad; END IF;
    SELECT count(*) INTO bad FROM compliance_checks WHERE tenant_id IS NULL;
    IF bad > 0 THEN RAISE EXCEPTION '161: % compliance_checks rows failed tenant backfill', bad; END IF;
    SELECT count(*) INTO bad FROM email_changes WHERE tenant_id IS NULL;
    IF bad > 0 THEN RAISE EXCEPTION '161: % email_changes rows failed tenant backfill', bad; END IF;
    SELECT count(*) INTO bad FROM password_resets WHERE tenant_id IS NULL;
    IF bad > 0 THEN RAISE EXCEPTION '161: % password_resets rows failed tenant backfill', bad; END IF;
    SELECT count(*) INTO bad FROM private_email_message_labels WHERE tenant_id IS NULL;
    IF bad > 0 THEN RAISE EXCEPTION '161: % private_email_message_labels rows failed tenant backfill', bad; END IF;
    SELECT count(*) INTO bad FROM tag_assignments WHERE tenant_id IS NULL;
    IF bad > 0 THEN RAISE EXCEPTION '161: % tag_assignments rows failed tenant backfill', bad; END IF;
    SELECT count(*) INTO bad FROM ticket_steps WHERE tenant_id IS NULL;
    IF bad > 0 THEN RAISE EXCEPTION '161: % ticket_steps rows failed tenant backfill', bad; END IF;
    SELECT count(*) INTO bad FROM user_avatars WHERE tenant_id IS NULL;
    IF bad > 0 THEN RAISE EXCEPTION '161: % user_avatars rows failed tenant backfill', bad; END IF;
END $$;

ALTER TABLE account_template_versions ALTER COLUMN tenant_id SET NOT NULL;
ALTER TABLE automation_runs ALTER COLUMN tenant_id SET NOT NULL;
ALTER TABLE client_contacts ALTER COLUMN tenant_id SET NOT NULL;
ALTER TABLE compliance_checks ALTER COLUMN tenant_id SET NOT NULL;
ALTER TABLE email_changes ALTER COLUMN tenant_id SET NOT NULL;
ALTER TABLE password_resets ALTER COLUMN tenant_id SET NOT NULL;
ALTER TABLE private_email_message_labels ALTER COLUMN tenant_id SET NOT NULL;
ALTER TABLE tag_assignments ALTER COLUMN tenant_id SET NOT NULL;
ALTER TABLE ticket_steps ALTER COLUMN tenant_id SET NOT NULL;
ALTER TABLE user_avatars ALTER COLUMN tenant_id SET NOT NULL;
-- workflow_template_steps deliberately stays NULLABLE (global-catalogue parent, see header).

CREATE INDEX IF NOT EXISTS idx_account_template_versions_tenant ON account_template_versions(tenant_id);
CREATE INDEX IF NOT EXISTS idx_automation_runs_tenant ON automation_runs(tenant_id);
CREATE INDEX IF NOT EXISTS idx_client_contacts_tenant ON client_contacts(tenant_id);
CREATE INDEX IF NOT EXISTS idx_compliance_checks_tenant ON compliance_checks(tenant_id);
CREATE INDEX IF NOT EXISTS idx_email_changes_tenant ON email_changes(tenant_id);
CREATE INDEX IF NOT EXISTS idx_password_resets_tenant ON password_resets(tenant_id);
CREATE INDEX IF NOT EXISTS idx_private_email_message_labels_tenant ON private_email_message_labels(tenant_id);
CREATE INDEX IF NOT EXISTS idx_tag_assignments_tenant ON tag_assignments(tenant_id);
CREATE INDEX IF NOT EXISTS idx_ticket_steps_tenant ON ticket_steps(tenant_id);
CREATE INDEX IF NOT EXISTS idx_user_avatars_tenant ON user_avatars(tenant_id);
CREATE INDEX IF NOT EXISTS idx_workflow_template_steps_tenant ON workflow_template_steps(tenant_id);

-- ── The same tenant_isolation policy 154/156 installed everywhere else. ────────────────────────────────────
DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY[
        'account_template_versions','automation_runs','client_contacts','compliance_checks',
        'email_changes','password_resets','private_email_message_labels','tag_assignments',
        'ticket_steps','user_avatars','workflow_template_steps'
    ] LOOP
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

-- ── Gate: all eleven are now ENABLE + FORCE with the policy (a miss aborts). ───────────────────────────────
DO $$
DECLARE bad text;
BEGIN
    SELECT string_agg(c.relname, ', ') INTO bad
      FROM pg_class c
      JOIN pg_namespace n ON n.oid = c.relnamespace
     WHERE n.nspname = 'public'
       AND c.relname IN ('account_template_versions','automation_runs','client_contacts','compliance_checks',
                         'email_changes','password_resets','private_email_message_labels','tag_assignments',
                         'ticket_steps','user_avatars','workflow_template_steps')
       AND NOT (c.relrowsecurity AND c.relforcerowsecurity);
    IF bad IS NOT NULL THEN
        RAISE EXCEPTION '161: these child tables are NOT ENABLE+FORCE RLS: %', bad;
    END IF;
END $$;

-- ── Clear the stale "RLS exempt (deferred)" COMMENTs 154 left on all fifteen child tables (the four 156
--    already protected keep their comment too; they are no longer exempt). ─────────────────────────────────
COMMENT ON TABLE account_template_versions IS NULL;
COMMENT ON TABLE automation_runs IS NULL;
COMMENT ON TABLE client_contacts IS NULL;
COMMENT ON TABLE compliance_checks IS NULL;
COMMENT ON TABLE dashboard_widgets IS NULL;
COMMENT ON TABLE email_changes IS NULL;
COMMENT ON TABLE password_resets IS NULL;
COMMENT ON TABLE private_email_message_labels IS NULL;
COMMENT ON TABLE tag_assignments IS NULL;
COMMENT ON TABLE ticket_steps IS NULL;
COMMENT ON TABLE user_avatars IS NULL;
COMMENT ON TABLE workflow_execution_logs IS NULL;
COMMENT ON TABLE workflow_instance_steps IS NULL;
COMMENT ON TABLE workflow_steps IS NULL;
COMMENT ON TABLE workflow_template_steps IS NULL;

-- ── Explain the one non-obvious choice for the next reader. ────────────────────────────────────────────────
COMMENT ON TABLE workflow_template_steps IS
    'tenant_id mirrors workflow_templates.tenant_id (NULLABLE global catalogue): NULL for platform-seeded blueprints, the owning account id for tenant-created templates. RLS hides NULL-tenant rows from tenant requests, same as workflow_templates.';
