-- 151: converge the tenant scoping column to `tenant_id` (ARCHITECTURE.md PART B step 4)
-- Renames 53 `aid` and 2 `account_id` columns to `tenant_id`, with matching index and
-- foreign-key renames, and repoints erase_tenant's v_root_cols to ['tenant_id'].
-- provider_keys keeps its aid+tenant_id mirror here (dropped in 152). DDL only; no rows touched.

-- ── 1. Column renames: aid -> tenant_id ─────────────────────────────
ALTER TABLE account_industries RENAME COLUMN aid TO tenant_id;
ALTER TABLE account_plans RENAME COLUMN aid TO tenant_id;
ALTER TABLE account_renditions RENAME COLUMN aid TO tenant_id;
ALTER TABLE account_templates RENAME COLUMN aid TO tenant_id;
ALTER TABLE admin_settings RENAME COLUMN aid TO tenant_id;
ALTER TABLE agent_profiles RENAME COLUMN aid TO tenant_id;
ALTER TABLE agent_tickets RENAME COLUMN aid TO tenant_id;
ALTER TABLE api_key_reveals RENAME COLUMN aid TO tenant_id;
ALTER TABLE api_keys RENAME COLUMN aid TO tenant_id;
ALTER TABLE audit_logs RENAME COLUMN aid TO tenant_id;
ALTER TABLE automations RENAME COLUMN aid TO tenant_id;
ALTER TABLE brand_monitor_items RENAME COLUMN aid TO tenant_id;
ALTER TABLE brand_monitors RENAME COLUMN aid TO tenant_id;
ALTER TABLE clients RENAME COLUMN aid TO tenant_id;
ALTER TABLE competitor_changes RENAME COLUMN aid TO tenant_id;
ALTER TABLE competitor_watch_items RENAME COLUMN aid TO tenant_id;
ALTER TABLE competitors RENAME COLUMN aid TO tenant_id;
ALTER TABLE coreswift_push_queue RENAME COLUMN aid TO tenant_id;
ALTER TABLE credit_transactions RENAME COLUMN aid TO tenant_id;
ALTER TABLE dashboard_data RENAME COLUMN aid TO tenant_id;
ALTER TABLE dashboard_data_sources RENAME COLUMN aid TO tenant_id;
ALTER TABLE dashboard_tab_config RENAME COLUMN aid TO tenant_id;
ALTER TABLE dashboard_workflow_links RENAME COLUMN aid TO tenant_id;
ALTER TABLE dashboards RENAME COLUMN aid TO tenant_id;
ALTER TABLE delivery_log RENAME COLUMN aid TO tenant_id;
ALTER TABLE email_templates RENAME COLUMN aid TO tenant_id;
ALTER TABLE extension_ingest_log RENAME COLUMN aid TO tenant_id;
ALTER TABLE feature_limits RENAME COLUMN aid TO tenant_id;
ALTER TABLE integration_targets RENAME COLUMN aid TO tenant_id;
ALTER TABLE invoices RENAME COLUMN aid TO tenant_id;
ALTER TABLE leads RENAME COLUMN aid TO tenant_id;
ALTER TABLE n8n_account_config RENAME COLUMN aid TO tenant_id;
ALTER TABLE notify_send_attempts RENAME COLUMN aid TO tenant_id;
ALTER TABLE onboarding_answers RENAME COLUMN aid TO tenant_id;
ALTER TABLE outbound_delivery RENAME COLUMN aid TO tenant_id;
ALTER TABLE payment_processor_settings RENAME COLUMN aid TO tenant_id;
ALTER TABLE payment_processor_webhook_events RENAME COLUMN aid TO tenant_id;
ALTER TABLE portfolio_companies RENAME COLUMN aid TO tenant_id;
ALTER TABLE prospecting_items RENAME COLUMN aid TO tenant_id;
ALTER TABLE prospecting_leads RENAME COLUMN aid TO tenant_id;
ALTER TABLE renditions RENAME COLUMN aid TO tenant_id;
ALTER TABLE surfaces RENAME COLUMN aid TO tenant_id;
ALTER TABLE tag_groups RENAME COLUMN aid TO tenant_id;
ALTER TABLE tags RENAME COLUMN aid TO tenant_id;
ALTER TABLE tickets RENAME COLUMN aid TO tenant_id;
ALTER TABLE user_api_keys RENAME COLUMN aid TO tenant_id;
ALTER TABLE users RENAME COLUMN aid TO tenant_id;
ALTER TABLE webhooks RENAME COLUMN aid TO tenant_id;
ALTER TABLE workflow_instances RENAME COLUMN aid TO tenant_id;
ALTER TABLE workflow_templates RENAME COLUMN aid TO tenant_id;
ALTER TABLE workflow_trigger_queue RENAME COLUMN aid TO tenant_id;
ALTER TABLE workflows RENAME COLUMN aid TO tenant_id;
ALTER TABLE workspace_webhook_secrets RENAME COLUMN aid TO tenant_id;

