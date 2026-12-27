//! 0.3.0: greeting previews (the first screen, D46) and the stored greeting versions (D47).
//! Storage (the latest capture; failed, empty and truncated captures), the versions'
//! fingerprints and 50-version cap, a dormant listing's last stored greeting, the owner's
//! opt-out (deletes everything) and the admin's hide (hides, keeps the data, capture goes
//! on), the prefetch endpoint, and where greetings show and where they never do.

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
    preview::record_capture(pool, id, at, &Capture::Screen(screen(text), None))
        .await
        .unwrap();
}

/// How many greeting versions an app has stored.
async fn versions(pool: &sqlx::SqlitePool, id: i64) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM greeting_versions WHERE app_id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn set_state(pool: &sqlx::SqlitePool, id: i64, state: &str) {
    sqlx::query("UPDATE apps SET state = ? WHERE id = ?")
        .bind(state)
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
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
        Capture::from_read(Some(&flood), None),
        Capture::Failed,
        "truncated"
    );
    assert_eq!(Capture::from_read(None, None), Capture::Failed);
    assert_eq!(shown().await.as_deref(), Some("HELLO"));
    assert_eq!(
        versions(&pool, a.id).await,
        1,
        "failed captures store nothing"
    );
    // Nothing visible: ignored like a failed capture; the last screen stays shown.
    assert_eq!(
        Capture::from_read(Some(b"\x1b[2J   "), None),
        Capture::Empty
    );
    preview::record_capture(&pool, a.id, NOW + 2 * DAY, &Capture::Empty)
        .await
        .unwrap();
    assert_eq!(shown().await.as_deref(), Some("HELLO"));
    assert_eq!(versions(&pool, a.id).await, 1);
    // Dormant apps aren't captured; ssh apps never are (no capture_due row for the job).
    let d = insert(&pool, "sleepy", "telnet", "dormant").await;
    assert!(!preview::capture_due(&pool, d.id, NOW).await.unwrap());
}

#[tokio::test]
async fn the_50_version_cap() {
    let (_app, pool) = setup().await;
    let a = insert(&pool, "bbs", "telnet", "live").await;
    // Each new fingerprint is stored at once; a digit-only change is the same version,
    // seen again, keeping the newest content.
    capture(&pool, a.id, NOW, "WELCOME\r\nPlayers: 12").await;
    capture(&pool, a.id, NOW + DAY, "WELCOME\r\nPlayers: 1,284").await;
    assert_eq!(versions(&pool, a.id).await, 1);
    let content: Vec<u8> =
        sqlx::query_scalar("SELECT content FROM greeting_versions WHERE app_id = ?")
            .bind(a.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        ttyd::db::greeting::decompress(&content).unwrap().plain(),
        "WELCOME\nPlayers: 1,284",
        "the most recent content"
    );
    // 60 distinct banners: only 50 versions in all.
    for i in 1..60u8 {
        let l = format!("{}{}", (b'A' + i % 26) as char, (b'a' + i / 26) as char);
        capture(
            &pool,
            a.id,
            NOW + (1 + i64::from(i)) * DAY,
            &format!("BANNER {l}"),
        )
        .await;
    }
    assert_eq!(
        versions(&pool, a.id).await,
        ttyd::db::greeting::MAX_VERSIONS
    );
    // Banners 50–59 came after the cap was reached (on day 50).
    let past_cap: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM greeting_versions WHERE app_id = ? AND first_seen > ?",
    )
    .bind(a.id)
    .bind(NOW + 50 * DAY)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(past_cap, 0, "nothing new is stored past the cap");
    // Past the cap a match still counts: last seen and times seen move on.
    capture(&pool, a.id, NOW + 100 * DAY, "WELCOME\r\nPlayers: 3").await;
    assert_eq!(
        versions(&pool, a.id).await,
        ttyd::db::greeting::MAX_VERSIONS
    );
    let (first, last, times): (i64, i64, i64) = sqlx::query_as(
        "SELECT first_seen, last_seen, times_seen FROM greeting_versions WHERE app_id = ? ORDER BY first_seen LIMIT 1",
    )
    .bind(a.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((first, last, times), (NOW, NOW + 100 * DAY, 3));
    // Other apps have their own 50.
    let b = insert(&pool, "other", "telnet", "live").await;
    capture(&pool, b.id, NOW, "BANNER Ba").await;
    assert_eq!(versions(&pool, b.id).await, 1);
}

