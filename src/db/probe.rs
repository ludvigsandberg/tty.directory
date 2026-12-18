//! Probe bookkeeping (SPEC §5, §6.1): checks, app_status, status_transitions, the
//! verifying → live/rejected and dormant ↔ live transitions, daily aggregation, retention.

use sqlx::{FromRow, SqlitePool};

use crate::domain::liveness::{DORMANT_AFTER_SECS, VERIFY_CHECKS, Verdict, next_status, verdict};
use crate::domain::text::ymd;
use crate::domain::{Protocol, State, Status};
use crate::probe::liveness::Outcome;
use crate::probe::mssp::Meta;
use crate::sanitize::{clean_line, truncate_chars};

/// An app the scheduler probes (state verifying, live or dormant).
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct Target {
    pub id: i64,
    pub slug: String,
    pub protocol: Protocol,
    pub host: String,
    pub port: i64,
    pub state: State,
    /// Owner opted out of MSSP (liveness stays).
    pub probe_opt_out: bool,
    /// Owner opted out of screen capture (D46).
    pub capture_opt_out: bool,
}

impl Target {
    /// MSSP applies to telnet and telnet+tls apps that haven't opted out (§6.1).
    pub fn wants_meta(&self) -> bool {
        !self.probe_opt_out && matches!(self.protocol, Protocol::Telnet | Protocol::TelnetTls)
    }

    /// Screen capture (D46) applies to telnet, telnet+tls and raw TCP apps that haven't
    /// opted out; whether one is due is decided per run (at most once a day, live only).
    pub fn wants_capture(&self) -> bool {
        !self.capture_opt_out
            && matches!(
                self.protocol,
                Protocol::Telnet | Protocol::TelnetTls | Protocol::Tcp
            )
    }

    /// The app gets the meta job at all: MSSP, a capture, or both.
    pub fn wants_meta_job(&self) -> bool {
        self.wants_meta() || self.wants_capture()
    }
}

pub async fn targets(pool: &SqlitePool) -> sqlx::Result<Vec<Target>> {
    sqlx::query_as(
        "SELECT id, slug, protocol, host, port, state, probe_opt_out, capture_opt_out FROM apps
         WHERE state IN ('verifying', 'live', 'dormant') ORDER BY id",
    )
    .fetch_all(pool)
    .await
}

/// What recording one check changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    pub status: Status,
    /// `Some((from, to))` if the status changed.
    pub transition: Option<(Status, Status)>,
    /// The app's state after this check.
    pub state: State,
}

const REASON_MAX: usize = 200;

/// Records one liveness check and applies every consequence in a single transaction.
pub async fn record(
    pool: &SqlitePool,
    app_id: i64,
    now: i64,
    o: &Outcome,
) -> sqlx::Result<Recorded> {
    let mut tx = pool.begin().await?;

    sqlx::query("INSERT INTO checks (app_id, checked_at, ok, latency_ms, error_kind) VALUES (?, ?, ?, ?, ?)")
        .bind(app_id)
        .bind(now)
        .bind(o.ok)
        .bind(o.latency_ms)
        .bind(o.error.map(|k| k.as_str()))
        .execute(&mut *tx)
        .await?;

    let prev: Option<(Status, i64)> =
        sqlx::query_as("SELECT status, consecutive_failures FROM app_status WHERE app_id = ?")
            .bind(app_id)
            .fetch_optional(&mut *tx)
            .await?;
    let (prev_status, prev_failures) = prev.unwrap_or((Status::Unknown, 0));
    let (status, failures) = next_status(prev_failures, o.ok);
    let changed = status != prev_status;

    sqlx::query(
        "INSERT INTO app_status (app_id, status, consecutive_failures, last_checked_at, last_ok_at, status_since, tls_note)
         VALUES (?1, ?2, ?3, ?4, CASE WHEN ?5 THEN ?4 END, ?4, ?6)
         ON CONFLICT(app_id) DO UPDATE SET
           status = excluded.status,
           consecutive_failures = excluded.consecutive_failures,
           last_checked_at = excluded.last_checked_at,
           last_ok_at = CASE WHEN ?5 THEN ?4 ELSE app_status.last_ok_at END,
           status_since = CASE WHEN app_status.status = excluded.status THEN app_status.status_since ELSE ?4 END,
           tls_note = CASE WHEN ?5 THEN ?6 ELSE app_status.tls_note END",
    )
    .bind(app_id)
    .bind(status)
    .bind(failures)
    .bind(now)
    .bind(o.ok)
    .bind(o.tls_note.map(|n| n.as_str()))
    .execute(&mut *tx)
    .await?;

    if changed {
        sqlx::query("INSERT INTO status_transitions (app_id, from_status, to_status, at) VALUES (?, ?, ?, ?)")
            .bind(app_id)
            .bind(prev_status)
            .bind(status)
            .bind(now)
            .execute(&mut *tx)
            .await?;
    }

    let (mut state, verify_started_at, dormant_by_owner): (State, Option<i64>, bool) =
        sqlx::query_as("SELECT state, verify_started_at, dormant_by_owner FROM apps WHERE id = ?")
            .bind(app_id)
            .fetch_one(&mut *tx)
            .await?;

    match state {
        State::Verifying => {
            let results: Vec<bool> = sqlx::query_scalar(
                "SELECT ok FROM checks WHERE app_id = ? AND checked_at >= ? ORDER BY checked_at, id LIMIT ?",
            )
            .bind(app_id)
            .bind(verify_started_at.unwrap_or(0))
            .bind(VERIFY_CHECKS as i64)
            .fetch_all(&mut *tx)
            .await?;
            match verdict(&results) {
                Verdict::Pending => {}
                Verdict::Pass => {
                    sqlx::query(
                        "UPDATE apps SET state = 'live', state_reason = NULL, live_at = COALESCE(live_at, ?1), updated_at = ?1
                         WHERE id = ?2",
                    )
                    .bind(now)
                    .bind(app_id)
                    .execute(&mut *tx)
                    .await?;
                    state = State::Live;
                }
                Verdict::Fail => {
                    let reason = o.message.as_deref().unwrap_or("The checks failed.");
                    let reason = truncate_chars(&clean_line(reason), REASON_MAX).to_string();
                    sqlx::query("UPDATE apps SET state = 'rejected', state_reason = ?, updated_at = ? WHERE id = ?")
                        .bind(reason)
                        .bind(now)
                        .bind(app_id)
                        .execute(&mut *tx)
                        .await?;
                    state = State::Rejected;
                }
            }
        }
        // §5: a dormant app returns to live on the first successful check, unless its
        // owner set it dormant (M8 point 1): then only the owner or admin sets it live.
        State::Dormant if o.ok && !dormant_by_owner => {
            sqlx::query("UPDATE apps SET state = 'live', updated_at = ? WHERE id = ?")
                .bind(now)
                .bind(app_id)
                .execute(&mut *tx)
                .await?;
            state = State::Live;
        }
        _ => {}
    }

    tx.commit().await?;
    Ok(Recorded {
        status,
        transition: changed.then_some((prev_status, status)),
        state,
    })
}

