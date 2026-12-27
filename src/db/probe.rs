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

    /// The SSH identity read (D48): SSH apps; whether one is due is decided per run (at most
    /// once a day, live only).
    pub fn wants_identity(&self) -> bool {
        self.protocol == Protocol::Ssh
    }

    /// The app gets the meta job at all: MSSP, a capture, an SSH identity read.
    pub fn wants_meta_job(&self) -> bool {
        self.wants_meta() || self.wants_capture() || self.wants_identity()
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
    let mut tx = crate::db::begin_write(pool).await?;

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
/// in range), appends a `player_samples` row; records the snapshot and boot time (D48).
/// MSSP data never touches `apps` (D18).
pub async fn record_meta(pool: &SqlitePool, app_id: i64, now: i64, m: &Meta) -> sqlx::Result<()> {
    let mut tx = crate::db::begin_write(pool).await?;
    sqlx::query(
        "INSERT INTO app_meta (app_id, players, reported_name, reported_uptime, codebase, genre, website, raw_json, updated_at, language)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(app_id) DO UPDATE SET
           players = excluded.players, reported_name = excluded.reported_name,
           reported_uptime = excluded.reported_uptime, codebase = excluded.codebase,
           genre = excluded.genre, website = excluded.website,
           raw_json = excluded.raw_json, updated_at = excluded.updated_at,
           language = excluded.language",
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
    // D57: normalized for the language filter.
    .bind(crate::domain::facts::language_column(&m.raw))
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
    // 0.3.0 (D48): the full set, deduplicated, and the boot time.
    super::identity::record_mssp(&mut tx, app_id, now, &m.raw, m.uptime).await?;
    tx.commit().await
}

/// How long the raw rows (`checks`, `player_samples`) are kept, in days. The daily tables
/// are rebuilt from them, so a day can only be rebuilt while all of its raw rows exist.
pub const RAW_DAYS: i64 = 7;
const DAY: i64 = 86400;

/// One UTC day of `daily_uptime` for every app with checks that day. `?1` the day's name,
/// `[?2, ?3)` its span. Never shrinks a stored day: a rebuild from fewer checks than
/// were counted before (raw rows pruned meanwhile) leaves the row as it was.
const DAILY_UPTIME_SQL: &str =
    "INSERT INTO daily_uptime (app_id, day, checks_total, checks_ok, avg_latency_ms)
     SELECT app_id, ?1, COUNT(*), SUM(ok), CAST(AVG(latency_ms) AS INTEGER)
     FROM checks WHERE checked_at >= ?2 AND checked_at < ?3 GROUP BY app_id
     ON CONFLICT(app_id, day) DO UPDATE SET
       checks_total = excluded.checks_total,
       checks_ok = excluded.checks_ok,
       avg_latency_ms = excluded.avg_latency_ms
     WHERE excluded.checks_total >= daily_uptime.checks_total";

/// The same for `players_daily` from `player_samples`.
const PLAYERS_DAILY_SQL: &str =
    "INSERT INTO players_daily (app_id, day, samples, players_sum, players_min, players_max)
     SELECT app_id, ?1, COUNT(*), SUM(players), MIN(players), MAX(players)
     FROM player_samples WHERE sampled_at >= ?2 AND sampled_at < ?3 GROUP BY app_id
     ON CONFLICT(app_id, day) DO UPDATE SET
       samples = excluded.samples,
       players_sum = excluded.players_sum,
       players_min = excluded.players_min,
       players_max = excluded.players_max
     WHERE excluded.samples >= players_daily.samples";

/// The players half of `directory_daily` (D48) for one day, after `players_daily`:
/// `players_avg` is the sum over reporting apps of each app's average that day (from
/// `players_daily`, sums over samples); `players_peak` the busiest hour's total (each app's
/// average in that hour, summed; from `player_samples`). The peak never shrinks.
///
/// Apps whose count was static at the end of the day (D52: the 48 hours before `?3` hold at
/// least 90 samples covering 47 hours, all the same value above 0) are left out of both. The
/// numbers are `listing::STATIC_*`; a test keeps them in step.
pub(crate) const DIRECTORY_PLAYERS_SQL: &str = "WITH static AS (
       SELECT app_id FROM player_samples
       WHERE sampled_at >= ?3 - 172800 AND sampled_at < ?3
       GROUP BY app_id
       HAVING COUNT(*) >= 90 AND MAX(sampled_at) - MIN(sampled_at) >= 169200
          AND MIN(players) = MAX(players) AND MIN(players) > 0)
     INSERT INTO directory_daily (day, players_avg, players_peak)
     SELECT ?1,
       (SELECT SUM(CAST(players_sum AS REAL) / samples) FROM players_daily
        WHERE day = ?1 AND app_id NOT IN static),
       (SELECT CAST(ROUND(MAX(total)) AS INTEGER) FROM
          (SELECT SUM(avg_p) AS total FROM
             (SELECT app_id, (sampled_at - ?2) / 3600 AS h, AVG(players) AS avg_p
              FROM player_samples WHERE sampled_at >= ?2 AND sampled_at < ?3
                AND app_id NOT IN static GROUP BY app_id, h)
           GROUP BY h))
     WHERE EXISTS (SELECT 1 FROM players_daily WHERE day = ?1)
     ON CONFLICT(day) DO UPDATE SET
       players_avg = excluded.players_avg,
       players_peak = MAX(COALESCE(directory_daily.players_peak, 0), COALESCE(excluded.players_peak, 0))";

/// The listings half of `directory_daily` (D48), for today: live public listings (the D20
/// ban rule as in the directory) and how many are up right now. The day's last hourly run
/// leaves its final value.
const DIRECTORY_LISTINGS_SQL: &str = "INSERT INTO directory_daily (day, listings, up)
     SELECT ?1, COUNT(*), COALESCE(SUM(s.status = 'up'), 0)
     FROM apps a LEFT JOIN app_status s ON s.app_id = a.id
     LEFT JOIN users sub ON sub.id = a.submitted_by
     WHERE a.state = 'live'
       AND NOT (COALESCE(sub.is_banned, 0) = 1
                AND NOT (a.owner_id IS NOT NULL AND a.owner_verified_at IS NOT NULL
                         AND a.owner_id IS NOT a.submitted_by))
     ON CONFLICT(day) DO UPDATE SET listings = excluded.listings, up = excluded.up";

/// Whether the UTC day starting at `start` still has all of its raw rows at `now`:
/// retention only deletes rows older than `now - RAW_DAYS` days.
pub fn day_is_complete(start: i64, now: i64) -> bool {
    start >= now - RAW_DAYS * DAY
}

/// Rebuilds one UTC day (starting at `start`) of `daily_uptime`, `players_daily` and the
/// players half of `directory_daily` from the raw rows. Idempotent. Does nothing (returns
/// false) for a day whose raw rows may be partly pruned: rebuilding it would lose data.
pub async fn rebuild_day(pool: &SqlitePool, start: i64, now: i64) -> sqlx::Result<bool> {
    if !day_is_complete(start, now) {
        return Ok(false);
    }
    let mut tx = crate::db::begin_write(pool).await?;
    for sql in [DAILY_UPTIME_SQL, PLAYERS_DAILY_SQL, DIRECTORY_PLAYERS_SQL] {
        sqlx::query(sql)
            .bind(ymd(start))
            .bind(start)
            .bind(start + DAY)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// The hourly aggregation (SPEC §4): rebuilds yesterday and today, plus every complete day
/// in the raw window that has raw rows but no daily rows (days the server was down for).
/// `full`: rebuild every complete day in the window (on start, so a day cut short by a
/// restart is completed). Then today's `directory_daily` listings snapshot (D48). Returns
/// the days rebuilt.
pub async fn aggregate_daily(pool: &SqlitePool, now: i64, full: bool) -> sqlx::Result<usize> {
    let today = now.div_euclid(DAY) * DAY;
    let window: Vec<i64> = (0..=RAW_DAYS)
        .map(|i| today - i * DAY)
        .filter(|d| day_is_complete(*d, now))
        .collect();
    let oldest = *window.last().unwrap_or(&today);
    let have_uptime: std::collections::HashSet<String> =
        sqlx::query_scalar("SELECT DISTINCT day FROM daily_uptime WHERE day >= ?")
            .bind(ymd(oldest))
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect();
    let have_players: std::collections::HashSet<String> =
        sqlx::query_scalar("SELECT DISTINCT day FROM players_daily WHERE day >= ?")
            .bind(ymd(oldest))
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect();
    let mut n = 0;
    for d in window {
        let wanted = full
            || d >= today - DAY
            || {
                let name = ymd(d);
                let raw: (i64, i64) = sqlx::query_as(
                "SELECT EXISTS (SELECT 1 FROM checks WHERE checked_at >= ?1 AND checked_at < ?2),
                        EXISTS (SELECT 1 FROM player_samples WHERE sampled_at >= ?1 AND sampled_at < ?2)",
            )
            .bind(d)
            .bind(d + DAY)
            .fetch_one(pool)
            .await?;
                (raw.0 == 1 && !have_uptime.contains(&name))
                    || (raw.1 == 1 && !have_players.contains(&name))
            };
        if wanted && rebuild_day(pool, d, now).await? {
            n += 1;
        }
    }
    sqlx::query(DIRECTORY_LISTINGS_SQL)
        .bind(ymd(today))
        .execute(pool)
        .await?;
    Ok(n)
}

/// Retention (SPEC §4): checks and player_samples 7 days (`RAW_DAYS`); daily_uptime and
/// players_daily forever (deleted only with the listing, by cascade); audit_log and
/// status_transitions 1 year. Returns rows deleted.
pub async fn retention(pool: &SqlitePool, now: i64) -> sqlx::Result<u64> {
    let day = DAY;
    let mut n = 0;
    n += sqlx::query("DELETE FROM checks WHERE checked_at < ?")
        .bind(now - RAW_DAYS * day)
        .execute(pool)
        .await?
        .rows_affected();
    n += sqlx::query("DELETE FROM player_samples WHERE sampled_at < ?")
        .bind(now - RAW_DAYS * day)
        .execute(pool)
        .await?
        .rows_affected();
    n += sqlx::query("DELETE FROM audit_log WHERE at < ?")
        .bind(now - 365 * day)
        .execute(pool)
        .await?
        .rows_affected();
    n += sqlx::query("DELETE FROM status_transitions WHERE at < ?")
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::listing::{STATIC_MIN_SAMPLES, STATIC_MIN_SPAN_SECS, STATIC_WINDOW_SECS};

    #[test]
    fn the_directory_static_rule_matches_the_listing() {
        assert!(DIRECTORY_PLAYERS_SQL.contains(&format!("?3 - {STATIC_WINDOW_SECS} ")));
        assert!(DIRECTORY_PLAYERS_SQL.contains(&format!("COUNT(*) >= {STATIC_MIN_SAMPLES} ")));
        assert!(DIRECTORY_PLAYERS_SQL.contains(&format!(
            "MAX(sampled_at) - MIN(sampled_at) >= {STATIC_MIN_SPAN_SECS}\n"
        )));
    }
}
