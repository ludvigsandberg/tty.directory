//! Users, sessions, likes, a user's submissions, and account deletion (M7, SPEC §8, §15).

use sqlx::{FromRow, SqlitePool};

use crate::domain::State;

/// The logged-in user behind a session cookie.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct SessionUser {
    pub user_id: i64,
    pub github_id: i64,
    pub login: String,
    pub is_admin: bool,
    pub is_banned: bool,
    pub github_created_at: i64,
    /// Per-session CSRF token (§14.2).
    pub csrf: String,
    /// SHA-256 of the cookie token, hex: identifies the session row.
    pub id_hash: String,
}

/// Creates or updates the user on login. `is_admin` comes from `TTYD_ADMIN_GITHUB_IDS`,
/// the single source of admin truth, so it is re-applied every login. Returns the user id.
pub async fn upsert_on_login(
    pool: &SqlitePool,
    github_id: i64,
    login: &str,
    github_created_at: i64,
    is_admin: bool,
    now: i64,
) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "INSERT INTO users (github_id, github_login, github_created_at, is_admin, created_at, last_login_at)
         VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT (github_id) DO UPDATE SET
           github_login = excluded.github_login,
           github_created_at = excluded.github_created_at,
           is_admin = excluded.is_admin,
           last_login_at = excluded.last_login_at
         RETURNING id",
    )
    .bind(github_id)
    .bind(login)
    .bind(github_created_at)
    .bind(is_admin)
    .bind(now)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn create_session(
    pool: &SqlitePool,
    user_id: i64,
    id_hash: &str,
    csrf: &str,
    now: i64,
    expires_at: i64,
) -> sqlx::Result<()> {
    // Expired sessions of this user go at the same time (cheap housekeeping).
    sqlx::query("DELETE FROM sessions WHERE user_id = ? AND expires_at <= ?")
        .bind(user_id)
        .bind(now)
        .execute(pool)
        .await?;
    sqlx::query(
        "INSERT INTO sessions (id_hash, user_id, csrf, created_at, expires_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(id_hash)
    .bind(user_id)
    .bind(csrf)
    .bind(now)
    .bind(expires_at)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn delete_session(pool: &SqlitePool, id_hash: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM sessions WHERE id_hash = ?")
        .bind(id_hash)
        .execute(pool)
        .await?;
    Ok(())
}

/// The user of an unexpired session, if any.
pub async fn session_user(
    pool: &SqlitePool,
    id_hash: &str,
    now: i64,
) -> sqlx::Result<Option<SessionUser>> {
    sqlx::query_as(
        "SELECT u.id AS user_id, u.github_id, u.github_login AS login, u.is_admin, u.is_banned,
                u.github_created_at, s.csrf, s.id_hash
         FROM sessions s JOIN users u ON u.id = s.user_id
         WHERE s.id_hash = ? AND s.expires_at > ?",
    )
    .bind(id_hash)
    .bind(now)
    .fetch_optional(pool)
    .await
}

pub async fn delete_expired_sessions(pool: &SqlitePool, now: i64) -> sqlx::Result<u64> {
    Ok(sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
        .bind(now)
        .execute(pool)
        .await?
        .rows_affected())
}

// ---- Likes ------------------------------------------------------------------------------

/// Likes or unlikes. Returns whether the user now likes the app.
pub async fn toggle_like(
    pool: &SqlitePool,
    user_id: i64,
    app_id: i64,
    now: i64,
) -> sqlx::Result<bool> {
    let mut tx = crate::db::begin_write(pool).await?;
    let removed = sqlx::query("DELETE FROM likes WHERE user_id = ? AND app_id = ?")
        .bind(user_id)
        .bind(app_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if removed == 0 {
        sqlx::query("INSERT INTO likes (user_id, app_id, created_at) VALUES (?, ?, ?)")
            .bind(user_id)
            .bind(app_id)
            .bind(now)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(removed == 0)
}

pub async fn likes(pool: &SqlitePool, user_id: i64, app_id: i64) -> sqlx::Result<bool> {
    let n: Option<i64> = sqlx::query_scalar("SELECT 1 FROM likes WHERE user_id = ? AND app_id = ?")
        .bind(user_id)
        .bind(app_id)
        .fetch_optional(pool)
        .await?;
    Ok(n.is_some())
}

/// Whether the user likes the app with this slug.
pub async fn likes_slug(pool: &SqlitePool, user_id: i64, slug: &str) -> sqlx::Result<bool> {
    let n: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM likes l JOIN apps a ON a.id = l.app_id WHERE l.user_id = ? AND a.slug = ?",
    )
    .bind(user_id)
    .bind(slug)
    .fetch_optional(pool)
    .await?;
    Ok(n.is_some())
}

/// Eligible likes for an app: the same rule as the listing (§10): not banned, and a GitHub
/// account created on or before `created_before`.
pub async fn like_count(pool: &SqlitePool, app_id: i64, created_before: i64) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM likes l JOIN users u ON u.id = l.user_id
         WHERE l.app_id = ? AND u.is_banned = 0 AND u.github_created_at <= ?",
    )
    .bind(app_id)
    .bind(created_before)
    .fetch_one(pool)
    .await
}

#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct AppRef {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub state: State,
    pub state_reason: Option<String>,
    pub created_at: i64,
}

