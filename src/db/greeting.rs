//! Greeting versions (0.3.0, D47): every distinct first screen an app has shown. Fed by each
//! successful capture (`db::preview::record_capture`); failed, empty and truncated captures
//! never get here.
//!
//! * A version is a fingerprint (`Preview::fingerprint`: numbers don't count) with the most
//!   recent content for it (the screen as ANSI, zstd-compressed), first and last seen, and
//!   how often it was seen.
//! * A capture matching a stored fingerprint updates it; a new one is stored, up to
//!   [`MAX_VERSIONS`] per app. Past the cap, matches still update but nothing new is stored.
//! * Not listed on the site. A dormant listing (down for good) shows its most recently seen
//!   version ([`last_seen`]).
//! * Kept forever; deleted with the listing (cascade) or when the owner opts out of
//!   capture ([`delete_all`]). An admin hide only hides it from the site.

use sqlx::{SqliteConnection, SqlitePool};

use crate::preview::Preview;

/// Most versions kept per app.
pub const MAX_VERSIONS: i64 = 50;
/// zstd level for the stored content (small screens: the level barely matters for speed).
const ZSTD_LEVEL: i32 = 19;

pub fn compress(p: &Preview) -> Vec<u8> {
    zstd::bulk::compress(p.to_ansi().as_bytes(), ZSTD_LEVEL).unwrap_or_default()
}

/// The screen stored for a version, parsed again (through the same sanitizing parser as a
/// capture). `None` if it can't be read.
pub fn decompress(content: &[u8]) -> Option<Preview> {
    let raw = zstd::bulk::decompress(content, crate::preview::MAX_INPUT).ok()?;
    Preview::from_bytes(&raw)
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
    let seen = sqlx::query(
        "UPDATE greeting_versions SET last_seen = ?, times_seen = times_seen + 1, content = ?
         WHERE app_id = ? AND fingerprint = ?",
    )
    .bind(now)
    .bind(&content)
    .bind(app_id)
    .bind(&fp)
    .execute(&mut *conn)
    .await?;
    if seen.rows_affected() > 0 {
        return Ok(());
    }
    // New: stored unless the app is at the cap.
    sqlx::query(
        "INSERT INTO greeting_versions (app_id, fingerprint, content, first_seen, last_seen, times_seen)
         SELECT ?1, ?2, ?3, ?4, ?4, 1
         WHERE (SELECT COUNT(*) FROM greeting_versions WHERE app_id = ?1) < ?5",
    )
    .bind(app_id)
    .bind(&fp)
    .bind(&content)
    .bind(now)
    .bind(MAX_VERSIONS)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The owner opted out of capture: every stored version goes.
pub async fn delete_all(conn: &mut SqliteConnection, app_id: i64) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM greeting_versions WHERE app_id = ?")
        .bind(app_id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// The most recently seen stored greeting and when it was last seen, for a dormant
/// listing's page. `None` when there is none, the owner opted out or an admin hid it.
pub async fn last_seen(pool: &SqlitePool, app_id: i64) -> sqlx::Result<Option<(Preview, i64)>> {
    let row: Option<(Vec<u8>, i64)> = sqlx::query_as(
        "SELECT v.content, v.last_seen FROM greeting_versions v JOIN apps a ON a.id = v.app_id
         WHERE v.app_id = ? AND a.preview_hidden = 0 AND a.capture_opt_out = 0
         ORDER BY v.last_seen DESC, v.id DESC LIMIT 1",
    )
    .bind(app_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(|(c, at)| decompress(&c).map(|p| (p, at))))
}

#[cfg(test)]
mod tests {
    use super::*;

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
