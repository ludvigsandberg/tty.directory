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
    uptime30: Option<f64>,
    live_at: Option<i64>,
    tags: Option<String>,
    imported: bool,
    featured_rank: Option<i64>,
    featured_note: Option<String>,
    genre: Option<String>,
    multi_user: bool,
    preview_cols: Option<i64>,
    preview_rows: Option<i64>,
}

const SELECT: &str =
    "SELECT a.slug, a.name, a.tagline, a.kind, a.protocol, a.access, a.host, a.port, a.ssh_user,
        a.uses_key_identity, a.state, s.status, s.status_since, s.last_checked_at,
        m.players, m.updated_at AS meta_at, m.genre, a.live_at, a.imported, a.featured_rank,
        a.featured_note, a.multi_user,
        (SELECT COUNT(*) FROM likes l JOIN users u ON u.id = l.user_id
          WHERE l.app_id = a.id AND u.is_banned = 0 AND u.github_created_at <= ?1) AS likes,
        -- 30-day uptime only once the app has at least 24 hours of checks (design tweak):
        -- its first check is a day old, or it has daily figures from before yesterday
        -- (checks themselves are kept only 7 days).
        CASE WHEN (SELECT MIN(c.checked_at) FROM checks c WHERE c.app_id = a.id) <= ?4
               OR EXISTS (SELECT 1 FROM daily_uptime d0 WHERE d0.app_id = a.id
                          AND d0.checks_total > 0 AND d0.day < ?5)
        THEN (SELECT CAST(SUM(d.checks_ok) AS REAL) * 100.0 / SUM(d.checks_total) FROM daily_uptime d
              WHERE d.app_id = a.id AND d.day >= ?2 AND d.checks_total > 0)
        END AS uptime30,
        (SELECT group_concat(t.tag, ' ') FROM app_tags t WHERE t.app_id = a.id) AS tags,
        -- D46, D47: the size of the preview that would be shown (same rule as
        -- db::preview::shown: the owner's wins), or NULL when none is.
        pv.used_cols AS preview_cols, pv.used_rows AS preview_rows
 FROM apps a
 LEFT JOIN app_previews pv ON pv.app_id = a.id AND a.preview_hidden = 0
   AND pv.kind = (SELECT p.kind FROM app_previews p WHERE p.app_id = a.id
                  AND (p.kind = 'owner' OR a.capture_opt_out = 0)
                  ORDER BY p.kind = 'owner' DESC LIMIT 1)
 LEFT JOIN app_status s ON s.app_id = a.id
 LEFT JOIN app_meta m ON m.app_id = a.id
 LEFT JOIN users sub ON sub.id = a.submitted_by
 WHERE a.state IN ('live', 'dormant')
   -- D20: hidden if submitted by a banned user, unless a different verified owner holds it.
   AND NOT (COALESCE(sub.is_banned, 0) = 1
            AND NOT (a.owner_id IS NOT NULL AND a.owner_verified_at IS NOT NULL
                     AND a.owner_id IS NOT a.submitted_by))
   AND (?3 IS NULL OR a.slug = ?3)";

/// How much check history an app needs before its 30-day uptime is shown (design tweak).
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
        uptime30: r.uptime30,
        live_at: r.live_at,
        tags,
        imported: r.imported,
        featured_rank: r.featured_rank,
        featured_note: r.featured_note,
        genre: r.genre,
        multi_user: r.multi_user,
        preview_size: r.preview_cols.zip(r.preview_rows).map(|(c, rw)| {
            (
                u16::try_from(c.clamp(1, 80)).unwrap_or(80),
                u16::try_from(rw.clamp(1, 25)).unwrap_or(25),
            )
        }),
    }
}
