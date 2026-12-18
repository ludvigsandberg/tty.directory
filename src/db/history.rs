//! Long-term history (D44): the hourly snapshot and daily summaries the scheduler writes,
//! and the loaders behind the app-page and `/stats` charts and their JSON.
//!
//! `player_samples` has no time index (dropped in 0009): every query reaches it through its
//! primary key `(app_id, sampled_at)`, with `apps` as the outer loop (`CROSS JOIN` fixes the
//! join order in SQLite). `tests/history.rs` checks the query plans.

use std::collections::{BTreeMap, BTreeSet};

use sqlx::SqlitePool;

use crate::domain::history::{
    self as h, AppHistory, DAY, DailyPlayers, DirectoryHistory, HOUR, Line, Players, Point, Range,
    Source,
};
use crate::domain::listing::{PLAYERS_FRESH_SECS, Totals};
use crate::domain::text::{parse_ymd, ymd};

/// Player samples with `?1 <= sampled_at < ?2` of the apps whose counts make up the
/// directory's online total: publicly listed (live or dormant, not hidden by a banned
/// submitter, D20) and not SSH (D23).
pub const SAMPLES_SQL: &str = "WITH pub AS (
       SELECT a.id FROM apps a LEFT JOIN users sub ON sub.id = a.submitted_by
       WHERE a.state IN ('live', 'dormant') AND a.protocol <> 'ssh'
         AND NOT (COALESCE(sub.is_banned, 0) = 1
                  AND NOT (a.owner_id IS NOT NULL AND a.owner_verified_at IS NOT NULL
                           AND a.owner_id IS NOT a.submitted_by)))
     SELECT ps.app_id, ps.sampled_at, ps.players
     FROM pub CROSS JOIN player_samples ps
       ON ps.app_id = pub.id AND ps.sampled_at >= ?1 AND ps.sampled_at < ?2";

/// [`SAMPLES_SQL`], grouped by app, each oldest first.
async fn public_samples(
    pool: &SqlitePool,
    from: i64,
    to: i64,
) -> sqlx::Result<Vec<Vec<(i64, i64)>>> {
    let rows: Vec<(i64, i64, i64)> = sqlx::query_as(SAMPLES_SQL)
        .bind(from)
        .bind(to)
        .fetch_all(pool)
        .await?;
    let mut by_app: BTreeMap<i64, Vec<(i64, i64)>> = BTreeMap::new();
    for (app, t, p) in rows {
        by_app.entry(app).or_default().push((t, p));
    }
    Ok(by_app
        .into_values()
        .map(|mut v| {
            v.sort_unstable();
            v
        })
        .collect())
}

/// Records live and up apps for the current hour (the same numbers as the headline).
pub async fn snapshot_hour(pool: &SqlitePool, now: i64, t: &Totals) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO directory_hourly (hour, live_count, up_count) VALUES (?, ?, ?)
         ON CONFLICT(hour) DO UPDATE SET live_count = excluded.live_count, up_count = excluded.up_count",
    )
    .bind(now.div_euclid(HOUR) * HOUR)
    .bind(t.live_count as i64)
    .bind(t.up_count as i64)
    .execute(pool)
    .await?;
    Ok(())
}

/// One day of `players_daily` for every app: `?1` the day's name, `[?2, ?3)` its span.
pub const PLAYERS_DAILY_SQL: &str =
    "INSERT INTO players_daily (app_id, day, avg, peak, min, samples)
     SELECT a.id, ?1, CAST(ROUND(AVG(ps.players)) AS INTEGER), MAX(ps.players),
            MIN(ps.players), COUNT(*)
     FROM apps a CROSS JOIN player_samples ps
       ON ps.app_id = a.id AND ps.sampled_at >= ?2 AND ps.sampled_at < ?3
     GROUP BY a.id
     ON CONFLICT(app_id, day) DO UPDATE SET
       avg = excluded.avg, peak = excluded.peak, min = excluded.min, samples = excluded.samples";

