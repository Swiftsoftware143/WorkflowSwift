//! `extension_bridge_watch` — tell the OPERATOR when a customer's browser extension has stopped
//! polling and its commands are backing up (engine audit gap 4, 2026-12-11).
//!
//! WHY THIS EXISTS: the browser extension pulls its work from `GET /bridge/commands`
//! (`handlers::bridge_handler::get_commands`), which marks each row `delivered`, and acks it back
//! through `POST /bridge/commands/ack`. If a customer's browser stops polling — closed, uninstalled,
//! asleep — the `extension_commands` rows sit `pending` silently. Nothing was ever told. The engine
//! audit (2026-12-11, gap 4) flags this as "add a watchdog before anyone depends on it": the bridge
//! is not load-bearing yet, so this watch exists so a stopped browser becomes a pageable event
//! instead of a silent stall.
//!
//! Mirrors `credential_watch` (the operator-alert pattern proven on ADASwift and this app):
//!   * the alert goes to the operator's `operator_alert_email` through the one send funnel, as
//!     SYSTEM mail, so it still arrives when the affected workspace's own mail path is the broken
//!     thing;
//!   * the once-per-tenant dedupe keys on `email_send_log.template` + `to_email` + `status =
//!     'sent'` + the tenant id in `detail`, and is WINDOWED (re-alert at most once per
//!     [`REALERT_HOURS`]) because a stopped browser is a recurring condition, not a one-time event;
//!   * a harness workspace (`accounts.probe_harness` stamped at signup) is never alerted.

use crate::state::AppState;
use uuid::Uuid;

/// How often the watch looks. Fifteen minutes bounds how long a stopped browser sits unreported.
pub const WATCH_INTERVAL_SECS: u64 = 15 * 60;

/// Grace period. A command pending less than this long is a browser that is merely busy, not gone.
pub const MIN_AGE_MINUTES: i64 = 30;

/// Tenants per pass, so one pass never sends an unbounded burst of mail.
pub const BATCH: i64 = 5;

/// Re-alert window. A stopped browser is a recurring condition: alert once, then again only if the
/// queue is STILL backed up after this many hours.
pub const REALERT_HOURS: i64 = 6;

/// The `email_templates.template_type` of the alert (migration 164) — and the key the
/// once-per-tenant dedupe reads back out of `email_send_log`.
pub const TEMPLATE: &str = "extension_bridge_queue_alert";

/// The selector, as ONE literal (a query is never BUILT at run time).
///
/// One row per tenant whose oldest `pending` command is past the grace period, with its depth and
/// oldest-command time. The `HAVING NOT EXISTS` is the once-per-window dedupe: a tenant already
/// mailed a SENT alert inside [`REALERT_HOURS`] is skipped (a withheld/unknown attempt is not a
/// report and stays eligible). Harness workspaces are excluded by `a.probe_harness IS NULL`.
///
/// Binds: $1 grace minutes, $2 batch size, $3 the operator address, $4 the re-alert window in hours.
const SELECTOR: &str = r#"
    SELECT c.tenant_id,
           count(*)                      AS depth,
           min(c.created_at)             AS oldest
      FROM extension_commands c
      JOIN accounts a ON a.id = c.tenant_id
     WHERE c.status = 'pending'
       AND c.created_at < now() - make_interval(mins => $1::int)
       AND a.is_active
       AND a.probe_harness IS NULL
     GROUP BY c.tenant_id
    HAVING NOT EXISTS (
              SELECT 1
                FROM email_send_log l
               WHERE l.template = 'extension_bridge_queue_alert'
                 AND l.to_email = $3
                 AND l.status = 'sent'
                 AND l.detail LIKE '%' || c.tenant_id::text || '%'
                 AND l.created_at > now() - make_interval(hours => $4::int)
          )
     ORDER BY min(c.created_at) ASC
     LIMIT $2
    "#;

/// Boot-time worker, started from `main` next to the credential watch and the execution worker. A
/// failure inside one pass is logged and the loop continues — an alerter must never take the app
/// down.
pub fn spawn_extension_bridge_watch(state: AppState) {
    tokio::spawn(async move {
        crate::db::service_scope(async move {
            let mut ticker =
                tokio::time::interval(std::time::Duration::from_secs(WATCH_INTERVAL_SECS));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                // First tick is immediate, so a deploy reports the existing backlog instead of
                // waiting a quarter of an hour.
                ticker.tick().await;
                match alert_once(&state).await {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(reported = n, "extension-bridge queue-depth alert"),
                    Err(e) => tracing::warn!(error = %e, "extension-bridge queue watch failed"),
                }
            }
        })
        .await
    });
}