-- ── 2. Column renames: account_id -> tenant_id ───────────────────────
ALTER TABLE account_logos RENAME COLUMN account_id TO tenant_id;
ALTER TABLE checkout_sessions RENAME COLUMN account_id TO tenant_id;

-- ── 3. Unique-constraint renames ─────────────────────────────────────
ALTER TABLE account_industries RENAME CONSTRAINT account_industries_aid_industry_slug_key TO account_industries_tenant_id_industry_slug_key;
ALTER TABLE n8n_account_config RENAME CONSTRAINT n8n_account_config_aid_key TO n8n_account_config_tenant_id_key;
ALTER TABLE onboarding_answers RENAME CONSTRAINT onboarding_answers_aid_question_key_key TO onboarding_answers_tenant_id_question_key_key;
ALTER TABLE tags RENAME CONSTRAINT tags_aid_name_key TO tags_tenant_id_name_key;
ALTER TABLE users RENAME CONSTRAINT users_aid_email_key TO users_tenant_id_email_key;

-- ── 4. Plain index renames ───────────────────────────────────────────
ALTER INDEX idx_account_industries_aid RENAME TO idx_account_industries_tenant_id;
ALTER INDEX account_plans_one_active_per_aid RENAME TO account_plans_one_active_per_tenant_id;
ALTER INDEX idx_account_plans_aid RENAME TO idx_account_plans_tenant_id;
ALTER INDEX idx_account_renditions_aid RENAME TO idx_account_renditions_tenant_id;
ALTER INDEX idx_account_templates_aid RENAME TO idx_account_templates_tenant_id;
ALTER INDEX idx_agent_profiles_aid RENAME TO idx_agent_profiles_tenant_id;
ALTER INDEX idx_agent_tickets_aid RENAME TO idx_agent_tickets_tenant_id;
ALTER INDEX idx_api_keys_aid RENAME TO idx_api_keys_tenant_id;
ALTER INDEX idx_audit_logs_aid RENAME TO idx_audit_logs_tenant_id;
ALTER INDEX idx_automations_aid RENAME TO idx_automations_tenant_id;
ALTER INDEX idx_brand_monitor_aid RENAME TO idx_brand_monitor_tenant_id;
ALTER INDEX idx_brand_monitors_aid RENAME TO idx_brand_monitors_tenant_id;
ALTER INDEX idx_checkout_sessions_account RENAME TO idx_checkout_sessions_tenant_id;
ALTER INDEX idx_clients_aid RENAME TO idx_clients_tenant_id;
ALTER INDEX idx_competitor_changes_aid RENAME TO idx_competitor_changes_tenant_id;
ALTER INDEX idx_competitors_aid RENAME TO idx_competitors_tenant_id;
ALTER INDEX coreswift_push_queue_aid RENAME TO coreswift_push_queue_tenant_id;
ALTER INDEX idx_credit_transactions_aid RENAME TO idx_credit_transactions_tenant_id;
ALTER INDEX idx_dashboard_data_aid RENAME TO idx_dashboard_data_tenant_id;
ALTER INDEX idx_dashboard_sources_aid RENAME TO idx_dashboard_sources_tenant_id;
ALTER INDEX idx_dashboards_aid RENAME TO idx_dashboards_tenant_id;
ALTER INDEX idx_delivery_log_aid_attempted RENAME TO idx_delivery_log_tenant_id_attempted;
ALTER INDEX idx_extension_ingest_log_aid RENAME TO idx_extension_ingest_log_tenant_id;
ALTER INDEX idx_integration_targets_aid RENAME TO idx_integration_targets_tenant_id;
ALTER INDEX idx_leads_aid RENAME TO idx_leads_tenant_id;
ALTER INDEX idx_notify_attempts_aid_created RENAME TO idx_notify_attempts_tenant_id_created;
ALTER INDEX idx_onboarding_answers_aid RENAME TO idx_onboarding_answers_tenant_id;
ALTER INDEX outbound_delivery_aid_idx RENAME TO outbound_delivery_tenant_id_idx;
ALTER INDEX idx_portfolio_companies_aid RENAME TO idx_portfolio_companies_tenant_id;
ALTER INDEX idx_prospecting_leads_aid RENAME TO idx_prospecting_leads_tenant_id;
ALTER INDEX uq_surfaces_aid_slug RENAME TO uq_surfaces_tenant_id_slug;
ALTER INDEX idx_tag_groups_aid RENAME TO idx_tag_groups_tenant_id;
ALTER INDEX idx_tags_aid RENAME TO idx_tags_tenant_id;
ALTER INDEX idx_tickets_aid RENAME TO idx_tickets_tenant_id;
ALTER INDEX idx_users_aid RENAME TO idx_users_tenant_id;
ALTER INDEX idx_webhooks_aid RENAME TO idx_webhooks_tenant_id;
ALTER INDEX idx_workflow_instances_aid RENAME TO idx_workflow_instances_tenant_id;
ALTER INDEX idx_workflows_aid RENAME TO idx_workflows_tenant_id;