#[tokio::test]
async fn dead_listing_shows_its_last_stored_greeting() {
    let (app, pool) = setup().await;
    let a = insert(&pool, "mud", "telnet", "live").await;
    capture(&pool, a.id, NOW - 40 * DAY, "OLD BANNER").await;
    capture(&pool, a.id, NOW - 30 * DAY, "NEW BANNER\r\nPlayers: 40").await;
    capture(&pool, a.id, NOW - 20 * DAY, "NEW BANNER\r\nPlayers: 41").await;
    // Then the app went quiet: an empty capture and failed ones change nothing, and after
    // 14 days down the listing is dormant.
    preview::record_capture(&pool, a.id, NOW - 19 * DAY, &Capture::Empty)
        .await
        .unwrap();
    preview::record_capture(&pool, a.id, NOW - 18 * DAY, &Capture::Failed)
        .await
        .unwrap();
    let (_, page) = get(&app, "/a/mud", &[]).await;
    assert!(
        page.contains("tp-cap\">Captured <time") && page.contains("Players: 41"),
        "live: the latest capture"
    );
    set_state(&pool, a.id, "dormant").await;
    let last = ttyd::domain::text::ymd(NOW - 20 * DAY);
    for path in ["/a/mud", "/a/mud/fragment"] {
        let (resp, page) = get(&app, path, &[]).await;
        assert_eq!(resp.status(), StatusCode::OK, "{path}");
        let fig = &page[page.find("<figure class=\"tpv\">").expect(path)..];
        assert!(fig.contains("tp-cap\">Last seen <time"), "{path}");
        // 0.3.6: the caption is below the screen.
        assert!(fig.find("<pre class=\"tp\"").unwrap() < fig.find("tp-cap").unwrap());
        assert!(
            fig.contains(&format!(">{last}</time>")),
            "{path}: the date last seen"
        );
        assert!(
            fig.contains("NEW BANNER") && !page.contains("OLD BANNER"),
            "{path}: the most recently seen one"
        );
        assert!(!fig.contains("Captured"));
    }
    // The admin hide and the owner's opt-out apply to it too.
    assert!(preview::set_hidden(&pool, 2, &a, true, NOW).await.unwrap());
    let (_, page) = get(&app, "/a/mud", &[]).await;
    assert!(!page.contains("BANNER"));
    preview::set_hidden(&pool, 2, &a, false, NOW).await.unwrap();
    let a = apps::get_by_slug(&pool, "mud").await.unwrap().unwrap();
    preview::set_capture_opt_out(&pool, 1, &a, true, NOW)
        .await
        .unwrap();
    let (_, page) = get(&app, "/a/mud", &[]).await;
    assert!(!page.contains("BANNER") && !page.contains("tpv"));
    // Back to live: the latest capture again, not the stored one.
    let b = insert(&pool, "back", "telnet", "live").await;
    capture(&pool, b.id, NOW - DAY, "BACK AGAIN").await;
    let (_, page) = get(&app, "/a/back", &[]).await;
    assert!(page.contains("tp-cap\">Captured <time") && page.contains("BACK AGAIN"));
}