/// Report at most [`BATCH`] tenants whose extension commands have backed up past the grace period.
///
/// Returns how many alerts actually reached the operator — a withheld send does not count, so the
/// number is "a human was told", not "a function ran".
pub async fn alert_once(state: &AppState) -> Result<usize, String> {
    // WHO the alert goes to is resolved BEFORE the selector, because "already reported" has to mean
    // "delivered to THIS operator". No configured address means nothing to send to.
    let Some(to) = crate::email::operator_alert_email(state).await else {
        return Ok(0);
    };

    let rows: Vec<(Uuid, i64, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(SELECTOR)
        .bind(MIN_AGE_MINUTES)
        .bind(BATCH)
        .bind(&to)
        .bind(REALERT_HOURS)
        .fetch_all(&state.db)
        .await
        .map_err(|e| format!("select backed-up extension queues: {e}"))?;

    if rows.is_empty() {
        return Ok(0);
    }

    let mut reported = 0usize;
    for (tenant_id, depth, oldest) in rows {
        // The name the operator recognises is `accounts.name`; `account_slug` is the fallback so
        // the alert never invents a label.
        let workspace: Option<String> = sqlx::query_scalar(
            "SELECT COALESCE(NULLIF(btrim(name), ''), account_slug) FROM accounts WHERE id = $1",
        )
        .bind(tenant_id)
        .fetch_optional(&state.db)
        .await
        .ok()
        .flatten();
        let workspace = workspace.unwrap_or_else(|| tenant_id.to_string());

        // Belt-and-suspenders on top of the SQL `probe_harness IS NULL` gate: a workspace whose NAME
        // is fleet machinery is never mailed, even if the harness marker was not stamped.
        if let Some(reason) = crate::security::probe_addr::synthetic_requester("", &workspace) {
            tracing::info!(
                tenant = %tenant_id,
                reason = %reason,
                "extension-bridge alert WITHHELD — the workspace is a synthetic identity"
            );
            continue;
        }

        let oldest = oldest.format("%Y-%m-%d %H:%M UTC").to_string();

        match crate::email::send_extension_bridge_queue_alert(
            state, tenant_id, &workspace, depth, &oldest, &to,
        )
        .await
        {
            Ok(status) if status == "sent" => {
                tracing::info!(
                    tenant = %tenant_id,
                    depth = depth,
                    "reported a backed-up extension queue to the operator"
                );
                reported += 1;
            }
            Ok(status) => tracing::warn!(
                tenant = %tenant_id,
                status = %status,
                "extension-bridge alert did not reach the operator; the next pass retries"
            ),
            Err(e) => {
                tracing::warn!(tenant = %tenant_id, error = %e, "extension-bridge alert failed")
            }
        }
    }
    Ok(reported)
}

#[cfg(test)]
mod selector_tests {
    use super::*;

    /// The statement keys the dedupe on the SAME template value the sender logs. Drift either way —
    /// a renamed const, a hand-edited SQL — would either re-alert one tenant every fifteen minutes
    /// or never alert at all, and neither shows up as a compile error.
    #[test]
    fn template_and_selector_agree() {
        assert_eq!(TEMPLATE, "extension_bridge_queue_alert");
        assert!(SELECTOR.contains("'extension_bridge_queue_alert'"));
    }

    /// The four values the caller binds, in the order the statement names them: grace minutes,
    /// batch, operator address, re-alert hours. A fifth hole would be a bind the caller never makes.
    #[test]
    fn binds_are_named_in_order() {
        for hole in ["$1", "$2", "$3", "$4"] {
            assert!(SELECTOR.contains(hole), "{hole} missing from the selector");
        }
        assert!(!SELECTOR.contains("$5"));
    }

    /// The dedupe must stay windowed on `created_at > now() - make_interval(hours => ...)` — a
    /// stopped browser is a recurring condition, so "already reported" has to mean "reported
    /// recently", never "reported ever" (the credential watch's once-ever model would retire a
    /// tenant permanently after one alert).
    #[test]
    fn the_dedupe_is_windowed_not_once_ever() {
        assert!(
            SELECTOR.contains("l.created_at > now() - make_interval(hours => $4::int)"),
            "the once-per-tenant key must stay within the re-alert window"
        );
    }
}
