//! M9: findability (D35), privacy page, security headers, request limits.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

use crate::common::*;
use ttyd::config::Config;
use ttyd::db::{self, OpenMode};
use ttyd::web::assets::Assets;
use ttyd::web::{AppState, router};

/// A DB-backed app plus its pool, for inserting rows.
async fn db_app() -> (TestApp, sqlx::SqlitePool) {
    let dir = tempfile::tempdir().unwrap();
    let pool = db::open(&dir.path().join("t.sqlite"), OpenMode::Create)
        .await
        .unwrap();
    db::migrate(&pool).await.unwrap();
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
    );
    (
        TestApp {
            router: router(state),
            _dir: dir,
        },
        pool,
    )
}

async fn insert(pool: &sqlx::SqlitePool, slug: &str, name: &str, state: &str, host: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO apps (slug, name, tagline, kind, access, protocol, host, port, state, multi_user,
                           created_at, updated_at, live_at)
         VALUES (?, ?, 'A tagline', 'mud', 'open', 'telnet', ?, 4000, ?, 1, 0, 1800000000, 0) RETURNING id",
    )
    .bind(slug)
    .bind(name)
    .bind(host)
    .bind(state)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// The JSON inside `<script type="application/ld+json">…</script>`.
fn json_ld(html: &str) -> Value {
    let start = html
        .find(r#"<script type="application/ld+json">"#)
        .expect("a JSON-LD block")
        + r#"<script type="application/ld+json">"#.len();
    let end = start + html[start..].find("</script>").unwrap();
    serde_json::from_str(&html[start..end]).expect("valid JSON")
}

#[tokio::test]
async fn security_headers_on_every_kind_of_response() {
    let app = fake_app().await;
    for uri in [
        "/",
        "/a/aardwolf",
        "/privacy",
        "/listings.json",
        "/robots.txt",
        "/sitemap.xml",
        "/api/status.json",
        "/nope",
    ] {
        let (resp, _) = get(&app, uri, &[]).await;
        let h = resp.headers();
        assert_eq!(h[header::CONTENT_SECURITY_POLICY], ttyd::web::CSP, "{uri}");
        assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff", "{uri}");
        assert_eq!(
            h["permissions-policy"],
            ttyd::web::PERMISSIONS_POLICY,
            "{uri}"
        );
        assert_eq!(h["cross-origin-opener-policy"], "same-origin", "{uri}");
        assert_eq!(
            h[header::REFERRER_POLICY],
            "strict-origin-when-cross-origin",
            "{uri}"
        );
    }
}

#[tokio::test]
async fn oversized_bodies_are_refused() {
    let app = fake_app().await;
    let body = "x=".to_string() + &"a".repeat(ttyd::web::MAX_BODY + 1);
    let resp = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/submit")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn privacy_page_says_what_and_how_long() {
    let app = fake_app().await;
    let (resp, body) = get(&app, "/privacy", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    for needle in [
        "never written down",
        "ttyd_session",
        "ttyd_oauth",
        "Login sessions: 30 days.",
        // 0.3.0: the raw window and the daily history, as db::probe::retention has them.
        "Individual checks and player counts: 7 days.",
        "kept as long as the listing exists, deleted with it.",
        // 0.3.0: the greeting and its history (db::preview, db::greeting).
        "captured at most once a day",
        "one, up to 50, with when it was first and last seen): as long as the listing exists.",
        "owners can turn capture off, which deletes them all",
        // D48: probe history and the listing change log.
        "SSH version and host key fingerprint, telnet options): every distinct value, as long as",
        "with the GitHub login of who made",
        "the entries stay without your login.",
        "Backups: at most 30 days.",
        "within 30 days",
        "Delete account",
        "CC BY 4.0",
        "IMY",
    ] {
        assert!(body.contains(needle), "missing {needle:?}");
    }
    assert_eq!(
        ttyd::db::probe::RAW_DAYS,
        7,
        "the privacy page's raw window above is the code's"
    );
    assert_eq!(
        ttyd::db::preview::CAPTURE_EVERY_SECS,
        86400,
        "the privacy page's \"at most once a day\" is the code's"
    );
    assert_eq!(
        ttyd::db::greeting::MAX_VERSIONS,
        50,
        "the privacy page's \"up to 50\" is the code's"
    );
    assert!(!body.contains("400 days") && !body.contains("48 hours"));
    assert!(body.contains("<link rel=\"canonical\" href=\"http://localhost:8080/privacy\">"));
}

#[tokio::test]
async fn licence_in_the_footer_and_about() {
    let app = fake_app().await;
    for uri in ["/", "/about", "/a/aardwolf", "/privacy", "/nope"] {
        let (_, body) = get(&app, uri, &[]).await;
        assert!(
            body.contains(
                "Listing data: <a href=\"https://creativecommons.org/licenses/by/4.0/\" rel=\"license\">CC BY 4.0</a>"
            ),
            "{uri}"
        );
        assert!(body.contains("href=\"/listings.json\""), "{uri}");
    }
    let (_, about) = get(&app, "/about", &[]).await;
    assert!(about.contains("Using the data"));
    assert!(about.contains("/llms.txt"));
    let (_, feed) = get(&app, "/feed.atom", &[]).await;
    assert!(feed.contains("<rights>Listing data: CC BY 4.0"));
}

#[tokio::test]
async fn robots_and_llms_txt() {
    let app = fake_app().await;
    let (resp, robots) = get(&app, "/robots.txt", &[]).await;
    assert!(
        resp.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/plain")
    );
    assert!(robots.contains("User-agent: *\nAllow: /\n"));
    assert!(robots.contains("Sitemap: http://localhost:8080/sitemap.xml"));
    let (_, llms) = get(&app, "/llms.txt", &[]).await;
    assert!(llms.starts_with("# tty.directory\n"));
    assert!(llms.contains("http://localhost:8080/listings.json"));
    assert!(llms.contains("CC BY 4.0"));
}

#[tokio::test]
async fn sitemap_lists_exactly_the_public_listings() {
    let (app, pool) = db_app().await;
    insert(&pool, "live-one", "Live One", "live", "a.example").await;
    insert(&pool, "sleepy", "Sleepy", "dormant", "b.example").await;
    for (slug, state, host) in [
        ("checking", "verifying", "c.example"),
        ("nope", "rejected", "d.example"),
        ("secret", "hidden", "e.example"),
    ] {
        insert(&pool, slug, slug, state, host).await;
    }
    let (resp, xml) = get(&app, "/sitemap.xml", &[]).await;
    assert!(
        resp.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("application/xml")
    );
    // Well-formed XML.
    let mut r = quick_xml::Reader::from_str(&xml);
    loop {
        match r.read_event() {
            Ok(quick_xml::events::Event::Eof) => break,
            Ok(_) => {}
            Err(e) => panic!("sitemap isn't well-formed: {e}"),
        }
    }
    let locs: Vec<String> = xml
        .split("<loc>")
        .skip(1)
        .map(|s| s.split("</loc>").next().unwrap().to_string())
        .collect();
    let apps: HashSet<&str> = locs
        .iter()
        .filter_map(|l| l.strip_prefix("https://tty.directory/a/"))
        .collect();
    assert_eq!(apps, HashSet::from(["live-one", "sleepy"]));
    assert!(locs.contains(&"https://tty.directory/privacy".to_string()));
    assert!(
        xml.contains("<lastmod>2027-01-15T08:00:00Z</lastmod>"),
        "{xml}"
    );
}

#[tokio::test]
async fn listings_json_is_the_public_list_with_status_and_licence() {
    let (app, pool) = db_app().await;
    let id = insert(&pool, "live-one", "Live One", "live", "a.example").await;
    insert(&pool, "sleepy", "Sleepy", "dormant", "b.example").await;
    insert(&pool, "secret", "Secret", "hidden", "e.example").await;
    // A banned submitter's listing is hidden from the list, so from the export too (D20).
    let banned = db::users::upsert_on_login(&pool, 9, "spammer", 0, false, 0)
        .await
        .unwrap();
    sqlx::query("UPDATE users SET is_banned = 1 WHERE id = ?")
        .bind(banned)
        .execute(&pool)
        .await
        .unwrap();
    let spam = insert(&pool, "spam", "Spam", "live", "s.example").await;
    sqlx::query("UPDATE apps SET submitted_by = ? WHERE id = ?")
        .bind(banned)
        .bind(spam)
        .execute(&pool)
        .await
        .unwrap();
    // An owner, whose login must not be exported (M9 point 3).
    let owner = db::users::upsert_on_login(&pool, 10, "octo", 0, false, 0)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE apps SET owner_id = ?, owner_verified_at = 1, submitted_by = ? WHERE id = ?",
    )
    .bind(owner)
    .bind(owner)
    .bind(id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app_status (app_id, status, consecutive_failures, last_checked_at, status_since)
         VALUES (?, 'up', 0, 1800000300, 1800000000)",
    )
    .bind(id)
    .execute(&pool)
    .await
    .unwrap();

    let (resp, body) = get(&app, "/listings.json", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CACHE_CONTROL], "public, max-age=60");
    let doc: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(doc["license"]["name"], "CC BY 4.0");
    assert_eq!(
        doc["license"]["url"],
        "https://creativecommons.org/licenses/by/4.0/"
    );
    assert_eq!(doc["count"], 2);
    let by: HashMap<String, &Value> = doc["listings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| (l["slug"].as_str().unwrap().to_string(), l))
        .collect();
    assert_eq!(
        by.keys().cloned().collect::<HashSet<_>>(),
        HashSet::from(["live-one".to_string(), "sleepy".to_string()])
    );
    let l = by["live-one"];
    assert_eq!(l["status"], "up");
    assert_eq!(l["last_checked_at"], "2027-01-15T08:05:00Z");
    assert_eq!(l["connect"], "telnet a.example 4000");
    assert_eq!(l["url"], "https://tty.directory/a/live-one");
    assert_eq!(l["verified_owner"], true);
    // Every listing has status and last_checked_at keys (null before the first check).
    for l in by.values() {
        assert!(l.get("status").is_some() && l.get("last_checked_at").is_some());
    }
    assert_eq!(by["sleepy"]["status"], "unknown");
    assert!(by["sleepy"]["last_checked_at"].is_null());
    // No logins anywhere in the export.
    assert!(!body.contains("octo") && !body.contains("spammer"));
}

#[tokio::test]
async fn listings_json_is_rate_limited() {
    let app = fake_app().await;
    let mut last = StatusCode::OK;
    for i in 0..=ttyd::web::rate_limit::EXPORT_PER_HOUR {
        let (resp, _) = get(&app, "/listings.json", &[]).await;
        last = resp.status();
        if i < ttyd::web::rate_limit::EXPORT_PER_HOUR {
            assert_eq!(last, StatusCode::OK, "request {i}");
        }
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn json_ld_on_app_pages_and_the_directory() {
    let app = fake_app().await;
    let (_, page) = get(&app, "/a/aardwolf", &[]).await;
    let ld = json_ld(&page);
    assert_eq!(ld["@context"], "https://schema.org");
    assert_eq!(ld["@type"], "SoftwareApplication");
    assert_eq!(ld["name"], "Aardwolf");
    assert_eq!(ld["url"], "http://localhost:8080/a/aardwolf");
    let props: HashMap<&str, &Value> = ld["additionalProperty"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["name"].as_str().unwrap(), &p["value"]))
        .collect();
    for k in [
        "protocol",
        "host",
        "port",
        "connect",
        "status",
        "last_checked_at",
    ] {
        assert!(props.contains_key(k), "missing {k}");
    }
    assert_eq!(
        ld["isPartOf"]["license"],
        "https://creativecommons.org/licenses/by/4.0/"
    );

    for uri in ["/", "/about"] {
        let (_, body) = get(&app, uri, &[]).await;
        let ld = json_ld(&body);
        assert_eq!(ld["@type"], "Dataset", "{uri}");
        assert_eq!(
            ld["license"],
            "https://creativecommons.org/licenses/by/4.0/"
        );
        assert_eq!(
            ld["distribution"][0]["contentUrl"],
            "http://localhost:8080/listings.json"
        );
    }
}

#[tokio::test]
async fn json_ld_survives_hostile_names() {
    let (app, pool) = db_app().await;
    insert(
        &pool,
        "evil",
        "</script><script>alert(1)</script><!--",
        "live",
        "x.example",
    )
    .await;
    let (resp, page) = get(&app, "/a/evil", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(!page.contains("<script>alert(1)"), "no breakout");
    // Exactly one script element besides app.js, and it's the data block.
    assert_eq!(page.matches("<script").count(), 2);
    let ld = json_ld(&page);
    assert_eq!(ld["name"], "</script><script>alert(1)</script><!--");
}

#[tokio::test]
async fn uptime_needs_24_hours_of_checks() {
    // Design tweak: no 30-day uptime until the app has at least 24 hours of checks, in the
    // list, the export and the expanded row alike.
    let (app, pool) = db_app().await;
    let young = insert(&pool, "young", "Young", "live", "y.example").await;
    let old = insert(&pool, "old", "Old", "live", "o.example").await;
    let now = ttyd::domain::now();
    for (id, first) in [(young, now - 3600), (old, now - 2 * 86400)] {
        for t in [first, now - 60] {
            sqlx::query(
                "INSERT INTO checks (app_id, checked_at, ok, latency_ms) VALUES (?, ?, 1, 10)",
            )
            .bind(id)
            .bind(t)
            .execute(&pool)
            .await
            .unwrap();
        }
    }
    ttyd::db::probe::aggregate_daily(&pool, now, false)
        .await
        .unwrap();
    let rows = ttyd::db::listing::load(&pool, now, 0).await.unwrap();
    let up = |slug: &str| rows.iter().find(|r| r.slug == slug).unwrap().uptime30;
    assert_eq!(up("young"), None, "an hour of checks: no uptime yet");
    assert!(up("old").is_some(), "two days of checks: uptime shown");

    let (_, body) = get(&app, "/listings.json", &[]).await;
    let doc: Value = serde_json::from_str(&body).unwrap();
    let by: HashMap<&str, &Value> = doc["listings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| (l["slug"].as_str().unwrap(), l))
        .collect();
    assert!(by["young"]["uptime_30d_percent"].is_null());
    assert!(by["old"]["uptime_30d_percent"].is_number());

    // The expanded row's history chart follows the same rule (0.3.0).
    let (_, page) = get(&app, "/a/young", &[]).await;
    assert!(
        page.contains(
            "data-default=\"New · checked for less than a day\">New · checked for less than a day<"
        ),
        "{page}"
    );
    let (_, page) = get(&app, "/a/old", &[]).await;
    assert!(page.contains("% uptime\">") && !page.contains(">New · checked"));
}

#[tokio::test]
async fn zero_likes_read_as_no_likes_yet() {
    // Design tweak: the list row is empty at zero; the app page says it in words.
    let (app, pool) = db_app().await;
    insert(&pool, "quiet", "Quiet", "live", "q.example").await;
    let (_, page) = get(&app, "/a/quiet", &[]).await;
    assert!(
        page.contains("<span class=\"lkn\">No likes yet</span>"),
        "{page}"
    );
    let (_, list) = get(&app, "/", &[]).await;
    assert!(list.contains("<span class=\"lkc\"></span><span class=\"sr\">No likes</span>"));
}

#[tokio::test]
async fn restored_backup_serves() {
    // M9 acceptance (your point 2d), in-process: back up, restore into a scratch directory,
    // check integrity, and serve from the restored file. (The same with the real binary and
    // Docker is in PROGRESS.md.)
    let live = tempfile::tempdir().unwrap();
    let pool = db::open(&live.path().join("ttyd.sqlite"), OpenMode::Create)
        .await
        .unwrap();
    db::migrate(&pool).await.unwrap();
    insert(&pool, "survivor", "Survivor", "live", "s.example").await;
    let out = ttyd::backup::run(&pool, &live.path().join("backups"), 14, 1_800_000_000)
        .await
        .unwrap();

    let scratch = tempfile::tempdir().unwrap();
    let restored = scratch.path().join("ttyd.sqlite");
    std::fs::copy(&out.path, &restored).unwrap();
    ttyd::backup::integrity_check(&restored).await.unwrap();
    let rpool = db::open(&restored, OpenMode::Create).await.unwrap();
    db::migrate(&rpool).await.unwrap(); // what `serve` does on start: a no-op here
    let config = Config::from_lookup(|_| None).unwrap();
    let app = router(AppState::new(
        rpool,
        Arc::new(config),
        Arc::new(Assets::embedded()),
        None,
    ));
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/a/survivor")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    assert!(String::from_utf8_lossy(&body).contains("Survivor"));
}

#[tokio::test]
async fn the_seed_sources_are_credited() {
    // 0.3.2: mu*index (CC BY 4.0, attribution "MUIndex") and LociTerm (permission).
    let app = fake_app().await;
    let (_, about) = get(&app, "/about", &[]).await;
    assert!(about.contains(">mu*index</a>") && about.contains(">LociTerm</a>"));
    assert!(about.contains("https://github.com/SharpMUSH/MUIndex"));
    let (_, llms) = get(&app, "/llms.txt", &[]).await;
    assert!(llms.contains(ttyd::web::findability::SEED_CREDIT));
    let (_, export) = get(&app, "/listings.json", &[]).await;
    let v: serde_json::Value = serde_json::from_str(&export).unwrap();
    assert_eq!(v["credits"], ttyd::web::findability::SEED_CREDIT);
}
