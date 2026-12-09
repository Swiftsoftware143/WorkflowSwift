-- 158 — close the tenant_id NOT NULL gap on the six tenant-scoped tables that still allowed NULL
-- (kanban t_5da1d79a, PART B step 5 "add tenant_id NOT NULL where missing").
--
-- WHY
--   RLS hides a NULL-tenant row from every tenant request (`tenant_id = NULL` matches no policy
--   arm), so a row inserted without a tenant is a SILENT data-loss bug — it is written, then
--   invisible to the very tenant it belongs to. NOT NULL turns that into a hard failure at the
--   INSERT, which is the fail-loud behaviour the isolation guarantee wants.
--
--   The six tables below are genuinely tenant-scoped (one row belongs to exactly one account) and
--   carry ZERO NULL rows today, so `SET NOT NULL` is a pure constraint add with no data change.
--
-- DELIBERATELY LEFT NULLABLE (documented exemptions, NOT a gap):
--   * admin_settings, email_templates, feature_limits, workflow_templates — global catalogue /
--     config tables whose rows are shared across tenants (tenant_id NULL = the global / default
--     row); the RLS policy already keeps them out of every tenant's view.
--   * invoices — three legacy rows (2026-11-24) carry a NULL tenant_id and predate the tenant_id
--     backfill; RLS already hides them from every tenant request, and re-parenting a billing row
--     to the wrong account is worse than leaving it invisible. A data backfill is the right place
--     to close this, not a schema constraint.
--   * credit_balance — a VIEW, not a table; RLS is enforced through its base tables.

ALTER TABLE api_key_reveals ALTER COLUMN tenant_id SET NOT NULL;
ALTER TABLE provider_keys   ALTER COLUMN tenant_id SET NOT NULL;
ALTER TABLE user_api_keys   ALTER COLUMN tenant_id SET NOT NULL;
ALTER TABLE delivery_log    ALTER COLUMN tenant_id SET NOT NULL;
ALTER TABLE renditions      ALTER COLUMN tenant_id SET NOT NULL;
ALTER TABLE tickets         ALTER COLUMN tenant_id SET NOT NULL;
