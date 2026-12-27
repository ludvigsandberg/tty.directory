//! `apps` and `app_tags` queries.

use sqlx::{FromRow, SqliteConnection, SqlitePool};

use crate::domain::validate::ValidApp;
use crate::domain::{Access, Kind, Protocol, State, slug};

/// Full `apps` row.
#[derive(Debug, Clone, FromRow)]
pub struct App {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub tagline: Option<String>,
    pub description: Option<String>,
    pub kind: Kind,
    pub access: Access,
    pub protocol: Protocol,
    pub host: String,
    pub port: i64,
    pub ssh_user: Option<String>,
    pub homepage_url: Option<String>,
    pub source_url: Option<String>,
    pub terminal_notes: Option<String>,
    pub uses_key_identity: bool,
    pub multi_user: bool,
    pub state: State,
    pub state_reason: Option<String>,
    pub featured_rank: Option<i64>,
    pub imported: bool,
    pub probe_opt_out: bool,
    pub submitted_by: Option<i64>,
    pub owner_id: Option<i64>,
    pub owner_verified_at: Option<i64>,
    pub owner_method: Option<String>,
    pub created_at: i64,
    pub live_at: Option<i64>,
    pub updated_at: i64,
    pub verify_started_at: Option<i64>,
    /// Set dormant by its owner (or the admin): a successful check doesn't revive it (M8).
    pub dormant_by_owner: bool,
    /// The owner turned screen capture off (D46).
    pub capture_opt_out: bool,
    /// An admin hid the text preview (D46).
    pub preview_hidden: bool,
}

impl App {
    /// The user id of the verified owner, if any.
    pub fn verified_owner(&self) -> Option<i64> {
        self.owner_id.filter(|_| self.owner_verified_at.is_some())
    }
}

/// Minimal view of an app sharing an endpoint, used for dedupe.
#[derive(Debug, Clone, FromRow)]
pub struct EndpointMatch {
    pub id: i64,
    pub slug: String,
    pub state: State,
    pub imported: bool,
}

/// All apps on (protocol, host, port), any state. `host` must be normalized (D17).
pub async fn find_by_endpoint(
    pool: &SqlitePool,
    protocol: Protocol,
    host: &str,
    port: u16,
) -> sqlx::Result<Vec<EndpointMatch>> {
    sqlx::query_as("SELECT id, slug, state, imported FROM apps WHERE protocol = ? AND host = ? AND port = ? ORDER BY id")
        .bind(protocol)
        .bind(host)
        .bind(i64::from(port))
        .fetch_all(pool)
        .await
}

pub async fn get(pool: &SqlitePool, id: i64) -> sqlx::Result<Option<App>> {
    sqlx::query_as("SELECT * FROM apps WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn get_by_slug(pool: &SqlitePool, slug: &str) -> sqlx::Result<Option<App>> {
    sqlx::query_as("SELECT * FROM apps WHERE slug = ?")
        .bind(slug)
        .fetch_optional(pool)
        .await
}

pub async fn tags(pool: &SqlitePool, app_id: i64) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar("SELECT tag FROM app_tags WHERE app_id = ? ORDER BY tag")
        .bind(app_id)
        .fetch_all(pool)
        .await
}

pub async fn count(pool: &SqlitePool) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT COUNT(*) FROM apps")
        .fetch_one(pool)
        .await
}

/// First free slug for `base`: `base`, `base-2`, `base-3`, …
async fn unique_slug(conn: &mut SqliteConnection, base: &str) -> sqlx::Result<String> {
    let mut n = 1;
    loop {
        let candidate = slug::candidate(base, n);
        let taken: Option<i64> = sqlx::query_scalar("SELECT 1 FROM apps WHERE slug = ?")
            .bind(&candidate)
            .fetch_optional(&mut *conn)
            .await?;
        if taken.is_none() {
            return Ok(candidate);
        }
        n += 1;
    }
}