/// Recomputes one UTC day (starting at `day`) of `players_daily` and `directory_daily`.
/// Idempotent: running it again gives the same rows. Only half hours up to `now` count.
pub async fn rollup_day(pool: &SqlitePool, day: i64, now: i64) -> sqlx::Result<()> {
    let name = ymd(day);
    sqlx::query(PLAYERS_DAILY_SQL)
        .bind(&name)
        .bind(day)
        .bind(day + DAY)
        .execute(pool)
        .await?;

    // The online total at each half hour of the day, from samples up to an hour earlier.
    let slots = h::slots(day, (day + DAY - 1).min(now));
    let online = if slots.is_empty() {
        None
    } else {
        let by_app = public_samples(pool, day - PLAYERS_FRESH_SECS, day + DAY).await?;
        h::online_day(&h::online_at(&by_app, &slots, PLAYERS_FRESH_SECS))
    };
    let (live, up): (Option<f64>, Option<f64>) = sqlx::query_as(
        "SELECT AVG(live_count), AVG(up_count) FROM directory_hourly WHERE hour >= ? AND hour < ?",
    )
    .bind(day)
    .bind(day + DAY)
    .fetch_one(pool)
    .await?;
    sqlx::query(
        "INSERT INTO directory_daily (day, online_avg, online_peak, reporting_apps, live_count, up_count)
         VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT(day) DO UPDATE SET
           online_avg = excluded.online_avg, online_peak = excluded.online_peak,
           reporting_apps = excluded.reporting_apps, live_count = excluded.live_count,
           up_count = excluded.up_count",
    )
    .bind(&name)
    .bind(online.map(|o| o.0))
    .bind(online.map(|o| o.1))
    .bind(online.map(|o| o.2))
    .bind(live.map(|v| v.round() as i64))
    .bind(up.map(|v| v.round() as i64))
    .execute(pool)
    .await?;
    Ok(())
}

/// The first day with any history: the oldest player sample (searched per app through the
/// primary key) or hourly snapshot.
async fn first_day(pool: &SqlitePool) -> sqlx::Result<Option<i64>> {
    let first: Option<i64> = sqlx::query_scalar(
        "SELECT MIN(t) FROM (
           SELECT (SELECT MIN(p.sampled_at) FROM player_samples p WHERE p.app_id = a.id) AS t FROM apps a
           UNION ALL SELECT MIN(hour) FROM directory_hourly)",
    )
    .fetch_one(pool)
    .await?;
    Ok(first.map(h::day_floor))
}

/// The hourly job: records this hour's live/up counts, recomputes yesterday and today, and
/// fills in any day since the first data that has no `directory_daily` row yet (the
/// backfill after this migration, and days the server was down). Returns days computed.
pub async fn hourly(pool: &SqlitePool, now: i64, totals: &Totals) -> sqlx::Result<usize> {
    snapshot_hour(pool, now, totals).await?;
    let today = h::day_floor(now);
    let mut days: BTreeSet<i64> = [today - DAY, today].into();
    if let Some(first) = first_day(pool).await? {
        let have: BTreeSet<i64> =
            sqlx::query_scalar::<_, String>("SELECT day FROM directory_daily")
                .fetch_all(pool)
                .await?
                .iter()
                .filter_map(|d| parse_ymd(d))
                .collect();
        let mut d = first;
        while d < today {
            if !have.contains(&d) {
                days.insert(d);
            }
            d += DAY;
        }
    }
    for d in &days {
        rollup_day(pool, *d, now).await?;
    }
    Ok(days.len())
}

/// The id of an app by slug (the caller has checked it's public).
async fn app_id(pool: &SqlitePool, slug: &str) -> sqlx::Result<Option<i64>> {
    sqlx::query_scalar("SELECT id FROM apps WHERE slug = ?")
        .bind(slug)
        .fetch_optional(pool)
        .await
}

