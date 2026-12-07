//! `audit_log` (SPEC §4, §16): admin actions, ownership changes, bans. Every write goes
//! through [`record`]. `detail` always carries the slug and login so an entry stays readable
//! after the app or user is gone (`ON DELETE SET NULL`).

use sqlx::{FromRow, SqliteConnection, SqlitePool};

/// Writes one audit row. Call inside the transaction that makes the change.
pub async fn record(
    conn: &mut SqliteConnection,
    at: i64,
    actor: Option<i64>,
    action: &str,
    app_id: Option<i64>,
    detail: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO audit_log (at, actor_user_id, action, app_id, detail) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(at)
    .bind(actor)
    .bind(action)
    .bind(app_id)
    .bind(detail)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Entry {
    pub id: i64,
    pub at: i64,
    pub actor: Option<String>,
    pub action: String,
    pub slug: Option<String>,
    pub detail: Option<String>,
}

/// The newest `limit` entries, newest first (`/admin`, §16: last 200).
pub async fn recent(pool: &SqlitePool, limit: i64) -> sqlx::Result<Vec<Entry>> {
    sqlx::query_as(
        "SELECT l.id, l.at, u.github_login AS actor, l.action, a.slug, l.detail
         FROM audit_log l
         LEFT JOIN users u ON u.id = l.actor_user_id
         LEFT JOIN apps a ON a.id = l.app_id
         ORDER BY l.at DESC, l.id DESC LIMIT ?",
    )
    .bind(limit)
    .fetch_all(pool)
    .await
}
