//! Greeting previews (D46, 0.3.0): the latest captured first screen of each telnet or tcp
//! app, when a capture is due, the owner's opt-out and the admin's hide (both
//! audit-logged). Every successful capture is also stored as a greeting version
//! (`db::greeting`), which is what a dormant listing shows.

use sqlx::SqlitePool;

use super::apps::App;
use crate::preview::Preview;

/// How long between capture attempts.
pub const CAPTURE_EVERY_SECS: i64 = 86400;

/// The preview shown for an app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub preview: Preview,
    /// When it was captured, or for a dormant listing when it was last seen.
    pub updated_at: i64,
    /// A dormant listing's last stored greeting ("last seen <date>").
    pub dormant: bool,
}

/// What a capture attempt found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Capture {
    /// Connected and drew something: replaces the stored capture, and is stored as a
    /// greeting version.
    Screen(Preview),
    /// Connected, nothing visible: the stored capture goes (only the latest is kept). Not
    /// stored as a version.
    Empty,
    /// Couldn't connect or read, or the read hit the byte limit (truncated): nothing
    /// changes.
    Failed,
}

impl Capture {
    /// From what the probe read: `None` when no connection was made.
    pub fn from_read(bytes: Option<&[u8]>) -> Capture {
        match bytes {
            None => Capture::Failed,
            Some(b) if b.len() >= crate::probe::mssp::CAPTURE_MAX => Capture::Failed,
            Some(b) => match Preview::from_bytes(b) {
                Some(p) => Capture::Screen(p),
                None => Capture::Empty,
            },
        }
    }
}

/// The captured preview, unless the owner opted out or an admin hid it.
pub async fn shown(pool: &SqlitePool, app_id: i64) -> sqlx::Result<Option<Shown>> {
    let row: Option<(String, i64)> = sqlx::query_as(
        "SELECT p.body, p.updated_at FROM app_previews p JOIN apps a ON a.id = p.app_id
         WHERE p.app_id = ? AND a.preview_hidden = 0 AND a.capture_opt_out = 0",
    )
    .bind(app_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(|(body, updated_at)| {
        Preview::from_body(&body).map(|preview| Shown {
            preview,
            updated_at,
            dormant: false,
        })
    }))
}

/// What an app page or expanded row shows: for a dormant listing (down for good) the most
/// recently seen stored greeting, labelled with that date; otherwise the latest capture.
pub async fn for_page(
    pool: &SqlitePool,
    app_id: i64,
    dormant: bool,
) -> sqlx::Result<Option<Shown>> {
    if !dormant {
        return shown(pool, app_id).await;
    }
    Ok(super::greeting::last_seen(pool, app_id)
        .await?
        .map(|(preview, at)| Shown {
            preview,
            updated_at: at,
            dormant: true,
        }))
}

/// Every shown preview by slug, for the list's hover popup (one request per page, D46).
/// The caller keeps only public listings.
pub async fn all_shown(pool: &SqlitePool) -> sqlx::Result<Vec<(String, Shown)>> {
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT a.slug, p.body, p.updated_at FROM app_previews p JOIN apps a ON a.id = p.app_id
         WHERE a.preview_hidden = 0 AND a.capture_opt_out = 0",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(slug, body, updated_at)| {
            Preview::from_body(&body).map(|preview| {
                (
                    slug,
                    Shown {
                        preview,
                        updated_at,
                        dormant: false,
                    },
                )
            })
        })
        .collect())
}

/// A capture is due for a live app whose owner hasn't opted out and that wasn't tried in
/// the last day. An admin hide doesn't stop it (hide only hides; versions are still kept).
pub async fn capture_due(pool: &SqlitePool, app_id: i64, now: i64) -> sqlx::Result<bool> {
    let due: Option<bool> = sqlx::query_scalar(
        "SELECT state = 'live' AND capture_opt_out = 0
                AND (capture_tried_at IS NULL OR capture_tried_at <= ?)
         FROM apps WHERE id = ?",
    )
    .bind(now - CAPTURE_EVERY_SECS)
    .bind(app_id)
    .fetch_optional(pool)
    .await?;
    Ok(due.unwrap_or(false))
}

