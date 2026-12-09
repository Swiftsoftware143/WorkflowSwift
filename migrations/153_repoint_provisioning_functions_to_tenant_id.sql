-- 153: repoint the two provisioning functions to the converged tenant_id column
-- Migration 151 renamed aid/account_id -> tenant_id across 55 tables. RENAME COLUMN auto-updates
-- dependent VIEW definitions but NOT function bodies (stored as opaque text), so the account-template
-- provisioning functions still referenced `aid`/`NEW.aid` and raised 42703 / "record new has no
-- field aid" on every signup (measured live: register 500). Recreate them against tenant_id.
CREATE OR REPLACE FUNCTION public.provision_account_templates(p_aid uuid)
 RETURNS integer
 LANGUAGE plpgsql
AS $function$
DECLARE
    acct_rank integer;
    created   integer := 0;
BEGIN
    IF to_regclass('public.account_templates') IS NULL
       OR to_regclass('public.workflow_templates') IS NULL
       OR to_regclass('public.workflow_template_steps') IS NULL THEN
        RETURN 0;
    END IF;

    SELECT COALESCE(MAX(pt.sort_order), 0)
      INTO acct_rank
      FROM public.accounts a
      LEFT JOIN public.account_plans ap ON ap.tenant_id = a.id AND ap.status = 'active'
      LEFT JOIN public.plan_tiers  pt ON pt.id = ap.plan_id
     WHERE a.id = p_aid;

    -- No such account: nothing to provision and nothing to warn about (a portfolio-sync door may call
    -- before its own row commits).
    IF acct_rank IS NULL THEN
        RETURN 0;
    END IF;

    INSERT INTO public.account_templates
        (tenant_id, source_template_id, library_key, name, description, category, tags, icon,
         definition, schema_version, version, provisioned_from_version)
    SELECT p_aid,
           t.id,
           t.library_key,
           t.name,
           t.description,
           COALESCE(NULLIF(t.category, ''), 'general'),
           COALESCE(t.tags, '[]'::jsonb),
           t.icon,
           jsonb_build_object(
               'schema_version', 1,
               'steps', COALESCE((
                   SELECT jsonb_agg(jsonb_build_object(
                              'step_type',   s.step_type,
                              'name',        s.name,
                              'description', s.description,
                              'sort_order',  s.sort_order,
                              'config',      s.config)
                          ORDER BY s.sort_order)
                     FROM public.workflow_template_steps s
                    WHERE s.template_id = t.id), '[]'::jsonb)),
           1,
           GREATEST(COALESCE(t.version, 1), 1),
           GREATEST(COALESCE(t.version, 1), 1)
      FROM public.workflow_templates t
      LEFT JOIN public.plan_tiers mt ON mt.slug = t.min_tier_slug
     WHERE t.tenant_id IS NULL
       AND t.is_public = true
       AND COALESCE(t.is_active, true)
       -- FAIL CLOSED: an unrecognised min_tier_slug (typo, retired tier) grants nothing.
       AND acct_rank >= COALESCE(mt.sort_order, 2147483647)
    ON CONFLICT (tenant_id, source_template_id) DO NOTHING;

    GET DIAGNOSTICS created = ROW_COUNT;
    RETURN created;
EXCEPTION
    WHEN OTHERS THEN
        RAISE WARNING 'provision_account_templates(%): % (SQLSTATE %) - provisioning skipped, the calling transaction continues',
            p_aid, SQLERRM, SQLSTATE;
        RETURN 0;
END;
$function$;

CREATE OR REPLACE FUNCTION public.trg_account_plans_provision_templates()
 RETURNS trigger
 LANGUAGE plpgsql
AS $function$
BEGIN
    PERFORM public.provision_account_templates(NEW.tenant_id);
    RETURN NEW;
END;
$function$;
