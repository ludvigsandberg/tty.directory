//! `ttyd backup <dir> [--keep N]` (SPEC §19, M9): the nightly second backup layer next to
//! Litestream's continuous replication.
//!
//! 1. `VACUUM INTO` a temporary file in `dir`: a consistent copy, safe while the server runs
//!    (SQLite takes a read transaction; WAL writers aren't blocked).
//! 2. Open the copy read-only and run `PRAGMA integrity_check`; refuse to keep a bad copy.
//! 3. Rename it to `ttyd-YYYYMMDDTHHMMSSZ.sqlite` (names sort by time).
//! 4. Delete all but the newest `keep` copies (default 14; the privacy page promises that no
//!    backup outlives 30 days, so keep × 1 day must stay ≤ 30).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use sqlx::SqlitePool;

use crate::db::{self, OpenMode};

pub const DEFAULT_KEEP: usize = 14;
const PREFIX: &str = "ttyd-";
const SUFFIX: &str = ".sqlite";

#[derive(Debug)]
pub struct Outcome {
    pub path: PathBuf,
    pub bytes: u64,
    pub apps: i64,
    pub pruned: Vec<PathBuf>,
}

fn stamp(unix: i64) -> String {
    // 2026-12-06T03:15:00Z → 20261206T031500Z
    crate::domain::text::rfc3339(unix).replace(['-', ':'], "")
}

/// The marker the nightly job (`deploy/systemd/ttyd-backup.service`) touches as its last
/// step, after the snapshot, the off-site copy and a Litestream restore all checked out:
/// `<db dir>/backups/verified`. Its age is what `/healthz` reports (`TTYD_BACKUP_MAX_AGE_HOURS`).
pub const VERIFIED_MARKER: &str = "verified";

pub fn verified_marker(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("backups")
        .join(VERIFIED_MARKER)
}

/// How long ago (seconds) the backups were last verified (`marker`'s age); `None`: never.
pub fn verified_age(marker: &Path, now: std::time::SystemTime) -> Option<u64> {
    let at = std::fs::metadata(marker).ok()?.modified().ok()?;
    Some(now.duration_since(at).map(|d| d.as_secs()).unwrap_or(0))
}

/// `ttyd check --max-age`: the newest liveness check in a database (e.g. a restored copy) is
/// at most `max_age` seconds older than `now`, so the copy isn't stale.
pub async fn fresh_check(path: &Path, max_age: i64, now: i64) -> Result<i64> {
    let pool = db::open(path, OpenMode::ReadOnly).await?;
    let newest: Option<i64> = sqlx::query_scalar("SELECT MAX(checked_at) FROM checks")
        .fetch_one(&pool)
        .await?;
    pool.close().await;
    match newest {
        Some(t) if now - t <= max_age => Ok(now - t),
        Some(t) => bail!(
            "{} is stale: its newest check is {} s old (allowed {max_age} s)",
            path.display(),
            now - t
        ),
        None => bail!("{} has no checks at all", path.display()),
    }
}

/// Runs `PRAGMA integrity_check` on a database file (read-only). `Ok(())` only for "ok".
pub async fn integrity_check(path: &Path) -> Result<()> {
    let pool = db::open(path, OpenMode::ReadOnly).await?;
    let rows: Vec<String> = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_all(&pool)
        .await?;
    pool.close().await;
    if rows.len() == 1 && rows[0] == "ok" {
        Ok(())
    } else {
        bail!(
            "integrity check failed for {}: {}",
            path.display(),
            rows.join("; ")
        )
    }
}

/// Backup copies in `dir`, oldest first.
pub fn copies(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(PREFIX) && n.ends_with(SUFFIX))
        })
        .collect();
    v.sort();
    Ok(v)
}

/// Pre-migration snapshots (`pre-migrate-<version>-<stamp>.sqlite`, M9.6).
pub const PRE_MIGRATE_PREFIX: &str = "pre-migrate-";
/// The longest any backup copy is kept (the `/privacy` promise).
pub const MAX_AGE_SECS: i64 = 30 * 86400;

/// A consistent, integrity-checked copy of the database at `path`: `VACUUM INTO` a
/// temporary file next to it, `PRAGMA integrity_check`, then rename. Nothing is left
/// behind on failure. Returns the number of apps in the copy.
pub async fn snapshot(pool: &SqlitePool, path: &Path) -> Result<i64> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("backup");
    let partial = dir.join(format!(".{name}.partial"));
    let _ = std::fs::remove_file(&partial);
    sqlx::query("VACUUM INTO ?")
        .bind(partial.to_string_lossy().to_string())
        .execute(pool)
        .await
        .with_context(|| format!("writing {}", partial.display()))?;
    if let Err(e) = integrity_check(&partial).await {
        let _ = std::fs::remove_file(&partial);
        return Err(e);
    }
    let apps: i64 = {
        let p = db::open(&partial, OpenMode::ReadOnly).await?;
        let n = sqlx::query_scalar("SELECT COUNT(*) FROM apps")
            .fetch_one(&p)
            .await?;
        p.close().await;
        n
    };
    std::fs::rename(&partial, path).with_context(|| format!("renaming to {}", path.display()))?;
    Ok(apps)
}