/// Inserts a new app in `verifying` with its tags. Call inside a transaction.
/// Returns `(id, slug)`. Fails with a unique-violation if a non-rejected app already
/// holds the endpoint (D15).
pub async fn insert_verifying(
    conn: &mut SqliteConnection,
    app: &ValidApp,
    imported: bool,
    submitted_by: Option<i64>,
    now: i64,
) -> sqlx::Result<(i64, String)> {
    let host = app.host.as_string();
    let slug = unique_slug(conn, &slug::base_slug(&app.name, &host)).await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO apps (slug, name, tagline, description, kind, access, protocol, host, port, ssh_user,
                           homepage_url, source_url, terminal_notes, state, imported, submitted_by,
                           created_at, updated_at, verify_started_at, multi_user, uses_key_identity,
                           description_source)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'verifying', ?, ?, ?, ?, ?, ?, ?, ?)
         RETURNING id",
    )
    .bind(&slug)
    .bind(&app.name)
    .bind(&app.tagline)
    .bind(&app.description)
    .bind(app.kind)
    .bind(app.access)
    .bind(app.protocol)
    .bind(&host)
    .bind(i64::from(app.port))
    .bind(&app.ssh_user)
    .bind(&app.homepage_url)
    .bind(&app.source_url)
    .bind(&app.terminal_notes)
    .bind(imported)
    .bind(submitted_by)
    .bind(now)
    .bind(now)
    .bind(now)
    .bind(app.multi_user)
    .bind(app.uses_key_identity)
    // D58: a submitter writes their own description; an import's is the directory's.
    .bind(
        app.description
            .as_ref()
            .map(|_| if imported { "editorial" } else { "owner" }),
    )
    .fetch_one(&mut *conn)
    .await?;
    for tag in &app.tags {
        sqlx::query("INSERT INTO app_tags (app_id, tag) VALUES (?, ?)")
            .bind(id)
            .bind(tag)
            .execute(&mut *conn)
            .await?;
    }
    Ok((id, slug))
}

