-- 169: Operator-agent automations for the SwiftSoftware tenant (kanban t_1a57e128).
--
-- One `automations` row per operator agent so the WorkflowSwift console shows a run card with a
-- schedule, a "Start now" button and a run history (the other half of David's card t_038dbf29 —
-- the run-card layer). The schedule is the design doc §1 cron in America/New_York (ET); the action
-- is the agent's n8n webhook trigger, fired by `POST /api/v1/automations/{id}/run`.
--
-- The account is resolved by SLUG, never a hardcoded tenant UUID: the same file seeds the correct
-- account on any install that has a `swiftsoftware` account. Idempotent via the NOT EXISTS guard
-- (there is no unique constraint on `automations(tenant_id, name)`, so a plain ON CONFLICT has
-- nothing to conflict on).
--
-- Webhook-path convention (owned here so the n8n lane can arm the matching triggers): the agent's
-- automation `name` is `agent:<slug>` (with the colon, matching the design's per-agent workspace
-- key), while the n8n webhook path in `action_config` is the clean slug `agent-<slug>` (n8n webhook
-- paths cannot carry a colon). WorkflowSwift fires `{N8N_WEBHOOK_URL}/webhook/agent-<slug>`.
INSERT INTO automations (
    tenant_id, name, description, trigger_type, trigger_config, action_type, action_config, is_active
)
SELECT
    a.id,
    v.name,
    v.description,
    'schedule',
    v.trigger_config::jsonb,
    'n8n_webhook',
    v.action_config::jsonb,
    true
FROM accounts a
CROSS JOIN (VALUES
    (
        'agent:content',
        'Content operator agent — writes the public voice of SwiftSoftware (newsletter drafts, blog/LinkedIn post copy).',
        '{"cron":"30 7 * * 1-5","timezone":"America/New_York","daily_cap":6,"schedule_label":"Weekdays 7:30 AM ET"}',
        '{"path":"agent-content"}'
    ),
    (
        'agent:outreach',
        'Outreach operator agent — opens conversations with named prospects (cold-email drafts, LinkedIn DM copy).',
        '{"cron":"15 8 * * 1-5","timezone":"America/New_York","daily_cap":25,"schedule_label":"Weekdays 8:15 AM ET"}',
        '{"path":"agent-outreach"}'
    ),
    (
        'agent:podcast',
        'Podcast operator agent — turns each episode into reusable material (show notes, clip brief, guest research brief).',
        '{"cron":"0 9 * * 1","timezone":"America/New_York","daily_cap":3,"schedule_label":"Mondays 9:00 AM ET"}',
        '{"path":"agent-podcast"}'
    ),
    (
        'agent:ads',
        'Ads operator agent — proposes ad copy and budget moves (copy variants, budget notes — proposal only).',
        '{"cron":"0 10 * * 2,4","timezone":"America/New_York","daily_cap":8,"schedule_label":"Tuesdays & Thursdays 10:00 AM ET"}',
        '{"path":"agent-ads"}'
    )
) AS v(name, description, trigger_config, action_config)
WHERE a.account_slug = 'swiftsoftware'
  AND NOT EXISTS (
      SELECT 1 FROM automations e
      WHERE e.tenant_id = a.id AND e.name = v.name
  );
