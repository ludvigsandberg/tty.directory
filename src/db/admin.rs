//! Admin queries and actions (SPEC §16). Every action writes exactly one audit row in the
//! same transaction.

use sqlx::{FromRow, SqlitePool};

use super::audit;
use crate::domain::State;

/// One row of "Recent submissions" (§16: last 50, with state and check results).
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Submission {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub state: State,
    pub state_reason: Option<String>,
    pub created_at: i64,
    pub submitter: Option<String>,
    pub imported: bool,
    /// Checks of the current verification round: passed / run (at most 3).
    pub checks_ok: i64,
    pub checks_run: i64,
}

/// One entry of a listing's change log (0.3.0, D48; admins only).
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Change {
    pub at: i64,
    /// The editor's login; `None` once the account is deleted.
    pub login: Option<String>,
    pub field: String,
    pub old_value: Option<String>,
    pub new_value: Option<String>,
}

/// A listing's change log, newest first (the last 200).
pub async fn listing_changes(pool: &SqlitePool, app_id: i64) -> sqlx::Result<Vec<Change>> {
    sqlx::query_as(
        "SELECT c.at, u.github_login AS login, c.field, c.old_value, c.new_value
         FROM listing_changes c LEFT JOIN users u ON u.id = c.user_id
         WHERE c.app_id = ? ORDER BY c.at DESC, c.id DESC LIMIT 200",
    )
    .bind(app_id)
    .fetch_all(pool)
    .await
}

pub async fn recent_submissions(pool: &SqlitePool, limit: i64) -> sqlx::Result<Vec<Submission>> {
    sqlx::query_as(
        "SELECT a.id, a.slug, a.name, a.state, a.state_reason, a.created_at, a.imported,
                u.github_login AS submitter,
                (SELECT COALESCE(SUM(ok), 0) FROM (SELECT ok FROM checks c
                   WHERE c.app_id = a.id AND c.checked_at >= COALESCE(a.verify_started_at, a.created_at)
                   ORDER BY c.checked_at, c.id LIMIT 3)) AS checks_ok,
                (SELECT COUNT(*) FROM (SELECT 1 FROM checks c
                   WHERE c.app_id = a.id AND c.checked_at >= COALESCE(a.verify_started_at, a.created_at)
                   ORDER BY c.checked_at, c.id LIMIT 3)) AS checks_run
         FROM apps a LEFT JOIN users u ON u.id = a.submitted_by
         ORDER BY a.created_at DESC, a.id DESC LIMIT ?",
    )
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// Apps whose slug or name contains `q` (admin app search), at most 50.
pub async fn find_apps(pool: &SqlitePool, q: &str) -> sqlx::Result<Vec<Submission>> {
    let like = format!("%{}%", q.replace(['%', '_', '\\'], ""));
    sqlx::query_as(
        "SELECT a.id, a.slug, a.name, a.state, a.state_reason, a.created_at, a.imported,
                u.github_login AS submitter, 0 AS checks_ok, 0 AS checks_run
         FROM apps a LEFT JOIN users u ON u.id = a.submitted_by
         WHERE a.slug LIKE ?1 OR a.name LIKE ?1
         ORDER BY a.name LIMIT 50",
    )
    .bind(like)
    .fetch_all(pool)
    .await
}

#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct UserRow {
    pub id: i64,
    pub login: String,
    pub is_admin: bool,
    pub is_banned: bool,
    pub created_at: i64,
    pub submissions: i64,
    pub owned: i64,
}

/// The newest users, or those whose login starts with `q` (case-insensitive). At most 50.
pub async fn users(pool: &SqlitePool, q: Option<&str>) -> sqlx::Result<Vec<UserRow>> {
    let prefix = q.map(|q| format!("{}%", q.replace(['%', '_', '\\'], "")));
    sqlx::query_as(
        "SELECT u.id, u.github_login AS login, u.is_admin, u.is_banned, u.created_at,
                (SELECT COUNT(*) FROM apps a WHERE a.submitted_by = u.id) AS submissions,
                (SELECT COUNT(*) FROM apps a WHERE a.owner_id = u.id AND a.owner_verified_at IS NOT NULL) AS owned
         FROM users u
         WHERE ?1 IS NULL OR u.github_login LIKE ?1
         ORDER BY u.created_at DESC, u.id DESC LIMIT 50",
    )
    .bind(prefix)
    .fetch_all(pool)
    .await
}

