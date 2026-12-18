//! M9.9 (D44): long-term history. The daily summaries and their backfill, the query plans
//! that keep `player_samples` fast without a time index, which data each range is drawn
//! from, short-history notes, and the endpoints (pages, partials, JSON, caching, limits).

use std::sync::Arc;

use axum::http::{StatusCode, header};
use serde_json::Value;

use crate::common::*;
use ttyd::config::Config;
use ttyd::db::{self, OpenMode, history};
use ttyd::domain::history::{DAY, Grain, HOUR, Range, Source};
use ttyd::domain::listing::Totals;
use ttyd::domain::text::{short_date, ymd};
use ttyd::web::assets::Assets;
use ttyd::web::{AppState, router};

/// 2026-12-17 14:20 UTC.
const NOW: i64 = 1_797_465_600 + 14 * HOUR + 20 * 60;
const TODAY: i64 = 1_797_465_600;

async fn pool_in(dir: &tempfile::TempDir) -> sqlx::SqlitePool {
    // write-lint: `dir` is a tempfile::TempDir (the type says so); every caller makes one.
    let pool = db::open(&dir.path().join("t.sqlite"), OpenMode::Create)
        .await
        .unwrap();
    db::migrate(&pool).await.unwrap();
    pool
}

async fn app_row(pool: &sqlx::SqlitePool, slug: &str, state: &str, protocol: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, multi_user,
                           created_at, updated_at, live_at)
         VALUES (?, ?, 'mud', 'open', ?, ? || '.example', 4000, ?, 1, 0, 0, 0) RETURNING id",
    )
    .bind(slug)
    .bind(slug)
    .bind(protocol)
    .bind(slug)
    .bind(state)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn samples(pool: &sqlx::SqlitePool, id: i64, from: i64, to: i64, every: i64, players: i64) {
    let mut t = from;
    let mut tx = pool.begin().await.unwrap();
    while t <= to {
        sqlx::query("INSERT INTO player_samples (app_id, sampled_at, players) VALUES (?, ?, ?)")
            .bind(id)
            .bind(t)
            .bind(players)
            .execute(&mut *tx)
            .await
            .unwrap();
        t += every;
    }
    tx.commit().await.unwrap();
}

fn totals(live: usize, up: usize) -> Totals {
    Totals {
        online_total: 0,
        reporting: 0,
        live_count: live,
        up_count: up,
    }
}

type DailyRow = (
    String,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
);

async fn directory_daily(pool: &sqlx::SqlitePool) -> Vec<DailyRow> {
    sqlx::query_as("SELECT * FROM directory_daily ORDER BY day")
        .fetch_all(pool)
        .await
        .unwrap()
}

