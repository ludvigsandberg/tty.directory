//! M9.6: migration 0008 (`ssh-app` → `app`, protocol `tcp`) keeps every row and link, and
//! `migrate_with_backup` writes a checked snapshot before applying pending migrations, and
//! refuses to migrate if it can't.

use std::path::Path;

use sqlx::SqlitePool;
use ttyd::db::{self, OpenMode};

/// A database exactly as a pre-M9.6 server left it: migrations 1–7 applied (and recorded
/// with their real checksums, so sqlx accepts them), 0008 pending.
async fn db_at_version_7(path: &Path) -> SqlitePool {
    db_at_version(path, 7).await
}

/// A database with migrations 1..=`version` applied and recorded, the rest pending.
async fn db_at_version(path: &Path, version: i64) -> SqlitePool {
    // write-lint: both callers pass a path inside their own tempdir.
    let pool = db::open(path, OpenMode::Create).await.unwrap();
    sqlx::query(
        "CREATE TABLE _sqlx_migrations (version BIGINT PRIMARY KEY, description TEXT NOT NULL,
           installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP, success BOOLEAN NOT NULL,
           checksum BLOB NOT NULL, execution_time BIGINT NOT NULL)",
    )
    .execute(&pool)
    .await
    .unwrap();
    for m in db::MIGRATOR.iter().filter(|m| m.version <= version) {
        sqlx::raw_sql(m.sql.clone()).execute(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
             VALUES (?, ?, 1, ?, 0)",
        )
        .bind(m.version)
        .bind(m.description.to_string())
        .bind(m.checksum.to_vec())
        .execute(&pool)
        .await
        .unwrap();
    }
    pool
}

