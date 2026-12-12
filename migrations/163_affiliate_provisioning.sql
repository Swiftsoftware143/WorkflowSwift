-- 163_affiliate_provisioning.sql — target-side affiliate provisioning receiver (2026-12-12).
--
-- Contract: /opt/swift/docs/affiliate-target-side-contract-20261211.md — the RECEIVING half of the
-- affiliate blueprint. The flagship (FunnelSwift) provisions a free, AFFILIATE-ATTRIBUTED account
-- here with a signed `POST /api/v1/internal/provision`.
--
-- Attribution lives on the ACCOUNT (write-once), never a user row: one email = one account, and an
-- account has several users. `referred_by_affiliate_id` is the affiliate the flagship named when it
-- provisioned the account; `referred_at` records when. Write-once is enforced in code (first touch
-- wins) — the column is nullable so an unattributed account stays unattributed, and checkout sends
-- NEITHER merchant-defined field when it is NULL (contract: never an empty string).

ALTER TABLE accounts
    ADD COLUMN IF NOT EXISTS referred_by_affiliate_id UUID,
    ADD COLUMN IF NOT EXISTS referred_at TIMESTAMPTZ;

CREATE INDEX IF NOT EXISTS idx_accounts_referred_by_affiliate_id
    ON accounts (referred_by_affiliate_id);

-- Idempotency ledger. The flagship's event id is the PRIMARY KEY, so a replayed delivery conflicts
-- and the receiver answers already_processed with nothing written (contract §2).
CREATE TABLE IF NOT EXISTS processed_provisioning_events (
    event_id      UUID PRIMARY KEY,
    email         TEXT,
    affiliate_id  UUID,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- The setup token reuses the existing invite/reset table `password_resets` (contract proof #5):
-- the token is already stored as a DIGEST and consumed by a `used = false` lookup. It carried a
-- `used BOOLEAN` but no timestamp; add `used_at` so a consumed claim is timestamped, not just
-- flipped.
ALTER TABLE password_resets
    ADD COLUMN IF NOT EXISTS used_at TIMESTAMPTZ;

-- The claim email template: one mail, a single-use link, NEVER a password (contract §6). The
-- `{{claim_url}}` placeholder is bound by the receiver; `{{name}}`/`{{email}}`/`{{app_url}}` match
-- the app's other system templates.
INSERT INTO email_templates (template_type, name, subject, body, html_body, is_html, is_default, is_active)
SELECT
    'claim_account',
    'Claim Your Account',
    'Set up your WorkflowSwift account',
    E'Hello {{name}},\n\nYour WorkflowSwift account is ready. Choose your password to sign in:\n\n    {{claim_url}}\n\nThis link can be used once and expires in 24 hours.\n\nIf you did not expect this, you can ignore this message.\n\n- The WorkflowSwift Team',
    '<!DOCTYPE html><html><head><meta charset="utf-8"></head><body style="font-family:Arial,sans-serif;line-height:1.6;color:#333"><div style="max-width:600px;margin:0 auto;padding:20px"><p>Hello <strong>{{name}}</strong>,</p><p>Your WorkflowSwift account is ready. Choose your password to sign in:</p><p style="margin:24px 0"><a href="{{claim_url}}" style="background:#2563eb;color:#fff;padding:12px 24px;border-radius:6px;text-decoration:none;font-weight:bold">Set your password</a></p><p style="color:#6b7280;font-size:13px">This link can be used once and expires in 24 hours.</p><p style="color:#6b7280;font-size:13px">If you did not expect this, you can ignore this message.</p></div></body></html>',
    true, true, true
WHERE NOT EXISTS (
    SELECT 1 FROM email_templates
    WHERE template_type = 'claim_account' AND tenant_id IS NULL AND is_default = true
);
