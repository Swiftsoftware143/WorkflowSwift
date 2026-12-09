use sha2::{Digest, Sha256};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::PgPool;
use uuid::Uuid;

// ── THE TENANT SCOPE ──────────────────────────────────────────────────────────────────────────────
// Row-level security reads two session variables that every connection checkout is stamped with:
//   * `app.tenant_id` = the caller's tenant (a customer request) — only that tenant's rows exist
//   * `app.service`   = 'on' (system work: boot backfills, background workers, the public auth
//     door, platform-admin reads) — cross-tenant BY DESIGN
// NO SCOPE AT ALL is fail-closed on purpose: the acquire hook writes an empty tenant with service
// off, and `tenant_id = NULL` matches no row. A query that escapes the request scope therefore
// reads NOTHING rather than everything — never flip the default to the service arm.
tokio::task_local! {
    static SCOPE: Scope;
}

#[derive(Clone, Copy, Debug)]
struct Scope {
    tenant: Option<Uuid>,
    service: bool,
}

/// Run `fut` with every database read/write bound to `tenant` (a customer request).
pub async fn tenant_scope<F, T>(tenant: Uuid, fut: F) -> T
where
    F: std::future::Future<Output = T>,
{
    SCOPE
        .scope(
            Scope {
                tenant: Some(tenant),
                service: false,
            },
            fut,
        )
        .await
}

/// Run `fut` with every database read/write in the SERVICE scope: boot backfills, background
/// workers, the public auth door and the platform-admin surface. Cross-tenant BY DESIGN — never
/// wrap a customer request in it.
pub async fn service_scope<F, T>(fut: F) -> T
where
    F: std::future::Future<Output = T>,
{
    SCOPE
        .scope(
            Scope {
                tenant: None,
                service: true,
            },
            fut,
        )
        .await
}

/// The scope currently in force, if any (used by [`spawn_scoped`] and by tests).
pub fn current_scope() -> Option<(Option<Uuid>, bool)> {
    SCOPE.try_with(|s| (s.tenant, s.service)).ok()
}

/// `tokio::spawn`, carrying the CURRENT scope into the new task.
///
/// A tokio task-local does not cross a `spawn` boundary, so a handler that enqueues work with a
/// plain `tokio::spawn` would start in the fail-closed scope and every tenant write would be
/// refused by the policy. Every spawn from a request path goes through here.
pub fn spawn_scoped<F>(fut: F) -> tokio::task::JoinHandle<F::Output>
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    match SCOPE.try_with(|s| *s).ok() {
        Some(scope) => tokio::spawn(SCOPE.scope(scope, fut)),
        None => tokio::spawn(fut),
    }
}

/// Write the scope into the session variables on one pooled connection. Called from the request
/// pool's `before_acquire` hook on EVERY checkout, so a connection recycled across tenants can
/// never leak the previous tenant's scope.
async fn apply_scope(conn: &mut sqlx::PgConnection) -> std::result::Result<(), sqlx::Error> {
    let (tenant, service) = match SCOPE.try_with(|s| *s).ok() {
        Some(s) => (
            s.tenant.map(|t| t.to_string()).unwrap_or_default(),
            if s.service { "on" } else { "off" },
        ),
        // No declared scope: fail closed. Empty tenant + service off matches no row.
        None => (String::new(), "off"),
    };
    sqlx::query(
        "SELECT set_config('app.tenant_id', $1, false), set_config('app.service', $2, false)",
    )
    .bind(tenant)
    .bind(service)
    .execute(conn)
    .await?;
    Ok(())
}

/// The role name carried by a connection URL, for the boot log. Never the password.
pub fn role_of(url: &str) -> String {
    url.split("://")
        .nth(1)
        .and_then(|rest| rest.split(':').next())
        .unwrap_or("?")
        .to_string()
}

pub async fn connect(database_url: &str, min_connections: u32, max_connections: u32) -> PgPool {
    let options: PgConnectOptions = database_url.parse().expect("Invalid DATABASE_URL format");

    match PgPoolOptions::new()
        .min_connections(min_connections)
        .max_connections(max_connections)
        .before_acquire(|conn, _meta| {
            Box::pin(async move { apply_scope(conn).await.map(|()| true) })
        })
        .connect_with(options)
        .await
    {
        Ok(pool) => pool,
        Err(e) => {
            tracing::error!(error = %e, "Failed to connect to database");
            std::process::exit(1);
        }
    }
}

