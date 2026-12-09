-- 157 — retry + dead-letter bookkeeping for the execution worker (kanban t_7d012d78 item 3).
--
-- Before this, a step whose resume kept failing was reset to `pending` on every worker tick
-- (execution_worker.rs), so a permanently-failing step stalled silently forever — the run stayed
-- `in_progress` and the customer saw nothing. The worker now carries a retry ladder and a
-- dead-letter, which needs `attempt_count` (how many resume attempts have failed) and
-- `last_error` (the failure reason, surfaced to the user) plus `started_at` (when a claim marked
-- the step in_progress, so a crashed worker's orphaned claims can be recovered on boot).
ALTER TABLE workflow_instance_steps ADD COLUMN IF NOT EXISTS attempt_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE workflow_instance_steps ADD COLUMN IF NOT EXISTS last_error TEXT;
ALTER TABLE workflow_instance_steps ADD COLUMN IF NOT EXISTS started_at TIMESTAMPTZ;
