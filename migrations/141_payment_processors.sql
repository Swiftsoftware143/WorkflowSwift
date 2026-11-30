-- 141 — THREE PAYMENT PROCESSOR SLOTS + ONE ACTIVE PER WORKSPACE (kanban t_4bdff519)
--
-- Port of the CoreSwift pattern proved on t_4241f51d. The owner is choosing a processor (Stripe
-- direct, NMI, or Electronic Payments / EPI) and may drop the old hosted-link provider entirely.
-- This migration stores the three slots beside every other provider credential
-- (`provider_keys.api_key`, sealed per account by `provider_key_crypto`) and gives each workspace
-- ONE active processor.
--
-- Rules it enforces:
--   * a slot's ADDITIONAL credentials (publishable key, webhook signing secret, tokenization key)
--     are sealed one value at a time into `provider_keys.secrets` — `enc:v1:<...>` like api_key,
--     never clear;
--   * `active_provider` is one of the three names or empty ("not chosen"), enforced by a CHECK;
--   * a webhook delivery is recorded once per (account, provider, replay key); a REPLAYED
--     nonce/event id cannot be stored twice, which is how a stale NMI delivery is refused (its
--     scheme signs a nonce, not a timestamp, so replay is the staleness check that exists);
--   * a workspace that already holds a Stripe key keeps Stripe active, so today's behaviour is
--     unchanged.
--
-- Idempotent on purpose: applied by hand or on the next boot with the `_migrations` ledger, the
-- state is the same.
--
-- Deliberately does NOT reuse the existing `payment_webhook_events` table (different shape: no aid,
-- no replay key, NOT NULL provider_type) and does NOT touch `payment_providers` (platform-global,
-- zero rows) or `checkout_sessions`.

ALTER TABLE provider_keys
    ADD COLUMN IF NOT EXISTS secrets jsonb NOT NULL DEFAULT '{}'::jsonb;

ALTER TABLE available_providers
    ADD COLUMN IF NOT EXISTS requires_secrets jsonb NOT NULL DEFAULT '[]'::jsonb;

CREATE TABLE IF NOT EXISTS payment_processor_settings (
    aid             uuid PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    active_provider varchar(16) NOT NULL DEFAULT '',
    updated_at      timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT payment_processor_settings_active_valid
        CHECK (active_provider IN ('', 'stripe', 'nmi', 'epi'))
);

CREATE TABLE IF NOT EXISTS payment_processor_webhook_events (
    id                 uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    aid                uuid NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    provider           varchar(16) NOT NULL,
    event_id           text,
    event_type         text,
    signature_verified boolean NOT NULL DEFAULT false,
    -- The provider's own replay handle: Stripe/EPI event id, NMI's signed nonce.
    replay_key         text,
    payload            jsonb NOT NULL DEFAULT '{}'::jsonb,
    received_at        timestamptz NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX IF NOT EXISTS payment_processor_webhook_events_replay_uniq
    ON payment_processor_webhook_events (aid, provider, replay_key)
    WHERE replay_key IS NOT NULL;

CREATE INDEX IF NOT EXISTS payment_processor_webhook_events_recent
    ON payment_processor_webhook_events (aid, provider, received_at DESC);

-- The three slots, in the catalogue the console already renders. `coming_soon` stays false: code
-- now reads each of these (a test connection and a signed receiver), so a stored key is spendable.
-- `category = 'payment'` keeps them out of the generic Provider Keys dropdown (the Integration
-- catalogue is openai/mailgun/twilio/coreswift…).
INSERT INTO available_providers
    (key, name, description, requires_base_url, requires_metadata, requires_secrets, icon, coming_soon, category)
VALUES
    ('stripe',
     'Stripe',
     'Your own Stripe account, charged directly (no reseller in between). Paste the secret key, the publishable key and the webhook signing secret from Stripe → Developers → Webhooks.',
     false,
     '[]'::jsonb,
     '["publishable_key","webhook_signing_secret"]'::jsonb,
     '💳',
     false,
     'payment'),
    ('nmi',
     'NMI',
     'Network Merchants (NMI) gateway. Paste the API security key, the Collect.js tokenization key and the webhook signing key shown under Settings → Webhooks.',
     true,
     '["username"]'::jsonb,
     '["tokenization_key","webhook_signing_secret"]'::jsonb,
     '💳',
     false,
     'payment'),
    ('epi',
     'Electronic Payments (EPI)',
     'Electronic Payments Inc — the Merchant360 gateway (Cygma). Paste the m360 API key (m360_live_… / m360_test_…) and the webhook signing secret (whsec_…) from Merchant360 → Developers & API.',
     true,
     '["terminal_id"]'::jsonb,
     '["webhook_signing_secret"]'::jsonb,
     '💳',
     false,
     'payment')
ON CONFLICT (key) DO UPDATE
    SET name              = EXCLUDED.name,
        description       = EXCLUDED.description,
        requires_base_url = EXCLUDED.requires_base_url,
        requires_metadata = EXCLUDED.requires_metadata,
        requires_secrets  = EXCLUDED.requires_secrets,
        icon              = EXCLUDED.icon,
        coming_soon       = EXCLUDED.coming_soon,
        category          = EXCLUDED.category;

-- Keep today's behaviour: whoever already holds a Stripe key keeps Stripe active.
INSERT INTO payment_processor_settings (aid, active_provider)
SELECT DISTINCT aid, 'stripe'
  FROM provider_keys
 WHERE provider = 'stripe' AND COALESCE(is_active, true) AND aid IS NOT NULL
ON CONFLICT (aid) DO NOTHING;
