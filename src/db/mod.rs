//! SQLite pool, migrations and queries. WAL mode, foreign keys on (SPEC §3.2).
//!
//! Queries use runtime-checked `sqlx::query*` with `FromRow`, covered by tests (see
//! PROGRESS.md for why not the compile-time macros).

pub mod admin;
pub mod apps;
pub mod audit;
pub mod chart;
pub mod claims;
pub mod detail;
pub mod export;
pub mod greeting;
pub mod identity;
pub mod listing;
pub mod preview;
pub mod probe;
pub mod rightnow;
pub mod usage;
pub mod users;

use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use sqlx::SqlitePool;
use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};

pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenMode {
    /// Create the file (and parent directory) if missing. Used by `ttyd init`, and by
    /// `serve` and `migrate` in dev only (see [`open_for_service`]).
    Create,
    /// The database must already exist. Used by `import` and by `serve`/`migrate` in prod.
    Existing,
    /// Existing database, opened read-only. Used by `import --dry-run`.
    ReadOnly,
}

/// A required database file doesn't exist. Typed so the CLI can exit with
/// [`DatabaseNotFound::EXIT_CODE`], which the systemd unit doesn't restart on.
#[derive(Debug)]
pub struct DatabaseNotFound(pub std::path::PathBuf);

impl DatabaseNotFound {
    /// `EX_CONFIG` from sysexits.h: a configuration error, not worth retrying.
    pub const EXIT_CODE: u8 = 78;
}

impl std::fmt::Display for DatabaseNotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", not_found_message(&self.0))
    }
}

impl std::error::Error for DatabaseNotFound {}

/// The error for a missing database, everywhere one is required.
pub fn not_found_message(path: &Path) -> String {
    format!(
        "database not found at {}; run `ttyd init` for a first deploy",
        path.display()
    )
}

pub async fn open(path: &Path, mode: OpenMode) -> Result<SqlitePool> {
    if mode == OpenMode::Create {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
    } else if !path.exists() {
        return Err(DatabaseNotFound(path.to_path_buf()).into());
    }
    let mut opts = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(mode == OpenMode::Create)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5));
    if mode == OpenMode::ReadOnly {
        opts = opts.read_only(true);
    } else {
        opts = opts
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal);
    }
    SqlitePoolOptions::new()
        .max_connections(8)
        .connect_with(opts)
        .await
        .with_context(|| format!("opening database {}", path.display()))
}

/// Every transaction starts here: `BEGIN IMMEDIATE` takes the write lock up front, waiting
/// up to the busy timeout. A deferred `pool.begin()` that reads and then writes fails at once
/// with `SQLITE_BUSY_SNAPSHOT` (517) if another connection committed in between, and the
/// busy timeout doesn't help: the importer in 0.3.3, a submission racing the scheduler in
/// 0.3.5. `tests/write_lint.rs` rejects `.begin()` in `src/`.
pub async fn begin_write(
    pool: &SqlitePool,
) -> sqlx::Result<sqlx::Transaction<'static, sqlx::Sqlite>> {
    pool.begin_with("BEGIN IMMEDIATE").await
}

/// In-memory database for tests. Single connection, so all queries see the same DB.
pub async fn open_memory() -> Result<SqlitePool> {
    let opts = SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(true);
    Ok(SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await?)
}

pub async fn migrate(pool: &SqlitePool) -> Result<()> {
    MIGRATOR.run(pool).await.context("running migrations")
}

/// How `serve` and `migrate` open the database. **Prod never creates one:** a missing file
/// at `TTYD_DB_PATH` is an error, because silently starting on a new, empty database (a
/// wrong path, a lost volume, a deleted file) would look like a working site that has lost
/// every listing. A first deploy runs `ttyd init`. Dev keeps creating it on demand.
pub async fn open_for_service(path: &Path, env: crate::config::Env) -> Result<SqlitePool> {
    match env {
        crate::config::Env::Prod => open(path, OpenMode::Existing).await,
        crate::config::Env::Dev => open(path, OpenMode::Create).await,
    }
}

/// `ttyd init`: creates a new database at `path` and applies every migration. Refuses if
/// anything is already there (the database, or a stray `-wal`/`-shm` that SQLite would
/// pick up), so it can never replace or touch existing data.
pub async fn init(path: &Path) -> Result<SqlitePool> {
    let side = |suffix: &str| {
        let mut s = path.as_os_str().to_owned();
        s.push(suffix);
        std::path::PathBuf::from(s)
    };
    if path.exists() {
        bail!(
            "a database already exists at {}; `ttyd init` only creates new ones (upgrades: `ttyd migrate`, or just start `ttyd serve`)",
            path.display()
        );
    }
    for p in [side("-wal"), side("-shm"), side("-journal")] {
        if p.exists() {
            bail!(
                "found {} but no database at {}; move it away before `ttyd init`",
                p.display(),
                path.display()
            );
        }
    }
    let pool = open(path, OpenMode::Create).await?;
    migrate(&pool).await?;
    Ok(pool)
}

/// Apps in state `live` (the startup sanity check).
pub async fn live_app_count(pool: &SqlitePool) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT COUNT(*) FROM apps WHERE state = 'live'")
            .fetch_one(pool)
            .await?,
    )
}

