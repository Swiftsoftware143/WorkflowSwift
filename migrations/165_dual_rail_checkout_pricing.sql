-- 165 — TWO RAILS AT THE TILL: card at list − 5%, PayPal at list (David, 2026-12-11 · ARCHITECTURE 4.17)
--
-- Measured on this install before the change: `checkout_sessions` recorded ONE number (`amount`,
-- NUMERIC dollars) and the processor (`provider_type`). A sale could not say what the list price had
-- been, what discount was given, or which rail took the money, so a PayPal purchase at list and a
-- card purchase at list − 5% would have been indistinguishable rows — and a refund had no rail to
-- match.
--
-- This app's `checkout_sessions` also carries rows that are NOT sales (the hosted-payment-page
-- hand-off, `provider_type = 'payment_link'`, and a configured provider's refusal,
-- `provider_type = 'provider_error'`). Those rows have no rail, so the new columns are NULLABLE and
-- every invariant is written NULL-safe (a NULL rail short-circuits the CHECK). Only a real
-- card/PayPal session populates them.
--
-- What this migration does, and why each part is load-bearing:
--   1. `checkout_sessions` gains the sale record the invoice needs: `rail` (nmi | edi | stripe |
--      paypal), `list_amount_cents`, `discount_cents`, and `refund_amount_cents` + `refunded_at`.
--      `amount` keeps its meaning: WHAT WAS ACTUALLY CHARGED (in dollars, as this table always held).
--   2. Invariants are enforced by the DATABASE, not by the reader, and only where a rail is set:
--        * discount = list − charged          (the three numbers can never disagree)
--        * a PayPal sale takes no discount     (paypal pays list, deliberately)
--        * a refund equals what that rail charged — never the list price, never a guess.
--   3. Existing real-sale rows are backfilled as what they were: card-rail sales at today's price,
--      so their list price is derived with the same arithmetic the app uses (÷ 0.95, to the cent).
--      A historical PayPal row (none exist on this install) is backfilled at its own charged amount
--      with no discount, so it never violates the "PayPal takes no discount" rule.
--
-- Nothing is deleted. The money history stays append-only.

-- 1 ── THE SALE RECORD ─────────────────────────────────────────────────────────────────────────────
ALTER TABLE checkout_sessions
    ADD COLUMN IF NOT EXISTS rail varchar(16),
    ADD COLUMN IF NOT EXISTS list_amount_cents bigint,
    ADD COLUMN IF NOT EXISTS discount_cents bigint,
    ADD COLUMN IF NOT EXISTS refund_amount_cents bigint,
    ADD COLUMN IF NOT EXISTS refunded_at timestamptz;

-- 2 ── BACKFILL: every real sale row (stripe/paypal) was a charge at today's price ─────────────────
-- `(cents × 20 + 9) / 19` is integer round(cents ÷ 0.95) — the same list the app derives.
UPDATE checkout_sessions
   SET rail = provider_type,
       list_amount_cents = CASE
           WHEN provider_type = 'paypal'
               THEN round(amount * 100)::bigint
           ELSE ((round(amount * 100)::bigint * 20 + 9) / 19)
       END,
       discount_cents = CASE
           WHEN provider_type = 'paypal'
               THEN 0
           ELSE GREATEST(((round(amount * 100)::bigint * 20 + 9) / 19) - round(amount * 100)::bigint, 0)
       END
 WHERE rail IS NULL AND provider_type IN ('stripe', 'paypal');

-- 3 ── THE INVARIANTS, AS DATABASE RULES (NULL-safe: a hand-off/refusal row has no rail) ───────────
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'checkout_sessions_rail_known') THEN
        ALTER TABLE checkout_sessions
            ADD CONSTRAINT checkout_sessions_rail_known
            CHECK (rail IS NULL OR rail IN ('nmi', 'edi', 'stripe', 'paypal'));
    END IF;

    -- `amount` is NUMERIC(10,2) dollars; `round(amount * 100)` is the charged cents, exact.
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'checkout_sessions_pricing_adds_up') THEN
        ALTER TABLE checkout_sessions
            ADD CONSTRAINT checkout_sessions_pricing_adds_up
            CHECK (rail IS NULL
                   OR (list_amount_cents IS NOT NULL AND discount_cents IS NOT NULL
                       AND list_amount_cents - discount_cents = round(amount * 100)::bigint
                       AND list_amount_cents >= round(amount * 100)::bigint));
    END IF;

    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'checkout_sessions_paypal_takes_no_discount') THEN
        ALTER TABLE checkout_sessions
            ADD CONSTRAINT checkout_sessions_paypal_takes_no_discount
            CHECK (rail IS NULL OR rail <> 'paypal' OR discount_cents = 0);
    END IF;

    -- A REFUND RETURNS WHAT THAT RAIL CHARGED. The list price is never refundable on a card sale,
    -- and a refund larger than the charge is impossible by construction.
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'checkout_sessions_refund_matches_the_rail') THEN
        ALTER TABLE checkout_sessions
            ADD CONSTRAINT checkout_sessions_refund_matches_the_rail
            CHECK (refund_amount_cents IS NULL OR refund_amount_cents = round(amount * 100)::bigint);
    END IF;
END $$;

-- The reconciliation read: "what did each rail take, at list and after discount".
CREATE INDEX IF NOT EXISTS checkout_sessions_rail_idx
    ON checkout_sessions (rail, created_at DESC)
    WHERE rail IS NOT NULL;

COMMENT ON COLUMN checkout_sessions.rail IS
    'The rail that took the money: nmi/edi/stripe = a card through our merchant account, paypal = the full-list rail. NULL on a hand-off/refusal row. Chosen at the till, never remembered in a cookie and never defaulted to paypal.';
COMMENT ON COLUMN checkout_sessions.list_amount_cents IS
    'The list price this purchase was quoted at, in cents. amount (charged) + discount_cents = list_amount_cents (discount is 0 on paypal).';
COMMENT ON COLUMN checkout_sessions.discount_cents IS
    'The card discount actually given: 5% off list, i.e. list - charged. Always 0 on the paypal rail.';
COMMENT ON COLUMN checkout_sessions.refund_amount_cents IS
    'Set when the sale is refunded: ALWAYS equals the charged cents — a refund returns what that rail charged, never the list price.';