/// Saves edited fields and tags (§8). `reverify`: start a new verification round
/// (endpoint changed, or a rejected app is resubmitted). Changes to name, host, port, kind
/// and description go to the listing change log with `actor` (0.3.0, D48). Call inside a
/// transaction.
pub async fn update_fields(
    conn: &mut SqliteConnection,
    id: i64,
    app: &ValidApp,
    reverify: bool,
    actor: Option<i64>,
    now: i64,
) -> sqlx::Result<()> {
    let old: (String, String, i64, String, Option<String>) =
        sqlx::query_as("SELECT name, host, port, kind, description FROM apps WHERE id = ?")
            .bind(id)
            .fetch_one(&mut *conn)
            .await?;
    let description_changed = old.4 != app.description;
    let new = (
        app.name.clone(),
        app.host.as_string(),
        i64::from(app.port),
        app.kind.as_str().to_string(),
        app.description.clone(),
    );
    let changes: [(&str, Option<String>, Option<String>); 5] = [
        ("name", Some(old.0), Some(new.0)),
        ("host", Some(old.1), Some(new.1)),
        ("port", Some(old.2.to_string()), Some(new.2.to_string())),
        ("kind", Some(old.3), Some(new.3)),
        ("description", old.4, new.4),
    ];
    for (field, before, after) in changes {
        if before != after {
            sqlx::query(
                "INSERT INTO listing_changes (app_id, at, user_id, field, old_value, new_value)
                 VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(id)
            .bind(now)
            .bind(actor)
            .bind(field)
            .bind(before)
            .bind(after)
            .execute(&mut *conn)
            .await?;
        }
    }
    // D58: a description written or changed through the form is the owner's from then on
    // (the editorial import never touches it again); an unchanged one keeps its source.
    if description_changed {
        sqlx::query("UPDATE apps SET description_source = ?, description_refs = NULL WHERE id = ?")
            .bind(app.description.as_ref().map(|_| "owner"))
            .bind(id)
            .execute(&mut *conn)
            .await?;
    }
    sqlx::query(
        "UPDATE apps SET name = ?, tagline = ?, description = ?, kind = ?, access = ?, protocol = ?,
                host = ?, port = ?, ssh_user = ?, homepage_url = ?, source_url = ?, terminal_notes = ?,
                multi_user = ?, uses_key_identity = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(&app.name)
    .bind(&app.tagline)
    .bind(&app.description)
    .bind(app.kind)
    .bind(app.access)
    .bind(app.protocol)
    .bind(app.host.as_string())
    .bind(i64::from(app.port))
    .bind(&app.ssh_user)
    .bind(&app.homepage_url)
    .bind(&app.source_url)
    .bind(&app.terminal_notes)
    .bind(app.multi_user)
    .bind(app.uses_key_identity)
    .bind(now)
    .bind(id)
    .execute(&mut *conn)
    .await?;
    if reverify {
        sqlx::query(
            "UPDATE apps SET state = 'verifying', state_reason = NULL, verify_started_at = ?,
                    dormant_by_owner = 0 WHERE id = ?",
        )
        .bind(now)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    }
    sqlx::query("DELETE FROM app_tags WHERE app_id = ?")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    for tag in &app.tags {
        sqlx::query("INSERT INTO app_tags (app_id, tag) VALUES (?, ?)")
            .bind(id)
            .bind(tag)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// One check of the current verification round (for the status page, §8).
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct CheckRow {
    pub checked_at: i64,
    pub ok: bool,
    pub error_kind: Option<crate::domain::ErrorKind>,
}

/// The checks of the app's current verification round, oldest first (at most 3).
pub async fn verification_checks(pool: &SqlitePool, app: &App) -> sqlx::Result<Vec<CheckRow>> {
    sqlx::query_as(
        "SELECT checked_at, ok, error_kind FROM checks WHERE app_id = ? AND checked_at >= ?
         ORDER BY checked_at, id LIMIT ?",
    )
    .bind(app.id)
    .bind(app.verify_started_at.unwrap_or(app.created_at))
    .bind(crate::domain::liveness::VERIFY_CHECKS as i64)
    .fetch_all(pool)
    .await
}

/// The submitter's login, if the submitter still exists (for "Submitted by", §12.6).
pub async fn submitter_login(pool: &SqlitePool, app_id: i64) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(
        "SELECT u.github_login FROM apps a JOIN users u ON u.id = a.submitted_by WHERE a.id = ?",
    )
    .bind(app_id)
    .fetch_optional(pool)
    .await
}

/// Sends a rejected app back to `verifying` (re-import, D16; resubmission in M7).
/// Returns false if the app wasn't rejected (nothing changed).
pub async fn reverify(conn: &mut SqliteConnection, id: i64, now: i64) -> sqlx::Result<bool> {
    let r = sqlx::query(
        "UPDATE apps SET state = 'verifying', state_reason = NULL, updated_at = ?, verify_started_at = ?
         WHERE id = ? AND state = 'rejected'",
    )
    .bind(now)
    .bind(now)
    .bind(id)
    .execute(&mut *conn)
    .await?;
    Ok(r.rows_affected() == 1)
}

/// Sets or clears an app's "Start here" rank and writes an audit_log row in the same
/// transaction. `actor`: the admin's user id, or `None` for the CLI. Returns `None` if no
/// app has this slug, else the app's state (so callers can warn about non-live apps).
/// What to do with the "Start here" note (D31).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteChange {
    Keep,
    Clear,
    /// Already sanitized (see `domain::validate::featured_note`).
    Set(String),
}

/// Sets or clears an app's "Start here" rank, and optionally its note; audit-logged.
/// Taking an app out of Start here (`rank = None`) also clears its note.
pub async fn set_featured(
    pool: &SqlitePool,
    slug: &str,
    rank: Option<i64>,
    note: NoteChange,
    actor: Option<i64>,
    via: &str,
    now: i64,
) -> sqlx::Result<Option<State>> {
    let note = if rank.is_none() {
        NoteChange::Clear
    } else {
        note
    };
    let mut tx = crate::db::begin_write(pool).await?;
    let found: Option<(i64, State)> = sqlx::query_as("SELECT id, state FROM apps WHERE slug = ?")
        .bind(slug)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((id, state)) = found else {
        return Ok(None);
    };
    sqlx::query("UPDATE apps SET featured_rank = ?, updated_at = ? WHERE id = ?")
        .bind(rank)
        .bind(now)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let note_detail = match &note {
        NoteChange::Keep => String::new(),
        NoteChange::Clear => " note=-".to_string(),
        NoteChange::Set(n) => format!(" note={n:?}"),
    };
    if note != NoteChange::Keep {
        let value = match &note {
            NoteChange::Set(n) => Some(n.as_str()),
            _ => None,
        };
        sqlx::query("UPDATE apps SET featured_note = ? WHERE id = ?")
            .bind(value)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    let (action, detail) = match rank {
        Some(r) => (
            "feature",
            format!("slug={slug} rank={r}{note_detail} via={via}"),
        ),
        None => ("unfeature", format!("slug={slug} via={via}")),
    };
    super::audit::record(&mut tx, now, actor, action, Some(id), &detail).await?;
    tx.commit().await?;
    Ok(Some(state))
}

/// Owner control (§9.3): `live ↔ dormant`. Dormant set this way sticks until the owner or
/// admin sets it live again (M8 point 1). Only live and dormant apps can switch. Returns
/// false if nothing changed. Audit-logged.
pub async fn set_owner_dormant(
    pool: &SqlitePool,
    actor: i64,
    app: &App,
    dormant: bool,
    now: i64,
) -> sqlx::Result<bool> {
    let mut tx = crate::db::begin_write(pool).await?;
    let r = if dormant {
        sqlx::query(
            "UPDATE apps SET state = 'dormant', dormant_by_owner = 1, updated_at = ?
             WHERE id = ? AND state IN ('live', 'dormant') AND NOT (state = 'dormant' AND dormant_by_owner = 1)",
        )
    } else {
        sqlx::query(
            "UPDATE apps SET state = 'live', dormant_by_owner = 0, updated_at = ?
             WHERE id = ? AND state = 'dormant'",
        )
    }
    .bind(now)
    .bind(app.id)
    .execute(&mut *tx)
    .await?;
    if r.rows_affected() == 0 {
        return Ok(false);
    }
    let to = if dormant { "dormant" } else { "live" };
    super::audit::record(
        &mut tx,
        now,
        Some(actor),
        "owner_state",
        Some(app.id),
        &format!("slug={} to={to}", app.slug),
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// Owner control (§9.3, §6.4): stop or resume MSSP probes. Liveness checks continue.
pub async fn set_probe_opt_out(
    pool: &SqlitePool,
    actor: i64,
    app: &App,
    opt_out: bool,
    now: i64,
) -> sqlx::Result<bool> {
    let mut tx = crate::db::begin_write(pool).await?;
    let r = sqlx::query(
        "UPDATE apps SET probe_opt_out = ?, updated_at = ? WHERE id = ? AND probe_opt_out <> ?",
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
    super::audit::record(
        &mut tx,
        now,
        Some(actor),
        "probe_opt_out",
        Some(app.id),
        &format!("slug={} opt_out={opt_out}", app.slug),
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// Whether the app has any MSSP data (for the owner page's MSSP hint).
pub async fn has_meta(pool: &SqlitePool, app_id: i64) -> sqlx::Result<bool> {
    let n: Option<i64> = sqlx::query_scalar("SELECT 1 FROM app_meta WHERE app_id = ?")
        .bind(app_id)
        .fetch_optional(pool)
        .await?;
    Ok(n.is_some())
}

/// True if `e` is a UNIQUE constraint violation (e.g. a concurrent insert won the endpoint).
pub fn is_unique_violation(e: &sqlx::Error) -> bool {
    matches!(e, sqlx::Error::Database(d) if d.is_unique_violation())
}