/// The startup warning for a database with no live apps, or `None` when there are some.
/// On a first deploy that's expected until the imported apps pass their checks; on a
/// running site it means the wrong database (or a lost one).
pub fn empty_warning(live: i64, path: &Path) -> Option<String> {
    (live == 0).then(|| {
        format!(
            "THE DATABASE HAS NO LIVE APPS ({}). Expected only on a first deploy, until the imported apps pass their checks (about 5 minutes after `ttyd import`). \
             Otherwise TTYD_DB_PATH points at the wrong file, or the data was lost: stop and restore (README \"Restore\").",
            path.display()
        )
    })
}

/// Versions of the migrations already applied (empty for a new database).
pub async fn applied_versions(pool: &SqlitePool) -> Result<Vec<i64>> {
    let has_table: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'",
    )
    .fetch_optional(pool)
    .await?;
    if has_table.is_none() {
        return Ok(Vec::new());
    }
    Ok(
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success = 1")
            .fetch_all(pool)
            .await?,
    )
}

/// Migrations in `migrator` not applied to `pool` yet, by version.
pub async fn pending_versions(pool: &SqlitePool, migrator: &Migrator) -> Result<Vec<i64>> {
    let applied = applied_versions(pool).await?;
    Ok(migrator
        .iter()
        .filter(|m| !m.migration_type.is_down_migration() && !applied.contains(&m.version))
        .map(|m| m.version)
        .collect())
}

/// `serve` and `migrate` (M9.6): before applying pending migrations to an existing database,
/// write a checked snapshot to `<db dir>/backups/pre-migrate-<version>-<stamp>.sqlite`, and
/// refuse to migrate if that fails. A new database (nothing applied yet) has nothing to back
/// up. Returns the snapshot's path, if one was written.
pub async fn migrate_with_backup(
    pool: &SqlitePool,
    db_path: &Path,
    now: i64,
) -> Result<Option<std::path::PathBuf>> {
    let written = migrate_with_backup_using(pool, db_path, now, &MIGRATOR).await?;
    // 0.3.1: MSSP snapshots from the 0.3.0 fingerprint rule, merged once.
    let merged = identity::rekey_mssp(pool)
        .await
        .context("merging MSSP snapshots under the new fingerprint")?;
    if merged > 0 {
        tracing::info!(
            rows = merged,
            "MSSP snapshots merged under the new fingerprint"
        );
    }
    // 0.3.6 (D57): languages for MSSP data stored before the column existed.
    let filled = backfill_languages(pool)
        .await
        .context("normalizing MSSP languages")?;
    if filled > 0 {
        tracing::info!(rows = filled, "MSSP languages normalized");
    }
    Ok(written)
}

/// Fills `app_meta.language` where it is still NULL (stored before 0.3.6) from the stored
/// MSSP variables. Idempotent: rows get '' when no language is reported.
pub async fn backfill_languages(pool: &SqlitePool) -> sqlx::Result<u64> {
    let rows: Vec<(i64, Option<String>)> =
        sqlx::query_as("SELECT app_id, raw_json FROM app_meta WHERE language IS NULL")
            .fetch_all(pool)
            .await?;
    let mut n = 0;
    for (id, raw) in rows {
        let vars: std::collections::BTreeMap<String, Vec<String>> = raw
            .and_then(|j| serde_json::from_str(&j).ok())
            .unwrap_or_default();
        n += sqlx::query("UPDATE app_meta SET language = ? WHERE app_id = ? AND language IS NULL")
            .bind(crate::domain::facts::language_column(&vars))
            .bind(id)
            .execute(pool)
            .await?
            .rows_affected();
    }
    Ok(n)
}

async fn migrate_with_backup_using(
    pool: &SqlitePool,
    db_path: &Path,
    now: i64,
    migrator: &Migrator,
) -> Result<Option<std::path::PathBuf>> {
    let applied = applied_versions(pool).await?;
    let pending = pending_versions(pool, migrator).await?;
    let mut written = None;
    if !applied.is_empty()
        && let Some(&target) = pending.iter().max()
    {
        let path = crate::backup::pre_migrate_path(db_path, target, now);
        crate::backup::snapshot(pool, &path)
            .await
            .with_context(|| {
                format!(
                    "backing up the database before migrating; not migrating (snapshot {})",
                    path.display()
                )
            })?;
        tracing::info!(path = %path.display(), pending = pending.len(), "pre-migration backup written");
        written = Some(path);
    }
    migrator.run(pool).await.context("running migrations")?;
    Ok(written)
}

/// Errors unless every migration in the binary has been applied.
pub async fn ensure_migrated(pool: &SqlitePool) -> Result<()> {
    let has_table: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'",
    )
    .fetch_optional(pool)
    .await?;
    let applied: i64 = if has_table.is_some() {
        sqlx::query_scalar("SELECT COUNT(*) FROM _sqlx_migrations WHERE success = 1")
            .fetch_one(pool)
            .await?
    } else {
        0
    };
    let expected = MIGRATOR.iter().count() as i64;
    if applied < expected {
        bail!(
            "database schema is out of date ({applied}/{expected} migrations); run `ttyd migrate` first"
        );
    }
    Ok(())
}