/// Why an admin action didn't happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    NotFound,
    /// Plain words for the admin.
    Not(&'static str),
}

/// Bans or unbans (D20: visibility of their submissions and likes is computed from the
/// flag, so unbanning restores everything). Admins can't be banned.
pub async fn set_banned(
    pool: &SqlitePool,
    actor: i64,
    user_id: i64,
    banned: bool,
    reason: &str,
    now: i64,
) -> sqlx::Result<Result<(), Refused>> {
    let mut tx = crate::db::begin_write(pool).await?;
    let row: Option<(String, bool, bool)> =
        sqlx::query_as("SELECT github_login, is_admin, is_banned FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((login, is_admin, was)) = row else {
        return Ok(Err(Refused::NotFound));
    };
    if is_admin && banned {
        return Ok(Err(Refused::Not("Admins can't be banned.")));
    }
    if was == banned {
        return Ok(Err(Refused::Not(if banned {
            "That user is already banned."
        } else {
            "That user isn't banned."
        })));
    }
    sqlx::query("UPDATE users SET is_banned = ? WHERE id = ?")
        .bind(banned)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    let detail = if reason.is_empty() {
        format!("login={login}")
    } else {
        format!("login={login} reason={reason:?}")
    };
    let action = if banned { "ban" } else { "unban" };
    audit::record(&mut tx, now, Some(actor), action, None, &detail).await?;
    tx.commit().await?;
    Ok(Ok(()))
}

/// Hides an app with a reason shown to its owner (§5), or unhides it. Unhiding sends the app
/// through verification again (3 checks), because a hidden app isn't probed and its status
/// is stale; `live_at` is kept, so it doesn't reappear as new.
pub async fn set_hidden(
    pool: &SqlitePool,
    actor: i64,
    app_id: i64,
    hidden: bool,
    reason: &str,
    now: i64,
) -> sqlx::Result<Result<(), Refused>> {
    let mut tx = crate::db::begin_write(pool).await?;
    let row: Option<(String, State)> = sqlx::query_as("SELECT slug, state FROM apps WHERE id = ?")
        .bind(app_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((slug, state)) = row else {
        return Ok(Err(Refused::NotFound));
    };
    if hidden == (state == State::Hidden) {
        return Ok(Err(Refused::Not(if hidden {
            "It's already hidden."
        } else {
            "It isn't hidden."
        })));
    }
    if hidden {
        sqlx::query(
            "UPDATE apps SET state = 'hidden', state_reason = ?, updated_at = ? WHERE id = ?",
        )
        .bind((!reason.is_empty()).then_some(reason))
        .bind(now)
        .bind(app_id)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query(
            "UPDATE apps SET state = 'verifying', state_reason = NULL, verify_started_at = ?,
                    dormant_by_owner = 0, updated_at = ?
             WHERE id = ?",
        )
        .bind(now)
        .bind(now)
        .bind(app_id)
        .execute(&mut *tx)
        .await?;
    }
    let detail = if hidden && !reason.is_empty() {
        format!("slug={slug} from={state} reason={reason:?}")
    } else if hidden {
        format!("slug={slug} from={state}")
    } else {
        format!("slug={slug}")
    };
    let action = if hidden { "hide" } else { "unhide" };
    audit::record(&mut tx, now, Some(actor), action, Some(app_id), &detail).await?;
    tx.commit().await?;
    Ok(Ok(()))
}

/// Deletes an app and everything that belongs to it (cascades), with one audit row.
/// `action`: `admin_delete` or `owner_delete`.
pub async fn delete_app(
    pool: &SqlitePool,
    actor: i64,
    app_id: i64,
    action: &str,
    now: i64,
) -> sqlx::Result<bool> {
    let mut tx = crate::db::begin_write(pool).await?;
    let slug: Option<String> = sqlx::query_scalar("SELECT slug FROM apps WHERE id = ?")
        .bind(app_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(slug) = slug else {
        return Ok(false);
    };
    let login = super::claims::login_of(&mut tx, actor).await?;
    sqlx::query("DELETE FROM apps WHERE id = ?")
        .bind(app_id)
        .execute(&mut *tx)
        .await?;
    // The app row is gone, so the entry keeps the slug in `detail` (app_id would be NULL).
    audit::record(
        &mut tx,
        now,
        Some(actor),
        action,
        None,
        &format!("slug={slug} by={login}"),
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}
