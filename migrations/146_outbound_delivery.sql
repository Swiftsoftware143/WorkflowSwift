-- Outbound contract v1 (fleet-outbound-integration-contract-20261207.md) — the delivery-state layer
-- for every outward send that is NOT the CoreSwift lead push (that path keeps `coreswift_push_queue`,
-- §6a, already met). This table is the IncentiveSwift `quiz_delivery_jobs` reference shape, adapted
-- to this app's `aid` tenant key and its two outward kinds.
--
-- WHY (contract §4): the request path saves a row and returns; a 30-second worker delivers it. A
-- slow or down destination must never freeze a workflow step, a capture, or an n8n proxy call.
--
-- One row per delivery event. The `event_id` is the idempotency key (contract §2): a re-enqueue of
-- the same business event cannot mint two deliveries.
CREATE TABLE IF NOT EXISTS outbound_delivery (
    id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    aid              uuid NOT NULL,
    -- integration_target = forward through the existing integration-target path (provider auth);
    -- webhook            = POST the envelope to a customer URL with an HMAC signature (contract §6B).
    kind             text NOT NULL CHECK (kind IN ('integration_target','webhook')),
    event_id         uuid NOT NULL UNIQUE,
    -- integration_target kind only: which target `forward_dispatch` should deliver through.
    target_id        uuid,
    -- webhook kind: the customer URL. integration_target kind: a human label for the console.
    destination      text NOT NULL,
    -- The fleet envelope (contract §2): event, event_id, workspace_id, occurred_at, person, data,
    -- tags, source_app, metadata. Always present.
    payload          jsonb NOT NULL,
    -- integration_target kind: the body `forward_dispatch` actually posts (the target's own shape).
    dispatch         jsonb,
    status           text NOT NULL DEFAULT 'pending'
                     CHECK (status IN ('pending','sending','sent','dead')),
    attempts         integer NOT NULL DEFAULT 0,
    next_attempt_at  timestamptz NOT NULL DEFAULT now(),
    last_error       text,
    last_status_code integer,
    created_at       timestamptz NOT NULL DEFAULT now(),
    sent_at          timestamptz
);

-- The worker's only query: due rows, oldest first.
CREATE INDEX IF NOT EXISTS outbound_delivery_due_idx
    ON outbound_delivery (next_attempt_at) WHERE status = 'pending';
CREATE INDEX IF NOT EXISTS outbound_delivery_aid_idx
    ON outbound_delivery (aid, created_at DESC);