async fn players_daily(pool: &sqlx::SqlitePool) -> Vec<(i64, String, i64, i64, i64, i64)> {
    sqlx::query_as("SELECT * FROM players_daily ORDER BY app_id, day")
        .fetch_all(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn summaries_are_idempotent_and_fill_missing_days() {
    let dir = tempfile::tempdir().unwrap();
    let pool = pool_in(&dir).await;
    let a = app_row(&pool, "a", "live", "telnet").await;
    let b = app_row(&pool, "b", "live", "telnet").await;
    let hidden = app_row(&pool, "c", "hidden", "telnet").await;
    // a: 10 players every half hour from three days ago; b: 5 players, yesterday only;
    // a hidden app: 1000 players, never counted in the directory's total.
    samples(&pool, a, TODAY - 3 * DAY, NOW, 1800, 10).await;
    samples(&pool, b, TODAY - DAY, TODAY - 1800, 1800, 5).await;
    samples(&pool, hidden, TODAY - DAY, NOW, 1800, 1000).await;

    let days = history::hourly(&pool, NOW, &totals(3, 2)).await.unwrap();
    assert_eq!(days, 4, "backfill from the first sample day to today");
    let dd = directory_daily(&pool).await;
    assert_eq!(
        dd.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(),
        ["2026-12-14", "2026-12-15", "2026-12-16", "2026-12-17"]
    );
    // Before this hour no live/up counts exist (they can't be rebuilt); online figures can.
    assert_eq!(
        dd[0],
        ("2026-12-14".into(), Some(10), Some(10), Some(1), None, None)
    );
    // Yesterday: a (10) + b (5) at every half hour; the hidden app's 1000 not counted.
    assert_eq!(
        dd[2],
        ("2026-12-16".into(), Some(15), Some(15), Some(2), None, None)
    );
    // Today: b's last sample (23:30) is fresh until 00:30, so 00:00 counts it.
    let today = &dd[3];
    assert_eq!(
        (today.4, today.5),
        (Some(3), Some(2)),
        "this hour's snapshot"
    );
    assert!(today.2 == Some(15) && today.1.unwrap() >= 10, "{today:?}");

    let pd = players_daily(&pool).await;
    let a_rows: Vec<_> = pd.iter().filter(|r| r.0 == a).collect();
    assert_eq!(a_rows.len(), 4);
    assert_eq!(a_rows[0].1, "2026-12-14");
    assert_eq!(
        (a_rows[0].2, a_rows[0].3, a_rows[0].4, a_rows[0].5),
        (10, 10, 10, 48)
    );
    // Per-app figures are kept for every app (visibility applies when they're shown).
    assert!(pd.iter().any(|r| r.0 == hidden));

    // Idempotent: the same rows again, at the same time.
    history::hourly(&pool, NOW, &totals(3, 2)).await.unwrap();
    assert_eq!(directory_daily(&pool).await, dd);
    assert_eq!(players_daily(&pool).await, pd);

    // A day lost (the server was down): the next run fills it in, identically.
    sqlx::query("DELETE FROM directory_daily WHERE day = '2026-12-15'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM players_daily WHERE day = '2026-12-15'")
        .execute(&pool)
        .await
        .unwrap();
    history::hourly(&pool, NOW, &totals(3, 2)).await.unwrap();
    assert_eq!(directory_daily(&pool).await, dd);
    assert_eq!(players_daily(&pool).await, pd);

    // An app deleted: its figures go with it (ON DELETE CASCADE).
    sqlx::query("DELETE FROM apps WHERE id = ?")
        .bind(hidden)
        .execute(&pool)
        .await
        .unwrap();
    assert!(!players_daily(&pool).await.iter().any(|r| r.0 == hidden));
}

#[tokio::test]
async fn live_and_up_are_daily_averages_of_the_hourly_snapshots() {
    let dir = tempfile::tempdir().unwrap();
    let pool = pool_in(&dir).await;
    history::snapshot_hour(&pool, TODAY + HOUR, &totals(10, 8))
        .await
        .unwrap();
    history::snapshot_hour(&pool, TODAY + 2 * HOUR + 59, &totals(12, 9))
        .await
        .unwrap();
    // The same hour again replaces its row.
    history::snapshot_hour(&pool, TODAY + 2 * HOUR + 600, &totals(12, 11))
        .await
        .unwrap();
    history::rollup_day(&pool, TODAY, NOW).await.unwrap();
    let dd = directory_daily(&pool).await;
    assert_eq!(
        dd,
        [("2026-12-17".into(), None, None, None, Some(11), Some(10))]
    );
}

/// `EXPLAIN QUERY PLAN` details for `sql`.
async fn plan(pool: &sqlx::SqlitePool, sql: &str, binds: &[&str]) -> String {
    let mut q = sqlx::query_as::<_, (i64, i64, i64, String)>(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {sql}"
    )));
    for b in binds {
        q = q.bind(b.to_string());
    }
    q.fetch_all(pool)
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.3)
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn player_samples_are_always_read_through_the_primary_key() {
    // 0009 dropped the time index; a full scan of player_samples (millions of rows after a
    // few years) must never happen.
    let dir = tempfile::tempdir().unwrap();
    let pool = pool_in(&dir).await;
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'player_samples_time'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(n, 0, "the index is gone");
    for (name, sql, binds) in [
        ("directory samples", history::SAMPLES_SQL, &["0", "1"][..]),
        (
            "players_daily",
            history::PLAYERS_DAILY_SQL,
            &["d", "0", "1"][..],
        ),
        (
            "app samples",
            "SELECT sampled_at, players FROM player_samples WHERE app_id = ? AND sampled_at >= ? ORDER BY sampled_at",
            &["1", "0"][..],
        ),
        (
            "first sample",
            "SELECT (SELECT MIN(p.sampled_at) FROM player_samples p WHERE p.app_id = a.id) FROM apps a",
            &[][..],
        ),
    ] {
        let p = plan(&pool, sql, binds).await;
        assert!(
            p.contains("USING PRIMARY KEY")
                && !p.contains("SCAN ps")
                && !p.contains("SCAN player_samples")
                && !p.contains("SCAN p\n")
                && !p.ends_with("SCAN p"),
            "{name}: {p}"
        );
    }
}