/// Apps the user likes, newest like first.
pub async fn liked_apps(pool: &SqlitePool, user_id: i64) -> sqlx::Result<Vec<AppRef>> {
    sqlx::query_as(
        "SELECT a.id, a.slug, a.name, a.state, a.state_reason, a.created_at
         FROM likes l JOIN apps a ON a.id = l.app_id
         WHERE l.user_id = ? ORDER BY l.created_at DESC, a.id DESC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

// ---- Submissions ------------------------------------------------------------------------

/// The user's submissions, newest first.
pub async fn submissions_by(pool: &SqlitePool, user_id: i64) -> sqlx::Result<Vec<AppRef>> {
    sqlx::query_as(
        "SELECT id, slug, name, state, state_reason, created_at FROM apps
         WHERE submitted_by = ? ORDER BY created_at DESC, id DESC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Submissions by the user since `since`, and the oldest of them (for "try again in …").
pub async fn submissions_since(
    pool: &SqlitePool,
    user_id: i64,
    since: i64,
) -> sqlx::Result<(i64, Option<i64>)> {
    sqlx::query_as(
        "SELECT COUNT(*), MIN(created_at) FROM apps WHERE submitted_by = ? AND created_at > ?",
    )
    .bind(user_id)
    .bind(since)
    .fetch_one(pool)
    .await
}

pub async fn verifying_count(pool: &SqlitePool, user_id: i64) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT COUNT(*) FROM apps WHERE submitted_by = ? AND state = 'verifying'")
        .bind(user_id)
        .fetch_one(pool)
        .await
}

// ---- Account deletion (§15) ---------------------------------------------------------------

/// Deletes the user. Likes, claims and sessions cascade; `submitted_by` on their
/// submissions becomes NULL (the listings stay); apps they own are released. One audit
/// row records it (the login is kept in `detail` so the entry stays readable).
pub async fn delete_account(pool: &SqlitePool, user_id: i64, now: i64) -> sqlx::Result<()> {
    let mut tx = crate::db::begin_write(pool).await?;
    let login: Option<String> = sqlx::query_scalar("SELECT github_login FROM users WHERE id = ?")
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(login) = login else {
        return Ok(());
    };
    let released = sqlx::query(
        "UPDATE apps SET owner_id = NULL, owner_verified_at = NULL, owner_method = NULL,
                dormant_by_owner = 0, updated_at = ?
         WHERE owner_id = ?",
    )
    .bind(now)
    .bind(user_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    super::audit::record(
        &mut tx,
        now,
        None,
        "delete_account",
        None,
        &format!("login={login} released_apps={released}"),
    )
    .await?;
    tx.commit().await
}
