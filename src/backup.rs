//! `ttyd backup <dir> [--keep N]` (SPEC §19, M9, D44): the nightly second backup layer next
//! to Litestream's continuous replication.
//!
//! 1. `VACUUM INTO` a temporary file in `dir`: a consistent copy, safe while the server runs
//!    (SQLite takes a read transaction; WAL writers aren't blocked).
//! 2. Open the copy read-only and run `PRAGMA integrity_check`; refuse to keep a bad copy.
//! 3. Compress it with zstd, unpack the result once to check it matches byte for byte, and
//!    only then delete the uncompressed copy. The result is
//!    `ttyd-YYYYMMDDTHHMMSSZ.sqlite.zst` (names sort by time).
//! 4. Delete all but the newest `keep` copies, compressed or not (default 3; the privacy
//!    page promises that no backup outlives 30 days, so keep × 1 day must stay ≤ 30).
//!
//! `ttyd check` and `ttyd restore` take either kind. They recognise zstd by its magic
//! number, not the file name.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use sqlx::SqlitePool;

use crate::db::{self, OpenMode};

pub const DEFAULT_KEEP: usize = 3;
const PREFIX: &str = "ttyd-";
const SUFFIX: &str = ".sqlite";
/// Compressed nightly copies (D44).
const ZST: &str = ".sqlite.zst";
/// zstd's default level: a 2.7× smaller copy of this database in seconds. Higher levels
/// save about a third more but take minutes on a small server.
pub const ZSTD_LEVEL: i32 = 3;
/// The first four bytes of every zstd frame.
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];

#[derive(Debug)]
pub struct Outcome {
    pub path: PathBuf,
    /// Size of the compressed copy.
    pub bytes: u64,
    /// Size of the database it holds.
    pub raw_bytes: u64,
    pub apps: i64,
    pub pruned: Vec<PathBuf>,
}

/// Whether `path` is zstd-compressed (by its first bytes).
pub fn is_zstd(path: &Path) -> Result<bool> {
    let mut f = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut magic = [0u8; 4];
    let n = f.read(&mut magic)?;
    Ok(n == 4 && magic == ZSTD_MAGIC)
}

/// SHA-256 of everything `r` yields.
fn digest(mut r: impl Read) -> Result<[u8; 32]> {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().into())
}

