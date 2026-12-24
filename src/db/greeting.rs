//! Greeting history (0.3.0): every distinct first screen an app has shown, and when it
//! changed. Fed by each successful capture (`db::preview::record_capture`); failed, empty
//! and truncated captures never get here.
//!
//! * A version is a fingerprint (`Preview::fingerprint`: digit runs don't count) with the
//!   most recent content for it (the screen as ANSI, zstd-compressed), first and last seen,
//!   and how often it was seen.
//! * A new fingerprint becomes a version, and a row in `greeting_changes`, only when two
//!   consecutive successful captures show it (debounce): one odd capture changes nothing.
//! * Rotating banners: when more than 5 of the last 10 captures differ from the one before,
//!   the app counts as rotating: each distinct variant is stored at once (up to
//!   [`MAX_VERSIONS`] per app) and no changes are logged, until at most 2 of the last 10
//!   differ again.
//! * Kept forever; deleted with the listing (cascade) or when the owner opts out of
//!   capture ([`delete_all`]). An admin hide only hides it from the site.

use sqlx::{SqliteConnection, SqlitePool};

use crate::preview::Preview;

/// Most versions kept per app.
pub const MAX_VERSIONS: i64 = 50;
/// How many recent captures the rotation rule looks at.
const RECENT: usize = 10;
/// More changes than this in the last [`RECENT`] captures: rotating.
const ROTATING_ABOVE: usize = 5;
/// At most this many: stable again.
const STABLE_AT_MOST: usize = 2;
/// zstd level for the stored content (small screens: the level barely matters for speed).
const ZSTD_LEVEL: i32 = 19;

#[derive(Debug, Default)]
struct State {
    current: Option<i64>,
    pending_fp: Option<Vec<u8>>,
    pending_content: Option<Vec<u8>>,
    pending_at: Option<i64>,
    recent: Vec<String>,
    rotating: bool,
}