/// An app with 400 days of daily figures, 2 days of raw checks and 40 days of samples, plus
/// 400 days of `players_daily` (average 77, so it's clear which source was used).
async fn seeded_app(pool: &sqlx::SqlitePool, now: i64) -> i64 {
    let id = app_row(pool, "old", "live", "telnet").await;
    let today = now.div_euclid(DAY) * DAY;
    let mut tx = pool.begin().await.unwrap();
    for d in 0..400 {
        let day = ymd(today - d * DAY);
        sqlx::query("INSERT INTO daily_uptime (app_id, day, checks_total, checks_ok) VALUES (?, ?, 288, 288)")
            .bind(id)
            .bind(&day)
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("INSERT INTO players_daily (app_id, day, avg, peak, min, samples) VALUES (?, ?, 77, 90, 60, 48)")
            .bind(id)
            .bind(&day)
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    let mut t = now - 2 * DAY;
    while t <= now {
        sqlx::query("INSERT INTO checks (app_id, checked_at, ok, latency_ms) VALUES (?, ?, ?, 10)")
            .bind(id)
            .bind(t)
            .bind(i64::from(t % 3600 != 0))
            .execute(&mut *tx)
            .await
            .unwrap();
        t += 300;
    }
    tx.commit().await.unwrap();
    samples(pool, id, now - 40 * DAY, now, 1800, 20).await;
    id
}

#[tokio::test]
async fn each_range_is_drawn_from_its_own_source() {
    let dir = tempfile::tempdir().unwrap();
    let pool = pool_in(&dir).await;
    seeded_app(&pool, NOW).await;
    let facts = history::AppFacts {
        current_players: Some(21),
        collecting: false,
        ssh: false,
    };
    let get = |r: Range| {
        let pool = pool.clone();
        async move {
            history::app(&pool, "old", r, NOW, facts)
                .await
                .unwrap()
                .unwrap()
        }
    };

    let h = get(Range::Day).await;
    assert_eq!((h.grain, h.bars.len()), (Grain::Hour, 24));
    // Raw checks: 12 per full hour, one failing (on the hour).
    assert_eq!((h.bars[22].total, h.bars[22].ok), (12, 11));
    let p = h.players.as_ref().unwrap();
    assert_eq!((p.source, p.points.len()), (Source::Raw, 49));
    // Samples peak at 20, but "now" is 21: the peak shown is never below "now".
    assert_eq!((p.current, p.peak, p.avg), (Some(21), 21, 20));
    assert_eq!(h.note(), None, "older than the range");

    let h = get(Range::Week).await;
    assert_eq!((h.grain, h.bars.len()), (Grain::SixHours, 28));
    assert_eq!(h.players.as_ref().unwrap().source, Source::Raw);

    let h = get(Range::Month).await;
    assert_eq!((h.grain, h.bars.len()), (Grain::Day, 30));
    assert_eq!(
        (h.bars[0].total, h.bars[0].ok),
        (288, 288),
        "from daily_uptime"
    );
    let p = h.players.as_ref().unwrap();
    assert_eq!((p.source, p.points.len()), (Source::Raw, 30 * 48 + 1));

    let h = get(Range::Year).await;
    assert_eq!((h.grain, h.bars.len()), (Grain::Week, 52));
    assert_eq!(h.bars[10].total, 7 * 288);
    let p = h.players.as_ref().unwrap();
    assert_eq!(p.source, Source::Daily);
    assert_eq!((p.avg, p.peak), (77, 90), "players_daily, not the samples");
    assert_eq!(p.daily.len(), 366);

    let h = get(Range::All).await;
    assert_eq!(h.grain, Grain::Month, "400 days: calendar months");
    assert_eq!(h.since, Some(TODAY - 399 * DAY));
    assert_eq!(h.players.as_ref().unwrap().daily.len(), 400);
    assert!(h.uptime().unwrap() > 99.9);

    // SSH apps never get a player line (D23), whatever is stored.
    let ssh = history::AppFacts { ssh: true, ..facts };
    let h = history::app(&pool, "old", Range::Day, NOW, ssh)
        .await
        .unwrap()
        .unwrap();
    assert!(h.players.is_none());
    assert!(
        history::app(&pool, "nope", Range::Day, NOW, facts)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn down_periods_come_from_status_transitions() {
    // D45 ribbon: the ribbon and bands are coloured from down periods (2+ failed checks in a
    // row), including one that started before the range and one still going on.
    let dir = tempfile::tempdir().unwrap();
    let pool = pool_in(&dir).await;
    let id = app_row(&pool, "flaky", "live", "telnet").await;
    for (from, to, at) in [
        ("up", "down", NOW - 30 * HOUR), // before the 24h range
        ("down", "up", NOW - 20 * HOUR),
        ("up", "degraded", NOW - 10 * HOUR), // one failed check: never down
        ("degraded", "up", NOW - 10 * HOUR + 300),
        ("up", "degraded", NOW - 2 * HOUR),
        ("degraded", "down", NOW - 2 * HOUR + 300), // still down now
    ] {
        sqlx::query("INSERT INTO status_transitions (app_id, from_status, to_status, at) VALUES (?, ?, ?, ?)")
            .bind(id)
            .bind(from)
            .bind(to)
            .bind(at)
            .execute(&pool)
            .await
            .unwrap();
    }
    let facts = history::AppFacts {
        current_players: None,
        collecting: false,
        ssh: false,
    };
    let h = history::app(&pool, "flaky", Range::Day, NOW, facts)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        h.down,
        [
            (NOW - 30 * HOUR, NOW - 20 * HOUR),
            (NOW - 2 * HOUR + 300, NOW)
        ]
    );
    // A 7-day range sees the same periods.
    let h = history::app(&pool, "flaky", Range::Week, NOW, facts)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(h.down.len(), 2);
}

/// A DB-backed app with a pinned rate-limit clock.
async fn web_app() -> (TestApp, sqlx::SqlitePool) {
    let dir = tempfile::tempdir().unwrap();
    let pool = pool_in(&dir).await;
    let config = Config::from_lookup(|k| match k {
        "TTYD_BASE_URL" => Some("https://tty.directory".into()),
        _ => None,
    })
    .unwrap();
    let state = AppState::new(
        pool.clone(),
        Arc::new(config),
        Arc::new(Assets::embedded()),
        None,
    )
    .with_clock(Arc::new(|| 1_800_000_000));
    (
        TestApp {
            router: router(state),
            _dir: dir,
        },
        pool,
    )
}

/// A young app: three days of checks and samples, as of the real clock.
async fn young_app(pool: &sqlx::SqlitePool) -> i64 {
    let now = ttyd::domain::now();
    let id = app_row(pool, "young", "live", "telnet").await;
    let mut t = now - 3 * DAY;
    while t <= now {
        sqlx::query("INSERT INTO checks (app_id, checked_at, ok, latency_ms) VALUES (?, ?, 1, 10)")
            .bind(id)
            .bind(t)
            .execute(pool)
            .await
            .unwrap();
        t += 1800;
    }
    samples(pool, id, now - 3 * DAY, now - 60, 1800, 12).await;
    sqlx::query("INSERT INTO app_meta (app_id, players, updated_at) VALUES (?, 12, ?)")
        .bind(id)
        .bind(now - 60)
        .execute(pool)
        .await
        .unwrap();
    ttyd::db::probe::aggregate_daily(pool, now).await.unwrap();
    // The days before yesterday, as the hourly job would have done when they happened.
    for d in 2..4 {
        ttyd::db::probe::aggregate_daily(pool, now - d * DAY)
            .await
            .unwrap();
    }
    history::hourly(pool, now, &totals(1, 1)).await.unwrap();
    id
}

#[tokio::test]
async fn short_history_shows_what_exists_with_a_quiet_note() {
    let (app, pool) = web_app().await;
    young_app(&pool).await;
    let now = ttyd::domain::now();
    let since = short_date(now - 3 * DAY);
    for (range, note) in [
        ("24h", false),
        ("7d", true),
        ("30d", true),
        ("1y", true),
        ("all", false),
    ] {
        let (resp, page) = get(&app, &format!("/a/young?range={range}"), &[]).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            page.contains(&format!("History since {since}.")),
            note,
            "{range}: {page}"
        );
        // Never an empty chart: the bars are there for the whole range, and the players line
        // draws the part that exists.
        assert!(page.contains("<figure class=\"sc-up\""), "{range}");
        assert!(page.contains("<polyline class=\"sc-line\""), "{range}");
        assert!(
            page.contains(&format!(
                "Uptime · {} <span class=\"sc-pct\">",
                if range == "all" { "all time" } else { range }
            )) && !page.contains("collecting data"),
            "{range}"
        );
        assert!(
            page.contains(&format!("data-range=\"{range}\" aria-current=\"true\"")),
            "{range}"
        );
    }
    // The canonical URL never carries the range.
    let (_, page) = get(&app, "/a/young?range=7d", &[]).await;
    assert!(page.contains("<link rel=\"canonical\" href=\"https://tty.directory/a/young\">"));
    // Unknown ranges fall back to the default.
    let (_, page) = get(&app, "/a/young?range=5y", &[]).await;
    assert!(page.contains("data-range=\"24h\" aria-current=\"true\""));
}

#[tokio::test]
async fn expanded_row_keeps_24h_charts_and_links_to_the_full_history() {
    let (app, pool) = web_app().await;
    young_app(&pool).await;
    let (_, frag) = get(&app, "/a/young/fragment", &[]).await;
    assert!(
        frag.contains("<a href=\"/a/young#history\">Full history →</a>"),
        "{frag}"
    );
    assert!(
        !frag.contains("class=\"ranges\""),
        "no range bar in the row"
    );
    // D45: the compact stock-chart style, 24 hours, for both players and uptime.
    assert!(
        frag.contains("<figure class=\"sc players compact\""),
        "{frag}"
    );
    assert!(frag.contains("<span class=\"sc-lbl\">players · 24h</span>"));
    assert!(frag.contains("<figure class=\"sc-up compact\""));
    assert!(frag.contains("Uptime · 24h <span class=\"sc-pct\">"));
    assert!(
        frag.contains("<p class=\"sc-stats\">peak "),
        "peak · low · avg"
    );
}

#[tokio::test]
async fn partials_and_json() {
    let (app, pool) = web_app().await;
    young_app(&pool).await;
    app_row(&pool, "secret", "hidden", "telnet").await;

    // The app's history section alone, for switching ranges in place.
    let (resp, html) = get(&app, "/a/young/charts?range=1y", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CACHE_CONTROL], "public, max-age=60");
    assert!(
        html.starts_with("<section class=\"history\" id=\"history\""),
        "{html}"
    );
    assert!(html.contains("data-range=\"1y\" aria-current=\"true\""));
    assert!(!html.contains("<html"), "a fragment, not a page");

    // JSON: shape, licence, caching.
    let (resp, body) = get(&app, "/a/young/history.json?range=7d", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CACHE_CONTROL], "public, max-age=60");
    assert!(
        resp.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("application/json")
    );
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["slug"], "young");
    assert_eq!(v["range"], "7d");
    assert_eq!(v["url"], "https://tty.directory/a/young");
    assert_eq!(v["license"]["name"], "CC BY 4.0");
    assert_eq!(v["uptime"]["bar"], "6h");
    assert_eq!(v["uptime"]["bars"].as_array().unwrap().len(), 28);
    for k in ["start", "end", "checks", "ok"] {
        assert!(!v["uptime"]["bars"][27][k].is_null(), "{k}");
    }
    assert_eq!(v["players"]["source"], "samples");
    assert_eq!(v["players"]["current"], 12);
    assert!(v["players"]["samples"].as_array().unwrap().len() > 100);
    assert!(
        v["players"]["samples"][0]["time"]
            .as_str()
            .unwrap()
            .ends_with('Z')
    );
    assert_eq!(v["ranges"].as_array().unwrap().len(), 5);
    let (_, body) = get(&app, "/a/young/history.json?range=1y", &[]).await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["players"]["source"], "daily");
    assert!(v["players"]["days"].is_array());

    // Hidden and unknown slugs: the same 404.
    for slug in ["secret", "nope"] {
        let (resp, body) = get(&app, &format!("/a/{slug}/history.json"), &[]).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND, "{slug}");
        assert!(body.contains("No public listing"));
        let (resp, _) = get(&app, &format!("/a/{slug}/charts"), &[]).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND, "{slug}");
    }

    // The directory: default 30 days, both lines, the reporting count.
    let (resp, body) = get(&app, "/stats/history.json", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["range"], "30d");
    assert!(v["people_online"]["points"].is_array());
    assert!(!v["people_online"]["reporting_apps_average"].is_null());
    assert!(v["live_apps"]["points"].is_array());
    assert_eq!(
        v["license"]["url"],
        "https://creativecommons.org/licenses/by/4.0/"
    );
    let (_, body) = get(&app, "/stats/history.json?range=24h", &[]).await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["people_online"]["source"], "samples");
    let points = v["people_online"]["points"].as_array().unwrap();
    assert!(!points.is_empty());
    assert!(
        points
            .iter()
            .all(|p| p["people_online"] == 12 || p["people_online"] == 0),
        "{points:?}"
    );
    let (resp, html) = get(&app, "/stats/charts?range=7d", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(
        html.contains("<span class=\"sc-lbl\">people online · 7d</span>")
            && html.contains("<span class=\"sc-lbl\">live apps · 7d</span>")
    );
    assert!(
        html.contains("Counted from apps that report player numbers (avg 1 app)."),
        "{html}"
    );
    let (_, page) = get(&app, "/stats", &[]).await;
    assert!(page.contains("data-range=\"30d\" aria-current=\"true\""));
}

