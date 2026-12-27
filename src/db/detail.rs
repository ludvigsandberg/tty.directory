//! Everything the expanded row / app page shows (SPEC §12.6), for one public app.

use std::collections::BTreeMap;

use sqlx::{FromRow, SqlitePool};

use crate::domain::TlsNote;
use crate::domain::facts::Facts;
use crate::domain::listing::ListingRow;
use crate::domain::text::ymd;

/// One day of the 30-day uptime strip. `total == 0` means no data that day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Day {
    pub day: String,
    pub total: i64,
    pub ok: i64,
}

/// MSSP-reported values shown in the details (display-time precedence, D18).
#[derive(Debug, Clone, PartialEq, Eq, Default, FromRow)]
pub struct MetaInfo {
    pub reported_name: Option<String>,
    pub codebase: Option<String>,
    pub genre: Option<String>,
    pub website: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Detail {
    pub row: ListingRow,
    pub description: Option<String>,
    pub homepage_url: Option<String>,
    pub source_url: Option<String>,
    pub terminal_notes: Option<String>,
    pub created_at: i64,
    /// Last content or state change (JSON-LD `dateModified`, D35).
    pub updated_at: i64,
    pub status_since: Option<i64>,
    pub last_ok_at: Option<i64>,
    pub consecutive_failures: i64,
    pub tls_note: Option<TlsNote>,
    pub owner_verified: bool,
    /// The verified owner's login (M8), when there is one.
    pub owner: Option<String>,
    /// The submitter's login (user submissions only; `None` for imports or deleted users).
    pub submitted_by: Option<String>,
    pub meta: Option<MetaInfo>,
    /// Oldest first, exactly 30 entries ending today (UTC).
    pub days: Vec<Day>,
    /// (unix seconds, players), last 24 h, oldest first.
    pub samples: Vec<(i64, i64)>,
    /// The greeting preview shown (D46): the latest capture, or for a dormant listing its
    /// most recently seen stored greeting (D47); none when opted out or hidden.
    pub preview: Option<super::preview::Shown>,
    /// SSH apps (D48): when the host key changed, if that was in the last 30 days.
    pub host_key_changed: Option<i64>,
    /// Charset, protocols, colour, language, year online, host key (0.3.6, D56).
    pub facts: Facts,
}

/// The details facts (D56) from the latest MSSP, the options offered in our latest telnet
/// session, the latest greeting (only when it's shown) and the latest SSH host key.
async fn facts(
    pool: &SqlitePool,
    app_id: i64,
    row: &ListingRow,
    preview: Option<&super::preview::Shown>,
    now: i64,
) -> sqlx::Result<Facts> {
    use crate::domain::facts::{Inputs, facts};
    let raw: Option<String> = sqlx::query_scalar(
        "SELECT raw_json FROM app_meta WHERE app_id = ? AND raw_json IS NOT NULL",
    )
    .bind(app_id)
    .fetch_optional(pool)
    .await?;
    let mssp: Option<BTreeMap<String, Vec<String>>> =
        raw.and_then(|j| serde_json::from_str(&j).ok());
    let latest = |kind: &'static str| {
        sqlx::query_scalar::<_, String>(
            "SELECT value FROM app_identity WHERE app_id = ? AND kind = ?
             ORDER BY last_seen DESC, id DESC LIMIT 1",
        )
        .bind(app_id)
        .bind(kind)
        .fetch_optional(pool)
    };
    let offered = latest("telnet_options").await?;
    let host_key = if row.protocol == crate::domain::Protocol::Ssh {
        latest("ssh_host_key").await?
    } else {
        None
    };
    let observed: Option<String> = match preview {
        Some(_) => sqlx::query_scalar("SELECT charset FROM app_previews WHERE app_id = ?")
            .bind(app_id)
            .fetch_optional(pool)
            .await?
            .flatten(),
        None => None,
    };
    let greeting = preview.map(|p| p.preview.plain());
    let year: i32 = crate::domain::text::ymd(now)[..4].parse().unwrap_or(2026);
    Ok(facts(&Inputs {
        protocol: Some(row.protocol),
        mssp: mssp.as_ref(),
        offered: offered.as_deref(),
        greeting: greeting.as_deref(),
        greeting_colour: preview.and_then(|p| p.preview.colour()),
        observed_charset: observed
            .as_deref()
            .and_then(crate::preview::Observed::parse),
        host_key: host_key.as_deref(),
        year,
    }))
}

