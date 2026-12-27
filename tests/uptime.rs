//! 0.3.5 (D54): no live listing shows a blank uptime. Under 24 hours of checks (or none) it
//! is "new"; from 24 hours to 30 days the figure covers the days there are; from 30 days on
//! it is the 30-day figure. Today's raw checks count before the hourly aggregation.

use crate::common::*;
use ttyd::db::listing::load;
use ttyd::domain::now;
use ttyd::domain::text::ymd;

const DAY: i64 = 86400;

async fn insert(pool: &sqlx::SqlitePool, slug: &str) -> i64 {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, multi_user, created_at, updated_at, live_at)
         VALUES (?, ?, 'mud', 'open', 'telnet', ? || '.example', 4000, 'live', 1, 0, 0, 0) RETURNING id",
    )
    .bind(slug)
    .bind(slug)
    .bind(slug)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO app_status (app_id, status, last_checked_at) VALUES (?, 'up', ?)")
        .bind(id)
        .bind(now() - 60)
        .execute(pool)
        .await
        .unwrap();
    id
}

async fn check(pool: &sqlx::SqlitePool, app: i64, at: i64, ok: bool) {
    sqlx::query("INSERT INTO checks (app_id, checked_at, ok, latency_ms) VALUES (?, ?, ?, 10)")
        .bind(app)
        .bind(at)
        .bind(ok)
        .execute(pool)
        .await
        .unwrap();
}

async fn daily(pool: &sqlx::SqlitePool, app: i64, day_start: i64, ok: i64, total: i64) {
    sqlx::query(
        "INSERT INTO daily_uptime (app_id, day, checks_total, checks_ok) VALUES (?, ?, ?, ?)",
    )
    .bind(app)
    .bind(ymd(day_start))
    .bind(total)
    .bind(ok)
    .execute(pool)
    .await
    .unwrap();
}

async fn uptime(pool: &sqlx::SqlitePool, slug: &str) -> (Option<f64>, i64) {
    let rows = load(pool, now(), 0).await.unwrap();
    let r = rows.iter().find(|r| r.slug == slug).unwrap();
    (r.uptime30, r.uptime_days)
}

fn close(a: Option<f64>, b: f64) -> bool {
    a.is_some_and(|a| (a - b).abs() < 1e-9)
}

#[tokio::test]
async fn no_checks_and_under_a_day_are_new() {
    let (app, pool) = app_with_pool().await;
    insert(&pool, "unchecked").await;
    let young = insert(&pool, "young").await;
    let t = now();
    // 14 hours of checks every 5 minutes, as for the seeded listings on 2026-12-27.
    for i in 0..168 {
        check(&pool, young, t - 60 - i * 300, true).await;
    }
    assert_eq!(uptime(&pool, "unchecked").await.0, None);
    assert_eq!(uptime(&pool, "young").await.0, None);

    // The list shows "new", dimmed, with the tooltip; never a blank.
    let (_, html) = get(&app, "/", &[]).await;
    for slug in ["unchecked", "young"] {
        let cell = html
            .split(&format!("data-slug=\"{slug}\""))
            .nth(1)
            .and_then(|r| r.split("class=\"ut").nth(1))
            .unwrap();
        assert!(
            cell.starts_with(" un\" title=\"Checked for less than a day\">new<"),
            "{slug}: {}",
            &cell[..120]
        );
    }
    let (_, body) = get(&app, "/api/status.json", &[]).await;
    let j: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert!(j["apps"]["young"].get("uptime_text").is_none(), "{body}");
}

#[tokio::test]
async fn a_partial_window_covers_the_days_there_are() {
    let (app, pool) = app_with_pool().await;
    let a = insert(&pool, "partial").await;
    let t = now();
    let today = t.div_euclid(DAY) * DAY;
    // First checked two days ago: daily figures for the two days before today, plus
    // today's raw checks (not yet aggregated).
    check(&pool, a, today - 2 * DAY + 60, true).await;
    daily(&pool, a, today - 2 * DAY, 90, 100).await;
    daily(&pool, a, today - DAY, 100, 100).await;
    check(&pool, a, today + 1, false).await;
    check(&pool, a, today + 2, true).await;
    let (u, days) = uptime(&pool, "partial").await;
    // (90 + 100 + 1) / (100 + 100 + 2)
    assert!(close(u, 191.0 * 100.0 / 202.0), "{u:?}");
    assert_eq!(days, 3, "two whole days and today");
    let (_, html) = get(&app, "/", &[]).await;
    let cell = html
        .split("data-slug=\"partial\"")
        .nth(1)
        .and_then(|r| r.split("class=\"ut").nth(1))
        .unwrap();
    assert!(
        cell.starts_with(
            "\" title=\"Over the last 3 days\">94.6%<span class=\"sr\"> uptime, 3 days<"
        ),
        "{}",
        &cell[..120]
    );
}

#[tokio::test]
async fn the_full_window_is_30_days() {
    let (app, pool) = app_with_pool().await;
    let a = insert(&pool, "veteran").await;
    let t = now();
    let today = t.div_euclid(DAY) * DAY;
    // 40 days of daily figures: only the last 29 whole days and today count.
    for d in 1..=40 {
        let ok = if d > 29 { 0 } else { 100 };
        daily(&pool, a, today - d * DAY, ok, 100).await;
    }
    check(&pool, a, today + 1, true).await;
    let (u, days) = uptime(&pool, "veteran").await;
    assert!(close(u, 100.0), "the down days are older than 30: {u:?}");
    assert_eq!(days, 30);
    let (_, html) = get(&app, "/", &[]).await;
    let cell = html
        .split("data-slug=\"veteran\"")
        .nth(1)
        .and_then(|r| r.split("class=\"ut").nth(1))
        .unwrap();
    assert!(
        cell.starts_with("\">100.0%<span class=\"sr\"> uptime, 30 days<"),
        "no title at 30 days: {}",
        &cell[..80]
    );
}

#[tokio::test]
async fn the_uptime_sort_puts_new_after_real_figures() {
    let (app, pool) = app_with_pool().await;
    let low = insert(&pool, "low").await;
    insert(&pool, "fresh").await;
    let high = insert(&pool, "high").await;
    let t = now();
    let today = t.div_euclid(DAY) * DAY;
    for (id, ok) in [(low, 50), (high, 99)] {
        check(&pool, id, today - 3 * DAY, true).await;
        daily(&pool, id, today - DAY, ok, 100).await;
    }
    let (_, html) = get(&app, "/?sort=uptime", &[]).await;
    let order: Vec<String> = rows(&html).into_iter().map(|(s, _)| s).collect();
    assert_eq!(order, ["high", "low", "fresh"]);
}
