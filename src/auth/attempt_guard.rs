//! THE IN-APP SIGN-IN ATTEMPT GUARD (kanban t_f3b31802) — 5 attempts / 15 min per ACCOUNT and per
//! IP, increasing backoff, reset flow in its own buckets.
//!
//! The EDGE half is nginx's `login_guard` zone (frontends repo, commit `679c1fd`): 6 r/m + burst 4
//! per address on the sign-in path, answering 429 with its own sentence. That is a REQUEST-RATE
//! bound and it is blind to an account — a caller with a pool of addresses, or a caller who waits
//! out the second, gets a fresh allowance against the same mailbox. This module is the half that
//! cannot be escaped: the counter lives in Postgres, keyed by the ACCOUNT as well as the address, so
//! it survives a restart, a new IP, and a direct call to the app's own port.
//!
//! The rules, identical in every fleet app:
//!   1. 5 failed sign-ins inside 15 min → lock the ACCOUNT. Key = sha256(lower(trim(email))); the
//!      raw address is never stored, so the counter can never become an address list.
//!   2. 5 failed sign-ins inside 15 min → lock the IP (the bypass-proof twin of the edge when nginx
//!      is not in the path, or when the caller rotates addresses faster than the edge notices).
//!   3. Backoff per key: 15 min, then 30, 60, 120, capped at 4 h. The offence ladder decays after
//!      24 h with no failure, so an honest user who mistyped once last week starts at 15 again.
//!   4. The refusal reads the SAME whether or not the address exists:
//!      `Too many attempts. Try again in X minutes, or reset your password.`
//!   5. A successful sign-in CLEARS the account key. The IP row deliberately survives it — otherwise
//!      one known-good account would wipe the address's offence history for whoever shares it.
//!   6. `forgot-password` / `reset-password` are throttled in their OWN scopes, so hammering reset
//!      can never lock sign-in and vice versa. A *completed* reset clears the sign-in lock, because
//!      redeeming the emailed token proves mailbox ownership.
//!   7. A request refused BY THE GUARD is never recorded as a new attempt — a locked-out caller must
//!      not be able to extend its own lock.
//!
//! The table is `auth_attempt_guards` (migration 143); one row per (scope, key_kind, key_hash).

use std::net::{IpAddr, Ipv4Addr};

use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

/// Failed attempts allowed inside one window before the key locks.
pub const MAX_ATTEMPTS: i32 = 5;

/// The window, in seconds (15 minutes).
const WINDOW_SECS: f64 = 15.0 * 60.0;

/// How long a key must go without a failure before its offence ladder resets (24 hours).
const DECAY_SECS: f64 = 24.0 * 60.0 * 60.0;

/// Guard rows with no activity for this long are swept on the next lock (housekeeping only — a row
/// that old can never lock anybody: its window and its offence ladder have both expired).
const RETENTION_DAYS: i32 = 30;

/// Sign-in failures (`POST /api/v1/auth/login`).
pub const SCOPE_LOGIN: &str = "login";
/// Requests to `POST /api/v1/auth/forgot-password`.
pub const SCOPE_RESET_MAIL: &str = "reset_mail";
/// Attempts at `POST /api/v1/auth/reset-password`.
pub const SCOPE_RESET_TOKEN: &str = "reset_token";

/// A lock that is in force, as the caller needs to hear it.
#[derive(Debug, Clone)]
pub struct Lock {
    /// `"account"` or `"ip"` — which key is locked (for the audit line, never for the client).
    pub key_kind: String,
    /// Whole seconds remaining, already rounded up, minimum 1.
    pub seconds: i64,
    /// How many attempts were on the key when it locked (the audit line's count).
    pub attempts: i32,
}

impl Lock {
    /// Minutes remaining for the sentence: rounded up, minimum 1 — never "try again in 0 minutes".
    pub fn minutes(&self) -> i64 {
        let whole = self.seconds / 60;
        let partial = i64::from(self.seconds % 60 != 0);
        (whole + partial).max(1)
    }
}

/// The backoff ladder, in seconds, for the Nth lock of one key (`offences` = locks already taken).
pub fn lock_seconds(offences: i32) -> i64 {
    match offences {
        n if n <= 0 => 15 * 60,
        1 => 30 * 60,
        2 => 60 * 60,
        3 => 120 * 60,
        _ => 4 * 60 * 60,
    }
}

/// sha256 of the account identity. Lowercased and trimmed first, so `A@B.com ` and `a@b.com` are
/// ONE counter — the same normalisation the login lookup itself uses.
pub fn account_key(email: &str) -> String {
    digest(email.trim().to_lowercase().as_bytes())
}

fn digest(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// One caller's guard for one scope: an optional account key plus the address it came from.
#[derive(Debug, Clone)]
pub struct Guard<'a> {
    scope: &'a str,
    account: Option<String>,
    ip_hash: String,
    ip: IpAddr,
}

