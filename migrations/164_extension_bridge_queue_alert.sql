-- 164_extension_bridge_queue_alert.sql
--
-- THE EXTENSION BRIDGE'S QUEUE-DEPTH ALARM NEEDS WORDS (engine audit gap 4, 2026-12-11).
--
-- The browser extension pulls its work from `GET /bridge/commands` (bridge_handler::get_commands,
-- which marks each row `delivered`) and acks it back through `POST /bridge/commands/ack`. If a
-- customer's browser stops polling — closed, uninstalled, asleep — the `extension_commands` rows
-- sit `pending` silently. `src/extension_bridge_watch.rs` now mails the operator when a tenant's
-- pending commands back up past a grace threshold, so a stopped browser becomes a pageable event
-- before anyone depends on the bridge for a critical path.
--
-- Same shape as migration 116: this app's one send funnel (`email::send_email`) resolves every
-- message from an `email_templates` row, so the alert needs its own GLOBAL row (`tenant_id` NULL,
-- the default for its type) or the operator would receive the generic "WorkflowSwift Notification"
-- body instead of the account details. Idempotent by construction: the INSERT is guarded by NOT
-- EXISTS on the same (template_type, tenant_id IS NULL, is_default) identity its unique index
-- enforces, so re-applying it changes nothing and an operator who has edited the row keeps their
-- edit. NOTE: migration 151 renamed `email_templates.aid` to `tenant_id`, so any file ordered
-- AFTER 151 (this one) must say `tenant_id` — migration 116 still says `aid` only because it runs
-- before the rename.
--
-- Placeholders are the funnel's single-brace form (`{workspace}`, `{depth}`, `{oldest}`, ...):
-- `email::render_template` substitutes both spellings, and an unknown key is reported rather than
-- silently left in the body.

INSERT INTO email_templates (template_type, name, subject, body, html_body, is_default, is_html, is_active)
SELECT
    'extension_bridge_queue_alert',
    'Extension bridge queue backed up — operator alert',
    'A customer''s browser extension has stopped collecting work',
    $body$A customer's browser extension has stopped polling, and its commands are sitting pending.

Workspace: {workspace}
Pending commands: {depth}
Oldest pending: {oldest}

Open the admin console to check the account: {admin_url}$body$,
    $html$<p>A customer's browser extension has stopped polling, and its commands are sitting
<strong>pending</strong>.</p>
<table cellpadding="6" cellspacing="0" style="border-collapse:collapse;font-size:14px;color:#374151">
<tr><td style="color:#6b7280">Workspace</td><td><strong>{workspace}</strong></td></tr>
<tr><td style="color:#6b7280">Pending commands</td><td>{depth}</td></tr>
<tr><td style="color:#6b7280">Oldest pending</td><td>{oldest}</td></tr>
</table>
<p><a href="{admin_url}" style="color:#2563eb">Open the admin console</a></p>$html$,
    true,
    true,
    true
WHERE NOT EXISTS (
    SELECT 1
      FROM email_templates
     WHERE template_type = 'extension_bridge_queue_alert'
       AND tenant_id IS NULL
       AND is_default = true
);
