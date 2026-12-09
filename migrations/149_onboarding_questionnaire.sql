-- 149_onboarding_questionnaire.sql
-- The data-driven onboarding questionnaire (kanban t_dbdeab02).
--
-- Same model as MissedCall's card t_62537e2a so the fleet stays consistent:
--   * ONE platform form (`onboarding_forms`) with an explicit version number;
--   * admin-editable questions (`onboarding_questions`) — key, label, help, type,
--     options, required, order, validation, conditional, maps_to;
--   * publishing is explicit (bumps `version`, stamps `published_at`);
--   * per-account answers (`onboarding_answers`) keyed by `(aid, question_key)`,
--     stamped with the form version the account answered, so changing the form
--     never rewrites an existing account's answers.
--
-- Industry is question one (key `industry`, maps_to `industry_slug`): its answer sets
-- `accounts.industry_slug` and seeds the industry dashboard + template set via the
-- SAME `crate::handlers::industry_handler::apply_industry` path the picker uses.

CREATE TABLE IF NOT EXISTS onboarding_forms (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    name text NOT NULL DEFAULT 'Customer onboarding',
    version integer NOT NULL DEFAULT 1,
    status text NOT NULL DEFAULT 'published',   -- 'draft' | 'published'
    published_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS onboarding_questions (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    form_id uuid NOT NULL REFERENCES onboarding_forms(id) ON DELETE CASCADE,
    key text NOT NULL,
    label text NOT NULL,
    help_text text,
    -- text | url | phone | select | multiselect | toggle | number
    type text NOT NULL DEFAULT 'text',
    options jsonb NOT NULL DEFAULT '[]'::jsonb,
    required boolean NOT NULL DEFAULT false,
    sort_order integer NOT NULL DEFAULT 0,
    -- e.g. {"format":"url"} — the only key the wizard/answer processor honours is `format`.
    validation jsonb,
    -- {"key":"booking_link","operator":"is_empty","value":null} — show_if.
    conditional jsonb,
    -- The merge token / account field this answer fills: 'industry_slug' or
    -- 'business.name' / 'business.website' / 'business.hours' /
    -- 'business.booking_link' / 'business.tone'.
    maps_to text,
    is_active boolean NOT NULL DEFAULT true,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (form_id, key)
);

CREATE INDEX IF NOT EXISTS idx_onboarding_questions_form
    ON onboarding_questions (form_id, sort_order);

CREATE TABLE IF NOT EXISTS onboarding_answers (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    aid uuid NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    question_key text NOT NULL,
    question_label text NOT NULL,
    value jsonb NOT NULL,
    form_version integer NOT NULL DEFAULT 1,
    answered_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (aid, question_key)
);

CREATE INDEX IF NOT EXISTS idx_onboarding_answers_aid ON onboarding_answers (aid);

-- Seed the one platform form (v1, already published so a fresh install has a live
-- wizard with no manual publish step) and its six default questions. The industry
-- question carries NO options: `maps_to = 'industry_slug'` marks it as the picker,
-- and the wizard renders it from the live `template_categories` list so adding an
-- industry later needs no form edit.
INSERT INTO onboarding_forms (name, version, status, published_at)
VALUES ('Customer onboarding', 1, 'published', now());

INSERT INTO onboarding_questions
    (form_id, key, label, help_text, type, options, required, sort_order, maps_to)
SELECT f.id, v.key, v.label, v.help, v.type, v.options, v.required, v.sort, v.maps_to
FROM onboarding_forms f
CROSS JOIN (VALUES
    ('industry',      'What industry are you in?',
     'Your industry drives the dashboard and templates you start with.',
     'select', '[]'::jsonb, true, 1, 'industry_slug'),
    ('business_name', 'What is your business name?',
     'Shown on your workspace and used in your templates.',
     'text',   '[]'::jsonb, true, 2, 'business.name'),
    ('website',       'What is your website?',
     'Used to personalise your automations.',
     'url',    '[]'::jsonb, true, 3, 'business.website'),
    ('hours',         'What are your business hours?',
     'Optional — e.g. "Mon–Fri 9–5".',
     'text',   '[]'::jsonb, false, 4, 'business.hours'),
    ('booking_link',  'Do you have a booking link?',
     'Optional — leave blank and templates will ask for preferred days instead.',
     'url',    '[]'::jsonb, false, 5, 'business.booking_link'),
    ('tone',          'How would you describe your brand tone?',
     'Optional — e.g. friendly, professional, playful.',
     'text',   '[]'::jsonb, false, 6, 'business.tone')
) AS v(key, label, help, type, options, required, sort, maps_to);