/// The first data an app has: its oldest daily uptime figure or player sample.
async fn app_since(pool: &SqlitePool, id: i64) -> sqlx::Result<Option<i64>> {
    let (day, sample): (Option<String>, Option<i64>) = sqlx::query_as(
        "SELECT (SELECT MIN(day) FROM daily_uptime WHERE app_id = ?1),
                (SELECT MIN(sampled_at) FROM player_samples WHERE app_id = ?1)",
    )
    .bind(id)
    .fetch_one(pool)
    .await?;
    Ok([day.as_deref().and_then(parse_ymd), sample]
        .into_iter()
        .flatten()
        .min())
}

/// What the app page needs to know about the app besides its history.
#[derive(Debug, Clone, Copy)]
pub struct AppFacts {
    /// Fresh players right now (`ListingRow::players`).
    pub current_players: Option<i64>,
    /// Less than 24 hours of checks (`ListingRow::uptime30` is `None`).
    pub collecting: bool,
    /// SSH apps never have player data (D23).
    pub ssh: bool,
}

/// One public app's history for `range`. `None` if the slug doesn't exist.
pub async fn app(
    pool: &SqlitePool,
    slug: &str,
    range: Range,
    now: i64,
    facts: AppFacts,
) -> sqlx::Result<Option<AppHistory>> {
    let Some(id) = app_id(pool, slug).await? else {
        return Ok(None);
    };
    let since = app_since(pool, id).await?;
    let (grain, spans) = h::bars(range, now, since);
    let first = spans.first().map(|s| s.0).unwrap_or(now);
    let bars = if grain.from_raw_checks() {
        let rows: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT checked_at, ok FROM checks WHERE app_id = ? AND checked_at >= ?",
        )
        .bind(id)
        .bind(first)
        .fetch_all(pool)
        .await?;
        h::fill(&spans, rows.into_iter().map(|(t, ok)| (t, 1, ok)))
    } else {
        let rows: Vec<(String, i64, i64)> = sqlx::query_as(
            "SELECT day, checks_total, checks_ok FROM daily_uptime WHERE app_id = ? AND day >= ?",
        )
        .bind(id)
        .bind(ymd(first))
        .fetch_all(pool)
        .await?;
        h::fill(
            &spans,
            rows.into_iter()
                .filter_map(|(d, t, ok)| parse_ymd(&d).map(|d| (d, t, ok))),
        )
    };
    let start = h::window_start(range, now, since);
    let players = if facts.ssh {
        None
    } else {
        match h::players_source(range, now, since) {
            Source::Raw => {
                let rows: Vec<(i64, i64)> = sqlx::query_as(
                    "SELECT sampled_at, players FROM player_samples
                     WHERE app_id = ? AND sampled_at >= ? ORDER BY sampled_at",
                )
                .bind(id)
                .bind(start)
                .fetch_all(pool)
                .await?;
                Players::from_raw(
                    rows.into_iter().map(|(t, v)| Point::new(t, v)).collect(),
                    facts.current_players,
                )
            }
            Source::Daily => {
                let rows: Vec<(String, i64, i64, i64, i64)> = sqlx::query_as(
                    "SELECT day, avg, peak, min, samples FROM players_daily
                     WHERE app_id = ? AND day >= ? ORDER BY day",
                )
                .bind(id)
                .bind(ymd(start))
                .fetch_all(pool)
                .await?;
                Players::from_daily(
                    rows.into_iter()
                        .filter_map(|(d, avg, peak, min, samples)| {
                            Some(DailyPlayers {
                                day: parse_ymd(&d)?,
                                avg,
                                peak,
                                min,
                                samples,
                            })
                        })
                        .collect(),
                    facts.current_players,
                )
            }
        }
    };
    // Down periods (D45 ribbon): the last transition before the range (is it down already?)
    // and every one after, through the (app_id, at) index.
    let transitions: Vec<(String, i64)> = sqlx::query_as(
        "SELECT to_status, at FROM status_transitions WHERE app_id = ?1 AND at >= COALESCE(
           (SELECT MAX(at) FROM status_transitions WHERE app_id = ?1 AND at < ?2), ?2)
         ORDER BY at, id",
    )
    .bind(id)
    .bind(first)
    .fetch_all(pool)
    .await?;
    Ok(Some(AppHistory {
        range,
        now,
        start,
        since,
        grain,
        bars,
        collecting: facts.collecting,
        players,
        down: h::down_periods(&transitions, now),
    }))
}

