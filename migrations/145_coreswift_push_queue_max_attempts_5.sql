-- Outbound contract §5: five attempts, then the row is failed and stays visible. The retry delays
-- between attempts are the fleet ladder (1m, 5m, 30m, 2h, 6h) — not the old 60s-doubling cap.
-- The DEFAULT governs new rows; the ladder itself lives in `push_backoff_secs` (coreswift_external.rs).
-- Pre-existing rows keep their stored max_attempts (6) — the contract is for new delivery events.
ALTER TABLE coreswift_push_queue ALTER COLUMN max_attempts SET DEFAULT 5;