/// Records a capture attempt: the latest screen, and its greeting version. A capture that
/// finished after the owner opted out is dropped.
pub async fn record_capture(
    pool: &SqlitePool,
    app_id: i64,
    now: i64,
    result: &Capture,
) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE apps SET capture_tried_at = ? WHERE id = ?")
        .bind(now)
        .bind(app_id)
        .execute(&mut *tx)
        .await?;
    let opted_out: bool = sqlx::query_scalar("SELECT capture_opt_out FROM apps WHERE id = ?")
        .bind(app_id)
        .fetch_optional(&mut *tx)
        .await?
        .unwrap_or(true);
    match result {
        Capture::Screen(p) if !opted_out => {
            sqlx::query(
                "INSERT INTO app_previews (app_id, body, updated_at) VALUES (?, ?, ?)
                 ON CONFLICT(app_id) DO UPDATE SET body = excluded.body, updated_at = excluded.updated_at",
            )
            .bind(app_id)
            .bind(p.body())
            .bind(now)
            .execute(&mut *tx)
            .await?;
            super::greeting::record(&mut tx, app_id, now, p).await?;
        }
        Capture::Screen(_) | Capture::Empty => {
            sqlx::query("DELETE FROM app_previews WHERE app_id = ?")
                .bind(app_id)
                .execute(&mut *tx)
                .await?;
        }
        Capture::Failed => {}
    }
    tx.commit().await
}

/// Turns screen capture off (deleting the stored capture and every greeting version)
/// or back on. Audit-logged. `false` when nothing changed.
pub async fn set_capture_opt_out(
    pool: &SqlitePool,
    actor: i64,
    app: &App,
    opt_out: bool,
    now: i64,
) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    let r = sqlx::query(
        "UPDATE apps SET capture_opt_out = ?, updated_at = ? WHERE id = ? AND capture_opt_out <> ?",
    )
    .bind(opt_out)
    .bind(now)
    .bind(app.id)
    .bind(opt_out)
    .execute(&mut *tx)
    .await?;
    if r.rows_affected() == 0 {
        return Ok(false);
    }
    if opt_out {
        sqlx::query("DELETE FROM app_previews WHERE app_id = ?")
            .bind(app.id)
            .execute(&mut *tx)
            .await?;
        super::greeting::delete_all(&mut tx, app.id).await?;
    } else {
        // Capture again at the next probe.
        sqlx::query("UPDATE apps SET capture_tried_at = NULL WHERE id = ?")
            .bind(app.id)
            .execute(&mut *tx)
            .await?;
    }
    super::audit::record(
        &mut tx,
        now,
        Some(actor),
        "capture_opt_out",
        Some(app.id),
        &format!("slug={} opt_out={opt_out}", app.slug),
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// Hides or shows an app's greeting on the site (admin): the latest preview and a dormant
/// listing's last stored greeting alike. The data is kept, and capture goes on. Audit-logged. `false` when
/// nothing changed.
pub async fn set_hidden(
    pool: &SqlitePool,
    actor: i64,
    app: &App,
    hidden: bool,
    now: i64,
) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    let r = sqlx::query("UPDATE apps SET preview_hidden = ? WHERE id = ? AND preview_hidden <> ?")
        .bind(hidden)
        .bind(app.id)
        .bind(hidden)
        .execute(&mut *tx)
        .await?;
    if r.rows_affected() == 0 {
        return Ok(false);
    }
    super::audit::record(
        &mut tx,
        now,
        Some(actor),
        if hidden {
            "preview_hidden"
        } else {
            "preview_shown"
        },
        Some(app.id),
        &format!("slug={}", app.slug),
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}
