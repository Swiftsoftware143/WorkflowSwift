-- 171 — per-account Legal Library (David fleet standard 2026-12-15, bus seq 6104).
--
-- Store once / inherit / per-item override. WorkflowSwift's "account" is the tenant
-- (`accounts`, whose `id` IS the fleet tenant id). Each account stores its campaign rules,
-- privacy policy, GDPR text, cookie-consent text and affiliate disclosure ONCE. A workflow
-- (campaign) inherits the account default and may carry a per-item override; editing the default
-- updates every item still pointing at it. No copy of an account default is ever written into an
-- item row — the workflow only ever carries an EXPLICIT override, and NULL means "inherit".
--
-- doc_key is a free text key (not an enum) so a new doc kind needs no schema migration. This app's
-- five kinds are `campaign_rules`, `privacy_policy`, `gdpr`, `cookie_consent`, `affiliate_disclosure`
-- (no `reward_terms` — WorkflowSwift has no rewards module). They map to the shared-page slugs
-- `campaign-rules`, `privacy`, `gdpr`, `cookies`, `affiliate-disclosure` respectively.
--
-- TENANT SCOPING: `tenant_id` (== account id) with the SAME `tenant_isolation` policy as every other
-- tenant-scoped table (the boot gate `db::verify_tenant_isolation` refuses to serve a `tenant_id`
-- table without ENABLE + FORCE). Carrying `tenant_id` also means migration 134's `erase_tenant`
-- census child-first deletes this table when an account is erased — the same path as every other
-- piece of customer data.
--
-- PRE-POPULATION: every account starts with SAMPLE legal text (editable, not a blank page) — the
-- backfill in this migration covers existing accounts, and the AFTER-INSERT trigger covers new ones.

CREATE TABLE IF NOT EXISTS public.legal_documents (
    id         UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id  UUID NOT NULL REFERENCES public.accounts(id) ON DELETE CASCADE,
    doc_key    TEXT NOT NULL,
    title      TEXT NOT NULL,
    body       TEXT NOT NULL DEFAULT '',
    ack_line   TEXT,
    version    INTEGER NOT NULL DEFAULT 1,
    updated_by UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT legal_documents_tenant_doc_key UNIQUE (tenant_id, doc_key)
);

CREATE INDEX IF NOT EXISTS idx_legal_documents_tenant
    ON public.legal_documents (tenant_id);

COMMENT ON TABLE public.legal_documents IS
    'Per-account legal library (fleet standard 2026-12-15). Keyed by (tenant_id, doc_key); '
    'workflows inherit the account default and may carry a per-item override body. NULL override '
    '= inherit.';

-- Item-level override: a workflow (campaign) may override the account campaign_rules default.
-- NULL = inherit the account default.
ALTER TABLE public.workflows
    ADD COLUMN IF NOT EXISTS campaign_rules_override text;

COMMENT ON COLUMN public.workflows.campaign_rules_override IS
    'Per-campaign override of the account''s campaign_rules legal default. NULL = inherit.';

-- RLS — required by the boot gate, the SAME tenant_isolation policy as every other tenant_id table.
ALTER TABLE public.legal_documents ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.legal_documents FORCE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS tenant_isolation ON public.legal_documents;
CREATE POLICY tenant_isolation ON public.legal_documents
    USING (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on')
    WITH CHECK (tenant_id = nullif(current_setting('app.tenant_id', true), '')::uuid
           OR current_setting('app.service', true) = 'on');

-- ---------------------------------------------------------------------------------------------
-- PRE-POPULATION — one account's SAMPLE legal text, inserted by the backfill and the trigger.
-- The sample is a usable, editable starting point (never a blank page) and is the account's OWN
-- row, so an edit never reaches another account.
-- ---------------------------------------------------------------------------------------------
CREATE OR REPLACE FUNCTION public.provision_account_legal(p_aid uuid)
RETURNS integer
LANGUAGE plpgsql
AS $fn$
DECLARE
    created integer := 0;
BEGIN
    IF to_regclass('public.legal_documents') IS NULL THEN
        RETURN 0;
    END IF;

    INSERT INTO public.legal_documents (tenant_id, doc_key, title, body, ack_line)
    VALUES
        (p_aid, 'campaign_rules', 'Campaign Rules & Terms',
         'Messages sent through this account go to contacts who have asked to hear from us. We honour every opt-out within one business day. We do not sell or share our contact lists, and message content is our own — our offers, our news.',
         'By remaining subscribed you agree to these campaign rules.'),
        (p_aid, 'privacy_policy', 'Privacy Policy',
         'We collect the contact details you give us and use them to send the messages you asked for. We keep your details only while we need them, and we never sell them. You can ask us at any time what we hold about you, and we will correct or remove it.',
         NULL),
        (p_aid, 'gdpr', 'GDPR & Data Rights',
         'Where the GDPR applies, you have the right to access, correct, export and erase the personal data we hold about you, and to withdraw consent at any time. To use any of these rights, reply to any message we sent you or contact the sender directly.',
         NULL),
        (p_aid, 'cookie_consent', 'Cookie Consent',
         'This site uses essential cookies to keep you signed in and to remember your preferences. We do not use advertising cookies.',
         NULL),
        (p_aid, 'affiliate_disclosure', 'Affiliate Disclosure',
         'Some links we send may be affiliate links. If you buy through them we may earn a commission, at no extra cost to you.',
         NULL)
    ON CONFLICT (tenant_id, doc_key) DO NOTHING;

    GET DIAGNOSTICS created = ROW_COUNT;
    RETURN created;
EXCEPTION
    WHEN OTHERS THEN
        RAISE WARNING 'provision_account_legal(%): % (SQLSTATE %) - provisioning skipped, the calling transaction continues',
            p_aid, SQLERRM, SQLSTATE;
        RETURN 0;
END;
$fn$;

COMMENT ON FUNCTION public.provision_account_legal(uuid) IS
    'Gives one account its own editable sample legal library (five doc kinds). Idempotent: existing (possibly edited) rows are never touched.';

CREATE OR REPLACE FUNCTION public.trg_accounts_provision_legal()
RETURNS trigger
LANGUAGE plpgsql
AS $t1$
BEGIN
    PERFORM public.provision_account_legal(NEW.id);
    RETURN NEW;
END;
$t1$;

DROP TRIGGER IF EXISTS accounts_provision_legal ON public.accounts;
CREATE TRIGGER accounts_provision_legal
    AFTER INSERT ON public.accounts
    FOR EACH ROW
    EXECUTE FUNCTION public.trg_accounts_provision_legal();

-- Backfill every account that already exists (new accounts are covered by the trigger above).
DO $backfill$
DECLARE
    acct record;
BEGIN
    IF to_regclass('public.legal_documents') IS NULL THEN
        RETURN;
    END IF;
    FOR acct IN SELECT id FROM public.accounts LOOP
        PERFORM public.provision_account_legal(acct.id);
    END LOOP;
END;
$backfill$;
