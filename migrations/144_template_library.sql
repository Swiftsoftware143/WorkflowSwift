-- 144_template_library.sql — THE TEMPLATE LIBRARY: pre-populated in every account, editable, gated by plan tier
-- (David, 2026-12-08, kanban t_e923a89b)
--
-- WHAT DAVID ASKED FOR (verbatim): "just like cart abandonment needs a template we'll need some automation
-- templates put in the system. They can be editable but they should pre-populate all of the accounts.
-- Because that is one of the things they will get. And actually the templates I should be able to assign
-- depending on their plan level."
--
-- THE SHAPE THAT ANSWER IMPLIES, in four parts:
--   1. A LIBRARY. `workflow_templates` already holds the platform blueprints (aid IS NULL, is_public) and
--      their steps. This file adds the one field the library was missing — the PLAN TIER a template needs
--      (`min_tier_slug`) — and the stable `library_key` that lets a seed be re-run without duplicating.
--   2. A PER-ACCOUNT EDITABLE COPY. A new account does not merely SEE a template; it RECEIVES its own copy
--      (`account_templates`), with the whole template (including its steps) in one versioned JSONB
--      `definition`. Editing that copy can never touch the library or another account's copy, because it is
--      a different row in a different table.
--   3. PROVISIONING AT THE RIGHT MOMENTS, WITHOUT A REQUEST PATH. A trigger on `accounts` (every creation
--      door: signup, operator-create, portfolio sync) and on `account_plans` (every plan set/upgrade door)
--      calls ONE function, so no door can be forgotten and a future door inherits the behaviour. The
--      function inserts ONLY the missing copies (`ON CONFLICT DO NOTHING`), which is exactly what makes an
--      upgrade ADD the new tier's templates without rewriting the edits a customer already made.
--   4. GATING BY TIER RANK, FAILING CLOSED. `plan_tiers.sort_order` is the tier ladder
--      (free 0, starter 1, professional 2, enterprise 3). A template is granted when
--      `account_rank >= template_rank`. A template whose `min_tier_slug` names no plan tier is NEVER
--      granted (COALESCE to the maximum rank) — a typo must not silently hand an enterprise template to a
--      free account.
--
-- WHY A TRIGGER AND NOT SIX RUST CALL SITES: accounts are created by `auth/signup.rs`,
-- `admin_settings_handler.rs`, `portfolio_handler.rs`, `portfolio_sync_handler.rs` (two queries) and the
-- checkout handler, and the active plan is written by `auth/signup.rs`, `admin_settings_handler.rs`,
-- `tickets_handler.rs` and `portfolio_sync_handler.rs`. A per-call-site edit is six chances to miss the
-- seventh door that will be written next month. The database already enforces `one active plan per
-- account` with its own partial unique index; provisioning belongs at the same layer.
--
-- SAFETY: every block is guarded and idempotent. The function catches its own exception and returns 0, so
-- a provisioning fault can never roll back a customer's signup or a plan change — it is OBSERVABLE (a
-- warning in the log, and `account_templates` visibly missing rows) rather than fatal.
--
-- NOT IN THIS FILE: the API, MCP tools, screens and guide line (Rust/JS, same card). Nothing here prices
-- anything: `min_tier_slug` is a tier NAME, never a number, so no price appears on a customer surface.

-- ---------------------------------------------------------------------------------------------
-- 1. THE LIBRARY'S MISSING COLUMNS
-- ---------------------------------------------------------------------------------------------
DO $ddl$
BEGIN
    IF to_regclass('public.workflow_templates') IS NULL OR to_regclass('public.plan_tiers') IS NULL THEN
        RAISE NOTICE '144: skipped DDL - workflow_templates/plan_tiers absent on this database';
        RETURN;
    END IF;

    -- The tier a template requires, by plan_tiers.slug. NEVER a price and never a plan uuid: a tier slug
    -- survives a repricing, and the rank comparison lives in the provisioning function.
    ALTER TABLE public.workflow_templates
        ADD COLUMN IF NOT EXISTS min_tier_slug text NOT NULL DEFAULT 'free';

    -- Stable identity for a seeded library entry, so re-running a seed updates in place instead of adding a
    -- second copy of the same template. Only platform rows (aid IS NULL) are keyed this way.
    ALTER TABLE public.workflow_templates
        ADD COLUMN IF NOT EXISTS library_key text;

    -- The library's own version. A copy stamps the version it was taken from, so a later library change is
    -- visible as "your copy is from v1, the library is v2" instead of silently rewriting customer edits.
    ALTER TABLE public.workflow_templates
        ADD COLUMN IF NOT EXISTS version integer NOT NULL DEFAULT 1;
