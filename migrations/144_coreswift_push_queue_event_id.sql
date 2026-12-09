-- Outbound contract §2 (fleet-outbound-integration-contract v1): every delivery event carries a
-- unique idempotency key so re-sending is always safe. The CoreSwift push retry queue gains
-- `event_id`; the idempotency key is minted when a failed push is queued for retry.
--
-- NULLABLE and NOT backfilled: pre-existing queued rows keep NULL (backfill beyond a bounded test
-- set is held for David under the program stop-list), and the fire-and-forget FIRST attempt still
-- relies on the hub's upsert-by-email idempotency (§6a, already met) — `event_id` governs the
-- retry queue so a repeated enqueue of the same failure cannot mint two deliveries.
ALTER TABLE coreswift_push_queue ADD COLUMN IF NOT EXISTS event_id UUID UNIQUE;