fn short(fp: &[u8]) -> String {
    fp.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// How many of the captures in `recent` differ from the one before them.
pub fn changes(recent: &[String]) -> usize {
    recent.windows(2).filter(|w| w[0] != w[1]).count()
}

/// The rotation rule, with its hysteresis.
pub fn is_rotating(was: bool, recent: &[String]) -> bool {
    let c = changes(recent);
    if was {
        c > STABLE_AT_MOST
    } else {
        c > ROTATING_ABOVE
    }
}

pub fn compress(p: &Preview) -> Vec<u8> {
    zstd::bulk::compress(p.to_ansi().as_bytes(), ZSTD_LEVEL).unwrap_or_default()
}

/// The screen stored for a version, parsed again (through the same sanitizing parser as a
/// capture). `None` if it can't be read.
pub fn decompress(content: &[u8]) -> Option<Preview> {
    let raw = zstd::bulk::decompress(content, crate::preview::MAX_INPUT).ok()?;
    Preview::from_bytes(&raw)
}

async fn load(conn: &mut SqliteConnection, app_id: i64) -> sqlx::Result<State> {
    type Row = (
        Option<i64>,
        Option<Vec<u8>>,
        Option<Vec<u8>>,
        Option<i64>,
        String,
        bool,
    );
    let row: Option<Row> = sqlx::query_as(
        "SELECT current_version, pending_fp, pending_content, pending_at, recent, rotating
         FROM greeting_state WHERE app_id = ?",
    )
    .bind(app_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(match row {
        None => State::default(),
        Some((current, pending_fp, pending_content, pending_at, recent, rotating)) => State {
            current,
            pending_fp,
            pending_content,
            pending_at,
            recent: recent
                .split(',')
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect(),
            rotating,
        },
    })
}

async fn save(conn: &mut SqliteConnection, app_id: i64, s: &State) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO greeting_state (app_id, current_version, pending_fp, pending_content, pending_at, recent, rotating)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(app_id) DO UPDATE SET current_version = excluded.current_version,
           pending_fp = excluded.pending_fp, pending_content = excluded.pending_content,
           pending_at = excluded.pending_at, recent = excluded.recent, rotating = excluded.rotating",
    )
    .bind(app_id)
    .bind(s.current)
    .bind(&s.pending_fp)
    .bind(&s.pending_content)
    .bind(s.pending_at)
    .bind(s.recent.join(","))
    .bind(s.rotating)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Seen again: last seen now, one more sighting, the newest content.
async fn touch(
    conn: &mut SqliteConnection,
    id: i64,
    now: i64,
    content: &[u8],
    times: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE greeting_versions SET last_seen = ?, times_seen = times_seen + ?, content = ? WHERE id = ?",
    )
    .bind(now)
    .bind(times)
    .bind(content)
    .bind(id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// A new version, unless the app already has [`MAX_VERSIONS`].
async fn insert(
    conn: &mut SqliteConnection,
    app_id: i64,
    fp: &[u8],
    content: &[u8],
    first_seen: i64,
    now: i64,
    times: i64,
) -> sqlx::Result<Option<i64>> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM greeting_versions WHERE app_id = ?")
        .bind(app_id)
        .fetch_one(&mut *conn)
        .await?;
    if n >= MAX_VERSIONS {
        return Ok(None);
    }
    let id = sqlx::query_scalar(
        "INSERT INTO greeting_versions (app_id, fingerprint, content, first_seen, last_seen, times_seen)
         VALUES (?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(app_id)
    .bind(fp)
    .bind(content)
    .bind(first_seen)
    .bind(now)
    .bind(times)
    .fetch_one(&mut *conn)
    .await?;
    Ok(Some(id))
}

/// Records one successful capture of `p` at `now` (inside the caller's transaction).
pub async fn record(
    conn: &mut SqliteConnection,
    app_id: i64,
    now: i64,
    p: &Preview,
) -> sqlx::Result<()> {
    let fp = p.fingerprint().to_vec();
    let content = compress(p);
    let mut s = load(conn, app_id).await?;
    s.recent.push(short(&fp));
    let excess = s.recent.len().saturating_sub(RECENT);
    s.recent.drain(..excess);
    s.rotating = is_rotating(s.rotating, &s.recent);

    let known: Option<i64> =
        sqlx::query_scalar("SELECT id FROM greeting_versions WHERE app_id = ? AND fingerprint = ?")
            .bind(app_id)
            .bind(&fp)
            .fetch_optional(&mut *conn)
            .await?;
    let current_fp: Option<Vec<u8>> = match s.current {
        Some(id) => {
            sqlx::query_scalar("SELECT fingerprint FROM greeting_versions WHERE id = ?")
                .bind(id)
                .fetch_optional(&mut *conn)
                .await?
        }
        None => None,
    };

    if current_fp.as_deref() == Some(fp.as_slice()) {
        // The same greeting again (digits aside): just seen again.
        touch(conn, s.current.unwrap_or_default(), now, &content, 1).await?;
        clear_pending(&mut s);
    } else if s.rotating {
        // Rotating banner: keep each variant (capped), log no changes.
        let id = match known {
            Some(id) => {
                touch(conn, id, now, &content, 1).await?;
                Some(id)
            }
            None => insert(conn, app_id, &fp, &content, now, now, 1).await?,
        };
        if id.is_some() {
            s.current = id;
        }
        clear_pending(&mut s);
    } else if s.pending_fp.as_deref() == Some(fp.as_slice()) {
        // Confirmed by a second capture in a row: a change.
        let since = s.pending_at.unwrap_or(now);
        let id = match known {
            Some(id) => {
                touch(conn, id, now, &content, 2).await?;
                Some(id)
            }
            None => insert(conn, app_id, &fp, &content, since, now, 2).await?,
        };
        if let Some(id) = id {
            sqlx::query("INSERT INTO greeting_changes (app_id, at, version_id) VALUES (?, ?, ?)")
                .bind(app_id)
                .bind(since)
                .bind(id)
                .execute(&mut *conn)
                .await?;
            s.current = Some(id);
        }
        clear_pending(&mut s);
    } else {
        // Something new (or back to an old version): wait for the next capture.
        s.pending_fp = Some(fp);
        s.pending_content = Some(content);
        s.pending_at = Some(now);
    }
    save(conn, app_id, &s).await
}

fn clear_pending(s: &mut State) {
    s.pending_fp = None;
    s.pending_content = None;
    s.pending_at = None;
}

/// The owner opted out of capture: the whole history goes.
pub async fn delete_all(conn: &mut SqliteConnection, app_id: i64) -> sqlx::Result<()> {
    for sql in [
        "DELETE FROM greeting_state WHERE app_id = ?",
        "DELETE FROM greeting_changes WHERE app_id = ?",
        "DELETE FROM greeting_versions WHERE app_id = ?",
    ] {
        sqlx::query(sql).bind(app_id).execute(&mut *conn).await?;
    }
    Ok(())
}

/// One version, as the history list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub id: i64,
    pub first_seen: i64,
    pub last_seen: i64,
    pub times_seen: i64,
}

/// An app's greeting history for the site, newest first; empty when the owner opted out
/// or an admin hid it.
pub async fn versions(pool: &SqlitePool, app_id: i64) -> sqlx::Result<Vec<Version>> {
    let rows: Vec<(i64, i64, i64, i64)> = sqlx::query_as(
        "SELECT v.id, v.first_seen, v.last_seen, v.times_seen FROM greeting_versions v
         JOIN apps a ON a.id = v.app_id
         WHERE v.app_id = ? AND a.preview_hidden = 0 AND a.capture_opt_out = 0
         ORDER BY v.first_seen DESC, v.id DESC",
    )
    .bind(app_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, first_seen, last_seen, times_seen)| Version {
            id,
            first_seen,
            last_seen,
            times_seen,
        })
        .collect())
}