-- ── 5. Foreign-key renames (scoping column only) ──────────────────────
ALTER TABLE account_logos RENAME CONSTRAINT account_logos_account_id_fkey TO account_logos_tenant_id_fkey;
ALTER TABLE account_renditions RENAME CONSTRAINT account_renditions_aid_fkey TO account_renditions_tenant_id_fkey;
ALTER TABLE account_templates RENAME CONSTRAINT account_templates_aid_fkey TO account_templates_tenant_id_fkey;
ALTER TABLE agent_profiles RENAME CONSTRAINT agent_profiles_aid_fkey TO agent_profiles_tenant_id_fkey;
ALTER TABLE agent_tickets RENAME CONSTRAINT agent_tickets_aid_fkey TO agent_tickets_tenant_id_fkey;
ALTER TABLE checkout_sessions RENAME CONSTRAINT checkout_sessions_account_id_fkey TO checkout_sessions_tenant_id_fkey;
ALTER TABLE delivery_log RENAME CONSTRAINT delivery_log_aid_fkey TO delivery_log_tenant_id_fkey;
ALTER TABLE email_templates RENAME CONSTRAINT email_templates_aid_fkey TO email_templates_tenant_id_fkey;
ALTER TABLE leads RENAME CONSTRAINT leads_aid_fkey TO leads_tenant_id_fkey;
ALTER TABLE notify_send_attempts RENAME CONSTRAINT notify_send_attempts_aid_fkey TO notify_send_attempts_tenant_id_fkey;
ALTER TABLE onboarding_answers RENAME CONSTRAINT onboarding_answers_aid_fkey TO onboarding_answers_tenant_id_fkey;
ALTER TABLE payment_processor_settings RENAME CONSTRAINT payment_processor_settings_aid_fkey TO payment_processor_settings_tenant_id_fkey;
ALTER TABLE payment_processor_webhook_events RENAME CONSTRAINT payment_processor_webhook_events_aid_fkey TO payment_processor_webhook_events_tenant_id_fkey;
ALTER TABLE surfaces RENAME CONSTRAINT surfaces_aid_fkey TO surfaces_tenant_id_fkey;
ALTER TABLE tag_groups RENAME CONSTRAINT tag_groups_aid_fkey TO tag_groups_tenant_id_fkey;
ALTER TABLE tickets RENAME CONSTRAINT tickets_aid_fkey TO tickets_tenant_id_fkey;
ALTER TABLE user_api_keys RENAME CONSTRAINT user_api_keys_aid_fkey TO user_api_keys_tenant_id_fkey;
ALTER TABLE webhooks RENAME CONSTRAINT webhooks_aid_fkey TO webhooks_tenant_id_fkey;
ALTER TABLE workflow_templates RENAME CONSTRAINT workflow_templates_aid_fkey TO workflow_templates_tenant_id_fkey;
ALTER TABLE workflow_trigger_queue RENAME CONSTRAINT workflow_trigger_queue_aid_fkey TO workflow_trigger_queue_tenant_id_fkey;

-- ── 6. erase_tenant: v_root_cols converges to ['tenant_id'] ────────────
CREATE OR REPLACE FUNCTION public.erase_tenant(p_root uuid, p_actor uuid, p_actor_email text)
 RETURNS jsonb
 LANGUAGE plpgsql
AS $function$
DECLARE
  v_root_table  constant text   := 'accounts';
  v_root_cols   constant text[] := ARRAY['tenant_id'];
  v_plan_table  constant text   := 'account_plans';
  r             record;
  v_pass        int := 0;
  v_rows        bigint := 0;
  v_tables      bigint := 0;
  v_billing     bigint := 0;
  v_invoices    bigint := 0;
  v_left        bigint;
  v_audit       uuid;
  v_n           bigint;
  v_pass_rows   bigint;