/// The 30 UTC days ending today, oldest first.
pub fn last_30_days(now: i64) -> Vec<String> {
    (0..30).rev().map(|i| ymd(now - i * 86400)).collect()
}

#[derive(FromRow)]
struct Extra {
    id: i64,
    description: Option<String>,
    homepage_url: Option<String>,
    source_url: Option<String>,
    terminal_notes: Option<String>,
    created_at: i64,
    updated_at: i64,
    owner_verified: bool,
    owner: Option<String>,
    submitted_by: Option<String>,
    status_since: Option<i64>,
    last_ok_at: Option<i64>,
    consecutive_failures: Option<i64>,
    tls_note: Option<String>,
}

pub async fn load(
    pool: &SqlitePool,
    slug: &str,
    now: i64,
    min_like_account_age_secs: i64,
) -> sqlx::Result<Option<Detail>> {
    let Some(row) = super::listing::load_one(pool, slug, now, min_like_account_age_secs).await?
    else {
        return Ok(None);
    };
    let x: Extra = sqlx::query_as(
        "SELECT a.id, a.description, a.homepage_url, a.source_url, a.terminal_notes, a.created_at, a.updated_at,
                (a.owner_id IS NOT NULL AND a.owner_verified_at IS NOT NULL) AS owner_verified,
                u.github_login AS submitted_by,
                CASE WHEN a.owner_verified_at IS NOT NULL THEN o.github_login END AS owner,
                s.status_since, s.last_ok_at, s.consecutive_failures, s.tls_note
         FROM apps a LEFT JOIN app_status s ON s.app_id = a.id
         LEFT JOIN users u ON u.id = a.submitted_by
         LEFT JOIN users o ON o.id = a.owner_id
         WHERE a.slug = ?",
    )
    .bind(slug)
    .fetch_one(pool)
    .await?;

    let meta: Option<MetaInfo> = sqlx::query_as(
        "SELECT reported_name, codebase, genre, website FROM app_meta WHERE app_id = ?",
    )
    .bind(x.id)
    .fetch_optional(pool)
    .await?;

    let days_wanted = last_30_days(now);
    let rows: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT day, checks_total, checks_ok FROM daily_uptime WHERE app_id = ? AND day >= ?",
    )
    .bind(x.id)
    .bind(&days_wanted[0])
    .fetch_all(pool)
    .await?;
    let days = days_wanted
        .into_iter()
        .map(|day| {
            let (total, ok) = rows
                .iter()
                .find(|r| r.0 == day)
                .map(|r| (r.1, r.2))
                .unwrap_or((0, 0));
            Day { day, total, ok }
        })
        .collect();

    let samples: Vec<(i64, i64)> = if row.players.is_some() {
        sqlx::query_as("SELECT sampled_at, players FROM player_samples WHERE app_id = ? AND sampled_at >= ? ORDER BY sampled_at")
            .bind(x.id)
            .bind(now - 86400)
            .fetch_all(pool)
            .await?
    } else {
        Vec::new()
    };

    let dormant = row.state == crate::domain::State::Dormant;
    let preview = super::preview::for_page(pool, x.id, dormant).await?;
    let host_key_changed = if row.protocol == crate::domain::Protocol::Ssh {
        super::identity::host_key_changed(pool, x.id, now).await?
    } else {
        None
    };
    let facts = facts(pool, x.id, &row, preview.as_ref(), now).await?;

    Ok(Some(Detail {
        preview,
        host_key_changed,
        facts,
        row,
        description: x.description,
        homepage_url: x.homepage_url,
        source_url: x.source_url,
        terminal_notes: x.terminal_notes,
        created_at: x.created_at,
        updated_at: x.updated_at,
        status_since: x.status_since,
        last_ok_at: x.last_ok_at,
        consecutive_failures: x.consecutive_failures.unwrap_or(0),
        tls_note: x.tls_note.and_then(|n| n.parse().ok()),
        owner_verified: x.owner_verified,
        owner: x.owner,
        submitted_by: x.submitted_by,
        meta,
        days,
        samples,
    }))
}
