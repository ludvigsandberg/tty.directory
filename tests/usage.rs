//! 0.3.7: aggregated usage counters (D61) and server-side page views for GoatCounter (D60).
//! Counters increment; the unique-client hash rotates daily; no IP is stored anywhere; only
//! real navigations to public pages are reported; a page answers normally with GoatCounter
//! down.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use tower::ServiceExt;

use ttyd::config::Config;
use ttyd::db::{self, OpenMode, usage};
use ttyd::web::pageviews::{Reporter, View};
use ttyd::web::{AppState, assets::Assets, router};

const DAY: i64 = 86400;
const T: i64 = 1_800_000_000; // a fixed "now"

async fn pool() -> (tempfile::TempDir, sqlx::SqlitePool) {
    let dir = tempfile::tempdir().unwrap();
    // write-lint: `dir` is the tempdir just made.
    let pool = db::open(&dir.path().join("t.sqlite"), OpenMode::Create)
        .await
        .unwrap();
    db::migrate(&pool).await.unwrap();
    (dir, pool)
}

async fn day_row(pool: &sqlx::SqlitePool, day: &str) -> (i64, i64, i64, i64) {
    sqlx::query_as("SELECT sessions, ssh, telnet, unique_clients FROM terminal_daily WHERE day = ?")
        .bind(day)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn sessions_are_counted_with_daily_unique_clients() {
    let (_d, pool) = pool().await;
    let a: IpAddr = "203.0.113.7".parse().unwrap();
    let b: IpAddr = "2001:db8::42".parse().unwrap();
    usage::record_session(&pool, T, a, "ssh").await.unwrap();
    usage::record_session(&pool, T + 60, a, "telnet")
        .await
        .unwrap();
    usage::record_session(&pool, T + 120, b, "ssh")
        .await
        .unwrap();
    // The same IPv4 address seen as IPv4-mapped IPv6 is the same client.
    let mapped: IpAddr = "::ffff:203.0.113.7".parse().unwrap();
    usage::record_session(&pool, T + 180, mapped, "ssh")
        .await
        .unwrap();
    let today = ttyd::domain::text::ymd(T);
    assert_eq!(day_row(&pool, &today).await, (4, 3, 1, 2));

    // The next day: a new salt, yesterday's salt and hashes gone, the same client counted
    // again (days can't be linked), and yesterday's totals kept.
    let salt1: Vec<u8> = sqlx::query_scalar("SELECT salt FROM usage_salt")
        .fetch_one(&pool)
        .await
        .unwrap();
    let hashes1: Vec<Vec<u8>> = sqlx::query_scalar("SELECT client FROM usage_clients_today")
        .fetch_all(&pool)
        .await
        .unwrap();
    usage::record_session(&pool, T + DAY, a, "ssh")
        .await
        .unwrap();
    let tomorrow = ttyd::domain::text::ymd(T + DAY);
    assert_eq!(day_row(&pool, &tomorrow).await, (1, 1, 0, 1));
    assert_eq!(day_row(&pool, &today).await, (4, 3, 1, 2), "kept");
    let salts: Vec<(String, Vec<u8>)> = sqlx::query_as("SELECT day, salt FROM usage_salt")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(salts.len(), 1, "only today's salt exists");
    assert_eq!(salts[0].0, tomorrow);
    assert_ne!(salts[0].1, salt1, "a fresh random salt");
    let hashes2: Vec<(String, Vec<u8>)> =
        sqlx::query_as("SELECT day, client FROM usage_clients_today")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(hashes2.len(), 1, "yesterday's hashes deleted");
    assert_eq!(hashes2[0].0, tomorrow);
    assert!(
        !hashes1.contains(&hashes2[0].1),
        "the same IP hashes differently on another day"
    );
}

/// Every value in every table, hex-encoded (text, numbers and blobs alike), for searching.
async fn everything(pool: &sqlx::SqlitePool) -> String {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let mut all = String::new();
    for t in tables {
        let cols: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT name FROM pragma_table_info('{t}')"
        )))
        .fetch_all(pool)
        .await
        .unwrap();
        for c in cols {
            // Test-only SQL from the schema's own table and column names.
            let vals: Vec<Option<String>> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                "SELECT hex(\"{c}\") FROM \"{t}\""
            )))
            .fetch_all(pool)
            .await
            .unwrap();
            for h in vals {
                all.push_str(&h.unwrap_or_default());
                all.push('\n');
            }
        }
    }
    all
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02X}")).collect()
}

