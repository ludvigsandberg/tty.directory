//! 0.3.5 (D52): a player count that hasn't moved in 48 hours (at least 90 MSSP samples
//! covering 47 hours or more, all the same value above 0) is static. It is shown dimmed but
//! left out of the header total, the players sort and the directory-wide figures, and
//! recovers as soon as it changes.

use crate::common::*;
use ttyd::db::listing::{STATIC_MIN_SAMPLES, STATIC_MIN_SPAN_SECS, STATIC_WINDOW_SECS, load};
use ttyd::domain::now;

/// Sample spacing: 31.7 minutes, so 90 samples cover 47 hours and 91 still fit in 48.
const STEP: i64 = 1902;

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

/// `values[0]` is the newest sample (now − 1 min), then one every `step` seconds back. The
/// latest value is also the fresh MSSP count in `app_meta`.
async fn samples_every(pool: &sqlx::SqlitePool, app: i64, values: &[i64], step: i64) {
    let t = now();
    sqlx::query("DELETE FROM player_samples WHERE app_id = ?")
        .bind(app)
        .execute(pool)
        .await
        .unwrap();
    for (i, p) in values.iter().enumerate() {
        sqlx::query("INSERT INTO player_samples (app_id, sampled_at, players) VALUES (?, ?, ?)")
            .bind(app)
            .bind(t - 60 - i as i64 * step)
            .bind(p)
            .execute(pool)
            .await
            .unwrap();
    }
    sqlx::query(
        "INSERT INTO app_meta (app_id, players, updated_at) VALUES (?, ?, ?)
         ON CONFLICT(app_id) DO UPDATE SET players = excluded.players, updated_at = excluded.updated_at",
    )
    .bind(app)
    .bind(values[0])
    .bind(t - 60)
    .execute(pool)
    .await
    .unwrap();
}

async fn samples(pool: &sqlx::SqlitePool, app: i64, values: &[i64]) {
    samples_every(pool, app, values, STEP).await
}

async fn static_of(pool: &sqlx::SqlitePool, slug: &str) -> (Option<i64>, bool) {
    let rows = load(pool, now(), 0).await.unwrap();
    let r = rows.iter().find(|r| r.slug == slug).unwrap();
    (r.players, r.players_static)
}

#[tokio::test]
async fn ninety_identical_samples_over_47_hours_are_static() {
    assert_eq!(STATIC_MIN_SAMPLES, 90);
    assert_eq!(STATIC_MIN_SPAN_SECS, 47 * 3600);
    assert_eq!(STATIC_WINDOW_SECS, 48 * 3600);
    let (_app, pool) = app_with_pool().await;
    let a = insert(&pool, "frozen").await;
    // 89 samples covering 47.7 hours: one too few.
    samples_every(&pool, a, &[71; 89], 1950).await;
    assert_eq!(static_of(&pool, "frozen").await, (Some(71), false), "89");
    // 90 samples every 30 minutes cover only 44.5 hours: a quiet night isn't static.
    samples_every(&pool, a, &[71; 90], 1800).await;
    assert_eq!(
        static_of(&pool, "frozen").await,
        (Some(71), false),
        "44.5 h"
    );
    // Exactly 90 covering 47 hours.
    samples(&pool, a, &[71; 90]).await;
    assert_eq!(
        static_of(&pool, "frozen").await,
        (Some(71), true),
        "90 over 47 h"
    );
}

#[tokio::test]
async fn a_static_count_recovers_as_soon_as_it_changes() {
    let (_app, pool) = app_with_pool().await;
    let a = insert(&pool, "frozen").await;
    let mut v = vec![71; 91];
    samples(&pool, a, &v).await;
    assert_eq!(static_of(&pool, "frozen").await, (Some(71), true));
    // One new sample with a different value: not static any more.
    v.insert(0, 72);
    samples(&pool, a, &v).await;
    assert_eq!(static_of(&pool, "frozen").await, (Some(72), false));
    // A change about 40 hours ago is still inside the window.
    let mut w = vec![72; 76];
    w.extend([5; 15]);
    samples(&pool, a, &w).await;
    assert_eq!(static_of(&pool, "frozen").await, (Some(72), false));
    // Once the window holds only 72s, it's static again.
    samples(&pool, a, &[72; 91]).await;
    assert_eq!(static_of(&pool, "frozen").await, (Some(72), true));
}