/// The pre-migration snapshot path for `db_path` before applying up to `version`.
pub fn pre_migrate_path(db_path: &Path, version: i64, now: i64) -> PathBuf {
    let dir = db_path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .join("backups");
    dir.join(format!(
        "{PRE_MIGRATE_PREFIX}{version}-{}{SUFFIX}",
        stamp(now)
    ))
}

/// Deletes pre-migration snapshots in `dir` older than [`MAX_AGE_SECS`] (judged by the
/// time in their name), so they don't outlive the `/privacy` promise.
pub fn prune_pre_migrate(dir: &Path, now: i64) -> Result<Vec<PathBuf>> {
    let cutoff = stamp(now - MAX_AGE_SECS);
    let mut pruned = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(pruned);
    };
    for e in entries.filter_map(|e| e.ok()) {
        let p = e.path();
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(rest) = name
            .strip_prefix(PRE_MIGRATE_PREFIX)
            .and_then(|r| r.strip_suffix(SUFFIX))
        else {
            continue;
        };
        // rest = "<version>-<stamp>"
        if let Some((_, when)) = rest.split_once('-')
            && when < cutoff.as_str()
        {
            std::fs::remove_file(&p).with_context(|| format!("deleting {}", p.display()))?;
            pruned.push(p);
        }
    }
    Ok(pruned)
}

pub async fn run(pool: &SqlitePool, dir: &Path, keep: usize, now: i64) -> Result<Outcome> {
    if keep == 0 {
        bail!("--keep must be at least 1");
    }
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = dir.join(format!("{PREFIX}{}{SUFFIX}", stamp(now)));
    let apps = snapshot(pool, &path).await?;
    let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let mut pruned = prune_pre_migrate(dir, now)?;
    let all = copies(dir)?;
    if all.len() > keep {
        for old in &all[..all.len() - keep] {
            std::fs::remove_file(old).with_context(|| format!("deleting {}", old.display()))?;
            pruned.push(old.clone());
        }
    }
    Ok(Outcome {
        path,
        bytes,
        apps,
        pruned,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn source(dir: &Path) -> SqlitePool {
        // write-lint: the only caller passes its tempdir.
        let pool = db::open(&dir.join("live.sqlite"), OpenMode::Create)
            .await
            .unwrap();
        db::migrate(&pool).await.unwrap();
        for i in 0..3 {
            sqlx::query(
                "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, multi_user, created_at, updated_at)
                 VALUES (?, 'A', 'mud', 'open', 'telnet', ?, 23, 'live', 1, 0, 0)",
            )
            .bind(format!("a{i}"))
            .bind(format!("h{i}.example"))
            .execute(&pool)
            .await
            .unwrap();
        }
        pool
    }

    #[tokio::test]
    async fn check_max_age_catches_a_stale_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = source(tmp.path()).await;
        let path = tmp.path().join("live.sqlite");
        let t = 1_800_000_000;
        assert!(
            fresh_check(&path, 3600, t).await.is_err(),
            "no checks at all"
        );
        sqlx::query("INSERT INTO checks (app_id, checked_at, ok) VALUES (1, ?, 1)")
            .bind(t - 600)
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
        assert_eq!(fresh_check(&path, 3600, t).await.unwrap(), 600);
        let err = fresh_check(&path, 3600, t + 7200)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("stale"), "{err}");
        // The healthz marker sits next to the nightly snapshots.
        assert_eq!(
            verified_marker(Path::new("/var/lib/ttyd/ttyd.sqlite")),
            Path::new("/var/lib/ttyd/backups/verified")
        );
        assert_eq!(
            verified_age(
                &tmp.path().join(VERIFIED_MARKER),
                std::time::SystemTime::now()
            ),
            None
        );
    }

    #[tokio::test]
    async fn backup_is_a_checked_copy_and_old_ones_are_pruned() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = source(tmp.path()).await;
        let out_dir = tmp.path().join("backups");
        let t0 = 1_800_000_000;
        for day in 0..16 {
            run(&pool, &out_dir, DEFAULT_KEEP, t0 + day * 86400)
                .await
                .unwrap();
        }
        let left = copies(&out_dir).unwrap();
        assert_eq!(left.len(), DEFAULT_KEEP, "keeps exactly 14");
        // The oldest two are gone; names sort by time.
        let first = left[0].file_name().unwrap().to_str().unwrap().to_string();
        assert_eq!(first, format!("ttyd-{}.sqlite", stamp(t0 + 2 * 86400)));
        // No partial files left behind.
        assert!(std::fs::read_dir(&out_dir).unwrap().all(|e| {
            !e.unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".partial")
        }));
        let last = run(&pool, &out_dir, DEFAULT_KEEP, t0 + 20 * 86400)
            .await
            .unwrap();
        assert_eq!(last.apps, 3);
        integrity_check(&last.path).await.unwrap();
    }

    #[tokio::test]
    async fn a_corrupt_file_fails_the_check() {
        let tmp = tempfile::tempdir().unwrap();
        let bad = tmp.path().join("bad.sqlite");
        let mut bytes = b"SQLite format 3\0".to_vec();
        bytes.extend(vec![0xAB; 8192]);
        std::fs::write(&bad, bytes).unwrap();
        assert!(integrity_check(&bad).await.is_err());
    }
}