END;
$ddl$;

CREATE UNIQUE INDEX IF NOT EXISTS workflow_templates_library_key_uniq
    ON public.workflow_templates (library_key)
    WHERE library_key IS NOT NULL AND aid IS NULL;

-- ---------------------------------------------------------------------------------------------
-- 2. THE ACCOUNT'S OWN COPY + ITS VERSION HISTORY
-- ---------------------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS public.account_templates (
    id                 uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    aid                uuid NOT NULL REFERENCES public.accounts(id) ON DELETE CASCADE,
    -- The library entry this copy came from. SET NULL (never CASCADE) on delete: retiring a library entry
    -- must never delete a customer's stored template.
    source_template_id uuid REFERENCES public.workflow_templates(id) ON DELETE SET NULL,
    -- Copied at provisioning time so the row still names its origin after the library row is retired.
    library_key        text,
    name               text NOT NULL,
    description        text,
    category           text NOT NULL DEFAULT 'general',
    tags               jsonb NOT NULL DEFAULT '[]'::jsonb,
    icon               text,
    -- The whole template, steps included: {"schema_version":1,"steps":[{step_type,name,description,sort_order,config}]}.
    -- This is the copy the customer edits and the copy an install reads — never the library row.
    definition         jsonb NOT NULL,
    schema_version     integer NOT NULL DEFAULT 1,
    version            integer NOT NULL DEFAULT 1,
    -- TRUE once the customer has saved an edit to this copy. It exists so the operator screen can say
    -- "12 accounts have it, 3 edited theirs" without diffing JSON.
    is_edited          boolean NOT NULL DEFAULT false,
    provisioned_from_version integer,
    installed_at       timestamptz NOT NULL DEFAULT now(),
    updated_at         timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT account_templates_one_per_source UNIQUE (aid, source_template_id)
);

CREATE INDEX IF NOT EXISTS idx_account_templates_aid
    ON public.account_templates (aid);
CREATE INDEX IF NOT EXISTS idx_account_templates_source
    ON public.account_templates (source_template_id);

COMMENT ON TABLE public.account_templates IS
    'One row per (account, library template). The account''s OWN editable copy; editing it never changes workflow_templates or another account''s copy (kanban t_e923a89b).';

CREATE TABLE IF NOT EXISTS public.account_template_versions (
    id                  uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    account_template_id uuid NOT NULL REFERENCES public.account_templates(id) ON DELETE CASCADE,
    version             integer NOT NULL,
    name                text NOT NULL,
    description         text,
    definition          jsonb NOT NULL,
    -- Who saved this version: the user id from the session, or 'api-key:<name>' / 'system' for the doors
    -- that have no user. Free text on purpose — an audit trail must record what was true, not be forced
    -- into a uuid that would make the row unpublishable.
    saved_by            text,
    created_at          timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT account_template_versions_one_per_version UNIQUE (account_template_id, version)
);