/// One version's screen, if it belongs to the app and may be shown.
pub async fn screen(pool: &SqlitePool, app_id: i64, id: i64) -> sqlx::Result<Option<Preview>> {
    let content: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT v.content FROM greeting_versions v JOIN apps a ON a.id = v.app_id
         WHERE v.id = ? AND v.app_id = ? AND a.preview_hidden = 0 AND a.capture_opt_out = 0",
    )
    .bind(id)
    .bind(app_id)
    .fetch_optional(pool)
    .await?;
    Ok(content.as_deref().and_then(decompress))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_rule_with_hysteresis() {
        let r = |s: &str| s.chars().map(|c| c.to_string()).collect::<Vec<_>>();
        assert_eq!(changes(&r("aaaaaaaaaa")), 0);
        assert_eq!(changes(&r("ababababab")), 9);
        assert!(
            !is_rotating(false, &r("aaaaabbbbb")),
            "one change is stable"
        );
        assert!(
            !is_rotating(false, &r("aabbaabbaa")),
            "4 changes: not more than half"
        );
        assert!(is_rotating(false, &r("abababaaaa")), "6 changes");
        assert!(
            is_rotating(true, &r("aaaaaaabab")),
            "3 changes: still rotating"
        );
        assert!(
            !is_rotating(true, &r("aaaaaaaabb")),
            "1 change: stable again"
        );
    }

    #[test]
    fn stored_content_round_trips_and_is_small() {
        let p = Preview::from_text(
            "\x1b[1;36m  WELCOME\x1b[0m to \x1b[38;5;208mOrbit\x1b[48;5;17m 42 \x1b[0m\r\n\r\nPlayers: 1,284",
        )
        .unwrap();
        let c = compress(&p);
        assert!(!c.is_empty() && c.len() < 200, "{} bytes", c.len());
        assert_eq!(decompress(&c), Some(p));
        assert!(decompress(b"not zstd").is_none());
    }
}
