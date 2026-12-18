//! D46: text previews. Storage (latest capture only, the owner's wins, once a day), the
//! owner's and admin's controls (opt-out deletes, hide hides everything), the endpoint
//! (200 / 204 / 404, caching, rate limit), where previews show and where they never do.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use tower::ServiceExt;

use crate::common::*;
use ttyd::config::Config;
use ttyd::db::preview::{self, Capture};
use ttyd::db::{self, OpenMode, apps};
use ttyd::preview::Preview;
use ttyd::web::assets::Assets;
use ttyd::web::{AppState, router};

const NOW: i64 = 1_800_000_000;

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

#[tokio::test]
async fn latest_capture_owner_wins_and_once_a_day() {
    let (_app, pool) = setup().await;
    let a = insert(&pool, "mud", "telnet", "live").await;
    assert!(preview::capture_due(&pool, a.id, NOW).await.unwrap());
    preview::record_capture(&pool, a.id, NOW, &Capture::Screen(screen("first")))
        .await
        .unwrap();
    // Not again within a day.
    assert!(!preview::capture_due(&pool, a.id, NOW + 3600).await.unwrap());
    assert!(
        preview::capture_due(&pool, a.id, NOW + 86400)
            .await
            .unwrap()
    );
    let s = preview::shown(&pool, a.id).await.unwrap().unwrap();
    assert_eq!((s.preview.plain(), s.owner), ("first".into(), false));
    // Only the latest is kept.
    preview::record_capture(&pool, a.id, NOW + 86400, &Capture::Screen(screen("second")))
        .await
        .unwrap();
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM app_previews")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 1);
    assert_eq!(
        preview::shown(&pool, a.id)
            .await
            .unwrap()
            .unwrap()
            .preview
            .plain(),
        "second"
    );
    // A failed attempt keeps it (and counts as a try); an empty screen removes it.
    preview::record_capture(&pool, a.id, NOW + 2 * 86400, &Capture::Failed)
        .await
        .unwrap();
    assert!(preview::shown(&pool, a.id).await.unwrap().is_some());
    assert!(
        !preview::capture_due(&pool, a.id, NOW + 2 * 86400 + 60)
            .await
            .unwrap()
    );
    preview::record_capture(&pool, a.id, NOW + 3 * 86400, &Capture::Empty)
        .await
        .unwrap();
    assert!(preview::shown(&pool, a.id).await.unwrap().is_none());
    // The owner's preview is shown instead of a capture.
    preview::record_capture(
        &pool,
        a.id,
        NOW + 4 * 86400,
        &Capture::Screen(screen("captured")),
    )
    .await
    .unwrap();
    preview::set_owner(&pool, 1, &a, Some(&screen("pasted")), NOW)
        .await
        .unwrap();
    let s = preview::shown(&pool, a.id).await.unwrap().unwrap();
    assert_eq!((s.preview.plain(), s.owner), ("pasted".into(), true));
    preview::set_owner(&pool, 1, &a, None, NOW).await.unwrap();
    assert_eq!(
        preview::shown(&pool, a.id)
            .await
            .unwrap()
            .unwrap()
            .preview
            .plain(),
        "captured"
    );
    // Only live apps are captured.
    let v = insert(&pool, "verifying", "telnet", "verifying").await;
    assert!(!preview::capture_due(&pool, v.id, NOW).await.unwrap());
    // Deleting the app deletes its previews.
    sqlx::query("DELETE FROM apps WHERE id = ?")
        .bind(a.id)
        .execute(&pool)
        .await
        .unwrap();
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM app_previews")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

#[tokio::test]
async fn opt_out_and_hide() {
    let (_app, pool) = setup().await;
    let a = insert(&pool, "mud", "telnet", "live").await;
    preview::record_capture(&pool, a.id, NOW, &Capture::Screen(screen("cap")))
        .await
        .unwrap();
    // Opting out deletes the capture and stops captures.
    assert!(
        preview::set_capture_opt_out(&pool, 1, &a, true, NOW)
            .await
            .unwrap()
    );
    assert!(
        !preview::set_capture_opt_out(&pool, 1, &a, true, NOW)
            .await
            .unwrap(),
        "no change"
    );
    assert!(preview::shown(&pool, a.id).await.unwrap().is_none());
    assert!(
        !preview::capture_due(&pool, a.id, NOW + 10 * 86400)
            .await
            .unwrap()
    );
    // A capture that finishes after opting out isn't stored.
    preview::record_capture(&pool, a.id, NOW + 60, &Capture::Screen(screen("late")))
        .await
        .unwrap();
    assert!(preview::shown(&pool, a.id).await.unwrap().is_none());
    // Back on: due right away.
    let a = apps::get_by_slug(&pool, "mud").await.unwrap().unwrap();
    preview::set_capture_opt_out(&pool, 1, &a, false, NOW + 120)
        .await
        .unwrap();
    assert!(preview::capture_due(&pool, a.id, NOW + 121).await.unwrap());
    // An admin hide hides the owner's preview too, and stops captures.
    preview::set_owner(&pool, 1, &a, Some(&screen("pasted")), NOW)
        .await
        .unwrap();
    let a = apps::get_by_slug(&pool, "mud").await.unwrap().unwrap();
    assert!(preview::set_hidden(&pool, 2, &a, true, NOW).await.unwrap());
    assert!(preview::shown(&pool, a.id).await.unwrap().is_none());
    assert!(
        !preview::capture_due(&pool, a.id, NOW + 10 * 86400)
            .await
            .unwrap()
    );
    preview::set_hidden(&pool, 2, &a, false, NOW).await.unwrap();
    assert!(preview::shown(&pool, a.id).await.unwrap().is_some());
    // Every control is audit-logged.
    let actions: Vec<String> = sqlx::query_scalar("SELECT action FROM audit_log ORDER BY id")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(
        actions,
        [
            "capture_opt_out",
            "capture_opt_out",
            "preview_set",
            "preview_hidden",
            "preview_shown"
        ]
    );
}

#[tokio::test]
async fn the_endpoint_and_where_previews_show() {
    let (app, pool) = setup().await;
    let a = insert(&pool, "mud", "telnet", "live").await;
    insert(&pool, "plain", "telnet", "live").await;
    let hidden = insert(&pool, "secret", "telnet", "hidden").await;
    preview::record_capture(
        &pool,
        a.id,
        NOW,
        &Capture::Screen(screen("\x1b[1;31mHELLO\x1b[0m <b>")),
    )
    .await
    .unwrap();
    preview::record_capture(&pool, hidden.id, NOW, &Capture::Screen(screen("nope")))
        .await
        .unwrap();

    let (resp, body) = get(&app, "/a/mud/preview", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CACHE_CONTROL], "public, max-age=300");
    assert!(body.starts_with("<figure class=\"tpv\">"), "{body}");
    // Bold red is bright red; the plain space joins the span before it.
    assert!(
        body.contains("<span class=\"f9 b\">HELLO </span>&lt;b&gt;"),
        "{body}"
    );
    assert!(!body.contains("style="));
    // No preview: 204. Not public: 404, like an unknown slug.
    let (resp, body) = get(&app, "/a/plain/preview", &[]).await;
    assert_eq!((resp.status(), body.as_str()), (StatusCode::NO_CONTENT, ""));
    for slug in ["secret", "nope"] {
        let (resp, _) = get(&app, &format!("/a/{slug}/preview"), &[]).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND, "{slug}");
    }
    // Shown in the expanded row and on the app page; never in the list or the data.
    let (_, frag) = get(&app, "/a/mud/fragment", &[]).await;
    assert!(frag.contains("<figure class=\"tpv\">"));
    let (_, page) = get(&app, "/a/mud", &[]).await;
    assert!(page.contains("<figure class=\"tpv\">") && page.contains("HELLO"));
    let (_, list) = get(&app, "/", &[]).await;
    assert!(
        !list.contains("HELLO") && !list.contains("tpv"),
        "no preview data in the list"
    );
    // Only its used size (D47: "HELLO <b>" is 9 columns, 1 row), on the row that has one,
    // so the hover popup opens at once at its final size.
    let row = |slug: &str| {
        let at = list
            .find(&format!("<li class=\"row\" id=\"{slug}\""))
            .unwrap();
        list[at..at + list[at..].find('>').unwrap()].to_string()
    };
    assert!(row("mud").contains("data-tp=\"9x1\""), "{}", row("mud"));
    assert!(!row("plain").contains("data-tp"), "{}", row("plain"));
    for path in [
        "/listings.json",
        "/a/mud/history.json",
        "/stats/history.json",
        "/feed.atom",
        "/sitemap.xml",
    ] {
        let (_, body) = get(&app, path, &[]).await;
        assert!(!body.contains("HELLO"), "{path}");
    }
    // Hidden by an admin: gone everywhere.
    preview::set_hidden(&pool, 1, &a, true, NOW).await.unwrap();
    let (resp, _) = get(&app, "/a/mud/preview", &[]).await;
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let (_, page) = get(&app, "/a/mud", &[]).await;
    assert!(!page.contains("HELLO"));
}