#[tokio::test]
async fn a_dead_listing_at_the_cap_shows_its_newest_screen() {
    let (app, pool) = setup().await;
    let a = insert(&pool, "busy", "telnet", "live").await;
    for i in 0..ttyd::db::greeting::MAX_VERSIONS {
        capture(
            &pool,
            a.id,
            NOW - (100 - i) * DAY,
            // Letters: digits alone don't make a new version.
            &format!(
                "BANNER {}{}",
                (b'A' + (i % 26) as u8) as char,
                (b'a' + (i / 26) as u8) as char
            ),
        )
        .await;
    }
    assert_eq!(
        versions(&pool, a.id).await,
        ttyd::db::greeting::MAX_VERSIONS
    );
    // A new screen past the cap: not archived, but it is the latest capture.
    capture(&pool, a.id, NOW - 30 * DAY, "THE FINAL SCREEN").await;
    assert_eq!(
        versions(&pool, a.id).await,
        ttyd::db::greeting::MAX_VERSIONS
    );
    let archived: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM greeting_versions WHERE app_id = ? AND last_seen = ?",
    )
    .bind(a.id)
    .bind(NOW - 30 * DAY)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(archived, 0, "the new screen isn't in the archive");
    set_state(&pool, a.id, "dormant").await;
    for path in ["/a/busy", "/a/busy/fragment"] {
        let (_, page) = get(&app, path, &[]).await;
        let fig = &page[page.find("<figure class=\"tpv\">").expect(path)..];
        assert!(
            fig.contains("THE FINAL SCREEN"),
            "{path}: the latest capture"
        );
        assert!(
            fig.contains(&format!(
                ">{}</time>",
                ttyd::domain::text::ymd(NOW - 30 * DAY)
            )),
            "{path}: dated when it was last seen"
        );
        assert!(!fig.contains("BANNER"), "{path}: not the last archived one");
    }
}

#[tokio::test]
async fn opt_out_deletes_every_version_and_hide_keeps_them() {
    let (app, pool) = setup().await;
    let a = insert(&pool, "mud", "telnet", "live").await;
    capture(&pool, a.id, NOW, "HELLO").await;
    capture(&pool, a.id, NOW + DAY, "WORLD").await;
    assert_eq!(versions(&pool, a.id).await, 2);
    // Admin hide: hidden from the site, data kept, capture goes on.
    assert!(preview::set_hidden(&pool, 2, &a, true, NOW).await.unwrap());
    assert!(preview::shown(&pool, a.id).await.unwrap().is_none());
    assert!(
        preview::for_page(&pool, a.id, true)
            .await
            .unwrap()
            .is_none(),
        "hidden on a dormant page too"
    );
    assert_eq!(versions(&pool, a.id).await, 2, "data kept");
    assert!(
        preview::capture_due(&pool, a.id, NOW + 3 * DAY)
            .await
            .unwrap()
    );
    let (_, page) = get(&app, "/a/mud", &[]).await;
    assert!(!page.contains("WORLD"));
    preview::set_hidden(&pool, 2, &a, false, NOW).await.unwrap();
    let (_, page) = get(&app, "/a/mud", &[]).await;
    assert!(page.contains("WORLD"), "shown again");
    // Owner opt-out: capture stops, and every version goes with the stored screen.
    let a = apps::get_by_slug(&pool, "mud").await.unwrap().unwrap();
    assert!(
        preview::set_capture_opt_out(&pool, 1, &a, true, NOW)
            .await
            .unwrap()
    );
    assert_eq!(versions(&pool, a.id).await, 0);
    assert!(
        !preview::capture_due(&pool, a.id, NOW + 10 * DAY)
            .await
            .unwrap()
    );
    // A capture that finishes after opting out isn't stored, nor recorded.
    capture(&pool, a.id, NOW + 60, "LATE").await;
    assert!(preview::shown(&pool, a.id).await.unwrap().is_none());
    assert_eq!(versions(&pool, a.id).await, 0);
    // Every control is audit-logged.
    let actions: Vec<String> = sqlx::query_scalar("SELECT action FROM audit_log ORDER BY id")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(
        actions,
        ["preview_hidden", "preview_shown", "capture_opt_out"]
    );
    // Deleting the listing deletes its versions (cascade).
    let b = insert(&pool, "gone", "telnet", "live").await;
    capture(&pool, b.id, NOW, "X").await;
    sqlx::query("DELETE FROM apps WHERE id = ?")
        .bind(b.id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(versions(&pool, b.id).await, 0);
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
    // 0.3.6: the popup gets the screen alone, no caption.
    assert!(html.starts_with("<pre class=\"tp\">"), "{html}");
    assert!(
        !html.contains("tp-cap") && !html.contains("Captured"),
        "{html}"
    );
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

    // 0.3.8: built once and served as stored bytes for a minute (a new capture shows up
    // with the next build), gzipped when the client takes it.
    let b = insert(&pool, "late", "telnet", "live").await;
    capture(&pool, b.id, NOW, "LATE GREETING").await;
    let (_, again) = get(&app, "/previews.json", &[]).await;
    assert_eq!(again, body, "the same bytes within the minute");
    let (resp, gz) = get_bytes(&app, "/previews.json", &[("accept-encoding", "gzip")]).await;
    assert_eq!(resp.headers()[header::CONTENT_ENCODING], "gzip");
    assert_eq!(resp.headers()[header::VARY], "Accept-Encoding");
    let mut plain = String::new();
    std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(gz.as_slice()), &mut plain)
        .unwrap();
    assert_eq!(plain, body);
}

