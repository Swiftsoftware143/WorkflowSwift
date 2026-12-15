-- 172_platform_template_library_read.sql
-- The template library's platform catalogue (workflow_templates / workflow_template_steps rows with
-- tenant_id IS NULL) must be READABLE by every authenticated tenant, but migration 154 (and 161 for
-- the steps table) widened the tenant_isolation policy so those NULL-tenant rows are hidden from a
-- tenant-scoped request. Measured live: `GET /template-library` returned 0 rows, and editing a
-- provisioned copy answered 402 "higher plan" because `load_copy`'s JOIN to the source template's
-- plan tier found nothing (required_rank fell back to 2147483647).
--
-- These are PUBLIC rows by design (is_public = true). We add a SELECT-only arm for the platform
-- rows; INSERT/UPDATE/DELETE stay governed by the existing tenant_isolation WITH CHECK, so a tenant
-- can read the catalogue but can never write a NULL-tenant (platform) row.

DROP POLICY IF EXISTS platform_templates_readable ON public.workflow_templates;
CREATE POLICY platform_templates_readable ON public.workflow_templates
    FOR SELECT USING (tenant_id IS NULL);

DROP POLICY IF EXISTS platform_template_steps_readable ON public.workflow_template_steps;
CREATE POLICY platform_template_steps_readable ON public.workflow_template_steps
    FOR SELECT USING (tenant_id IS NULL);
