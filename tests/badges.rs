//! Status badges (M9.8, D42): `/badge/<slug>.svg` and `/badge/<slug>.json`.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

use crate::common::*;
use ttyd::config::Config;
use ttyd::db::{self, OpenMode};
use ttyd::web::assets::Assets;
use ttyd::web::badge;
use ttyd::web::{AppState, router};

/// The message part of a badge SVG (the second `<text>`).
fn svg_message(svg: &str) -> String {
    let t = svg.split("<text ").nth(2).expect("two text runs");
    let start = t.find('>').unwrap() + 1;
    t[start..t.find("</text>").unwrap()].to_string()
}

fn json(body: &str) -> Value {
    serde_json::from_str(body).expect("valid JSON")
}

#[tokio::test]
async fn every_status_and_players_only_when_fresh() {
    let app = fake_app().await;
    for (slug, message) in [
        ("aardwolf", "up · 212 online"), // fresh MSSP players
        ("neon-undercity", "up"),        // stale players (5 h old) are never shown
        ("pixelwar", "up"),              // SSH apps never have players (D23)
        ("ssh-chat", "degraded"),
        ("level-29", "down"),
        ("old-gods-mush", "dormant"),
        ("nullspace", "not checked yet"),
        ("no-such-app", "not listed"),
    ] {
        let (resp, svg) = get(&app, &format!("/badge/{slug}.svg"), &[]).await;
        assert_eq!(resp.status(), StatusCode::OK, "{slug}");
        assert_eq!(
            resp.headers()[header::CONTENT_TYPE],
            "image/svg+xml; charset=utf-8"
        );
        // XML escaping turns nothing in these messages into entities.
        assert_eq!(svg_message(&svg), message, "{slug}");
        let (resp, body) = get(&app, &format!("/badge/{slug}.json"), &[]).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()[header::CONTENT_TYPE],
            "application/json; charset=utf-8"
        );
        assert_eq!(json(&body)["message"], message, "{slug}");
    }
}

#[tokio::test]
async fn colors_follow_the_status() {
    let app = fake_app().await;
    for (slug, color) in [
        ("aardwolf", badge::UP),
        ("ssh-chat", badge::DEGRADED),
        ("level-29", badge::DOWN),
        ("old-gods-mush", badge::GRAY),
        ("nullspace", badge::GRAY),
        ("no-such-app", badge::GRAY),
    ] {
        let (_, svg) = get(&app, &format!("/badge/{slug}.svg"), &[]).await;
        assert!(svg.contains(&format!("fill=\"#{color}\"")), "{slug}: {svg}");
        let (_, body) = get(&app, &format!("/badge/{slug}.json"), &[]).await;
        assert_eq!(json(&body)["color"], color, "{slug}");
    }
}

#[tokio::test]
async fn shields_endpoint_shape() {
    let app = fake_app().await;
    let (_, body) = get(&app, "/badge/aardwolf.json", &[]).await;
    let v = json(&body);
    let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["cacheSeconds", "color", "label", "message", "schemaVersion"]
    );
    assert_eq!(v["schemaVersion"], 1);
    assert_eq!(v["label"], "tty.directory");
    assert_eq!(v["cacheSeconds"], 300);
    assert!(
        v["color"]
            .as_str()
            .unwrap()
            .chars()
            .all(|c| c.is_ascii_hexdigit()),
        "hex without #"
    );
}

#[tokio::test]
async fn caching_headers_and_etag() {
    let app = fake_app().await;
    for path in [
        "/badge/aardwolf.svg",
        "/badge/aardwolf.json",
        "/badge/nope.svg",
    ] {
        let (resp, _) = get(&app, path, &[]).await;
        let h = resp.headers();
        assert_eq!(h[header::CACHE_CONTROL], "public, max-age=300", "{path}");
        assert!(h.get(header::SET_COOKIE).is_none(), "{path}: no cookies");
        assert!(
            h.get(header::VARY)
                .is_none_or(|v| !v.to_str().unwrap().contains("Cookie")),
            "{path}: the same for everyone"
        );
        assert_eq!(h["x-content-type-options"], "nosniff");
        let etag = h[header::ETAG].to_str().unwrap().to_string();
        assert!(
            etag.starts_with('"') && etag.len() == 26,
            "strong ETag: {etag}"
        );
        let (resp, body) = get(&app, path, &[("if-none-match", &etag)]).await;
        assert_eq!(resp.status(), StatusCode::NOT_MODIFIED, "{path}");
        assert!(body.is_empty());
    }
    // Different badges, different ETags.
    let (a, _) = get(&app, "/badge/aardwolf.svg", &[]).await;
    let (b, _) = get(&app, "/badge/level-29.svg", &[]).await;
    assert_ne!(a.headers()[header::ETAG], b.headers()[header::ETAG]);
}