impl<'a> Guard<'a> {
    /// `email` is the address as the caller typed it (normalised here); `None` for a door that has
    /// no account yet in hand (an unreadable reset token).
    pub fn new(scope: &'a str, email: Option<&str>, ip: IpAddr) -> Self {
        Self {
            scope,
            account: email.map(account_key),
            ip_hash: digest(ip.to_string().as_bytes()),
            ip,
        }
    }

    pub fn scope_name(&self) -> &'a str {
        self.scope
    }

    /// The caller's address, for the audit line (the guard itself only ever stores its digest).
    pub fn ip_text(&self) -> String {
        self.ip.to_string()
    }

    /// Is either key locked? `Some(lock)` means refuse — before any credential is looked at, and
    /// before anything is counted.
    pub async fn locked_for(&self, db: &PgPool) -> Result<Option<Lock>, sqlx::Error> {
        let row: Option<(String, f64, i32)> = sqlx::query_as(
            r#"SELECT key_kind,
                      CEIL(EXTRACT(EPOCH FROM (locked_until - NOW())))::double precision,
                      attempts
                 FROM auth_attempt_guards
                WHERE scope = $1
                  AND locked_until > NOW()
                  AND ((key_kind = 'account' AND key_hash = $2::text)
                    OR (key_kind = 'ip'      AND key_hash = $3))
                ORDER BY locked_until DESC
                LIMIT 1"#,
        )
        .bind(self.scope)
        .bind(self.account.as_deref())
        .bind(&self.ip_hash)
        .fetch_optional(db)
        .await?;

        Ok(row.map(|(key_kind, seconds, attempts)| Lock {
            key_kind,
            // `CEIL` guarantees > 0 already; `max(1)` costs nothing and keeps the sentence honest.
            seconds: (seconds.ceil() as i64).max(1),
            attempts,
        }))
    }

    /// Count one attempt. Returns every key that JUST locked, so the caller can write one audit line
    /// each. A call made while the guard is already locked records NOTHING (rule 7).
    pub async fn record_attempt(&self, db: &PgPool) -> Result<Vec<Lock>, sqlx::Error> {
        if self.locked_for(db).await?.is_some() {
            return Ok(Vec::new());
        }

        let mut tx = db.begin().await?;
        let mut locks = Vec::new();

        let mut keys: Vec<(&str, &str)> = Vec::with_capacity(2);
        if let Some(account) = self.account.as_deref() {
            keys.push(("account", account));
        }
        keys.push(("ip", self.ip_hash.as_str()));

        for (kind, key_hash) in keys {
            // One statement per key: roll the window over, decay the offence ladder after 24 h of
            // quiet, count this attempt, and report the row as it now stands.
            let (attempts, offences, locked_until): (i32, i32, Option<DateTime<Utc>>) =
                sqlx::query_as(
                    r#"INSERT INTO auth_attempt_guards AS g
                           (scope, key_kind, key_hash, attempts, window_started_at,
                            last_failure_at, offence_count, updated_at)
                       VALUES ($1, $2, $3, 1, NOW(), NOW(), 0, NOW())
                       ON CONFLICT (scope, key_kind, key_hash) DO UPDATE SET
                           offence_count = CASE
                               WHEN g.last_failure_at < NOW() - ($4::double precision * INTERVAL '1 second')
                               THEN 0 ELSE g.offence_count END,
                           attempts = CASE
                               WHEN g.window_started_at < NOW() - ($5::double precision * INTERVAL '1 second')
                               THEN 1 ELSE g.attempts + 1 END,
                           window_started_at = CASE
                               WHEN g.window_started_at < NOW() - ($5::double precision * INTERVAL '1 second')
                               THEN NOW() ELSE g.window_started_at END,
                           last_failure_at = NOW(),
                           updated_at = NOW()
                       RETURNING attempts, offence_count, locked_until"#,
                )
                .bind(self.scope)
                .bind(kind)
                .bind(key_hash)
                .bind(DECAY_SECS)
                .bind(WINDOW_SECS)
                .fetch_one(&mut *tx)
                .await?;

            let already_locked = locked_until.map(|t| t > Utc::now()).unwrap_or(false);
            if attempts >= MAX_ATTEMPTS && !already_locked {
                let seconds = lock_seconds(offences);
                sqlx::query(
                    r#"UPDATE auth_attempt_guards
                          SET locked_until = NOW() + ($4::double precision * INTERVAL '1 second'),
                              offence_count = offence_count + 1,
                              updated_at = NOW()
                        WHERE scope = $1 AND key_kind = $2 AND key_hash = $3"#,
                )
                .bind(self.scope)
                .bind(kind)
                .bind(key_hash)
                .bind(seconds as f64)
                .execute(&mut *tx)
                .await?;

                locks.push(Lock {
                    key_kind: kind.to_string(),
                    seconds,
                    attempts,
                });
            }
        }

        tx.commit().await?;

        if !locks.is_empty() {
            sweep(db).await;
        }

        Ok(locks)
    }

    /// Clear this scope's ACCOUNT key — called on a successful sign-in and on a completed password
    /// reset. The IP row is left alone on purpose: an address's offence history must not be wiped by
    /// whoever happens to hold one working credential behind it.
    pub async fn clear_account(&self, db: &PgPool) -> Result<(), sqlx::Error> {
        let Some(account) = self.account.as_deref() else {
            return Ok(());
        };
        sqlx::query(
            r#"DELETE FROM auth_attempt_guards
                WHERE scope = $1 AND key_kind = 'account' AND key_hash = $2"#,
        )
        .bind(self.scope)
        .bind(account)
        .execute(db)
        .await?;
        Ok(())
    }
}

