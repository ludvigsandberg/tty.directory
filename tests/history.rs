//! 0.3.0: the expanded listing's history chart. The range links work without JS (the app
//! page takes `?range=`), the chart endpoint is public, cached and 404s for anything that
//! isn't a public listing, and empty or too-short ranges aren't offered.

use axum::http::{StatusCode, header};

use crate::common::*;

fn current_range(body: &str) -> Option<String> {
    let at = body.find("data-range-chart=")?;
    let fig = &body[at..];
    let fig = &fig[..fig.find("</figure>")?];
    let cur = fig.split("aria-current=\"true\">").nth(1)?;
    Some(cur[..cur.find('<')?].to_string())
}

#[tokio::test]
async fn range_links_work_without_js() {
    let app = fake_app().await;
    // The fragment and the app page default to 24h.
    let (_, frag) = get(&app, "/a/aardwolf/fragment", &[]).await;
    assert_eq!(current_range(&frag).as_deref(), Some("24h"), "{frag}");
    assert!(frag.contains("href=\"/a/aardwolf?range=7d\""));
    for (q, want, label) in [
        ("7d", "7d", "Players · 7 days"),
        ("30d", "30d", "Players · 30 days"),
        ("1y", "1y", "Players · 1 year"),
        ("bogus", "24h", "Players · 24 h"),
    ] {
        let (resp, page) = get(&app, &format!("/a/aardwolf?range={q}"), &[]).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(current_range(&page).as_deref(), Some(want), "?range={q}");
        assert!(page.contains(label), "?range={q}: {label}");
    }
    // An app without player counts: the uptime bars alone.
    let (_, ssh) = get(&app, "/a/pixelwar?range=30d", &[]).await;
    assert!(ssh.contains("Uptime · 30 days") && !ssh.contains("polyline"));
}

#[tokio::test]
async fn the_chart_endpoint_is_cacheable_and_public_only() {
    let app = fake_app().await;
    let (resp, body) = get(&app, "/a/aardwolf/chart?range=7d", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CACHE_CONTROL], "public, max-age=60");
    assert!(body.starts_with("<figure class=\"chart range\""), "{body}");
    assert_eq!(current_range(&body).as_deref(), Some("7d"));
    // Hourly buckets for 7 days: 168 bars, each with its own title.
    assert_eq!(body.matches("<rect ").count(), 168);
    for slug in ["nope", "../etc"] {
        let (resp, _) = get(&app, &format!("/a/{slug}/chart"), &[]).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND, "{slug}");
    }
}

#[tokio::test]
async fn ranges_without_data_are_not_offered() {
    // A real database: an app with only an hour of checks offers 24h alone (no picker), and
    // asking for a longer range shows 24h.
    let (app, pool) = app_with_pool().await;
    let pool = &pool;
    let now = ttyd::domain::now();
    sqlx::query(
        "INSERT INTO apps (id, slug, name, kind, access, protocol, host, port, state, created_at, updated_at, live_at, multi_user)
         VALUES (1, 'young', 'Young', 'app', 'open', 'ssh', 'young.example', 22, 'live', 0, 0, ?, 1)",
    )
    .bind(now - 3600)
    .execute(pool)
    .await
    .unwrap();
    for t in [now - 3000, now - 1500] {
        sqlx::query("INSERT INTO checks (app_id, checked_at, ok) VALUES (1, ?, 1)")
            .bind(t)
            .execute(pool)
            .await
            .unwrap();
    }
    let (_, page) = get(&app, "/a/young?range=all", &[]).await;
    assert!(page.contains("Uptime · 24 h"), "{page}");
    assert!(
        !page.contains("class=\"tabs ranges\""),
        "one range: no picker"
    );
    let (_, none) = get(&app, "/a/young/chart?range=7d", &[]).await;
    assert!(none.contains("Uptime · 24 h"));
}
