//! Outbound delivery — the fleet contract (fleet-outbound-integration-contract-20261207.md) for every
//! outward send that is NOT the CoreSwift lead push (that path keeps `coreswift_push_queue`, §6a).
//!
//! The rule this module enforces: **a request path never waits on somebody else's server**. The
//! caller saves one `outbound_delivery` row and returns; a 30-second worker posts it, retries on the
//! fleet ladder (§5: 1m, 5m, 30m, 2h, 6h, five attempts), and leaves the last error on the row so the
//! console can show it. The destination is data (a row in `integration_targets`, or a customer URL),
//! never a constant in source.
//!
//! This is the IncentiveSwift `quiz_delivery.rs` reference shape (cards t_3a932ff2 / t_3a94edb4 /
//! t_de9af479), adapted to this app's `aid` tenant key and its two outward kinds.

use crate::error::AppError;
use crate::state::AppState;
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// Five attempts, then the job is dead and stays visible: 1m, 5m, 30m, 2h, 6h (contract §5).
const RETRY_SECONDS: [i64; 5] = [60, 300, 1800, 7200, 21600];
const MAX_ATTEMPTS: i32 = 5;
const WORKER_TICK_SECS: u64 = 30;
const WORKER_BATCH: usize = 10;

// ── HMAC signing (A3) ────────────────────────────────────────────────────────────────────────────

/// The contract §6B signature: `sha256=HMAC(body, secret)`. The receiver verifies with the same
/// workspace secret, so a payload that verifies is provably from this app.
pub fn sign_hmac(secret: &str, body: &[u8]) -> String {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(body);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

/// The per-workspace secret used to sign outbound webhooks. Minted on first use, sealed at rest with
/// `secret_box` (AES-256-GCM under the app master key), and opened only here at sign time.
pub async fn ensure_workspace_secret(state: &AppState, aid: Uuid) -> Result<String, AppError> {
    let stored: Option<String> =
        sqlx::query_scalar("SELECT secret FROM workspace_webhook_secrets WHERE tenant_id = $1")
            .bind(aid)
            .fetch_optional(&state.db)
            .await?
            .flatten();
    if let Some(sealed) = stored {
        if !sealed.is_empty() {
            let open = crate::secret_box::open(aid, &sealed);
            if !open.is_empty() {
                return Ok(open);
            }
        }
    }
    let mut buf = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut buf);
    let secret = hex::encode(buf);
    let sealed = crate::secret_box::seal(aid, &secret)?;
    sqlx::query(
        "INSERT INTO workspace_webhook_secrets (tenant_id, secret) VALUES ($1, $2)
         ON CONFLICT (tenant_id) DO UPDATE SET secret = EXCLUDED.secret",
    )
    .bind(aid)
    .bind(&sealed)
    .execute(&state.db)
    .await?;
    Ok(secret)
}

// ── the envelope (C1) ────────────────────────────────────────────────────────────────────────────

/// The fleet envelope (§2). One shape for every destination: `data` carries human-readable values,
/// raw ids live in `metadata`, and no secrets are ever placed here.
#[allow(clippy::too_many_arguments)]
pub fn build_envelope(
    event: &str,
    event_id: Uuid,
    aid: Uuid,
    person: Value,
    data: Value,
    tags: Vec<String>,
    metadata: Value,
) -> Value {
    json!({
        "event": event,
        "event_id": event_id,
        "workspace_id": aid,
        "occurred_at": chrono::Utc::now(),
        "person": person,
        "data": data,
        "tags": tags,
        "source_app": "workflowswift",
        "metadata": metadata,
    })
}

// ── enqueue ──────────────────────────────────────────────────────────────────────────────────────

/// Save one delivery job and return. Never fails the caller's request: a delivery that cannot even be
/// queued is logged, and the caller still answers its normal success shape (the source row is truth).
#[allow(clippy::too_many_arguments)]
pub async fn enqueue(
    state: &AppState,
    aid: Uuid,
    kind: &str,
    event_id: Uuid,
    target_id: Option<Uuid>,
    destination: &str,
    payload: &Value,
    dispatch: Option<&Value>,
) -> Result<Uuid, AppError> {
    let id = Uuid::new_v4();
    let inserted = sqlx::query(
        "INSERT INTO outbound_delivery
           (id, tenant_id, kind, event_id, target_id, destination, payload, dispatch)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8)",
    )
    .bind(id)
    .bind(aid)
    .bind(kind)
    .bind(event_id)
    .bind(target_id)
    .bind(destination)
    .bind(payload)
    .bind(dispatch)
    .execute(&state.db)
    .await;
    if let Err(e) = inserted {
        tracing::warn!(error = %e, aid = %aid, kind, "outbound: job insert failed");
        return Err(AppError::Internal(format!(
            "Could not queue the delivery: {e}"
        )));
    }
    Ok(id)
}

// ── the worker ───────────────────────────────────────────────────────────────────────────────────

