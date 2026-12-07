//! Reads for the "right now" view (SPEC §10): recent `down` → `up` transitions for Back up.
//! Filtering (≥ 6 h down, still answering, listed) happens in `domain::rightnow`.

use sqlx::SqlitePool;

use crate::domain::rightnow::{BACK_UP_WINDOW_SECS, BackUpEvent};

/// Every `down` → `up` transition in the last 24 h, with the start of the down period
/// (the latest transition into `down` before it).
pub async fn back_up_events(pool: &SqlitePool, now: i64) -> sqlx::Result<Vec<BackUpEvent>> {
    let rows: Vec<(String, i64, Option<i64>)> = sqlx::query_as(
        "SELECT a.slug, t.at,
                (SELECT MAX(p.at) FROM status_transitions p
                  WHERE p.app_id = t.app_id AND p.to_status = 'down' AND p.at <= t.at) AS down_since
         FROM status_transitions t JOIN apps a ON a.id = t.app_id
         WHERE t.from_status = 'down' AND t.to_status = 'up' AND t.at >= ?
         ORDER BY t.at DESC",
    )
    .bind(now - BACK_UP_WINDOW_SECS)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(slug, back_at, down_since)| {
            Some(BackUpEvent {
                slug,
                back_at,
                down_since: down_since?,
            })
        })
        .collect())
}
