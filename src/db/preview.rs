//! Text previews (D46): the stored capture and owner preview, which one is shown, when a
//! capture is due, and the owner's and admin's controls (audit-logged).

use sqlx::SqlitePool;

use super::apps::App;
use crate::preview::Preview;

/// How long between capture attempts.
pub const CAPTURE_EVERY_SECS: i64 = 86400;

/// The preview shown for an app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub preview: Preview,
    /// Pasted by the owner (otherwise captured by the probe).
    pub owner: bool,
    pub updated_at: i64,
}

/// What a capture attempt found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Capture {
    /// Connected and drew something: replaces the stored capture.
    Screen(Preview),
    /// Connected, nothing visible: the stored capture goes too (only the latest is kept).
    Empty,
    /// Couldn't connect or read: the stored capture stays.
    Failed,
}

/// The owner's preview if there is one, else the capture; nothing if an admin hid it.
pub async fn shown(pool: &SqlitePool, app_id: i64) -> sqlx::Result<Option<Shown>> {
    let row: Option<(String, String, i64)> = sqlx::query_as(
        "SELECT p.kind, p.body, p.updated_at FROM app_previews p JOIN apps a ON a.id = p.app_id
         WHERE p.app_id = ? AND a.preview_hidden = 0
           AND (p.kind = 'owner' OR a.capture_opt_out = 0)
         ORDER BY p.kind = 'owner' DESC LIMIT 1",
    )
    .bind(app_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(|(kind, body, updated_at)| {
        Preview::from_body(&body).map(|preview| Shown {
            preview,
            owner: kind == "owner",
            updated_at,
        })
    }))
}

/// [`shown`] by slug. The caller checks that the app is public.
pub async fn shown_by_slug(pool: &SqlitePool, slug: &str) -> sqlx::Result<Option<Shown>> {
    let id: Option<i64> = sqlx::query_scalar("SELECT id FROM apps WHERE slug = ?")
        .bind(slug)
        .fetch_optional(pool)
        .await?;
    match id {
        Some(id) => shown(pool, id).await,
        None => Ok(None),
    }
}

/// A capture is due for a live app whose owner hasn't opted out, whose preview isn't
/// hidden, and that wasn't tried in the last day.
pub async fn capture_due(pool: &SqlitePool, app_id: i64, now: i64) -> sqlx::Result<bool> {
    let due: Option<bool> = sqlx::query_scalar(
        "SELECT state = 'live' AND capture_opt_out = 0 AND preview_hidden = 0
                AND (capture_tried_at IS NULL OR capture_tried_at <= ?)
         FROM apps WHERE id = ?",
    )
    .bind(now - CAPTURE_EVERY_SECS)
    .bind(app_id)
    .fetch_optional(pool)
    .await?;
    Ok(due.unwrap_or(false))
}

/// Records a capture attempt. A capture that finished after the owner opted out is
/// dropped.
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
            let (cols, rows) = p.size();
            sqlx::query(
                "INSERT INTO app_previews (app_id, kind, body, updated_at, used_cols, used_rows)
                 VALUES (?, 'capture', ?, ?, ?, ?)
                 ON CONFLICT(app_id, kind) DO UPDATE SET body = excluded.body, updated_at = excluded.updated_at,
                   used_cols = excluded.used_cols, used_rows = excluded.used_rows",
            )
            .bind(app_id)
            .bind(p.body())
            .bind(now)
            .bind(cols as i64)
            .bind(rows as i64)
            .execute(&mut *tx)
            .await?;
        }
        Capture::Screen(_) | Capture::Empty => {
            sqlx::query("DELETE FROM app_previews WHERE app_id = ? AND kind = 'capture'")
                .bind(app_id)
                .execute(&mut *tx)
                .await?;
        }
        Capture::Failed => {}
    }
    tx.commit().await
}

/// Sets (or with `None` removes) the owner's preview. Audit-logged.
pub async fn set_owner(
    pool: &SqlitePool,
    actor: i64,
    app: &App,
    preview: Option<&Preview>,
    now: i64,
) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    match preview {
        Some(p) => {
            let (cols, rows) = p.size();
            sqlx::query(
                "INSERT INTO app_previews (app_id, kind, body, updated_at, used_cols, used_rows)
                 VALUES (?, 'owner', ?, ?, ?, ?)
                 ON CONFLICT(app_id, kind) DO UPDATE SET body = excluded.body, updated_at = excluded.updated_at,
                   used_cols = excluded.used_cols, used_rows = excluded.used_rows",
            )
            .bind(app.id)
            .bind(p.body())
            .bind(now)
            .bind(cols as i64)
            .bind(rows as i64)
            .execute(&mut *tx)
            .await?;
        }
        None => {
            sqlx::query("DELETE FROM app_previews WHERE app_id = ? AND kind = 'owner'")
                .bind(app.id)
                .execute(&mut *tx)
                .await?;
        }
    }
    super::audit::record(
        &mut tx,
        now,
        Some(actor),
        if preview.is_some() {
            "preview_set"
        } else {
            "preview_cleared"
        },
        Some(app.id),
        &format!("slug={}", app.slug),
    )
    .await?;
    tx.commit().await
}

/// Turns screen capture off (deleting the stored capture) or back on. Audit-logged.
/// `false` when nothing changed.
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
        sqlx::query("DELETE FROM app_previews WHERE app_id = ? AND kind = 'capture'")
            .bind(app.id)
            .execute(&mut *tx)
            .await?;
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

/// Hides or shows an app's preview (admin). Audit-logged. `false` when nothing changed.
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