async fn trusted_app(pool: &sqlx::SqlitePool, extra: &[(&str, &str)]) -> axum::Router {
    let mut map: HashMap<String, String> = [
        ("TTYD_TRUSTED_PROXIES", "0.0.0.0"),
        ("TTYD_BASE_URL", "https://tty.directory"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    for (k, v) in extra {
        map.insert(k.to_string(), v.to_string());
    }
    let config = Config::from_lookup(|k| map.get(k).cloned()).unwrap();
    router(AppState::new(
        pool.clone(),
        Arc::new(config),
        Arc::new(Assets::embedded()),
        None,
    ))
}

async fn send(r: &axum::Router, method: Method, uri: &str, headers: &[(&str, &str)]) -> StatusCode {
    let mut req = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    r.clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap()
        .status()
}

async fn insert_app(pool: &sqlx::SqlitePool, slug: &str) {
    sqlx::query(
        "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, multi_user, created_at, updated_at, live_at)
         VALUES (?, ?, 'mud', 'open', 'telnet', ? || '.example', 4000, 'live', 1, 0, 0, 0)",
    )
    .bind(slug)
    .bind(slug)
    .bind(slug)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn copies_are_counted_per_listing_per_day_from_our_pages_only() {
    let (_d, pool) = pool().await;
    insert_app(&pool, "mud").await;
    let r = trusted_app(&pool, &[]).await;
    let ip = ("x-forwarded-for", "198.51.100.23");
    let same = ("sec-fetch-site", "same-origin");
    for _ in 0..3 {
        assert_eq!(
            send(&r, Method::POST, "/api/copy/mud", &[ip, same]).await,
            StatusCode::NO_CONTENT
        );
    }
    // Another site posting, or a listing that doesn't exist: answered, not counted.
    send(
        &r,
        Method::POST,
        "/api/copy/mud",
        &[ip, ("sec-fetch-site", "cross-site")],
    )
    .await;
    send(
        &r,
        Method::POST,
        "/api/copy/mud",
        &[ip, ("origin", "https://evil.example")],
    )
    .await;
    send(&r, Method::POST, "/api/copy/nope", &[ip, same]).await;
    // An old browser without Sec-Fetch-Site but with our Origin counts.
    send(
        &r,
        Method::POST,
        "/api/copy/mud",
        &[ip, ("origin", "https://tty.directory")],
    )
    .await;
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT a.slug, c.copies FROM copies_daily c JOIN apps a ON a.id = c.app_id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(rows, [("mud".to_string(), 4)]);
    let top = usage::top_copied(&pool, ttyd::domain::now(), 30, 10)
        .await
        .unwrap();
    assert_eq!(top[0].copies, 4);

    // And no IP was written anywhere.
    usage::record_session(
        &pool,
        ttyd::domain::now(),
        "198.51.100.23".parse().unwrap(),
        "ssh",
    )
    .await
    .unwrap();
    let all = everything(&pool).await;
    // As text, and as the four raw address bytes (C6 33 64 17).
    for needle in [hex("198.51.100.23"), "C6336417".to_string()] {
        let needle = needle.as_str();
        assert!(!all.contains(needle), "an IP was stored: {needle}");
    }
}

fn reporting(pool: &sqlx::SqlitePool) -> (axum::Router, tokio::sync::mpsc::Receiver<View>) {
    let (reporter, rx) = Reporter::for_tests(64);
    let map: HashMap<String, String> = [
        ("TTYD_TRUSTED_PROXIES", "0.0.0.0"),
        ("TTYD_BASE_URL", "https://tty.directory"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let config = Config::from_lookup(|k| map.get(k).cloned()).unwrap();
    let state = AppState::new(
        pool.clone(),
        Arc::new(config),
        Arc::new(Assets::embedded()),
        None,
    )
    .with_pageviews(reporter);
    (router(state), rx)
}

const NAV: [(&str, &str); 3] = [
    ("sec-fetch-mode", "navigate"),
    ("sec-fetch-dest", "document"),
    ("x-forwarded-for", "192.0.2.77"),
];

#[tokio::test]
async fn only_real_navigations_to_public_pages_are_reported() {
    let (_d, pool) = pool().await;
    insert_app(&pool, "mud").await;
    let (r, mut rx) = reporting(&pool);
    let with = |extra: &[(&'static str, &'static str)]| {
        let mut h = NAV.to_vec();
        h.extend_from_slice(extra);
        h
    };
    // Counted: the home page (with a query, sent without it) and an app page from another site.
    send(&r, Method::GET, "/?q=dragons", &NAV).await;
    send(
        &r,
        Method::GET,
        "/a/mud",
        &with(&[
            ("referer", "https://news.example/item?id=1"),
            ("user-agent", "Mozilla/5.0 Test"),
        ]),
    )
    .await;
    // Not counted: no Sec-Fetch headers, fetches (fragment, chart swap, live refresh), HEAD,
    // a redirect, a 404, admin/owner/login pages, JSON and feeds.
    send(&r, Method::GET, "/", &[("x-forwarded-for", "192.0.2.77")]).await;
    let fetch = [("sec-fetch-mode", "cors"), ("sec-fetch-dest", "empty")];
    send(&r, Method::GET, "/a/mud/fragment", &fetch).await;
    send(&r, Method::GET, "/a/mud/fragment", &NAV).await;
    send(&r, Method::GET, "/a/mud/chart?range=7d", &NAV).await;
    send(&r, Method::GET, "/api/status.json", &fetch).await;
    send(&r, Method::GET, "/api/status.json", &NAV).await;
    send(&r, Method::HEAD, "/", &NAV).await;
    assert_eq!(
        send(&r, Method::GET, "/random", &NAV).await.as_u16() / 100,
        3
    );
    assert_eq!(
        send(&r, Method::GET, "/a/nope", &NAV).await,
        StatusCode::NOT_FOUND
    );
    for p in [
        "/admin",
        "/me",
        "/submit",
        "/login",
        "/a/mud/edit",
        "/a/mud/claim",
        "/listings.json",
        "/feed.atom",
    ] {
        send(&r, Method::GET, p, &NAV).await;
    }
    send(&r, Method::GET, "/", &with(&[("sec-purpose", "prefetch")])).await;

    let mut views = Vec::new();
    while let Ok(v) = rx.try_recv() {
        views.push(v);
    }
    assert_eq!(
        views,
        [
            View {
                path: "/".into(),
                referrer: None,
                user_agent: String::new(),
                ip: "192.0.2.77".into()
            },
            View {
                path: "/a/mud".into(),
                referrer: Some("https://news.example/item".into()),
                user_agent: "Mozilla/5.0 Test".into(),
                ip: "192.0.2.77".into()
            },
        ]
    );
}

#[tokio::test]
async fn pages_answer_normally_with_goatcounter_down() {
    let (_d, pool) = pool().await;
    insert_app(&pool, "mud").await;
    // A loopback port nothing listens on.
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let addr = format!("127.0.0.1:{port}");
    let r = trusted_app(
        &pool,
        &[
            ("TTYD_GOATCOUNTER_ADDR", addr.as_str()),
            ("TTYD_GOATCOUNTER_HOST", "stats.tty.directory"),
            ("TTYD_GOATCOUNTER_TOKEN", "abc123"),
        ],
    )
    .await;
    let start = Instant::now();
    for _ in 0..50 {
        assert_eq!(send(&r, Method::GET, "/", &NAV).await, StatusCode::OK);
        assert_eq!(send(&r, Method::GET, "/a/mud", &NAV).await, StatusCode::OK);
    }
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn goatcounter_config_is_all_or_nothing_and_loopback_only() {
    let cfg = |pairs: &[(&str, &str)]| {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Config::from_lookup(|k| m.get(k).cloned())
    };
    assert!(cfg(&[]).unwrap().goatcounter.is_none());
    assert!(
        cfg(&[("TTYD_GOATCOUNTER_ADDR", "127.0.0.1:8081")]).is_err(),
        "all three or none"
    );
    let ok = cfg(&[
        ("TTYD_GOATCOUNTER_ADDR", "127.0.0.1:8081"),
        ("TTYD_GOATCOUNTER_HOST", "stats.tty.directory"),
        ("TTYD_GOATCOUNTER_TOKEN", "abc123"),
    ])
    .unwrap();
    assert!(
        !format!("{:?}", ok.goatcounter).contains("abc123"),
        "the token is never printed"
    );
    assert!(
        cfg(&[
            ("TTYD_GOATCOUNTER_ADDR", "203.0.113.5:8081"),
            ("TTYD_GOATCOUNTER_HOST", "stats.tty.directory"),
            ("TTYD_GOATCOUNTER_TOKEN", "abc123"),
        ])
        .is_err(),
        "loopback only"
    );
}