/// The directory's history for `/stats`: people online and live apps. `totals`: right now.
pub async fn directory(
    pool: &SqlitePool,
    range: Range,
    now: i64,
    totals: &Totals,
) -> sqlx::Result<DirectoryHistory> {
    let (online_since, live_since): (Option<String>, Option<i64>) = sqlx::query_as(
        "SELECT (SELECT MIN(day) FROM directory_daily WHERE online_avg IS NOT NULL),
                (SELECT MIN(hour) FROM directory_hourly)",
    )
    .fetch_one(pool)
    .await?;
    let online_since = online_since.as_deref().and_then(parse_ymd);
    let since = [online_since, live_since].into_iter().flatten().min();
    let start = h::window_start(range, now, since);
    let source = h::directory_source(range, now, since);
    let (online, live) = match source {
        Source::Raw => {
            let by_app = public_samples(pool, start - PLAYERS_FRESH_SECS, now + 1).await?;
            let online = h::online_at(&by_app, &h::slots(start, now), PLAYERS_FRESH_SECS);
            let live: Vec<(i64, i64, i64)> = sqlx::query_as(
                "SELECT hour, live_count, up_count FROM directory_hourly WHERE hour >= ? ORDER BY hour",
            )
            .bind(start.div_euclid(HOUR) * HOUR)
            .fetch_all(pool)
            .await?;
            let live: Vec<Point> = live
                .into_iter()
                .map(|(t, v, n)| Point { t, v, n })
                .collect();
            // Slots before the first sample day show nothing, not a false zero.
            let online: Vec<Point> = online
                .into_iter()
                .filter(|p| online_since.is_some_and(|s| p.t >= s) || p.n > 0)
                .collect();
            (
                Line::new(Source::Raw, online, online_since, totals.online_total, None),
                Line::new(
                    Source::Raw,
                    live,
                    live_since,
                    totals.live_count as i64,
                    None,
                ),
            )
        }
        Source::Daily => {
            type Row = (
                String,
                Option<i64>,
                Option<i64>,
                Option<i64>,
                Option<i64>,
                Option<i64>,
            );
            let rows: Vec<Row> = sqlx::query_as(
                "SELECT day, online_avg, online_peak, reporting_apps, live_count, up_count
                 FROM directory_daily WHERE day >= ? ORDER BY day",
            )
            .bind(ymd(start))
            .fetch_all(pool)
            .await?;
            let mut online = Vec::new();
            let mut live = Vec::new();
            let mut peak: Option<i64> = None;
            for (d, avg, pk, rep, lc, uc) in rows {
                let Some(day) = parse_ymd(&d) else { continue };
                if let (Some(v), Some(n)) = (avg, rep) {
                    online.push(Point {
                        t: h::midday(day),
                        v,
                        n,
                    });
                    peak = peak.max(pk);
                }
                if let (Some(v), Some(n)) = (lc, uc) {
                    live.push(Point {
                        t: h::midday(day),
                        v,
                        n,
                    });
                }
            }
            (
                Line::new(
                    Source::Daily,
                    online,
                    online_since,
                    totals.online_total,
                    peak,
                ),
                Line::new(
                    Source::Daily,
                    live,
                    live_since,
                    totals.live_count as i64,
                    None,
                ),
            )
        }
    };
    Ok(DirectoryHistory {
        range,
        now,
        start,
        online,
        live,
    })
}