#[tokio::test]
async fn other_file_names_are_a_normal_404() {
    let app = fake_app().await;
    let (resp, _) = get(&app, "/badge/aardwolf.png", &[]).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

/// A DB-backed app plus its pool, for hidden and hostile rows.
async fn db_app() -> (TestApp, sqlx::SqlitePool) {
    let dir = tempfile::tempdir().unwrap();
    let pool = db::open(&dir.path().join("t.sqlite"), OpenMode::Create)
        .await
        .unwrap();
    db::migrate(&pool).await.unwrap();
    let config = Config::from_lookup(|_| None).unwrap();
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

async fn insert(pool: &sqlx::SqlitePool, slug: &str, name: &str, state: &str) {
    sqlx::query(
        "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, multi_user, created_at, updated_at, live_at)
         VALUES (?, ?, 'mud', 'open', 'telnet', ?, 4000, ?, 1, 0, 0, 0)",
    )
    .bind(slug)
    .bind(name)
    .bind(format!("{slug}.example"))
    .bind(state)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn hidden_and_unlisted_slugs_answer_not_listed_like_unknown_ones() {
    let (app, pool) = db_app().await;
    insert(&pool, "secret", "Secret", "hidden").await;
    insert(&pool, "pending", "Pending", "verifying").await;
    insert(&pool, "refused", "Refused", "rejected").await;
    let (_, unknown) = get(&app, "/badge/never-existed.svg", &[]).await;
    for slug in ["secret", "pending", "refused"] {
        let (resp, svg) = get(&app, &format!("/badge/{slug}.svg"), &[]).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            svg, unknown,
            "{slug}: indistinguishable from an unknown slug"
        );
        assert!(!svg.contains(slug) && !svg.contains("Secret"), "{svg}");
    }
}

#[tokio::test]
async fn hostile_names_render_inert() {
    let (app, pool) = db_app().await;
    // Names are sanitized on the way in; this one is stored raw to test the output side.
    insert(
        &pool,
        "evil",
        "</title><script>alert(1)</script>\"'&<svg onload=x>",
        "live",
    )
    .await;
    let (resp, svg) = get(&app, "/badge/evil.svg", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(!svg.contains("<script"), "{svg}");
    assert!(!svg.contains("<svg onload"), "{svg}");
    assert_eq!(svg.matches("<svg").count(), 1);
    assert_eq!(svg.matches("<title>").count(), 1);
    assert!(
        svg.contains("&lt;/title&gt;&lt;script&gt;alert(1)&lt;/script&gt;"),
        "{svg}"
    );
    // The name is only in the title and aria-label, never drawn.
    assert_eq!(svg_message(&svg), "not checked yet");
    let (_, body) = get(&app, "/badge/evil.json", &[]).await;
    assert!(
        !body.contains("script"),
        "the JSON has no name at all: {body}"
    );
}

#[tokio::test]
async fn over_the_badge_limit_a_gray_try_later_badge() {
    // The rate-limit clock is pinned: 3600 requests take seconds, and a real clock would
    // refill a token every second (3600/h) while they run.
    let dir = tempfile::tempdir().unwrap();
    let pool = db::open(&dir.path().join("t.sqlite"), OpenMode::Create)
        .await
        .unwrap();
    db::migrate(&pool).await.unwrap();
    let config = Config::from_lookup(|k| (k == "TTYD_DEV_FAKE_DATA").then(|| "1".into())).unwrap();
    let state = AppState::new(pool, Arc::new(config), Arc::new(Assets::embedded()), None)
        .with_clock(Arc::new(|| 1_800_000_000));
    let app = TestApp {
        router: router(state),
        _dir: dir,
    };
    // 3600 per IP per hour (D42); all oneshot requests share one address.
    for i in 0..3600 {
        let (resp, _) = get_bytes(&app, "/badge/aardwolf.svg", &[]).await;
        assert_eq!(resp.status(), StatusCode::OK, "request {i}");
    }
    for path in ["/badge/aardwolf.svg", "/badge/aardwolf.json"] {
        let (resp, body) = get(&app, path, &[]).await;
        assert_eq!(resp.status(), StatusCode::OK, "never a 429 for a badge");
        assert_eq!(resp.headers()[header::CACHE_CONTROL], "public, max-age=60");
        assert!(body.contains("try later"), "{body}");
        assert!(body.contains(badge::GRAY), "{body}");
    }
    // The export keeps its own bucket.
    let (resp, _) = get(&app, "/listings.json", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
}

/// A `MakeWriter` that collects log output in memory.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Captured {
    type Writer = Captured;
    fn make_writer(&'a self) -> Captured {
        self.clone()
    }
}

#[tokio::test]
async fn badge_requests_are_never_logged_with_ips() {
    let app = fake_app().await;
    let logs = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_max_level(tracing::Level::TRACE)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let ip: SocketAddr = "203.0.113.77:40000".parse().unwrap();
    for path in [
        "/badge/aardwolf.svg",
        "/badge/aardwolf.json",
        "/badge/secret.svg",
    ] {
        let mut req = Request::builder().uri(path).body(Body::empty()).unwrap();
        req.extensions_mut().insert(ConnectInfo(ip));
        let resp = app.router.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let _ = resp.into_body().collect().await;
    }
    let out = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(!out.contains("203.0.113.77"), "an IP in the logs:\n{out}");
}

#[tokio::test]
async fn app_page_has_a_badge_section_with_snippets() {
    let app = fake_app().await;
    let (_, body) = get(&app, "/a/aardwolf", &[]).await;
    let section = body
        .split("<section class=\"badge\"")
        .nth(1)
        .expect("a Badge section")
        .split("</section>")
        .next()
        .unwrap();
    assert!(section.contains("<h2 id=\"badge-h\">Badge</h2>"));
    // The preview has its exact size (no layout shift) and the served title as alt text.
    let (_, svg) = get(&app, "/badge/aardwolf.svg", &[]).await;
    let w = attr(&svg[..svg.find('>').unwrap()], "width").unwrap();
    assert!(
        section.contains(&format!(
            "<img src=\"/badge/aardwolf.svg\" alt=\"tty.directory: Aardwolf is up · 212 online\" width=\"{w}\" height=\"20\">"
        )),
        "{section}"
    );
    // Snippets (HTML-escaped in the page), both linking to the app page.
    let base = "http://localhost:8080";
    let md = format!("[![tty.directory status]({base}/badge/aardwolf.svg)]({base}/a/aardwolf)");
    assert!(
        section.contains(&format!("data-copy=\"{md}\"")),
        "{section}"
    );
    let html = format!(
        "&lt;a href=&quot;{base}/a/aardwolf&quot;&gt;&lt;img src=&quot;{base}/badge/aardwolf.svg&quot; alt=&quot;tty.directory status&quot; height=&quot;20&quot;&gt;&lt;/a&gt;"
    );
    assert!(
        section.contains(&format!("data-copy=\"{html}\"")),
        "{section}"
    );
    assert!(section.contains("href=\"/badge/aardwolf.json\""));
}

#[tokio::test]
async fn about_and_llms_mention_badges() {
    let app = fake_app().await;
    let (_, about) = get(&app, "/about", &[]).await;
    assert!(about.contains("<h2 id=\"badges\">Status badges</h2>"));
    assert!(about.contains("/badge/&lt;slug&gt;.svg"));
    let (_, llms) = get(&app, "/llms.txt", &[]).await;
    assert!(llms.contains("http://localhost:8080/badge/<slug>.svg"));
    assert!(llms.contains("http://localhost:8080/badge/<slug>.json"));
}