/// Drop rows nothing can ever read again. Best effort: housekeeping must never fail a sign-in.
async fn sweep(db: &PgPool) {
    let _ = sqlx::query(
        r#"DELETE FROM auth_attempt_guards
            WHERE last_failure_at < NOW() - (make_interval(days => $1))"#,
    )
    .bind(RETENTION_DAYS)
    .execute(db)
    .await;
}

/// The caller's address as an `IpAddr`, in this app's order of trust. `X-Real-IP` is what nginx
/// REPLACES (rewritten from Cloudflare's `CF-Connecting-IP` inside the trusted range), so it wins;
/// `CF-Connecting-IP` is the second arm, and the rightmost `X-Forwarded-For` hop — the one our
/// proxy appended — the third. No parseable proxy header means an on-box caller, which shares the
/// `127.0.0.1` bucket rather than getting an escape.
pub fn client_ip_from_headers(headers: &axum::http::HeaderMap) -> IpAddr {
    if let Some(real) = headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<IpAddr>().ok())
    {
        return real;
    }
    if let Some(cf) = headers
        .get("cf-connecting-ip")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<IpAddr>().ok())
    {
        return cf;
    }
    if let Some(forwarded) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
        if let Some(last) = forwarded.rsplit(',').next() {
            if let Ok(ip) = last.trim().parse::<IpAddr>() {
                return ip;
            }
        }
    }
    IpAddr::V4(Ipv4Addr::LOCALHOST)
}

/// `j***@example.com` — enough for the operator to recognise the account, never the whole address.
/// A value with no `@` is reduced to `***` (a malformed address must not leak itself through the
/// audit trail either).
pub fn mask_email(email: &str) -> String {
    let trimmed = email.trim();
    match trimmed.split_once('@') {
        Some((local, domain)) if !domain.is_empty() => {
            let first: String = local.chars().take(1).collect();
            if first.is_empty() {
                format!("***@{domain}")
            } else {
                format!("{first}***@{domain}")
            }
        }
        _ => "***".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ladder_is_15_30_60_120_then_4h() {
        assert_eq!(lock_seconds(0), 900);
        assert_eq!(lock_seconds(1), 1800);
        assert_eq!(lock_seconds(2), 3600);
        assert_eq!(lock_seconds(3), 7200);
        assert_eq!(lock_seconds(4), 14_400);
        assert_eq!(lock_seconds(99), 14_400);
    }

    #[test]
    fn minutes_round_up_and_never_zero() {
        let lock = |seconds| Lock {
            key_kind: "account".into(),
            seconds,
            attempts: 5,
        };
        assert_eq!(lock(900).minutes(), 15);
        assert_eq!(lock(1).minutes(), 1);
        assert_eq!(lock(61).minutes(), 2);
        assert_eq!(lock(0).minutes(), 1);
    }

    #[test]
    fn account_key_ignores_case_and_padding() {
        assert_eq!(
            account_key("  David@Example.COM "),
            account_key("david@example.com")
        );
        assert_eq!(account_key("a@b.com").len(), 64);
        assert_ne!(account_key("a@b.com"), account_key("c@b.com"));
    }

    #[test]
    fn masked_email_keeps_the_domain_only() {
        assert_eq!(mask_email("david@example.com"), "d***@example.com");
        assert_eq!(mask_email("not-an-address"), "***");
        assert_eq!(mask_email("@example.com"), "***@example.com");
    }

    #[test]
    fn the_identity_prefers_the_header_nginx_sets() {
        let mut h = axum::http::HeaderMap::new();
        assert_eq!(client_ip_from_headers(&h), IpAddr::V4(Ipv4Addr::LOCALHOST));
        h.insert("x-forwarded-for", "9.9.9.9, 8.8.8.8".parse().unwrap());
        assert_eq!(
            client_ip_from_headers(&h),
            "8.8.8.8".parse::<IpAddr>().unwrap()
        );
        h.insert("cf-connecting-ip", "7.7.7.7".parse().unwrap());
        assert_eq!(
            client_ip_from_headers(&h),
            "7.7.7.7".parse::<IpAddr>().unwrap()
        );
        h.insert("x-real-ip", "6.6.6.6".parse().unwrap());
        assert_eq!(
            client_ip_from_headers(&h),
            "6.6.6.6".parse::<IpAddr>().unwrap()
        );
    }
}
