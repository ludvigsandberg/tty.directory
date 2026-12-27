//! Loads the directory listing: live + dormant apps with status, fresh MSSP players,
//! eligible likes and 30-day uptime, in one query. The app page uses the same query for
//! one slug, so visibility rules (states, D20 bans) are identical everywhere.

use sqlx::{FromRow, SqlitePool};

use crate::domain::listing::{ListingRow, fresh_players};
use crate::domain::text::ymd;
use crate::domain::{Access, Kind, Protocol, State, Status};

#[derive(FromRow)]
struct Raw {
    slug: String,
    name: String,
    tagline: Option<String>,
    kind: Kind,
    protocol: Protocol,
    access: Access,
    host: String,
    port: i64,
    ssh_user: Option<String>,
    uses_key_identity: bool,
    state: State,
    status: Option<Status>,
    status_since: Option<i64>,
    last_checked_at: Option<i64>,
    players: Option<i64>,
    meta_at: Option<i64>,
    likes: i64,
    uptime_history: bool,
    uptime30: Option<f64>,
    uptime_days: i64,
    live_at: Option<i64>,
    tags: Option<String>,
    imported: bool,
    featured_rank: Option<i64>,
    featured_note: Option<String>,
    genre: Option<String>,
    multi_user: bool,
    players_static: bool,
    name_en: Option<String>,
    language: Option<String>,
}

const SELECT: &str =
    "SELECT a.slug, a.name, a.tagline, a.kind, a.protocol, a.access, a.host, a.port, a.ssh_user,
        a.uses_key_identity, a.state, s.status, s.status_since, s.last_checked_at,
        m.players, m.updated_at AS meta_at, m.genre, a.live_at, a.imported, a.featured_rank,
        a.featured_note, a.multi_user, a.name_en, m.language,
        (SELECT COUNT(*) FROM likes l JOIN users u ON u.id = l.user_id
          WHERE l.app_id = a.id AND u.is_banned = 0 AND u.github_created_at <= ?1) AS likes,
        -- Uptime (D54): shown once the app has at least 24 hours of checks: its first check
        -- is a day old, or it has daily figures from before yesterday (checks themselves
        -- are kept only 7 days). Before that it shows as new.
        COALESCE((SELECT MIN(c.checked_at) FROM checks c WHERE c.app_id = a.id) <= ?4
          OR EXISTS (SELECT 1 FROM daily_uptime d0 WHERE d0.app_id = a.id
                     AND d0.checks_total > 0 AND d0.day < ?5), 0) AS uptime_history,
        -- Over the last 30 days, or as much of them as there are: the daily figures for
        -- days before today, plus today's raw checks (today's daily row is only rebuilt
        -- hourly). Through the (app_id, day) and (app_id, checked_at) keys.
        (SELECT CAST(SUM(ok) AS REAL) * 100.0 / SUM(total) FROM (
           SELECT d.checks_ok AS ok, d.checks_total AS total FROM daily_uptime d
           WHERE d.app_id = a.id AND d.day >= ?2 AND d.day < ?9 AND d.checks_total > 0
           UNION ALL
           SELECT SUM(c.ok), COUNT(*) FROM checks c WHERE c.app_id = a.id AND c.checked_at >= ?10)
        ) AS uptime30,
        -- How many calendar days the figure covers, today included (1–30).
        CAST(julianday(?9) - julianday(COALESCE(
           (SELECT MIN(d.day) FROM daily_uptime d
            WHERE d.app_id = a.id AND d.day >= ?2 AND d.day < ?9 AND d.checks_total > 0), ?9))
           AS INTEGER) + 1 AS uptime_days,
        (SELECT group_concat(t.tag, ' ') FROM app_tags t WHERE t.app_id = a.id) AS tags,
        -- 0.3.5: a static count (STATIC_*): at least 90 samples in 48 h covering 47 h or
        -- more, all the same, above 0. Through the (app_id, sampled_at) key.
        COALESCE((SELECT COUNT(*) >= ?7 AND MAX(ps.sampled_at) - MIN(ps.sampled_at) >= ?8
                         AND MIN(ps.players) = MAX(ps.players) AND MIN(ps.players) > 0
                  FROM player_samples ps WHERE ps.app_id = a.id AND ps.sampled_at >= ?6), 0) AS players_static
 FROM apps a
 LEFT JOIN app_status s ON s.app_id = a.id
 LEFT JOIN app_meta m ON m.app_id = a.id
 LEFT JOIN users sub ON sub.id = a.submitted_by
 WHERE a.state IN ('live', 'dormant')
   -- D20: hidden if submitted by a banned user, unless a different verified owner holds it.
   AND NOT (COALESCE(sub.is_banned, 0) = 1
            AND NOT (a.owner_id IS NOT NULL AND a.owner_verified_at IS NOT NULL
                     AND a.owner_id IS NOT a.submitted_by))
   AND (?3 IS NULL OR a.slug = ?3)";