/* ---------------------------------------------------------------------------------------------
   3. THE ONE PROVISIONING FUNCTION
   ---------------------------------------------------------------------------------------------
   Called by the triggers below and by the operator "re-run for this account" route. Reads the account's
   CURRENT tier rank and inserts a copy of every library entry at or below it that the account does not
   already hold. Returns the number of copies created (0 on a no-op, on an unknown account, or on a caught
   fault — the warning names the fault).

   `acct_rank` is the MAXIMUM rank among the account's active plan rows. The partial unique index
   `account_plans_one_active_per_aid` already guarantees at most one, and MAX keeps the answer sane if that
   index is ever absent in a restore. An account with NO active plan is Free (rank 0) — the same answer
   `list_templates` gives, so the gallery and the copy set cannot disagree.
   --------------------------------------------------------------------------------------------- */
CREATE OR REPLACE FUNCTION public.provision_account_templates(p_aid uuid)
RETURNS integer
LANGUAGE plpgsql
AS $fn$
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
      LEFT JOIN public.account_plans ap ON ap.aid = a.id AND ap.status = 'active'
      LEFT JOIN public.plan_tiers  pt ON pt.id = ap.plan_id
     WHERE a.id = p_aid;

    -- No such account: nothing to provision and nothing to warn about (a portfolio-sync door may call
    -- before its own row commits).
    IF acct_rank IS NULL THEN
        RETURN 0;
    END IF;

    INSERT INTO public.account_templates
        (aid, source_template_id, library_key, name, description, category, tags, icon,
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
     WHERE t.aid IS NULL
       AND t.is_public = true
       AND COALESCE(t.is_active, true)
       -- FAIL CLOSED: an unrecognised min_tier_slug (typo, retired tier) grants nothing.
       AND acct_rank >= COALESCE(mt.sort_order, 2147483647)
    ON CONFLICT (aid, source_template_id) DO NOTHING;

    GET DIAGNOSTICS created = ROW_COUNT;
    RETURN created;
EXCEPTION
    WHEN OTHERS THEN
        RAISE WARNING 'provision_account_templates(%): % (SQLSTATE %) - provisioning skipped, the calling transaction continues',
            p_aid, SQLERRM, SQLSTATE;
        RETURN 0;
END;
$fn$;

COMMENT ON FUNCTION public.provision_account_templates(uuid) IS
    'Gives one account its own editable copy of every library template its plan tier allows. Idempotent: existing (possibly edited) copies are never touched (kanban t_e923a89b).';

-- ---------------------------------------------------------------------------------------------
-- 4. THE TWO MOMENTS: ACCOUNT CREATED, PLAN SET OR CHANGED
-- ---------------------------------------------------------------------------------------------
CREATE OR REPLACE FUNCTION public.trg_accounts_provision_templates()
RETURNS trigger
LANGUAGE plpgsql
AS $t1$
BEGIN
    PERFORM public.provision_account_templates(NEW.id);
    RETURN NEW;
END;
$t1$;

DROP TRIGGER IF EXISTS accounts_provision_templates ON public.accounts;
CREATE TRIGGER accounts_provision_templates
    AFTER INSERT ON public.accounts
    FOR EACH ROW
    EXECUTE FUNCTION public.trg_accounts_provision_templates();

CREATE OR REPLACE FUNCTION public.trg_account_plans_provision_templates()
RETURNS trigger
LANGUAGE plpgsql
AS $t2$
BEGIN
    PERFORM public.provision_account_templates(NEW.aid);
    RETURN NEW;
END;
$t2$;

DROP TRIGGER IF EXISTS account_plans_provision_templates ON public.account_plans;
CREATE TRIGGER account_plans_provision_templates
    AFTER INSERT OR UPDATE ON public.account_plans
    FOR EACH ROW
    EXECUTE FUNCTION public.trg_account_plans_provision_templates();

-- ---------------------------------------------------------------------------------------------
-- 5. THE SEED LIBRARY (v1) — six automation templates, as RECORDS
-- ---------------------------------------------------------------------------------------------
-- Step vocabulary is constrained by the engine, not by this file:
--   * position 0 MUST be a `data-card` (assert_template_opens_with_data_card);
--   * every step type must be in EXECUTABLE_STEP_TYPES;
--   * customer-facing messages are `notify` on the `webhook` channel, because that channel depends on no
--     sender (email/SMS availability is per install, and a template that cannot install is not a template);
--     the step description tells the tenant to point it at their own sender (CoreSwift, MissedCall,
--     PageSprout/their provider). Waits are `delay` with an explicit duration_seconds; human decisions are
--     `manual`, which parks the run for Approve/Reject in run history.
DO $seed$
DECLARE
    still_missing text;
BEGIN
    IF to_regclass('public.workflow_templates') IS NULL
       OR to_regclass('public.workflow_template_steps') IS NULL THEN
        RAISE NOTICE '144: skipped seed - workflow_templates absent on this database';
        RETURN;
    END IF;

    INSERT INTO public.workflow_templates
        (id, name, description, category, tags, is_public, aid, is_active, sort_order,
         min_tier_slug, library_key, version, icon)
    SELECT uuid_generate_v4(), v.name, v.description, v.category, v.tags, true, NULL, true,
           v.sort_order, v.min_tier_slug, v.library_key, 1, v.icon
      FROM (VALUES
        ('Welcome & Onboarding',
         'Every new customer gets the same first week: welcome message, a check that their details are right, a check-in after a day, and a confirmed first win. Copy it, then edit the wording and the waits to match how you actually onboard.',
         'general', '["onboarding","welcome","retention"]'::jsonb, 100, 'free', 'welcome-onboarding', '👋'),
        ('Missed-call text-back',
         'A missed call is a lost sale unless someone answers it in minutes. This template texts the caller back, waits an hour, then puts the lead in front of a person. Point the send step at your SMS sender (MissedCall, Twilio or your provider).',
         'general', '["missed-call","text-back","lead"]'::jsonb, 110, 'free', 'missed-call-textback', '📞'),
        ('Checkout & cart recovery',
         'The shopper left without paying. Wait an hour, send the first reminder, wait a day, send one more nudge, then have a person look at what was recovered. The events come from whoever owns the checkout (Mintbird, PageSprout, your store) - stop the run the moment the order is paid.',
         'e-commerce', '["checkout","cart","recovery","revenue"]'::jsonb, 120, 'starter', 'checkout-recovery', '🛒'),
        ('Demo & quote no-show re-book',
         'Someone booked a demo or asked for a quote and did not turn up. Confirm the miss, offer two new times, follow up once more after two days, then mark the outcome. Works for sales calls and for on-site quotes.',
         'real-estate', '["no-show","rebook","sales"]'::jsonb, 130, 'starter', 'no-show-rebook', '📅'),
        ('Win-back a lapsed customer',
         'A customer who has not bought in a while is cheaper to recover than a stranger is to win. Wait the lapsed window, send the win-back message, then a single offer, and record what came back.',
         'e-commerce', '["win-back","lapsed","retention"]'::jsonb, 140, 'professional', 'winback-lapsed', '🔁'),
        ('Referral & review ask',
         'Ask the happiest customers for a review and a referral while the win is fresh: confirm they are happy, ask for the review, wait a week, then ask whether they know someone else who needs you.',
         'general', '["referral","review","advocacy"]'::jsonb, 150, 'enterprise', 'referral-review', '⭐')
      ) AS v(name, description, category, tags, sort_order, min_tier_slug, library_key, icon)
     WHERE NOT EXISTS (
         SELECT 1 FROM public.workflow_templates t
          WHERE t.library_key = v.library_key AND t.aid IS NULL);

    -- The five pre-existing platform blueprints join the ladder too, so the library is one list and the
    -- gating story is complete rather than "six seed templates plus five ungoverned ones".
    UPDATE public.workflow_templates t
       SET min_tier_slug = v.tier,
           library_key   = COALESCE(t.library_key, v.key),
           is_public     = true,
           is_active     = true
      FROM (VALUES
        ('Client Onboarding',               'free',         'client-onboarding'),
        ('Lead Generation',                 'starter',      'lead-generation'),
        ('Newsletter Campaign',             'starter',      'newsletter-campaign'),
        ('Project Delivery',                'professional', 'project-delivery'),
        ('Government Contracting Lifecycle','enterprise',   'government-contracting')
      ) AS v(name, tier, key)
     WHERE t.aid IS NULL AND t.name = v.name;

    -- STEPS. Inserted only for a library row that still carries none, so re-running this file never
    -- overwrites a tenant-editable library row an operator has since edited.
    INSERT INTO public.workflow_template_steps
        (id, template_id, step_type, name, description, sort_order, config)
    SELECT uuid_generate_v4(), t.id, v.step_type, v.name, v.description, v.sort_order, v.config
      FROM (VALUES
        -- Welcome & Onboarding
        ('welcome-onboarding', 'data-card', 'New customer intake',
         'Pick the dashboard widget this run opens with.', 0, NULL::jsonb),
        ('welcome-onboarding', 'manual', 'Check the signup details',
         'Everything you need to deliver is on the record - name, contact and what they bought.', 1, NULL),
        ('welcome-onboarding', 'notify', 'Send the welcome message',
         'Point this at your email sender. Until a URL is set the step records that no URL is configured.', 2,
         '{"channel":"webhook","recipient":""}'::jsonb),
        ('welcome-onboarding', 'delay', 'Wait a day, then follow up',
         'Give them a day with the product before you ask anything.', 3,
         '{"duration_seconds":86400}'::jsonb),
        ('welcome-onboarding', 'manual', 'Confirm the first win',
         'They have done the thing they bought this for. Mark it done, or hand it to support.', 4, NULL),

        -- Missed-call text-back
        ('missed-call-textback', 'data-card', 'Missed calls this run',
         'Pick the dashboard widget holding the missed calls this run works.', 0, NULL),
        ('missed-call-textback', 'notify', 'Text the caller back',
         'Point this at your SMS sender (MissedCall, Twilio or your provider) with a short "sorry we missed you" message.', 1,
         '{"channel":"webhook","recipient":""}'::jsonb),
        ('missed-call-textback', 'delay', 'Wait an hour',
         'Most callers reply within the hour; do not pile a second message on top.', 2,
         '{"duration_seconds":3600}'::jsonb),
        ('missed-call-textback', 'manual', 'Call the lead back',
         'If they replied, call them. If they did not, decide whether one more text is worth it.', 3, NULL),
        ('missed-call-textback', 'manual', 'Close or hand to sales',
         'Record booked or lost so the same lead is never worked twice.', 4, NULL),

        -- Checkout & cart recovery
        ('checkout-recovery', 'data-card', 'Abandoned carts this run',
         'Pick the dashboard widget holding the carts this run works.', 0, NULL),
        ('checkout-recovery', 'delay', 'Wait one hour after the cart is abandoned',
         'Long enough to be a real abandonment, short enough to still be useful.', 1,
         '{"duration_seconds":3600}'::jsonb),
        ('checkout-recovery', 'notify', 'Send the first recovery message',
         'Point this at your email or SMS sender, and make it easy to finish the order.', 2,
         '{"channel":"webhook","recipient":""}'::jsonb),
        ('checkout-recovery', 'delay', 'Wait a day',
         'One nudge, one day, one more try - three messages is a campaign, four is harassment.', 3,
         '{"duration_seconds":86400}'::jsonb),
        ('checkout-recovery', 'notify', 'Send the second nudge',
         'Optional: add your incentive here only if the margin allows it.', 4,
         '{"channel":"webhook","recipient":""}'::jsonb),
        ('checkout-recovery', 'manual', 'Review what came back',
         'Before anything else is sent, confirm the order is still unpaid - a purchase must stop the run.', 5, NULL),

        -- Demo & quote no-show re-book
        ('no-show-rebook', 'data-card', 'Appointments this run',
         'Pick the dashboard widget holding the appointments this run works.', 0, NULL),
        ('no-show-rebook', 'manual', 'Confirm the appointment was missed',
         'A no-show is only a no-show if they did not turn up and did not cancel.', 1, NULL),
        ('no-show-rebook', 'notify', 'Offer two new times',
         'Point this at your email or SMS sender. Two concrete times beat "let us know when".', 2,
         '{"channel":"webhook","recipient":""}'::jsonb),
        ('no-show-rebook', 'delay', 'Wait two days',
         'Then one last follow-up, and stop.', 3, '{"duration_seconds":172800}'::jsonb),
        ('no-show-rebook', 'notify', 'Send the last follow-up',
         'Keep it short: still interested?', 4,
         '{"channel":"webhook","recipient":""}'::jsonb),
        ('no-show-rebook', 'manual', 'Mark re-booked or lost',
         'The outcome is the only thing this template needs to report.', 5, NULL),

        -- Win-back a lapsed customer
        ('winback-lapsed', 'data-card', 'Lapsed customers this run',
         'Pick the dashboard widget holding the customers this run works.', 0, NULL),
        ('winback-lapsed', 'delay', 'Wait the lapsed window',
         'Set this to the gap that actually means lapsed for you (14 days here).', 1,
         '{"duration_seconds":1209600}'::jsonb),
        ('winback-lapsed', 'notify', 'Send the win-back message',
         'Name what they bought before, and what is new since.', 2,
         '{"channel":"webhook","recipient":""}'::jsonb),
        ('winback-lapsed', 'notify', 'Send one offer',
         'Optional: a single offer, never a drip of discounts.', 3,
         '{"channel":"webhook","recipient":""}'::jsonb),
        ('winback-lapsed', 'manual', 'Record what came back',
         'Recovered or lost - the result is the point of the template.', 4, NULL),

        -- Referral & review ask
        ('referral-review', 'data-card', 'Happy customers this run',
         'Pick the dashboard widget holding the customers this run works.', 0, NULL),
        ('referral-review', 'manual', 'Confirm they are happy',
         'Never ask for a public review from someone who has an open complaint.', 1, NULL),
        ('referral-review', 'notify', 'Ask for the review',
         'Point this at your email or SMS sender, and link straight to the review page.', 2,
         '{"channel":"webhook","recipient":""}'::jsonb),
        ('referral-review', 'delay', 'Wait a week',
         'Give the review time to land before you ask for anything else.', 3,
         '{"duration_seconds":604800}'::jsonb),
        ('referral-review', 'notify', 'Ask for the referral',
         'One sentence: who else do you know that needs this?', 4,
         '{"channel":"webhook","recipient":""}'::jsonb)
      ) AS v(library_key, step_type, name, description, sort_order, config)
      JOIN public.workflow_templates t
        ON t.library_key = v.library_key AND t.aid IS NULL
     WHERE NOT EXISTS (
         SELECT 1 FROM public.workflow_template_steps s WHERE s.template_id = t.id);

    -- Name what is still empty, so an operator reading the boot log knows the library is not complete
    -- rather than discovering it from a customer.
    SELECT string_agg(t.name, ', ')
      INTO still_missing
      FROM public.workflow_templates t
     WHERE t.aid IS NULL
       AND COALESCE(t.is_active, true)
       AND NOT EXISTS (SELECT 1 FROM public.workflow_template_steps s WHERE s.template_id = t.id);
    IF still_missing IS NOT NULL THEN
        RAISE NOTICE '144: library entries still carrying no steps: %', still_missing;
    END IF;
END;
$seed$;

-- ---------------------------------------------------------------------------------------------
-- 6. BACKFILL — the accounts that already exist get theirs too
-- ---------------------------------------------------------------------------------------------
-- Same function, same idempotence: an account that already holds a copy keeps it untouched.
DO $backfill$
DECLARE
    acct record;
    made integer;
    total integer := 0;
BEGIN
    IF to_regclass('public.account_templates') IS NULL THEN
        RETURN;
    END IF;
    FOR acct IN SELECT id FROM public.accounts LOOP
        made := public.provision_account_templates(acct.id);
        total := total + made;
    END LOOP;
    RAISE NOTICE '144: template library backfill created % copies across existing accounts', total;
END;
$backfill$;