#[tokio::test]
async fn zero_is_never_static() {
    let (_app, pool) = app_with_pool().await;
    let a = insert(&pool, "empty").await;
    samples(&pool, a, &[0; 91]).await;
    assert_eq!(static_of(&pool, "empty").await, (Some(0), false));
}

#[tokio::test]
async fn static_counts_are_left_out_of_the_total_and_sort_last() {
    let (app, pool) = app_with_pool().await;
    let frozen = insert(&pool, "frozen").await;
    let busy = insert(&pool, "busy").await;
    let quiet = insert(&pool, "quiet").await;
    insert(&pool, "silent").await; // no MSSP at all
    samples(&pool, frozen, &[500; 91]).await;
    let mut b = vec![40; 91];
    b[3] = 41;
    samples(&pool, busy, &b).await;
    let mut q = vec![3; 91];
    q[5] = 2;
    samples(&pool, quiet, &q).await;

    let (_, body) = get(&app, "/api/status.json", &[]).await;
    let j: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        j["online_total"], 43,
        "the static 500 isn't counted: {body}"
    );
    assert_eq!(j["apps"]["frozen"]["players"], 500, "it is still shown");
    assert_eq!(j["apps"]["frozen"]["players_static"], true);
    assert!(j["apps"]["busy"].get("players_static").is_none());

    // The default sort is players: the static app ranks with the apps that report none.
    let (_, html) = get(&app, "/", &[]).await;
    let order: Vec<String> = rows(&html).into_iter().map(|(s, _)| s).collect();
    let pos = |s: &str| order.iter().position(|o| o == s).unwrap();
    assert!(pos("busy") < pos("quiet"), "{order:?}");
    assert!(pos("quiet") < pos("frozen"), "{order:?}");
    // Dimmed, with the tooltip.
    let cell = html
        .split("data-slug=\"frozen\"")
        .nth(1)
        .and_then(|r| r.split("class=\"pl").nth(1))
        .unwrap();
    assert!(cell.starts_with(" ps\""), "{}", &cell[..80]);
    assert!(cell.contains("title=\"This count hasn't changed in 48 hours and may not be live\""));
    let busy_cell = html
        .split("data-slug=\"busy\"")
        .nth(1)
        .and_then(|r| r.split("class=\"pl").nth(1))
        .unwrap();
    assert!(busy_cell.starts_with('"'), "not dimmed");
}

#[tokio::test]
async fn static_apps_are_left_out_of_the_directory_daily_figures() {
    use ttyd::db::probe::aggregate_daily;
    let (_app, pool) = app_with_pool().await;
    let frozen = insert(&pool, "frozen").await;
    let busy = insert(&pool, "busy").await;
    let t = now();
    let yesterday = t.div_euclid(86400) * 86400 - 86400;
    // 48 hours of samples ending at the end of yesterday: frozen always 500, busy
    // alternating 10 and 30 (23 of each within yesterday).
    for i in 0..91 {
        let at = yesterday + 86400 - 60 - i * STEP;
        for (app, p) in [(frozen, 500), (busy, if i % 2 == 0 { 10 } else { 30 })] {
            sqlx::query(
                "INSERT INTO player_samples (app_id, sampled_at, players) VALUES (?, ?, ?)",
            )
            .bind(app)
            .bind(at)
            .bind(p)
            .execute(&pool)
            .await
            .unwrap();
        }
    }
    aggregate_daily(&pool, t, true).await.unwrap();
    let (avg, peak): (f64, i64) =
        sqlx::query_as("SELECT players_avg, players_peak FROM directory_daily WHERE day = ?")
            .bind(ttyd::domain::text::ymd(yesterday))
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!((avg - 20.0).abs() < 1e-9, "only busy's average: {avg}");
    assert!(
        (10..=30).contains(&peak),
        "only busy's busiest hour: {peak}"
    );
}
