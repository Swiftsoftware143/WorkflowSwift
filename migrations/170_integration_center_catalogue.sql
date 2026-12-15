-- 170: Integration Center catalogue — sign-up links + the "this app actually uses it" flag.
--
-- David's fleet rule (2026-12-15): the Integration Center is a DATA-BACKED catalogue grid, not a
-- 274-provider wall. It shows ONLY the providers this app actually reads a BYOK credential for —
-- the 11 that resolve through `provider_keys` in this crate:
--
--   AI:      openai, anthropic, deepseek, gemini   (src/ai_llm.rs AI_PROVIDERS)
--   Email:   mailgun, sendgrid, sendiio, smtp      (src/email.rs EMAIL_PROVIDERS)
--   SMS:     twilio                                (src/sms.rs SMS_PROVIDERS)
--   Data:    google_places                         (src/handlers/prospecting_handler.rs)
--   CRM:     coreswift                             (src/handlers/coreswift_external.rs)
--
-- Everything else in `available_providers` is NOT a provider-key integration this app uses:
--   * payment processors (stripe/nmi/epi)       -> their own Payments screen (payment_processors table)
--   * cross-app destinations (funnelswift/incentiveswift) -> Integration Targets / Destination Values
--   * hexomatic                                 -> accounts.hexomatic_key (its own Prospecting screen)
--   * n8n                                       -> platform proxy, admin-only, not a per-tenant key
--   * coming_soon rows (facebook, letterman, linkedin, nexweave, openclaw, sam_gov, yelp) -> no code
--     path reads a key, so a Connect button would store a key nothing reads ("Connect that does nothing").
--
-- `show_in_integration_center` is the explicit, data-backed signal the console filters on, so a
-- connector can be added later with ONE row change (INSERT + set the flag + a sign_up_url), never a
-- code change.

ALTER TABLE available_providers ADD COLUMN IF NOT EXISTS sign_up_url TEXT;
ALTER TABLE available_providers ADD COLUMN IF NOT EXISTS show_in_integration_center BOOLEAN NOT NULL DEFAULT false;

-- Fix the category column the Integration Center's category filter reads. Migration 036 set 'ai' for
-- openai/anthropic/deepseek and 086/098 seeded gemini/google_places/n8n, but the live catalogue shows
-- the AI rows and n8n with a NULL category (the 036 UPDATE ran before those rows existed on some
-- installs), so the filter would drop them. Re-assert the categories here — idempotent.
UPDATE available_providers SET category = 'ai'        WHERE key IN ('openai','anthropic','deepseek','gemini') AND (category IS NULL OR category = '');
UPDATE available_providers SET category = 'automation' WHERE key = 'n8n' AND (category IS NULL OR category = '');

-- Mark the 11 BYOK providers this app actually reads.
UPDATE available_providers SET show_in_integration_center = true WHERE key IN (
  'openai','anthropic','deepseek','gemini',
  'mailgun','sendgrid','sendiio','smtp',
  'twilio','google_places','coreswift'
);

-- Sign-up links ("Sign up at LINK" on the card), where a public sign-up exists. smtp and coreswift
-- have none: SMTP is "bring your own host", CoreSwift is this platform's own CRM sibling.
UPDATE available_providers SET sign_up_url = 'https://platform.openai.com/signup'              WHERE key = 'openai';
UPDATE available_providers SET sign_up_url = 'https://console.anthropic.com'                  WHERE key = 'anthropic';
UPDATE available_providers SET sign_up_url = 'https://platform.deepseek.com'                  WHERE key = 'deepseek';
UPDATE available_providers SET sign_up_url = 'https://aistudio.google.com'                    WHERE key = 'gemini';
UPDATE available_providers SET sign_up_url = 'https://signup.mailgun.com'                     WHERE key = 'mailgun';
UPDATE available_providers SET sign_up_url = 'https://signup.sendgrid.com'                    WHERE key = 'sendgrid';
UPDATE available_providers SET sign_up_url = 'https://sendiio.com'                            WHERE key = 'sendiio';
UPDATE available_providers SET sign_up_url = 'https://www.twilio.com/try-twilio'              WHERE key = 'twilio';
UPDATE available_providers SET sign_up_url = 'https://console.cloud.google.com/google/maps-apis' WHERE key = 'google_places';