BEGIN
  -- 0. billing documents are KEPT. Invoices are detached from the account, never deleted.
  FOR r IN SELECT table_name, column_name FROM information_schema.columns
            WHERE table_schema='public' AND table_name='invoices' AND column_name = ANY(v_root_cols) LOOP
    EXECUTE format('UPDATE %I SET %I = NULL WHERE %I = $1', r.table_name, r.column_name, r.column_name)
      USING p_root;
    GET DIAGNOSTICS v_invoices = ROW_COUNT;
    EXIT;
  END LOOP;

  -- 0b. the plan the customer was on is a billing document too: copy it, detached, then it cascades.
  FOR r IN SELECT column_name FROM information_schema.columns
            WHERE table_schema='public' AND table_name=v_plan_table AND column_name = ANY(v_root_cols) LOOP
    EXECUTE format('INSERT INTO erasure_billing_retention (erased_tenant_id, source, document)
                    SELECT $1, %L, to_jsonb(t) FROM %I t WHERE t.%I = $1', v_plan_table, v_plan_table, r.column_name)
      USING p_root;
    GET DIAGNOSTICS v_billing = ROW_COUNT;
    EXIT;
  END LOOP;

  -- 1. child-first delete over every table that names this account. Retry (up to 12 passes)
  --    tolerating foreign_key_violation so a NO ACTION / RESTRICT sibling is retried after the
  --    row blocking it is gone. Any other error RAISEs: success is never reported on a partial purge.
  --    BASE TABLE only: a VIEW (e.g. `credit_balance`) also exposes a root column in
  --    information_schema.columns but cannot be DELETEd, so views are excluded from the purge.
  WHILE v_pass < 12 LOOP
    v_pass := v_pass + 1;
    v_pass_rows := 0;
    FOR r IN SELECT c.table_name, c.column_name
              FROM information_schema.columns c
              JOIN information_schema.tables t
                ON t.table_name = c.table_name AND t.table_schema = c.table_schema
              WHERE c.table_schema='public' AND t.table_type='BASE TABLE'
                AND c.column_name = ANY(v_root_cols)
                AND c.table_name <> 'invoices'
                AND c.table_name <> v_root_table LOOP
      BEGIN
        EXECUTE format('DELETE FROM %I WHERE %I = $1', r.table_name, r.column_name) USING p_root;
        GET DIAGNOSTICS v_n = ROW_COUNT;
        IF v_n > 0 THEN
          v_tables := v_tables + 1;
          v_rows := v_rows + v_n;
          v_pass_rows := v_pass_rows + v_n;
        END IF;
      EXCEPTION WHEN foreign_key_violation THEN
        NULL;  -- a sibling still points here; the next pass retries after it is deleted
      END;
    END LOOP;
    -- A full pass deleted nothing new: either the tree is empty or a blocker the census below will
    -- catch. Stop rather than spin the remaining budget on an unchanged graph.
    EXIT WHEN v_pass_rows = 0;
  END LOOP;

  -- 2. the account itself (its own FKs CASCADE)
  EXECUTE format('DELETE FROM %I WHERE id = $1', v_root_table) USING p_root;

  -- 3. census: nothing may still name the account except the retained invoices (NULL now). BASE
  --    TABLE only, for the same reason as the delete loop (a view cannot be purged and must not be
  --    counted as leftover).
  SELECT COALESCE(sum(c), 0) INTO v_left FROM (
    SELECT (xpath('/row/c/text()', query_to_xml(
       format('SELECT count(*) AS c FROM %I WHERE %I = %L', c.table_name, c.column_name, p_root),
       false, true, '')))[1]::text::bigint AS c
    FROM information_schema.columns c
    JOIN information_schema.tables t
      ON t.table_name = c.table_name AND t.table_schema = c.table_schema
    WHERE c.table_schema='public' AND t.table_type='BASE TABLE'
      AND c.column_name = ANY(v_root_cols)
      AND c.table_name NOT IN ('invoices', v_root_table)
  ) s;
  IF v_left > 0 THEN
    RAISE EXCEPTION 'erasure incomplete: % rows still reference account %', v_left, p_root;
  END IF;

  -- 4. ONE audit row that survives the purge (no FK, no password, no token).
  INSERT INTO account_erasures (erased_tenant_id, actor_user_id, actor_email, action, records)
  VALUES (p_root, p_actor, p_actor_email, 'erase_data',
          jsonb_build_object('rows_deleted', v_rows, 'tables_touched', v_tables,
                             'billing_documents_retained', v_billing,
                             'invoices_retained', v_invoices))
  RETURNING id INTO v_audit;

  RETURN jsonb_build_object(
    'status', 'account_erased',
    'erased_tenant_id', p_root,
    'erased_at', now(),
    'audit_id', v_audit,
    'records', jsonb_build_object('rows_deleted', v_rows, 'tables_touched', v_tables,
                                  'billing_documents_retained', v_billing,
                                  'invoices_retained', v_invoices));
END $function$