#[tokio::test]
async fn history_requests_are_rate_limited_per_ip() {
    let (app, pool) = web_app().await;
    young_app(&pool).await;
    let limit = ttyd::web::rate_limit::HISTORY_PER_HOUR;
    for i in 0..limit {
        let path = if i % 2 == 0 {
            "/a/young/history.json"
        } else {
            "/stats/charts"
        };
        let (resp, _) = get_bytes(&app, path, &[]).await;
        assert_eq!(resp.status(), StatusCode::OK, "request {i}");
    }
    let (resp, body) = get(&app, "/a/young/history.json", &[]).await;
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(resp.headers().contains_key(header::RETRY_AFTER));
    assert!(serde_json::from_str::<Value>(&body).unwrap()["error"].is_string());
    let (resp, _) = get(&app, "/stats/charts", &[]).await;
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    // Pages and the export are not in this bucket.
    let (resp, _) = get(&app, "/a/young?range=7d", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let (resp, _) = get(&app, "/listings.json", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn fake_data_mode_has_history_for_every_range() {
    // The browser check and screenshots run on fixture data.
    let app = fake_app().await;
    for r in Range::ALL {
        let (resp, page) = get(&app, &format!("/a/aardwolf?range={}", r.as_str()), &[]).await;
        assert_eq!(resp.status(), StatusCode::OK, "{r:?}");
        assert!(page.contains("<figure class=\"sc players\""), "{r:?}");
        let (resp, page) = get(&app, &format!("/stats?range={}", r.as_str()), &[]).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(page.contains("<figure class=\"sc online\""), "{r:?}");
    }
    // SSH apps: uptime only.
    let (_, page) = get(&app, "/a/sdf-public-access-unix-system?range=7d", &[]).await;
    // SSH apps: uptime only, the 8 px ribbon on its own.
    assert!(page.contains("<figure class=\"sc-up solo\"") && !page.contains("class=\"sc players"));
}