/// Apply every `./migrations/*.sql` file that is not yet recorded in `_migrations`.
///
/// Each file runs as ONE batch over PostgreSQL's simple query protocol
/// (`sqlx::raw_sql`), which the server executes as a single implicit transaction:
/// the whole file lands, or none of it does. The previous implementation split the
/// file on every `';'` character and ran the fragments as separate statements,
/// downgraded each error to a `warn!` and then inserted the filename into
/// `_migrations` regardless. Measured 2026-09-21 (card t_bc8e40a0): a semicolon
/// inside a *prose comment* in 049_/051_extension_commands_ack.sql shattered the
/// file into a comment sliver, a syntax error and two half-statements, so
/// `acknowledged_at` and its index were never created while `_migrations` claimed
/// the file was applied — every later boot logged "already applied, skipping" and
/// the endpoint that writes that column would have 500'd in production, with a
/// green deploy and a green health check.
///
/// A file that fails is NOT recorded, so the next start retries it, and the
/// failure is reported at `error!` level. By default the process then exits
/// non-zero, so a schema that does not match the code fails the deploy instead of
/// being served; `MIGRATIONS_FATAL=0` is the single operational escape hatch (boot
/// anyway, still `error!`). There is deliberately no silent mode.
pub async fn run_migrations(pool: &PgPool) {
    let migration_dir = std::path::Path::new("./migrations");
    if !migration_dir.exists() {
        tracing::warn!("Migrations directory not found at ./migrations");
        return;
    }

    let mut entries: Vec<_> = match std::fs::read_dir(migration_dir) {
        Ok(entries) => entries,
        Err(e) => {
            tracing::error!(error = %e, "Failed to read migrations directory");
            return;
        }
    }
    .filter_map(|e| e.ok())
    .filter(|e| {
        e.path()
            .extension()
            .map(|ext| ext == "sql")
            .unwrap_or(false)
    })
    .collect();

    entries.sort_by_key(|e| e.file_name());

    // Create migrations tracking table. `checksum` is the sha256 of the file bytes at the moment
    // it was applied; it lets the next boot prove an already-applied file was not edited after the
    // fact (see the drift check in the loop below).
    if let Err(e) = sqlx::query(
        r#"CREATE TABLE IF NOT EXISTS _migrations (
            id SERIAL PRIMARY KEY,
            filename VARCHAR(255) NOT NULL UNIQUE,
            checksum VARCHAR(64) NOT NULL DEFAULT '',
            applied_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )"#,
    )
    .execute(pool)
    .await
    {
        tracing::error!(error = %e, "Failed to create migrations tracking table");
        return;
    }

    // Bootstrap the checksum column for a ledger that predates it: `CREATE TABLE IF NOT EXISTS`
    // above is a no-op on a live database, so the column must be added out-of-band BEFORE the loop
    // reads it for already-applied files. Migration 150 records the same change as versioned history
    // (for the from-zero install path and for the schema dump), but it sorts LAST, so it cannot have
    // run before the first already-applied file is inspected here.
    if let Err(e) = sqlx::query(
        r#"ALTER TABLE _migrations ADD COLUMN IF NOT EXISTS checksum VARCHAR(64) NOT NULL DEFAULT ''"#,
    )
    .execute(pool)
    .await
    {
        tracing::error!(error = %e, "Failed to add checksum column to migrations tracking table");
        return;
    }

    // (filename, reason) for every file this boot could not apply and record.
    let mut failures: Vec<(String, String)> = Vec::new();
    // Full sentences for every already-applied file whose bytes changed since it was recorded.
    // Drift is a hard refusal (see the check after the loop): an edited applied migration silently
    // diverges the schema from what the ledger and this binary believe, so serving on top of it is
    // exactly the bug this change closes.
    let mut drift: Vec<String> = Vec::new();

    for entry in &entries {
        let filename = entry.file_name().to_string_lossy().to_string();

        // Read the file bytes first — the checksum is computed for every file, applied or not,
        // because an already-applied file is precisely the one that must be proven unchanged.
        let bytes = match std::fs::read(entry.path()) {
            Ok(b) => b,
            Err(e) => {
                tracing::error!(filename = %filename, error = %e, "Failed to read migration file");
                failures.push((filename.clone(), format!("read failed: {e}")));
                continue;
            }
        };
        let checksum = hex::encode(Sha256::digest(&bytes));

        // Is this filename already in the ledger, and with what checksum? `None` = not applied yet.
        let recorded = match sqlx::query_scalar::<_, String>(
            "SELECT checksum FROM _migrations WHERE filename = $1",
        )
        .bind(&filename)
        .fetch_optional(pool)
        .await
        {
            Ok(v) => v,
            Err(e) => {
                tracing::error!(filename = %filename, error = %e, "Failed to query migrations ledger");
                failures.push((filename.clone(), format!("ledger query failed: {e}")));
                continue;
            }
        };

        if let Some(ledger_checksum) = recorded {
            if ledger_checksum.is_empty() {
                // Historical row recorded before checksums existed. Record its CURRENT bytes —
                // never rewrite the row's other fields, never fabricate the original bytes, and
                // never treat a missing checksum as drift. From this boot on, any edit is caught.
                match sqlx::query("UPDATE _migrations SET checksum = $1 WHERE filename = $2")
                    .bind(&checksum)
                    .bind(&filename)
                    .execute(pool)
                    .await
                {
                    Ok(_) => tracing::info!(
                        filename = %filename,
                        checksum = %checksum,
                        "Recorded checksum for already-applied migration"
                    ),
                    Err(e) => {
                        tracing::error!(filename = %filename, error = %e, "Failed to record checksum for already-applied migration");
                        failures.push((filename.clone(), format!("checksum backfill failed: {e}")));
                    }
                }
            } else if ledger_checksum != checksum {
                drift.push(format!(
                    "migration file '{}' was edited after it was already applied (ledger sha256 {} != on-disk sha256 {}). An applied migration must never change — revert the edit or add a NEW migration file.",
                    filename, ledger_checksum, checksum
                ));
            } else {
                tracing::info!("Migration {} already applied, skipping", filename);
            }
            continue;
        }

        let sql = String::from_utf8_lossy(&bytes).to_string();

        tracing::info!("Applying migration: {}", filename);

        // The whole file, one statement batch: no splitting on ';', so a semicolon
        // inside a comment, a string literal or a dollar-quoted body can no longer
        // truncate the migration. Postgres wraps a multi-statement simple query in a
        // single implicit transaction, so a failure leaves nothing half-applied.
        match sqlx::raw_sql(&sql).execute(pool).await {
            Ok(_) => {
                if let Err(e) =
                    sqlx::query("INSERT INTO _migrations (filename, checksum) VALUES ($1, $2)")
                        .bind(&filename)
                        .bind(&checksum)
                        .execute(pool)
                        .await
                {
                    // The DDL landed but we could not write the ledger row. Re-running the
                    // file is harmless (every migration in this directory is idempotent),
                    // whereas recording it blind is exactly how an unapplied migration
                    // becomes invisible. So: loud, and leave it unrecorded.
                    tracing::error!(
                        filename = %filename,
                        error = %e,
                        "Migration applied but could NOT be recorded in _migrations — it will be re-run at the next start"
                    );
                    failures.push((filename.clone(), format!("ledger insert failed: {e}")));
                } else {
                    tracing::info!(filename = %filename, "Migration applied");
                }
            }
            Err(e) => {
                tracing::error!(
                    filename = %filename,
                    error = %e,
                    "MIGRATION FAILED — not recorded in _migrations, so the next start retries it"
                );
                failures.push((filename.clone(), e.to_string()));
            }
        }
    }

    // Drift is checked BEFORE the apply-failure path and is ALWAYS fatal — there is deliberately no
    // escape hatch for it. `MIGRATIONS_FATAL=0` exists for a migration that *could not be applied*
    // (retry next boot); it must not paper over a file whose already-applied bytes were silently
    // changed, because that is the exact state this code exists to refuse.
    if !drift.is_empty() {
        for sentence in &drift {
            tracing::error!("{sentence}");
        }
        tracing::error!(
            drifted = drift.len(),
            "Refusing to serve: {} migration file(s) changed on disk after being applied. Revert the edit(s) or add a NEW migration file — never modify an applied migration.",
            drift.len()
        );
        std::process::exit(1);
    }

    if failures.is_empty() {
        tracing::info!("All migrations applied successfully");
        return;
    }

    for (filename, reason) in &failures {
        tracing::error!(filename = %filename, error = %reason, "migration NOT applied");
    }

    let fatal = std::env::var("MIGRATIONS_FATAL")
        .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
        .unwrap_or(true);

    if fatal {
        tracing::error!(
            failed = failures.len(),
            "Refusing to serve: {} migration file(s) could not be applied, so the schema does not match this binary. Fix the file(s) and redeploy, or set MIGRATIONS_FATAL=0 to boot anyway.",
            failures.len()
        );
        std::process::exit(1);
    }

    tracing::error!(
        failed = failures.len(),
        "MIGRATIONS_FATAL=0: booting anyway with {} migration file(s) UNAPPLIED — the schema does not match this binary",
        failures.len()
    );
}
