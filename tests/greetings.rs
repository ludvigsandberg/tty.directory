//! 0.3.0: greeting previews (the first screen, D46) and the greeting history. Storage
//! (latest capture only; failed, empty and truncated captures), the owner's opt-out (deletes
//! everything) and the admin's hide (hides, keeps the data, capture goes on), the history's
//! fingerprints, debounce, rotation and cap, the prefetch endpoint, and where greetings
//! show and where they never do.

use std::sync::Arc;

use axum::http::{StatusCode, header};

use crate::common::*;
use ttyd::config::Config;
use ttyd::db::preview::{self, Capture};
use ttyd::db::{self, OpenMode, apps};
use ttyd::preview::Preview;
use ttyd::web::assets::Assets;
use ttyd::web::{AppState, router};

const NOW: i64 = 1_800_000_000;
const DAY: i64 = 86400;

async fn setup() -> (TestApp, sqlx::SqlitePool) {
    let dir = tempfile::tempdir().unwrap();
    // write-lint: `dir` is the tempdir just made; TestApp keeps it alive.
    let pool = db::open(&dir.path().join("t.sqlite"), OpenMode::Create)
        .await
        .unwrap();
    db::migrate(&pool).await.unwrap();
    // Users 1 (an owner) and 2 (an admin), for the audit log.
    for (id, login) in [(1, "owner"), (2, "admin")] {
        sqlx::query("INSERT INTO users (id, github_id, github_login, github_created_at, created_at) VALUES (?, ?, ?, 0, 0)")
            .bind(id)
            .bind(id)
            .bind(login)
            .execute(&pool)
            .await
            .unwrap();
    }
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

async fn insert(pool: &sqlx::SqlitePool, slug: &str, protocol: &str, state: &str) -> apps::App {
    sqlx::query(
        "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, multi_user, created_at, updated_at, live_at)
         VALUES (?, ?, 'mud', 'open', ?, ? || '.example', 4000, ?, 1, 0, 0, 0)",
    )
    .bind(slug)
    .bind(slug)
    .bind(protocol)
    .bind(slug)
    .bind(state)
    .execute(pool)
    .await
    .unwrap();
    apps::get_by_slug(pool, slug).await.unwrap().unwrap()
}

fn screen(text: &str) -> Preview {
    Preview::from_text(text).unwrap()
}

async fn capture(pool: &sqlx::SqlitePool, id: i64, at: i64, text: &str) {
    preview::record_capture(pool, id, at, &Capture::Screen(screen(text)))
        .await
        .unwrap();
}

/// (versions, changes) for an app.
async fn counts(pool: &sqlx::SqlitePool, id: i64) -> (i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM greeting_versions WHERE app_id = ?1),
                (SELECT COUNT(*) FROM greeting_changes WHERE app_id = ?1)",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn latest_capture_failed_empty_and_truncated() {
    let (_app, pool) = setup().await;
    let a = insert(&pool, "mud", "telnet", "live").await;
    assert!(preview::capture_due(&pool, a.id, NOW).await.unwrap());
    capture(&pool, a.id, NOW, "HELLO").await;
    assert!(
        !preview::capture_due(&pool, a.id, NOW + 3600).await.unwrap(),
        "once a day"
    );
    assert!(preview::capture_due(&pool, a.id, NOW + DAY).await.unwrap());
    let shown = || async {
        preview::shown(&pool, a.id)
            .await
            .unwrap()
            .map(|s| s.preview.plain())
    };
    assert_eq!(shown().await.as_deref(), Some("HELLO"));
    // A failed connection, or a read that hit the byte limit, changes nothing.
    preview::record_capture(&pool, a.id, NOW + DAY, &Capture::Failed)
        .await
        .unwrap();
    let flood = vec![b'x'; ttyd::probe::mssp::CAPTURE_MAX];
    assert_eq!(
        Capture::from_read(Some(&flood)),
        Capture::Failed,
        "truncated"
    );
    assert_eq!(Capture::from_read(None), Capture::Failed);
    assert_eq!(shown().await.as_deref(), Some("HELLO"));
    // Nothing visible: the stored screen goes (only the latest is kept), history stays.
    assert_eq!(Capture::from_read(Some(b"\x1b[2J   ")), Capture::Empty);
    preview::record_capture(&pool, a.id, NOW + 2 * DAY, &Capture::Empty)
        .await
        .unwrap();
    assert_eq!(shown().await, None);
    // Dormant apps aren't captured; ssh apps never are (no capture_due row for the job).
    let d = insert(&pool, "sleepy", "telnet", "dormant").await;
    assert!(!preview::capture_due(&pool, d.id, NOW).await.unwrap());
}