/// Compresses `src` into `dest` (created; must not exist), then unpacks `dest` once and
/// compares it with `src`. `dest` is removed if anything fails.
fn compress_checked(src: &Path, dest: &Path) -> Result<()> {
    let result = (|| -> Result<()> {
        let input = std::fs::File::open(src)?;
        let out = std::fs::File::options()
            .write(true)
            .create_new(true)
            .open(dest)
            .with_context(|| format!("creating {}", dest.display()))?;
        let mut enc = zstd::stream::Encoder::new(std::io::BufWriter::new(out), ZSTD_LEVEL)?;
        enc.include_checksum(true)?;
        std::io::copy(&mut std::io::BufReader::new(input), &mut enc)?;
        let mut w = enc.finish()?;
        w.flush()?;
        w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        let want = digest(std::fs::File::open(src)?)?;
        let got = digest(zstd::stream::Decoder::new(std::fs::File::open(dest)?)?)?;
        if want != got {
            bail!("the compressed copy doesn't unpack to the same bytes");
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(dest);
    }
    result.with_context(|| format!("compressing to {}", dest.display()))
}

/// Writes the database inside `src` (zstd or plain) to `dest` (created; must not exist).
fn unpack(src: &Path, dest: &Path) -> Result<()> {
    let out = std::fs::File::options()
        .write(true)
        .create_new(true)
        .open(dest)
        .with_context(|| format!("creating {}", dest.display()))?;
    let mut w = std::io::BufWriter::new(out);
    let input = std::fs::File::open(src).with_context(|| format!("opening {}", src.display()))?;
    let result = if is_zstd(src)? {
        zstd::stream::copy_decode(input, &mut w)
            .with_context(|| format!("unpacking {} (damaged?)", src.display()))
    } else {
        std::io::copy(&mut std::io::BufReader::new(input), &mut w)
            .map(|_| ())
            .with_context(|| format!("copying {}", src.display()))
    };
    let result = result.and_then(|_| {
        w.flush()?;
        w.into_inner()
            .map_err(|e| e.into_error())?
            .sync_all()
            .map_err(Into::into)
    });
    if result.is_err() {
        let _ = std::fs::remove_file(dest);
    }
    result
}

/// `ttyd check <file>`: `PRAGMA integrity_check` on a database file or a compressed backup.
/// A compressed one is unpacked to a temporary file next to it (`.<name>.check`), which is
/// deleted afterwards whatever the result.
pub async fn check_file(path: &Path) -> Result<()> {
    if !is_zstd(path)? {
        return integrity_check(path).await;
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("backup");
    let tmp = path.with_file_name(format!(".{name}.check"));
    let _ = std::fs::remove_file(&tmp);
    let result = match unpack(path, &tmp) {
        Ok(()) => integrity_check(&tmp).await,
        Err(e) => Err(e),
    };
    let _ = std::fs::remove_file(&tmp);
    result
}

/// `ttyd restore <backup> <dest>`: unpacks (or copies) a backup to `dest`, which must not
/// exist, and checks it. Written to `<dest>.partial` first and renamed only when the check
/// passes, so `dest` is never a half-written or damaged database. Returns the app count.
pub async fn restore(src: &Path, dest: &Path) -> Result<i64> {
    if dest.exists() {
        bail!(
            "{} already exists; restore into a new path, then move it into place (README \"Restore\")",
            dest.display()
        );
    }
    let name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("restore");
    let partial = dest.with_file_name(format!("{name}.partial"));
    let _ = std::fs::remove_file(&partial);
    let result = async {
        unpack(src, &partial)?;
        integrity_check(&partial).await?;
        let p = db::open(&partial, OpenMode::ReadOnly).await?;
        let apps: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM apps")
            .fetch_one(&p)
            .await?;
        p.close().await;
        std::fs::rename(&partial, dest)
            .with_context(|| format!("renaming to {}", dest.display()))?;
        Ok(apps)
    }
    .await;
    if result.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    result
}

fn stamp(unix: i64) -> String {
    // 2026-12-06T03:15:00Z → 20261206T031500Z
    crate::domain::text::rfc3339(unix).replace(['-', ':'], "")
}

/// Runs `PRAGMA integrity_check` on a database file (read-only). `Ok(())` only for "ok".
pub async fn integrity_check(path: &Path) -> Result<()> {
    let pool = db::open(path, OpenMode::ReadOnly).await?;
    let rows = sqlx::query_scalar::<_, String>("PRAGMA integrity_check")
        .fetch_all(&pool)
        .await;
    // Closed on every path: an open handle would keep a damaged file from being deleted
    // (Windows) and leak a connection.
    pool.close().await;
    let rows = rows.with_context(|| format!("checking {}", path.display()))?;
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

/// Nightly copies in `dir`, compressed (`.sqlite.zst`) and older uncompressed ones
/// (`.sqlite`) alike, oldest first (the names sort by time).
pub fn copies(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(PREFIX) && (n.ends_with(SUFFIX) || n.ends_with(ZST)))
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
    let name = format!("{PREFIX}{}", stamp(now));
    // Hidden working names: `copies` never lists them, so a failed run can't count as a copy.
    let plain = dir.join(format!(".{name}{SUFFIX}"));
    let packing = dir.join(format!(".{name}{ZST}.partial"));
    let path = dir.join(format!("{name}{ZST}"));
    for p in [&plain, &packing] {
        let _ = std::fs::remove_file(p);
    }
    let apps = snapshot(pool, &plain).await?;
    let raw_bytes = std::fs::metadata(&plain).map(|m| m.len()).unwrap_or(0);
    let packed = compress_checked(&plain, &packing)
        .and_then(|()| std::fs::rename(&packing, &path).context("renaming the compressed copy"));
    let _ = std::fs::remove_file(&plain);
    packed?;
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
        raw_bytes,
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

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[tokio::test]
    async fn backup_is_a_checked_compressed_copy_and_old_ones_are_pruned() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = source(tmp.path()).await;
        let out_dir = tmp.path().join("backups");
        let t0 = 1_800_000_000;
        for day in 0..5 {
            run(&pool, &out_dir, DEFAULT_KEEP, t0 + day * 86400)
                .await
                .unwrap();
        }
        assert_eq!(DEFAULT_KEEP, 3);
        // Exactly 3 compressed copies, the oldest two gone; nothing else left behind (no
        // uncompressed copy, no working files).
        assert_eq!(
            names(&out_dir),
            (2..5)
                .map(|d| format!("ttyd-{}.sqlite.zst", stamp(t0 + d * 86400)))
                .collect::<Vec<_>>()
        );
        let last = run(&pool, &out_dir, DEFAULT_KEEP, t0 + 20 * 86400)
            .await
            .unwrap();
        assert_eq!(last.apps, 3);
        assert!(is_zstd(&last.path).unwrap());
        assert!(last.bytes > 0 && last.bytes < last.raw_bytes, "{last:?}");
        check_file(&last.path).await.unwrap();
        assert_eq!(names(&out_dir).len(), 3, "check leaves no temporary file");

        // Restore: unpacks, checks, refuses to overwrite.
        let restored = tmp.path().join("restored.sqlite");
        assert_eq!(restore(&last.path, &restored).await.unwrap(), 3);
        integrity_check(&restored).await.unwrap();
        let err = restore(&last.path, &restored).await.unwrap_err();
        assert!(format!("{err:#}").contains("already exists"), "{err:#}");
        // A plain (uncompressed) backup restores too.
        let plain = tmp.path().join("plain.sqlite");
        snapshot(&pool, &plain).await.unwrap();
        let restored_plain = tmp.path().join("restored-plain.sqlite");
        assert_eq!(restore(&plain, &restored_plain).await.unwrap(), 3);
        check_file(&plain).await.unwrap();
    }

    #[tokio::test]
    async fn uncompressed_copies_from_before_are_pruned_with_the_new_ones() {
        // Upgrading from 14 uncompressed nightly copies: the first compressed run keeps the
        // newest 3 of all of them.
        let tmp = tempfile::tempdir().unwrap();
        let pool = source(tmp.path()).await;
        let out_dir = tmp.path().join("backups");
        std::fs::create_dir_all(&out_dir).unwrap();
        let t0 = 1_800_000_000;
        for day in 0..14 {
            let old = out_dir.join(format!("ttyd-{}.sqlite", stamp(t0 + day * 86400)));
            std::fs::write(&old, b"old copy").unwrap();
        }
        let out = run(&pool, &out_dir, DEFAULT_KEEP, t0 + 14 * 86400)
            .await
            .unwrap();
        assert_eq!(out.pruned.len(), 12);
        assert_eq!(
            names(&out_dir),
            [
                format!("ttyd-{}.sqlite", stamp(t0 + 12 * 86400)),
                format!("ttyd-{}.sqlite", stamp(t0 + 13 * 86400)),
                format!("ttyd-{}.sqlite.zst", stamp(t0 + 14 * 86400)),
            ]
        );
    }

    #[tokio::test]
    async fn damaged_backups_fail_check_and_restore_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        // zstd magic, then garbage.
        let bad_zst = tmp.path().join("bad.sqlite.zst");
        let mut bytes = ZSTD_MAGIC.to_vec();
        bytes.extend(vec![0x5A; 4096]);
        std::fs::write(&bad_zst, bytes).unwrap();
        assert!(is_zstd(&bad_zst).unwrap());
        assert!(check_file(&bad_zst).await.is_err());
        let dest = tmp.path().join("out.sqlite");
        assert!(restore(&bad_zst, &dest).await.is_err());
        // A plain file that isn't a healthy database.
        let bad_plain = tmp.path().join("bad.sqlite");
        let mut bytes = b"SQLite format 3\0".to_vec();
        bytes.extend(vec![0xAB; 8192]);
        std::fs::write(&bad_plain, bytes).unwrap();
        assert!(!is_zstd(&bad_plain).unwrap());
        assert!(restore(&bad_plain, &dest).await.is_err());
        // Nothing half-written is left: no destination, no partial, no check file.
        assert_eq!(names(tmp.path()), ["bad.sqlite", "bad.sqlite.zst"]);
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