/// How much check history an app needs before its uptime is shown (design tweak, D54).
pub const UPTIME_MIN_HISTORY_SECS: i64 = 86400;

/// Every publicly listable app. `min_like_account_age_secs`: likes only count from
/// accounts at least this old (SPEC §10).
pub async fn load(
    pool: &SqlitePool,
    now: i64,
    min_like_account_age_secs: i64,
) -> sqlx::Result<Vec<ListingRow>> {
    load_where(pool, now, min_like_account_age_secs, None).await
}

/// A player count is static (D52) when every MSSP sample in this window is the same...
pub const STATIC_WINDOW_SECS: i64 = 48 * 3600;
/// ...there are at least this many of them (MSSP is sampled every 30 minutes, ~96 in 48 h)...
pub const STATIC_MIN_SAMPLES: i64 = 90;
/// ...and they cover at least this long, so a quiet night or a new listing isn't static.
/// 0 is never static (empty MUDs are normal).
pub const STATIC_MIN_SPAN_SECS: i64 = 47 * 3600;

/// One publicly listable app by slug (`None` if it doesn't exist or isn't public).
pub async fn load_one(
    pool: &SqlitePool,
    slug: &str,
    now: i64,
    min_like_account_age_secs: i64,
) -> sqlx::Result<Option<ListingRow>> {
    Ok(load_where(pool, now, min_like_account_age_secs, Some(slug))
        .await?
        .into_iter()
        .next())
}

async fn load_where(
    pool: &SqlitePool,
    now: i64,
    min_like_account_age_secs: i64,
    slug: Option<&str>,
) -> sqlx::Result<Vec<ListingRow>> {
    let raws: Vec<Raw> = sqlx::query_as(SELECT)
        .bind(now - min_like_account_age_secs)
        .bind(ymd(now - 29 * 86400))
        .bind(slug)
        .bind(now - UPTIME_MIN_HISTORY_SECS)
        .bind(ymd(now - UPTIME_MIN_HISTORY_SECS))
        .bind(now - STATIC_WINDOW_SECS)
        .bind(STATIC_MIN_SAMPLES)
        .bind(STATIC_MIN_SPAN_SECS)
        .bind(ymd(now))
        .bind(now.div_euclid(86400) * 86400)
        .fetch_all(pool)
        .await?;
    Ok(raws.into_iter().map(|r| to_row(r, now)).collect())
}

fn to_row(r: Raw, now: i64) -> ListingRow {
    let mut tags: Vec<String> = r
        .tags
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    tags.sort();
    ListingRow {
        // Player data comes only from MSSP, which SSH apps never have (D23).
        players: if r.protocol == Protocol::Ssh {
            None
        } else {
            fresh_players(r.players, r.meta_at, now)
        },
        slug: r.slug,
        name: r.name,
        tagline: r.tagline,
        kind: r.kind,
        protocol: r.protocol,
        access: r.access,
        host: r.host,
        port: u16::try_from(r.port).unwrap_or(0),
        ssh_user: r.ssh_user,
        uses_key_identity: r.uses_key_identity,
        state: r.state,
        status: r.status.unwrap_or(Status::Unknown),
        status_since: r.status_since,
        last_checked_at: r.last_checked_at,
        likes: r.likes,
        // Under 24 hours of checks: no figure yet, shown as "new" (D54).
        uptime30: r.uptime30.filter(|_| r.uptime_history),
        uptime_days: r.uptime_days.clamp(1, 30),
        live_at: r.live_at,
        tags,
        imported: r.imported,
        featured_rank: r.featured_rank,
        featured_note: r.featured_note,
        genre: r.genre,
        multi_user: r.multi_user,
        players_static: r.players_static,
        languages: r
            .language
            .unwrap_or_default()
            .split(", ")
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect(),
        name_en: r.name_en,
    }
}