/// Stores MSSP results (SPEC §6.3): upserts `app_meta` and, when PLAYERS is present (and
/// in range), appends a `player_samples` row. MSSP data never touches `apps` (D18).
pub async fn record_meta(pool: &SqlitePool, app_id: i64, now: i64, m: &Meta) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO app_meta (app_id, players, reported_name, reported_uptime, codebase, genre, website, raw_json, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(app_id) DO UPDATE SET
           players = excluded.players, reported_name = excluded.reported_name,
           reported_uptime = excluded.reported_uptime, codebase = excluded.codebase,
           genre = excluded.genre, website = excluded.website,
           raw_json = excluded.raw_json, updated_at = excluded.updated_at",
    )
    .bind(app_id)
    .bind(m.players)
    .bind(&m.name)
    .bind(m.uptime)
    .bind(&m.codebase)
    .bind(&m.genre)
    .bind(&m.website)
    .bind(m.raw_json())
    .bind(now)
    .execute(&mut *tx)
    .await?;
    if let Some(p) = m.players {
        sqlx::query(
            "INSERT OR REPLACE INTO player_samples (app_id, sampled_at, players) VALUES (?, ?, ?)",
        )
        .bind(app_id)
        .bind(now)
        .bind(p)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// Recomputes `daily_uptime` for yesterday and today (UTC) from `checks`. Idempotent.
pub async fn aggregate_daily(pool: &SqlitePool, now: i64) -> sqlx::Result<()> {
    let today = now.div_euclid(86400) * 86400;
    for start in [today - 86400, today] {
        sqlx::query(
            "INSERT INTO daily_uptime (app_id, day, checks_total, checks_ok, avg_latency_ms)
             SELECT app_id, ?1, COUNT(*), SUM(ok), CAST(AVG(latency_ms) AS INTEGER)
             FROM checks WHERE checked_at >= ?2 AND checked_at < ?3 GROUP BY app_id
             ON CONFLICT(app_id, day) DO UPDATE SET
               checks_total = excluded.checks_total,
               checks_ok = excluded.checks_ok,
               avg_latency_ms = excluded.avg_latency_ms",
        )
        .bind(ymd(start))
        .bind(start)
        .bind(start + 86400)
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// Retention (SPEC §4, D44): checks 90 days, audit_log 1 year. Player samples, daily uptime,
/// status transitions and the history tables are kept forever. Returns rows deleted.
pub async fn retention(pool: &SqlitePool, now: i64) -> sqlx::Result<u64> {
    let day = 86400;
    let mut n = 0;
    n += sqlx::query("DELETE FROM checks WHERE checked_at < ?")
        .bind(now - crate::domain::history::CHECKS_KEEP_DAYS * day)
        .execute(pool)
        .await?
        .rows_affected();
    n += sqlx::query("DELETE FROM audit_log WHERE at < ?")
        .bind(now - 365 * day)
        .execute(pool)
        .await?
        .rows_affected();
    // Expired login sessions (M7).
    n += super::users::delete_expired_sessions(pool, now).await?;
    Ok(n)
}

/// §5: live apps down continuously for 14 days become dormant. Returns how many.
pub async fn apply_dormant(pool: &SqlitePool, now: i64) -> sqlx::Result<u64> {
    Ok(sqlx::query(
        "UPDATE apps SET state = 'dormant', updated_at = ?1
         WHERE state = 'live' AND id IN
           (SELECT app_id FROM app_status WHERE status = 'down' AND status_since <= ?2)",
    )
    .bind(now)
    .bind(now - DORMANT_AFTER_SECS)
    .execute(pool)
    .await?
    .rows_affected())
}
