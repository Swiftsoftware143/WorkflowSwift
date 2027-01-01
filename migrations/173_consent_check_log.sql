-- 173 — ConsentLayer sender-check log (kanban t_279c1e69).
--
-- Every workflow send step asks the shared consent service (ConsentLayer,
-- `POST /v1/contact-checks`) TWICE per message: once before the send is queued and again
-- immediately before the provider call. One row here per answer, so the operator can see what
-- the consent service said and what the sender did about it.
--
-- TENANT SCOPING: `tenant_id` (== account id), the SAME `tenant_isolation` policy as every other
-- tenant-scoped table (the boot gate `db::verify_tenant_isolation` requires ENABLE + FORCE). The
-- account-erasure function (134) sweeps any table that carries a `tenant_id` column, so an
-- erased account's rows go with it.
--
-- The check is SHADOW for now: a denial with `must_block = false` is recorded (`blocked = false`)
-- and the send continues; a must-block (a suppression — an opt-out, a hard bounce, a complaint —
-- or any error/timeout, which fails closed) stops the step (`blocked = true`).

CREATE TABLE IF NOT EXISTS public.consent_check_log (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id         UUID NOT NULL REFERENCES public.accounts(id) ON DELETE CASCADE,
    point             TEXT NOT NULL CHECK (point IN ('queue', 'send')),
    channel           TEXT NOT NULL,
    purpose           TEXT NOT NULL,
    identifier_kind   TEXT NOT NULL,
    identifier        TEXT NOT NULL,
    workflow_id       UUID,
    step_index        INTEGER,
    campaign_ref      TEXT,
    workflow_ref      TEXT,
    correlation_key   TEXT NOT NULL,
    outcome           TEXT NOT NULL CHECK (outcome IN ('allowed', 'denied', 'error')),
    allowed           BOOLEAN NOT NULL,
    decision_id       UUID,
    code              TEXT,
    reason            TEXT,
    enforcement_mode  TEXT,
    must_block        BOOLEAN NOT NULL DEFAULT false,
    blocked           BOOLEAN NOT NULL DEFAULT false,
    error             TEXT,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_consent_check_log_tenant_created
    ON public.consent_check_log (tenant_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_consent_check_log_correlation
    ON public.consent_check_log (correlation_key);
CREATE INDEX IF NOT EXISTS idx_consent_check_log_workflow
    ON public.consent_check_log (workflow_id);

COMMENT ON TABLE public.consent_check_log IS
    'One row per ConsentLayer answer for a workflow Notify send (two per message: queue + send). '
    'blocked = true means the step stopped (must_block, or a check error — fail closed).';

ALTER TABLE public.consent_check_log ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.consent_check_log FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.consent_check_log;
CREATE POLICY tenant_isolation ON public.consent_check_log
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');