#[tokio::test]
async fn sizes_are_stored_with_the_body_and_backfilled_by_the_migration() {
    // D47: each write stores the used size; migration 0011 measured the bodies already there.
    let (_app, pool) = setup().await;
    let a = insert(&pool, "mud", "telnet", "live").await;
    preview::record_capture(
        &pool,
        a.id,
        NOW,
        &Capture::Screen(screen("hello\r\nworld!")),
    )
    .await
    .unwrap();
    let size: (i64, i64) =
        sqlx::query_as("SELECT used_cols, used_rows FROM app_previews WHERE app_id = ?")
            .bind(a.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(size, (6, 2));
    // The backfill statement, run again on a row with the defaults, finds the same size.
    sqlx::query("UPDATE app_previews SET used_cols = 80, used_rows = 25")
        .execute(&pool)
        .await
        .unwrap();
    let migration = include_str!("../migrations/0011_preview_size.sql");
    let update = &migration[migration.find("UPDATE app_previews").unwrap()..];
    sqlx::query(update).execute(&pool).await.unwrap();
    let size: (i64, i64) =
        sqlx::query_as("SELECT used_cols, used_rows FROM app_previews WHERE app_id = ?")
            .bind(a.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(size, (6, 2));
}

#[tokio::test]
async fn preview_requests_are_rate_limited() {
    let (app, pool) = setup().await;
    insert(&pool, "mud", "telnet", "live").await;
    for i in 0..ttyd::web::rate_limit::PREVIEW_PER_HOUR {
        let (resp, _) = get_bytes(&app, "/a/mud/preview", &[]).await;
        assert_eq!(resp.status(), StatusCode::NO_CONTENT, "request {i}");
    }
    let (resp, _) = get(&app, "/a/mud/preview", &[]).await;
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(resp.headers().contains_key(header::RETRY_AFTER));
}

#[tokio::test]
async fn posting_a_preview_needs_the_owner_and_a_token() {
    let (app, pool) = setup().await;
    insert(&pool, "mud", "telnet", "live").await;
    // Logged out: asked to log in, nothing stored.
    let resp = app
        .router
        .clone()
        .oneshot(
            Request::post("/a/mud/preview")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("action=save&text=hi"))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    assert!(
        String::from_utf8_lossy(&body).contains("Log in"),
        "{status}"
    );
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM app_previews")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

#[test]
fn pasted_previews_are_sanitized_like_captures() {
    let p = ttyd::preview::from_paste("\\e[32mok\\e[0m\x1b]8;;http://x\x1b\\link\x1b[6n\u{202e}")
        .unwrap();
    assert_eq!(p.plain(), "oklink");
    assert_eq!(p.rows[0][0], (2, -1, 0, "ok".into()));
}