pub fn spawn_worker(state: AppState) {
    tokio::spawn(async move {
        crate::db::service_scope(async move {
            let mut ticker =
                tokio::time::interval(std::time::Duration::from_secs(WORKER_TICK_SECS));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                match sweep_once(&state).await {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(sent = n, "outbound delivery sweep"),
                    Err(e) => tracing::warn!(error = %e, "outbound delivery sweep failed"),
                }
            }
        })
        .await
    });
}

struct Job {
    id: Uuid,
    aid: Uuid,
    kind: String,
    target_id: Option<Uuid>,
    destination: String,
    payload: Value,
    dispatch: Option<Value>,
    attempts: i32,
}

async fn claim_job(pool: &PgPool) -> Result<Option<Job>, AppError> {
    let mut tx = pool.begin().await?;
    let row = sqlx::query(
        "SELECT id, tenant_id, kind, target_id, destination, payload, dispatch, attempts
           FROM outbound_delivery
          WHERE status = 'pending' AND next_attempt_at <= now()
          ORDER BY next_attempt_at ASC
          LIMIT 1 FOR UPDATE SKIP LOCKED",
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(r) = row else {
        tx.commit().await?;
        return Ok(None);
    };
    let job = Job {
        id: r.get("id"),
        aid: r.get("tenant_id"),
        kind: r.get("kind"),
        target_id: r.get("target_id"),
        destination: r.get("destination"),
        payload: r.get("payload"),
        dispatch: r.get("dispatch"),
        attempts: r.get::<i32, _>("attempts"),
    };
    sqlx::query("UPDATE outbound_delivery SET status = 'sending' WHERE id = $1")
        .bind(job.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(job))
}

async fn sweep_once(state: &AppState) -> Result<usize, AppError> {
    let mut sent = 0usize;
    for _ in 0..WORKER_BATCH {
        let Some(job) = claim_job(&state.db).await? else {
            break;
        };
        let (ok, status_code, error) = deliver(state, &job).await;
        let attempts = job.attempts + 1;
        if ok {
            sqlx::query(
                "UPDATE outbound_delivery
                    SET status = 'sent', attempts = $2, sent_at = now(), last_error = NULL,
                        last_status_code = $3
                  WHERE id = $1",
            )
            .bind(job.id)
            .bind(attempts)
            .bind(status_code)
            .execute(&state.db)
            .await?;
            sent += 1;
        } else if attempts >= MAX_ATTEMPTS {
            sqlx::query(
                "UPDATE outbound_delivery
                    SET status = 'dead', attempts = $2, last_error = $3, last_status_code = $4
                  WHERE id = $1",
            )
            .bind(job.id)
            .bind(attempts)
            .bind(&error)
            .bind(status_code)
            .execute(&state.db)
            .await?;
            tracing::warn!(job = %job.id, error = %error, "outbound delivery gave up after the last attempt");
        } else {
            let delay =
                RETRY_SECONDS[(attempts - 1).clamp(0, RETRY_SECONDS.len() as i32 - 1) as usize];
            sqlx::query(
                "UPDATE outbound_delivery
                    SET status = 'pending', attempts = $2, last_error = $3,
                        last_status_code = $4,
                        next_attempt_at = now() + make_interval(secs => $5)
                  WHERE id = $1",
            )
            .bind(job.id)
            .bind(attempts)
            .bind(&error)
            .bind(status_code)
            .bind(delay as f64)
            .execute(&state.db)
            .await?;
        }
    }
    Ok(sent)
}

/// One delivery. Returns `(delivered, http status, error in words)`.
async fn deliver(state: &AppState, job: &Job) -> (bool, Option<i32>, String) {
    match job.kind.as_str() {
        "integration_target" => deliver_integration_target(state, job).await,
        _ => deliver_webhook(state, job).await,
    }
}

/// Deliver through the integration-target path. A RAW-WEBHOOK target (`webhook_url` set, no provider
/// preset) is contract §6B: POST the signed envelope to the customer URL. A provider target goes
/// through `forward_dispatch` with the provider's own auth. One attempt each; the retry ladder wraps.
async fn deliver_integration_target(state: &AppState, job: &Job) -> (bool, Option<i32>, String) {
    let Some(target_id) = job.target_id else {
        return (
            false,
            None,
            "No integration target on this delivery.".into(),
        );
    };
    let row: Option<(String, Option<String>)> = match sqlx::query_as(
        "SELECT COALESCE(webhook_url, ''), provider_preset \
               FROM integration_targets WHERE id = $1 AND tenant_id = $2 AND is_active = true",
    )
    .bind(target_id)
    .bind(job.aid)
    .fetch_optional(&state.db)
    .await
    {
        Ok(r) => r,
        Err(e) => return (false, None, format!("DB error reading the target: {e}")),
    };
    let (webhook_url, preset) = match row {
        Some(r) => r,
        None => {
            return (
                false,
                None,
                "Integration target not found or inactive".into(),
            )
        }
    };

    // Raw webhook (§6B): the signed envelope is the payload, and the signature is how the receiver
    // knows it is really us. No provider auth is injected.
    if !webhook_url.is_empty() && preset.is_none() {
        let outcome = post_signed_envelope(state, job.aid, &webhook_url, &job.payload).await;
        return record_outcome(state, target_id, job, outcome).await;
    }

    let body = match job.dispatch.clone() {
        Some(b) => b,
        None => job
            .payload
            .get("data")
            .cloned()
            .unwrap_or_else(|| json!({})),
    };
    let outcome: (bool, Option<i32>, String) =
        match crate::handlers::integration_dispatch_handler::forward_dispatch(
            &state.db, target_id, job.aid, &body,
        )
        .await
        {
            Ok(result) => {
                let code = result
                    .get("status")
                    .and_then(Value::as_u64)
                    .map(|s| s as i32);
                if code.is_some_and(|c| (200..300).contains(&c)) {
                    (true, code, String::new())
                } else {
                    (
                        false,
                        code,
                        format!(
                            "The destination answered {}: {}",
                            code.map(|c| c.to_string())
                                .unwrap_or_else(|| "no status".into()),
                            short(result.get("body").and_then(Value::as_str).unwrap_or(""))
                        ),
                    )
                }
            }
            Err(e) => (false, None, e),
        };
    record_outcome(state, target_id, job, outcome).await
}

/// Record one attempt against the target's daily quota — the row `check_daily_limit` reads on the
/// next enqueue — so the async move in B1/B2 does not silently disable the daily cap. Best effort: a
/// lost log row degrades the limiter to "one free call", never fails a delivery that happened.
async fn record_outcome(
    state: &AppState,
    target_id: Uuid,
    job: &Job,
    outcome: (bool, Option<i32>, String),
) -> (bool, Option<i32>, String) {
    let (ok, code, error) = &outcome;
    crate::security::webhook_security::record_delivery(
        &state.db,
        &target_id,
        &job.aid,
        &job.destination,
        if *ok {
            "success"
        } else if code.is_some() {
            "rejected"
        } else {
            "failed"
        },
        *code,
        if error.is_empty() {
            None
        } else {
            Some(error.as_str())
        },
    )
    .await;
    outcome
}

/// POST the envelope to a customer URL with the HMAC signature (§6B). This is what Zapier/Make catch,
/// and the signature is how the receiver knows it is really us.
async fn post_signed_envelope(
    state: &AppState,
    aid: Uuid,
    url: &str,
    envelope: &Value,
) -> (bool, Option<i32>, String) {
    let body = match serde_json::to_vec(envelope) {
        Ok(b) => b,
        Err(e) => {
            return (
                false,
                None,
                format!("Could not serialise the envelope: {e}"),
            )
        }
    };
    let secret = match ensure_workspace_secret(state, aid).await {
        Ok(s) => s,
        Err(e) => {
            return (
                false,
                None,
                format!("Could not read the workspace secret: {e}"),
            )
        }
    };
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
    {
        Ok(c) => c,
        Err(e) => return (false, None, format!("Could not build the HTTP client: {e}")),
    };
    let signature = sign_hmac(&secret, &body);
    match client
        .post(url)
        .header("Content-Type", "application/json")
        .header("X-Event-Signature", &signature)
        .body(body)
        .send()
        .await
    {
        Ok(resp) => {
            let code = resp.status().as_u16() as i32;
            let text = resp.text().await.unwrap_or_default();
            if (200..300).contains(&code) {
                (true, Some(code), String::new())
            } else {
                (
                    false,
                    Some(code),
                    format!("The webhook answered {code}: {}", short(&text)),
                )
            }
        }
        Err(e) => (false, None, format!("Could not reach {url}: {e}")),
    }
}

/// The generic `webhook` kind: post the envelope to the job's recorded destination, signed (§6B).
async fn deliver_webhook(state: &AppState, job: &Job) -> (bool, Option<i32>, String) {
    post_signed_envelope(state, job.aid, &job.destination, &job.payload).await
}

/// One line of somebody else's error text, never a pasted body.
fn short(text: &str) -> String {
    let t = text.trim().replace('\n', " ");
    let clipped: String = t.chars().take(200).collect();
    if t.chars().count() > 200 {
        format!("{clipped}…")
    } else if clipped.is_empty() {
        "(it said nothing)".to_string()
    } else {
        clipped
    }
}

#[cfg(test)]
mod tests {
    /// §9.3 "signature verifies": the signature is standard HMAC-SHA256 (RFC 4231 Test Case 2), so a
    /// receiver that verifies `sha256=HMAC-SHA256(body, secret)` will accept our webhook as really us.
    #[test]
    fn signature_is_standard_hmac_sha256() {
        // key = "Jefe", data = "what do ya want for nothing?" -> RFC 4231 TC2 digest.
        let sig = super::sign_hmac("Jefe", b"what do ya want for nothing?");
        assert_eq!(
            sig,
            "sha256=5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