#[tokio::test]
async fn the_greeting_charset_comes_from_the_server_then_the_directory() {
    use std::collections::BTreeMap;
    use ttyd::preview::{Charset, Observed};
    let (_app, pool) = setup().await;
    let a = insert(&pool, "chinese-mud", "telnet", "live").await;
    let vars = |cs: &str| -> BTreeMap<String, Vec<String>> {
        [("CHARSET".to_string(), vec![cs.to_string()])]
            .into_iter()
            .collect()
    };
    // Nothing known: CP437 later (None here).
    assert_eq!(preview::charset_for(&pool, a.id, None).await.unwrap(), None);
    // The directory's record (mu*index's charset field, via apps.charset).
    sqlx::query("UPDATE apps SET charset = 'big5' WHERE id = ?")
        .bind(a.id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        preview::charset_for(&pool, a.id, None).await.unwrap(),
        Some(Charset::Big5)
    );
    // The server's own MSSP CHARSET comes first; a declared UTF-8 doesn't decide.
    let gbk = vars("GBK");
    assert_eq!(
        preview::charset_for(&pool, a.id, Some(&gbk)).await.unwrap(),
        Some(Charset::Gbk)
    );
    let utf8 = vars("UTF-8");
    assert_eq!(
        preview::charset_for(&pool, a.id, Some(&utf8))
            .await
            .unwrap(),
        Some(Charset::Big5)
    );
    // The last MSSP stored counts when this probe had none.
    ttyd::db::probe::record_meta(
        &pool,
        a.id,
        NOW,
        &ttyd::probe::mssp::Meta::from_vars(vars("euc-kr")),
    )
    .await
    .unwrap();
    assert_eq!(
        preview::charset_for(&pool, a.id, None).await.unwrap(),
        Some(Charset::EucKr)
    );
    // The database only takes known names.
    assert!(
        sqlx::query("UPDATE apps SET charset = 'klingon' WHERE id = ?")
            .bind(a.id)
            .execute(&pool)
            .await
            .is_err()
    );
    // End to end: GBK bytes become Chinese with the charset, and since 0.3.6 (D56) without
    // one too: the detector reads them as GBK. CP437 art stays CP437.
    let bytes = encoding_rs_gbk("欢迎光临");
    match Capture::from_read(Some(&bytes), Some(Charset::Gbk)) {
        Capture::Screen(p, o) => {
            assert_eq!(p.plain(), "欢迎光临");
            assert_eq!(o, Some(Observed::Legacy(Charset::Gbk)));
        }
        other => panic!("{other:?}"),
    }
    let greeting = encoding_rs_gbk("北大侠客行\r\n欢迎光临，请输入您的英文名字：");
    match Capture::from_read(Some(&greeting), None) {
        Capture::Screen(p, o) => {
            assert_eq!(p.plain(), "北大侠客行\n欢迎光临，请输入您的英文名字：");
            assert_eq!(o, Some(Observed::Legacy(Charset::Gbk)));
        }
        other => panic!("{other:?}"),
    }
    let art: &[u8] = b"\xdb\xdb\xb2\xb1\xb0 \xc9\xcd\xcd\xbb\r\n\xdb\xdb\xb2\xb1\xb0 \xba BBS \xba\r\n\xc8\xcd\xcd\xbc";
    match Capture::from_read(Some(art), None) {
        Capture::Screen(p, o) => {
            assert!(p.plain().starts_with("██▓▒░ ╔══╗"), "{}", p.plain());
            assert_eq!(o, Some(Observed::Legacy(Charset::Cp437)));
        }
        other => panic!("{other:?}"),
    }
}

fn encoding_rs_gbk(s: &str) -> Vec<u8> {
    encoding_rs::GBK.encode(s).0.into_owned()
}