#[tokio::test]
async fn debounce_digits_and_failed_captures() {
    let (_app, pool) = setup().await;
    let a = insert(&pool, "mud", "telnet", "live").await;
    // One capture: nothing yet (it needs confirming).
    capture(&pool, a.id, NOW, "WELCOME\r\nPlayers: 12").await;
    assert_eq!(counts(&pool, a.id).await, (0, 0));
    // Confirmed by the next one, with only digits changed: one version, one change.
    capture(&pool, a.id, NOW + DAY, "WELCOME\r\nPlayers: 1,284").await;
    assert_eq!(counts(&pool, a.id).await, (1, 1));
    // Failed captures never get here; digit-only changes are the same version, seen again,
    // keeping the newest content.
    preview::record_capture(&pool, a.id, NOW + 2 * DAY, &Capture::Failed)
        .await
        .unwrap();
    capture(&pool, a.id, NOW + 3 * DAY, "WELCOME\r\nPlayers: 7").await;
    assert_eq!(counts(&pool, a.id).await, (1, 1));
    let (first, last, times): (i64, i64, i64) = sqlx::query_as(
        "SELECT first_seen, last_seen, times_seen FROM greeting_versions WHERE app_id = ?",
    )
    .bind(a.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((first, last, times), (NOW, NOW + 3 * DAY, 3));
    let content: Vec<u8> =
        sqlx::query_scalar("SELECT content FROM greeting_versions WHERE app_id = ?")
            .bind(a.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        ttyd::db::greeting::decompress(&content).unwrap().plain(),
        "WELCOME\nPlayers: 7",
        "the most recent content"
    );
    // One odd capture doesn't log a change, and back to the usual one is no change either.
    capture(&pool, a.id, NOW + 4 * DAY, "MAINTENANCE TONIGHT").await;
    capture(&pool, a.id, NOW + 5 * DAY, "WELCOME\r\nPlayers: 9").await;
    assert_eq!(counts(&pool, a.id).await, (1, 1));
    // A real change: the new screen twice in a row.
    capture(&pool, a.id, NOW + 6 * DAY, "NEW WORLD").await;
    capture(&pool, a.id, NOW + 7 * DAY, "NEW WORLD").await;
    assert_eq!(counts(&pool, a.id).await, (2, 2));
    let at: i64 = sqlx::query_scalar(
        "SELECT at FROM greeting_changes WHERE app_id = ? ORDER BY at DESC LIMIT 1",
    )
    .bind(a.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(at, NOW + 6 * DAY, "dated when it was first seen");
    // Back to the old one, confirmed: a change to the existing version, no new version.
    capture(&pool, a.id, NOW + 8 * DAY, "WELCOME\r\nPlayers: 3").await;
    capture(&pool, a.id, NOW + 9 * DAY, "WELCOME\r\nPlayers: 4").await;
    assert_eq!(counts(&pool, a.id).await, (2, 3));
}

#[tokio::test]
async fn rotating_banners_and_the_50_version_cap() {
    let (_app, pool) = setup().await;
    let a = insert(&pool, "bbs", "telnet", "live").await;
    // A different banner on every capture: after enough changes the app counts as rotating;
    // from then on every variant is kept (up to 50), and no changes are logged.
    for i in 0..80 {
        capture(
            &pool,
            a.id,
            NOW + i * DAY,
            &format!(
                "BANNER {}",
                ["A", "B", "C", "D", "E", "F", "G", "H", "I", "J"][i as usize % 10]
            ),
        )
        .await;
    }
    let rotating: bool = sqlx::query_scalar("SELECT rotating FROM greeting_state WHERE app_id = ?")
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(rotating);
    let (versions, changes) = counts(&pool, a.id).await;
    assert_eq!(versions, 10, "every distinct variant, once");
    assert_eq!(changes, 0, "rotating from the start: no changes logged");
    // The cap: 60 distinct banners still keep 50 versions.
    let b = insert(&pool, "busy", "telnet", "live").await;
    let letters: Vec<String> = (0..60u8)
        .map(|i| format!("{}{}", (b'A' + i % 26) as char, (b'a' + i / 26) as char))
        .collect();
    for (i, l) in letters.iter().enumerate() {
        capture(&pool, b.id, NOW + i as i64 * DAY, &format!("BANNER {l}")).await;
    }
    assert_eq!(
        counts(&pool, b.id).await.0,
        ttyd::db::greeting::MAX_VERSIONS
    );
    // Stable again: the same banner for 10 captures; then a change is logged as usual.
    for i in 0..10 {
        capture(&pool, a.id, NOW + (100 + i) * DAY, "BANNER A").await;
    }
    capture(&pool, a.id, NOW + 120 * DAY, "QUIET").await;
    capture(&pool, a.id, NOW + 121 * DAY, "QUIET").await;
    assert_eq!(counts(&pool, a.id).await, (11, 1));
}

#[tokio::test]
async fn opt_out_deletes_history_and_hide_keeps_it() {
    let (app, pool) = setup().await;
    let a = insert(&pool, "mud", "telnet", "live").await;
    for i in 0..2 {
        capture(&pool, a.id, NOW + i * DAY, "HELLO").await;
    }
    assert_eq!(counts(&pool, a.id).await, (1, 1));
    // Admin hide: hidden from the site, data kept, capture goes on.
    assert!(preview::set_hidden(&pool, 2, &a, true, NOW).await.unwrap());
    assert!(preview::shown(&pool, a.id).await.unwrap().is_none());
    assert!(
        ttyd::db::greeting::versions(&pool, a.id)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(counts(&pool, a.id).await, (1, 1), "data kept");
    assert!(
        preview::capture_due(&pool, a.id, NOW + 3 * DAY)
            .await
            .unwrap()
    );
    let (_, page) = get(&app, "/a/mud", &[]).await;
    assert!(!page.contains("HELLO") && !page.contains("Greeting history"));
    preview::set_hidden(&pool, 2, &a, false, NOW).await.unwrap();
    let (_, page) = get(&app, "/a/mud", &[]).await;
    assert!(page.contains("Greeting history"), "shown again");
    // Owner opt-out: capture stops, and the history goes with the stored screen.
    let a = apps::get_by_slug(&pool, "mud").await.unwrap().unwrap();
    assert!(
        preview::set_capture_opt_out(&pool, 1, &a, true, NOW)
            .await
            .unwrap()
    );
    assert_eq!(counts(&pool, a.id).await, (0, 0));
    let state: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM greeting_state")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, 0);
    assert!(
        !preview::capture_due(&pool, a.id, NOW + 10 * DAY)
            .await
            .unwrap()
    );
    // A capture that finishes after opting out isn't stored, nor recorded.
    capture(&pool, a.id, NOW + 60, "LATE").await;
    assert!(preview::shown(&pool, a.id).await.unwrap().is_none());
    assert_eq!(counts(&pool, a.id).await, (0, 0));
    // Every control is audit-logged.
    let actions: Vec<String> = sqlx::query_scalar("SELECT action FROM audit_log ORDER BY id")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(
        actions,
        ["preview_hidden", "preview_shown", "capture_opt_out"]
    );
    // Deleting the listing deletes its history (cascade).
    let b = insert(&pool, "gone", "telnet", "live").await;
    capture(&pool, b.id, NOW, "X").await;
    capture(&pool, b.id, NOW + DAY, "X").await;
    sqlx::query("DELETE FROM apps WHERE id = ?")
        .bind(b.id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(counts(&pool, b.id).await, (0, 0));
}

#[tokio::test]
async fn previews_are_prefetched_once_never_in_the_list() {
    let (app, pool) = setup().await;
    let a = insert(&pool, "mud", "telnet", "live").await;
    insert(&pool, "plain", "telnet", "live").await;
    let hidden = insert(&pool, "secret", "telnet", "hidden").await;
    capture(&pool, a.id, NOW, "\x1b[1;31mHELLO\x1b[0m <b>").await;
    capture(&pool, hidden.id, NOW, "nope").await;
    // The list has no preview data; one request fetches them all, for public listings.
    let (_, list) = get(&app, "/", &[]).await;
    assert!(!list.contains("HELLO") && !list.contains("tpv"));
    let (resp, body) = get(&app, "/previews.json", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CACHE_CONTROL], "public, max-age=300");
    let map: serde_json::Value = serde_json::from_str(&body).unwrap();
    let map = map.as_object().unwrap();
    assert_eq!(map.keys().collect::<Vec<_>>(), ["mud"]);
    let html = map["mud"].as_str().unwrap();
    assert!(html.starts_with("<figure class=\"tpv\">"), "{html}");
    assert!(
        html.contains("<span class=\"f9 b\">HELLO </span>&lt;b&gt;"),
        "{html}"
    );
    assert!(!html.contains("style="));
    // Shown in the expanded row and on the app page; never in the data or the feeds.
    let (_, frag) = get(&app, "/a/mud/fragment", &[]).await;
    assert!(frag.contains("<figure class=\"tpv\">") && frag.contains("HELLO"));
    for path in ["/listings.json", "/feed.atom", "/sitemap.xml"] {
        let (_, body) = get(&app, path, &[]).await;
        assert!(!body.contains("HELLO"), "{path}");
    }
}

#[tokio::test]
async fn the_app_page_lists_the_greeting_history() {
    let (app, pool) = setup().await;
    let a = insert(&pool, "mud", "telnet", "live").await;
    for (i, t) in ["FIRST", "FIRST", "SECOND", "SECOND"].iter().enumerate() {
        capture(&pool, a.id, NOW - (10 - i as i64) * DAY, t).await;
    }
    let vs = ttyd::db::greeting::versions(&pool, a.id).await.unwrap();
    assert_eq!(vs.len(), 2);
    assert!(vs[0].first_seen > vs[1].first_seen, "newest first");
    let (_, page) = get(&app, "/a/mud", &[]).await;
    assert!(page.contains("<h2>Greeting history</h2>"));
    assert!(page.contains(&format!("href=\"/a/mud?greeting={}#greetings\"", vs[1].id)));
    // Selecting a version shows that screen, in the preview component (no JS needed).
    let (_, page) = get(&app, &format!("/a/mud?greeting={}", vs[1].id), &[]).await;
    let section = &page[page.find("id=\"greetings\"").unwrap()..];
    assert!(section.contains("<figure class=\"tpv\">") && section.contains("FIRST"));
    // Another app's version id shows nothing extra.
    let b = insert(&pool, "other", "telnet", "live").await;
    capture(&pool, b.id, NOW - 2 * DAY, "B").await;
    capture(&pool, b.id, NOW - DAY, "B").await;
    let (_, page) = get(&app, &format!("/a/other?greeting={}", vs[1].id), &[]).await;
    assert!(!page.contains("FIRST"));
}