async fn n(pool: &SqlitePool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

/// Rows in every table that points at apps or users, before and after.
async fn seed_old_rows(pool: &SqlitePool) {
    for sql in [
        "INSERT INTO users (id, github_id, github_login, github_created_at, created_at) VALUES (1, 1, 'octo', 0, 0)",
        "INSERT INTO apps (id, slug, name, kind, access, protocol, host, port, state, submitted_by, owner_id, owner_verified_at, owner_method, created_at, updated_at, multi_user, featured_rank, featured_note)
         VALUES (1, 'chat', 'Chat', 'ssh-app', 'open', 'ssh', 'chat.example', 22, 'live', 1, 1, 5, 'dns', 0, 0, 1, 3, 'A note')",
        "INSERT INTO apps (id, slug, name, kind, access, protocol, host, port, state, created_at, updated_at, multi_user)
         VALUES (2, 'mud', 'Mud', 'mud', 'open', 'telnet', 'mud.example', 23, 'dormant', 0, 0, 1)",
        "INSERT INTO app_tags (app_id, tag) VALUES (1, 'chat')",
        "INSERT INTO likes (user_id, app_id, created_at) VALUES (1, 1, 0)",
        "INSERT INTO checks (app_id, checked_at, ok, latency_ms) VALUES (1, 10, 1, 5)",
        "INSERT INTO daily_uptime (app_id, day, checks_total, checks_ok) VALUES (1, '2026-12-01', 10, 10)",
        "INSERT INTO app_status (app_id, status, consecutive_failures) VALUES (1, 'up', 0)",
        "INSERT INTO app_meta (app_id, players, updated_at) VALUES (2, 4, 0)",
        "INSERT INTO player_samples (app_id, sampled_at, players) VALUES (2, 0, 4)",
        "INSERT INTO claims (app_id, user_id, token, created_at, expires_at, verified_at, method) VALUES (1, 1, 'tok', 0, 9, 5, 'dns')",
        "INSERT INTO audit_log (at, actor_user_id, action, app_id, detail) VALUES (0, 1, 'claim_verified', 1, 'slug=chat')",
        "INSERT INTO status_transitions (app_id, from_status, to_status, at) VALUES (1, 'unknown', 'up', 0)",
    ] {
        sqlx::query(sql).execute(pool).await.unwrap();
    }
}

#[tokio::test]
async fn migration_0008_keeps_every_row_and_renames_the_kind() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ttyd.sqlite");
    let pool = db_at_version_7(&path).await;
    seed_old_rows(&pool).await;
    // Before: tcp isn't allowed yet.
    assert!(
        sqlx::query("INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, created_at, updated_at) VALUES ('t', 'T', 'other', 'open', 'tcp', 't.example', 7, 'live', 0, 0)")
            .execute(&pool)
            .await
            .is_err()
    );

    let backup = db::migrate_with_backup(&pool, &path, 1_800_000_000)
        .await
        .unwrap()
        .expect("a backup before migrating");

    assert_eq!(
        n(&pool, "SELECT kind = 'app' FROM apps WHERE id = 1").await,
        1
    );
    assert_eq!(
        n(&pool, "SELECT kind = 'mud' FROM apps WHERE id = 2").await,
        1
    );
    for (sql, want) in [
        ("SELECT COUNT(*) FROM apps", 2),
        ("SELECT COUNT(*) FROM app_tags", 1),
        ("SELECT COUNT(*) FROM likes", 1),
        ("SELECT COUNT(*) FROM checks", 1),
        ("SELECT COUNT(*) FROM daily_uptime", 1),
        ("SELECT COUNT(*) FROM app_status", 1),
        ("SELECT COUNT(*) FROM app_meta", 1),
        ("SELECT COUNT(*) FROM player_samples", 1),
        ("SELECT COUNT(*) FROM claims", 1),
        ("SELECT COUNT(*) FROM audit_log WHERE app_id = 1", 1),
        ("SELECT COUNT(*) FROM status_transitions", 1),
        ("SELECT owner_id FROM apps WHERE id = 1", 1),
        ("SELECT featured_rank FROM apps WHERE id = 1", 3),
    ] {
        assert_eq!(n(&pool, sql).await, want, "{sql}");
    }
    // No dangling references, and foreign keys are enforced again.
    let violations: Vec<(String,)> = sqlx::query_as("PRAGMA foreign_key_check")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert!(violations.is_empty(), "{violations:?}");
    assert_eq!(n(&pool, "PRAGMA foreign_keys").await, 1);
    sqlx::query("DELETE FROM apps WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        n(&pool, "SELECT COUNT(*) FROM likes").await,
        0,
        "cascades still work"
    );
    // After: tcp is allowed, the old kind name isn't.
    sqlx::query("INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, created_at, updated_at) VALUES ('t', 'T', 'app', 'open', 'tcp', 't.example', 7, 'live', 0, 0)")
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        sqlx::query("INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, created_at, updated_at) VALUES ('u', 'U', 'ssh-app', 'open', 'ssh', 'u.example', 22, 'live', 0, 0)")
            .execute(&pool)
            .await
            .is_err()
    );
    // The snapshot is the old database, checked. It is named after the newest migration it
    // was taken for (0008 and everything after it were pending).
    let newest = db::MIGRATOR.iter().map(|m| m.version).max().unwrap();
    assert!(
        backup
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with(&format!("pre-migrate-{newest}-20270115T080000Z"))
    );
    ttyd::backup::integrity_check(&backup).await.unwrap();
    let old = db::open(&backup, OpenMode::ReadOnly).await.unwrap();
    assert_eq!(
        n(&old, "SELECT kind = 'ssh-app' FROM apps WHERE id = 1").await,
        1,
        "the backup is from before the migration"
    );
    // Everything applied now: no more backups.
    assert_eq!(
        db::migrate_with_backup(&pool, &path, 1_800_000_100)
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn from_the_first_release_history_is_backfilled_and_kept() {
    // Production runs v0.1.0: migrations 1-8. 0.3.0's migrations apply cleanly on top, and
    // players_daily is filled from the samples that exist (per app per UTC day).
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ttyd.sqlite");
    let pool = db_at_version(&path, 8).await;
    let day = 86400;
    let d0 = 20_000 * day; // 2024-10-04
    for sql in [
        "INSERT INTO apps (id, slug, name, kind, access, protocol, host, port, state, created_at, updated_at, multi_user)
         VALUES (2, 'mud', 'Mud', 'mud', 'open', 'telnet', 'mud.example', 23, 'live', 0, 0, 1)",
        "INSERT INTO daily_uptime (app_id, day, checks_total, checks_ok) VALUES (2, '2023-01-01', 288, 280)",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    for (t, p) in [(d0 - 900, 4), (d0 - 300, 10), (d0 + 60, 7)] {
        sqlx::query("INSERT INTO player_samples (app_id, sampled_at, players) VALUES (2, ?, ?)")
            .bind(t)
            .bind(p)
            .execute(&pool)
            .await
            .unwrap();
    }
    db::migrate_with_backup(&pool, &path, 1_800_000_000)
        .await
        .unwrap()
        .expect("a backup before migrating");
    db::ensure_migrated(&pool).await.unwrap();
    let rows: Vec<(String, i64, i64, i64, i64)> = sqlx::query_as(
        "SELECT day, samples, players_sum, players_min, players_max FROM players_daily ORDER BY day",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        rows,
        [
            ("2024-10-03".to_string(), 2, 14, 4, 10),
            ("2024-10-04".to_string(), 1, 7, 7, 7)
        ]
    );
    // A daily_uptime row older than the old 400-day limit survives retention now.
    ttyd::db::probe::retention(&pool, 1_800_000_000)
        .await
        .unwrap();
    assert_eq!(n(&pool, "SELECT COUNT(*) FROM daily_uptime").await, 1);
}

#[tokio::test]
async fn a_new_database_needs_no_backup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ttyd.sqlite");
    let pool = db::open(&path, OpenMode::Create).await.unwrap();
    assert_eq!(
        db::migrate_with_backup(&pool, &path, 0).await.unwrap(),
        None
    );
    db::ensure_migrated(&pool).await.unwrap();
    assert!(!dir.path().join("backups").exists());
}

#[tokio::test]
async fn no_migration_without_a_backup() {
    // If the snapshot can't be written, nothing is migrated (startup aborts).
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ttyd.sqlite");
    let pool = db_at_version_7(&path).await;
    std::fs::write(
        dir.path().join("backups"),
        b"a file where the directory should be",
    )
    .unwrap();
    let err = db::migrate_with_backup(&pool, &path, 0).await.unwrap_err();
    assert!(
        format!("{err:#}").contains("backing up the database before migrating; not migrating"),
        "{err:#}"
    );
    assert!(
        db::ensure_migrated(&pool).await.is_err(),
        "0008 still pending"
    );
}

#[tokio::test]
async fn old_pre_migrate_snapshots_are_pruned_after_30_days() {
    // The /privacy promise: no backup outlives 30 days, pre-migration snapshots included.
    let dir = tempfile::tempdir().unwrap();
    let backups = dir.path().join("backups");
    std::fs::create_dir_all(&backups).unwrap();
    let now = 1_800_000_000;
    let old = ttyd::backup::pre_migrate_path(&dir.path().join("x.sqlite"), 8, now - 31 * 86400);
    let recent = ttyd::backup::pre_migrate_path(&dir.path().join("x.sqlite"), 8, now - 29 * 86400);
    std::fs::write(&old, b"x").unwrap();
    std::fs::write(&recent, b"x").unwrap();
    let pruned = ttyd::backup::prune_pre_migrate(&backups, now).unwrap();
    assert_eq!(pruned, std::slice::from_ref(&old));
    assert!(!old.exists() && recent.exists());
}
