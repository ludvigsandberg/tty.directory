//! Route tests for the directory page, static assets and headers.

use crate::common::*;
use axum::http::{StatusCode, header};
use ttyd::web::assets::{Assets, IMMUTABLE};

#[tokio::test]
async fn directory_renders_with_security_headers() {
    let app = fake_app().await;
    let (resp, body) = get(&app, "/", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let h = resp.headers();
    assert_eq!(h[header::CONTENT_SECURITY_POLICY], ttyd::web::CSP);
    assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(
        h[header::REFERRER_POLICY],
        "strict-origin-when-cross-origin"
    );
    assert_eq!(h[header::CACHE_CONTROL], "no-cache");
    assert!(
        h.get(header::STRICT_TRANSPORT_SECURITY).is_none(),
        "HSTS is prod-only"
    );
    assert!(body.starts_with("<!DOCTYPE html>"));
    assert!(body.contains("people online right now"));
    // All rows are present; dormant ones are hidden by default.
    let all = rows(&body);
    assert!(all.len() >= 40);
    assert!(all.iter().any(|(s, h)| s == "old-gods-mush" && *h));
    assert!(all.iter().any(|(s, h)| s == "aardwolf" && !*h));
}

#[tokio::test]
async fn etag_gives_304() {
    let app = fake_app().await;
    let (resp, _) = get(&app, "/", &[]).await;
    let etag = resp.headers()[header::ETAG].to_str().unwrap().to_string();
    // Fixture times are relative to `now`, so the page is deterministic.
    let (resp2, body2) = get(&app, "/", &[("if-none-match", &etag)]).await;
    assert_eq!(resp2.status(), StatusCode::NOT_MODIFIED);
    assert!(body2.is_empty());
    let (resp3, _) = get(&app, "/", &[("if-none-match", "\"nope\"")]).await;
    assert_eq!(resp3.status(), StatusCode::OK);
}

#[tokio::test]
async fn server_side_filters_and_sorts() {
    let app = fake_app().await;
    // `/?kind=bbs` alone redirects here (D40; see tests/categories.rs).
    let (_, body) = get(&app, "/bbs", &[]).await;
    let v = visible(&body);
    assert!(!v.is_empty());
    assert!(
        v.iter().all(|s| [
            "vertrauen",
            "level-29",
            "hearthstone-tavern-bbs",
            "telegraph-office",
            "ansi-atelier",
            "doorway-bbs",
            "qsl-board"
        ]
        .contains(&s.as_str())),
        "{v:?}"
    );

    let (_, body) = get(&app, "/?q=fyrtorn", &[]).await;
    assert_eq!(visible(&body), ["kolmardens-fyrtorn"]);

    // Default sort (D50, 0.3.4): players online desc.
    let (_, body) = get(&app, "/", &[]).await;
    let v = visible(&body);
    assert_eq!(&v[..3], ["glasswater-shores", "aardwolf", "achaea"]);
    // Popular (D25, likes desc) is still one link away.
    let (_, body) = get(&app, "/?sort=popular", &[]).await;
    let v = visible(&body);
    assert_eq!(
        &v[..3],
        [
            "glasswater-shores",
            "pixelwar",
            "sdf-public-access-unix-system"
        ]
    );

    // Players sort: fresh players desc first; the stale 88 of Neon Undercity doesn't count.
    let (_, body) = get(&app, "/?sort=players", &[]).await;
    let v = visible(&body);
    assert_eq!(&v[..3], ["glasswater-shores", "aardwolf", "achaea"]);
    let neon = v.iter().position(|s| s == "neon-undercity").unwrap();
    let last_with_players = v.iter().position(|s| s == "starport-kessel").unwrap();
    assert!(
        neon > last_with_players,
        "stale player data must not sort as known"
    );

    let (_, body) = get(&app, "/?dormant=1&status=down", &[]).await;
    let v = visible(&body);
    assert!(
        v.contains(&"old-gods-mush".to_string()) && v.contains(&"level-29".to_string()),
        "{v:?}"
    );

    let (_, body) = get(&app, "/?q=zzzz-no-match", &[]).await;
    assert!(visible(&body).is_empty());
    assert!(
        !tag_with_id(&body, "empty").contains(" hidden"),
        "empty message shown"
    );
}

#[tokio::test]
async fn ssh_apps_never_show_players() {
    let app = fake_app().await;
    let (_, body) = get(&app, "/", &[]).await;
    // No number, ever (D23); since 0.3.5 a dimmed "–" says why (D55).
    let row = body
        .split("<li class=\"row\" id=\"pixelwar\"")
        .nth(1)
        .unwrap();
    assert!(
        row.contains(
            "<span class=\"pl pn\" title=\"This server doesn't report a player count (MSSP)\">"
        ),
        "SSH row players cell is the no-count dash"
    );
    assert_eq!(
        cell(&body, "pixelwar", "pl pn"),
        "<span aria-hidden=\"true\">–</span><span class=\"sr\">No player count. This server doesn't report a player count (MSSP)</span>"
    );
    // Telnet rows show the number only (the word "online" is screen-reader text).
    assert_eq!(
        cell(&body, "aardwolf", "pl"),
        "212<span class=\"sr\"> online</span>"
    );
}

/// Inner HTML of the `<span class="{class}" ...>` cell in the row for `slug`.
fn cell(body: &str, slug: &str, class: &str) -> String {
    // Anchor on the list row itself (Start here / New links also carry data-slug).
    let row = body
        .split(&format!("<li class=\"row\" id=\"{slug}\""))
        .nth(1)
        .unwrap()
        .split("</li>")
        .next()
        .unwrap();
    let start = row.find(&format!("<span class=\"{class}\"")).unwrap();
    let open_end = start + row[start..].find('>').unwrap() + 1;
    // Cells here contain at most one nested span level.
    let rest = &row[open_end..];
    let mut depth = 0;
    let mut i = 0;
    while i < rest.len() {
        if rest[i..].starts_with("<span") {
            depth += 1;
        } else if rest[i..].starts_with("</span>") {
            if depth == 0 {
                return rest[..i].to_string();
            }
            depth -= 1;
        }
        i += rest[i..].chars().next().unwrap().len_utf8();
    }
    panic!("unclosed cell");
}

#[tokio::test]
async fn hostile_text_is_escaped() {
    let app = fake_app().await;
    let (_, body) = get(&app, "/", &[]).await;
    assert!(!body.contains("<script>alert"), "raw script tag leaked");
    assert!(body.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(!body.contains('\u{1B}') && !body.contains('\u{202E}'));
    // Query echo is escaped too.
    let (_, body) = get(&app, "/?q=%22%3E%3Cimg%20src%3Dx%3E", &[]).await;
    assert!(!body.contains("\"><img"), "query reflected unescaped");
}

#[tokio::test]
async fn likes_are_plain_text_and_copy_buttons_start_inert() {
    let app = fake_app().await;
    let (_, body) = get(&app, "/", &[]).await;
    // Likes: number only, no glyph, no link.
    assert_eq!(
        cell(&body, "aardwolf", "lk"),
        "<span class=\"lkc\">87</span><span class=\"sr\"> likes</span>"
    );
    // Design tweak: zero likes show nothing in the row; screen readers hear "No likes".
    assert!(body.contains("<span class=\"lkc\"></span><span class=\"sr\">No likes</span>"));
    assert!(!body.contains("<span class=\"lkc\">0</span>"));
    assert!(!body.contains('▲'));
    // Copy: the command is plain text until JS turns it into a button; the label starts hidden.
    let cm = cell(&body, "aardwolf", "cm");
    assert!(cm.contains("data-copy=\"telnet aardmud.org\""), "{cm}");
    assert!(cm.contains("<code>telnet aardmud.org</code>"), "{cm}");
    // WCAG 2.5.3: the label is part of the button's name ("<command> Copy"), so it isn't
    // aria-hidden; `hidden` keeps it out of sight and out of the name until JS runs.
    assert!(
        cm.contains("<code>telnet aardmud.org</code> <span class=\"cp\" hidden>Copy</span>"),
        "{cm}"
    );
    assert!(
        !cm.contains("aria-label"),
        "the name comes from the visible text: {cm}"
    );
    assert!(!cm.contains("<button"), "no button element before JS: {cm}");
}

#[tokio::test]
async fn one_live_count_tabs_and_sort_headers() {
    let app = fake_app().await;
    let (_, body) = get(&app, "/?kind=bbs&dormant=1", &[]).await;
    // One count everywhere: 43 apps are in state live in the fixture. On a category the
    // search box counts that kind (D40); the home placeholder rides along for the tabs.
    assert!(body.contains("data-search=\"Search 43 live apps\""));
    let ph = body.split("placeholder=\"").nth(1).unwrap();
    assert!(ph.starts_with("Search 7 live BBSes\""), "{}", &ph[..40]);
    assert!(body.contains("<span id=\"live-n\">43</span> live apps."));
    // Kind tabs are links that keep the other state; the active one is marked. A kind with
    // a category page goes in the path (D40).
    assert!(body.contains("href=\"/bbs?dormant=1\" data-kind=\"bbs\" aria-current=\"true\""));
    assert!(body.contains("href=\"/?dormant=1\" data-kind=\"\">All"));
    // Sort headers: links, the active one aria-current (M9: the list isn't an ARIA table,
    // so aria-sort, which ARIA allows only on column headers, was invalid).
    // Players is the default (D50), so Online needs no parameter and Likes does.
    assert!(body.contains("<a class=\"sort\" href=\"/bbs?dormant=1\" data-sort=\"players\" aria-current=\"true\"><span class=\"sr\">Sort by </span>Online"));
    assert!(body.contains("<a class=\"sort\" href=\"/bbs?dormant=1&amp;sort=popular\" data-sort=\"popular\"><span class=\"sr\">Sort by </span>Likes"));
    assert!(!body.contains("role=\"table\"") && !body.contains("role=\"row\""));
    // The default sort is first in data-sorts (app.js relies on that).
    assert!(body.contains("data-sorts=\"players popular newest uptime\""));
    // The Filters disclosure shows how many hidden filters are active.
    let fcount = body.split("id=\"fcount\"").nth(1).unwrap();
    assert!(fcount.starts_with("> · 1</span>"), "{}", &fcount[..40]);
    // Terminal line and header nav.
    assert!(body.contains("data-copy=\"ssh tty.directory\""));
    assert!(body.contains("data-copy=\"telnet tty.directory\""));
    assert!(body.contains("href=\"/about/connect\""));
    assert!(body.contains("href=\"/random\">Random</a>"));
}

#[tokio::test]
async fn embedded_static_assets_are_immutable() {
    let app = fake_app().await;
    let (_, page) = get(&app, "/", &[]).await;
    let css = page
        .split("rel=\"stylesheet\" href=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_string();
    assert!(css.starts_with("/static/app.") && css != "/static/app.css");
    let (resp, body) = get(&app, &css, &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CACHE_CONTROL], IMMUTABLE);
    assert!(
        resp.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/css")
    );
    assert!(body.contains("--font-ui:"));
    let (resp, _) = get(&app, "/static/app.css", &[]).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn disk_assets_are_no_cache() {
    let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/static"));
    let app = app(&[("TTYD_DEV_FAKE_DATA", "1")], Assets::Disk(dir)).await;
    let (resp, body) = get(&app, "/static/app.js", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-cache");
    assert!(body.contains("rowFromData"));
    let (resp, _) = get(&app, "/static/../Cargo.toml", &[]).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn gzip_when_accepted() {
    let app = fake_app().await;
    let (resp, _) = get(&app, "/", &[("accept-encoding", "gzip")]).await;
    assert_eq!(resp.headers()[header::CONTENT_ENCODING], "gzip");
}

#[tokio::test]
async fn not_found_and_healthz() {
    let app = fake_app().await;
    let (resp, body) = get(&app, "/nope", &[]).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    assert!(body.contains("Not found"));
    assert_eq!(
        resp.headers()[header::CONTENT_SECURITY_POLICY],
        ttyd::web::CSP
    );
    let (resp, _) = get(&app, "/healthz", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn empty_db_renders() {
    let app = app(&[], Assets::embedded()).await;
    let (resp, body) = get(&app, "/", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(rows(&body).is_empty());
    // D27: without enough player data, the line shows live/up counts instead.
    assert!(
        body.contains(">0</span> live apps · <span id=\"up-n\">0</span> up right now."),
        "counts form expected"
    );
    assert!(
        !body.contains("people online"),
        "no online clause without player data"
    );
    assert!(!tag_with_id(&body, "empty").contains(" hidden"));
}

/// The opening tag of the element with `id`.
fn tag_with_id<'a>(html: &'a str, id: &str) -> &'a str {
    let at = html.find(&format!("id=\"{id}\"")).expect("id present");
    let start = html[..at].rfind('<').unwrap();
    let end = at + html[at..].find('>').unwrap();
    &html[start..=end]
}

#[tokio::test]
async fn page_budget_at_500_rows() {
    // SPEC §12.10: `/` <= 60 KB gzipped at 500 apps. Measured with the server's own gzip.
    let app = app(&[("TTYD_DEV_FAKE_DATA", "500")], Assets::embedded()).await;
    let (_, body) = get(&app, "/", &[]).await;
    assert_eq!(rows(&body).len(), 500);
    let (resp, gz) = get_bytes(&app, "/", &[("accept-encoding", "gzip")]).await;
    assert_eq!(resp.headers()[header::CONTENT_ENCODING], "gzip");
    eprintln!(
        "/ at 500 rows: {} bytes raw, {} bytes gzipped",
        body.len(),
        gz.len()
    );
    assert!(gz.len() <= 60 * 1024, "gzipped page is {} bytes", gz.len());
}

#[tokio::test]
async fn js_css_and_font_budgets() {
    // SPEC §12.10: one JS file ≤ 15 KB gzipped, one CSS file ≤ 15 KB gzipped, exactly two
    // preloaded fonts. Measured as served (embedded, fingerprinted, with the server's gzip).
    let app = fake_app().await;
    let (_, page) = get(&app, "/", &[]).await;
    let url_of = |marker: &str| {
        page.split(marker)
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
            .to_string()
    };
    for (what, url) in [
        ("JS", url_of("<script src=\"")),
        ("CSS", url_of("rel=\"stylesheet\" href=\"")),
    ] {
        let (resp, gz) = get_bytes(&app, &url, &[("accept-encoding", "gzip")]).await;
        assert_eq!(resp.headers()[header::CONTENT_ENCODING], "gzip", "{what}");
        eprintln!("{what} {url}: {} bytes gzipped", gz.len());
        assert!(
            gz.len() <= 15 * 1024,
            "{what} is {} bytes gzipped",
            gz.len()
        );
    }
    assert_eq!(page.matches("<script src=").count(), 1, "one JS file");
    assert_eq!(
        page.matches("rel=\"stylesheet\"").count(),
        1,
        "one CSS file"
    );
    assert_eq!(
        page.matches("rel=\"preload\"").count(),
        2,
        "two preloaded fonts"
    );
}

#[tokio::test]
async fn status_json_shape() {
    let app = fake_app().await;
    let (resp, body) = get(&app, "/api/status.json", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CONTENT_TYPE], "application/json");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["live_count"], 43);
    assert_eq!(v["live_count_text"], "43");
    // 2,089 reported, less Bramblewood MUCK's static 71 (D52).
    assert_eq!(v["online_total_text"], "2,018");
    assert_eq!(v["apps"]["bramblewood-muck"]["players_static"], true);
    // The fixture has many reporting apps and > 100 players: online form (D27).
    assert_eq!(v["headline"], "online");
    assert!(v["up_count"].as_u64().unwrap() > 0);
    let a = &v["apps"]["aardwolf"];
    assert_eq!(a["status"], "up");
    assert_eq!(a["label"], "Up");
    assert_eq!(a["players"], 212);
    assert_eq!(a["uptime_text"], "99.9%");
    assert!(a["title"].as_str().unwrap().starts_with("Up · checked "));
    // SSH apps never carry players (D23); the field is absent, not null.
    let p = v["apps"]["pixelwar"].as_object().unwrap();
    assert!(!p.contains_key("players") && !p.contains_key("players_text"));
    // Dormant rows are included (they are in the DOM too).
    assert_eq!(v["apps"]["old-gods-mush"]["status"], "down");
}

#[tokio::test]
async fn healthz_reports_probes_off() {
    let app = fake_app().await;
    let (resp, body) = get(&app, "/healthz", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(body, "ok db; probes off\n");
}

#[tokio::test]
async fn healthz_alerts_when_backups_go_unverified() {
    use std::time::{Duration, SystemTime};
    let dir = tempfile::tempdir().unwrap();
    // write-lint: everything below lives in the tempdir just made.
    let db_path = dir.path().join("ttyd.sqlite");
    let pool = ttyd::db::open(&db_path, ttyd::db::OpenMode::Create)
        .await
        .unwrap();
    ttyd::db::migrate(&pool).await.unwrap();
    let make = |hours: Option<&str>| {
        let mut env = vec![("TTYD_DB_PATH".to_string(), db_path.display().to_string())];
        if let Some(h) = hours {
            env.push(("TTYD_BACKUP_MAX_AGE_HOURS".into(), h.into()));
        }
        let config = ttyd::config::Config::from_lookup(|k| {
            env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())
        })
        .unwrap();
        crate::common::TestApp {
            router: ttyd::web::router(ttyd::web::AppState::new(
                pool.clone(),
                std::sync::Arc::new(config),
                std::sync::Arc::new(ttyd::web::assets::Assets::embedded()),
                None,
            )),
            _dir: tempfile::tempdir().unwrap(),
        }
    };
    // Not configured (dev, or no nightly job): no backup check at all.
    let (resp, body) = get(&make(None), "/healthz", &[]).await;
    assert_eq!(
        (resp.status(), body.as_str()),
        (StatusCode::OK, "ok db; probes off\n")
    );
    // Configured, never verified: 503 for the monitor, but update.sh's ?backup=skip passes.
    let app = make(Some("30"));
    let (resp, body) = get(&app, "/healthz", &[]).await;
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(body.starts_with("backups never verified"), "{body}");
    let (resp, body) = get(&app, "/healthz?backup=skip", &[]).await;
    assert_eq!(
        (resp.status(), body.as_str()),
        (StatusCode::OK, "ok db; probes off\n")
    );
    // The nightly job's marker, just touched: healthy, with its age.
    let marker = ttyd::backup::verified_marker(&db_path);
    std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
    let f = std::fs::File::create(&marker).unwrap();
    let (resp, body) = get(&app, "/healthz", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(body, "ok db; probes off; backups verified 0h ago\n");
    // A night missed: 29 h is still fine, 31 h alerts.
    f.set_modified(SystemTime::now() - Duration::from_secs(29 * 3600))
        .unwrap();
    let (resp, _) = get(&app, "/healthz", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    f.set_modified(SystemTime::now() - Duration::from_secs(31 * 3600))
        .unwrap();
    let (resp, body) = get(&app, "/healthz", &[]).await;
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(
        body.starts_with("backups not verified for 31h (allowed 30h)"),
        "{body}"
    );
    // The setting must make sense.
    assert!(
        ttyd::config::Config::from_lookup(
            |k| (k == "TTYD_BACKUP_MAX_AGE_HOURS").then(|| "0".into())
        )
        .is_err()
    );
}

#[tokio::test]
async fn logged_out_directory_pages_come_precompressed_and_match() {
    use std::io::Read;
    let (app, pool) = crate::common::app_with_pool().await;
    for (slug, kind) in [("a-mud", "mud"), ("a-bbs", "bbs")] {
        sqlx::query(
            "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, multi_user, created_at, updated_at, live_at)
             VALUES (?, ?, ?, 'open', 'telnet', ? || '.example', 23, 'live', 1, 0, 0, 0)",
        )
        .bind(slug)
        .bind(slug)
        .bind(kind)
        .bind(slug)
        .execute(&pool)
        .await
        .unwrap();
    }
    for path in ["/", "/muds", "/bbs"] {
        let (plain, html) = get(&app, path, &[]).await;
        assert_eq!(plain.status(), StatusCode::OK, "{path}");
        assert!(
            plain.headers().get(header::CONTENT_ENCODING).is_none(),
            "{path}"
        );
        let (gz, bytes) =
            crate::common::get_bytes(&app, path, &[("accept-encoding", "gzip, br")]).await;
        assert_eq!(gz.headers()[header::CONTENT_ENCODING], "gzip", "{path}");
        assert!(
            gz.headers()[header::VARY]
                .to_str()
                .unwrap()
                .contains("Accept-Encoding")
        );
        let mut unzipped = String::new();
        flate2::read::GzDecoder::new(&bytes[..])
            .read_to_string(&mut unzipped)
            .unwrap();
        assert_eq!(unzipped, html, "{path}: the same page either way");
        assert!(html.contains("a-mud"), "{path}");
        // Same page, same ETag: a revalidation is a 304.
        let etag = gz.headers()[header::ETAG].to_str().unwrap().to_string();
        assert_eq!(plain.headers()[header::ETAG].to_str().unwrap(), etag);
        let (again, _) = get(&app, path, &[("if-none-match", &etag)]).await;
        assert_eq!(again.status(), StatusCode::NOT_MODIFIED, "{path}");
        // A gzip refusal gets the plain page.
        let (refused, body) = get(&app, path, &[("accept-encoding", "gzip;q=0")]).await;
        assert!(refused.headers().get(header::CONTENT_ENCODING).is_none());
        assert_eq!(body, html);
    }
    // Category pages are cached separately from the directory.
    let (_, muds) = get(&app, "/muds", &[]).await;
    let (_, home) = get(&app, "/", &[]).await;
    assert_ne!(muds, home);
    // A query isn't cached: it still renders for that query.
    let (_, q) = get(&app, "/?q=a-bbs", &[]).await;
    assert!(q.contains("a-bbs"));
}

#[tokio::test]
async fn about_crawler_page() {
    let app = app(
        &[
            ("TTYD_DEV_FAKE_DATA", "1"),
            ("TTYD_ADMIN_CONTACT", "admin@tty.directory"),
            ("TTYD_PROBE_INTERVAL_SECS", "300"),
            ("TTYD_META_INTERVAL_SECS", "1800"),
        ],
        Assets::embedded(),
    )
    .await;
    let (resp, body) = get(&app, "/about/crawler", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()[header::CONTENT_SECURITY_POLICY],
        ttyd::web::CSP
    );
    assert!(body.contains("<title>Crawler · tty.directory</title>"));
    assert!(
        body.contains("every 5 minutes"),
        "liveness interval from config"
    );
    assert!(
        body.contains("every 30 minutes"),
        "MSSP interval from config"
    );
    assert!(body.contains("SSH-2.0-ttydirectory_probe"));
    assert!(body.contains("probe.tty.directory"));
    assert!(body.contains("href=\"mailto:admin@tty.directory\""));
    assert!(body.contains("Show live player counts"));
    assert!(body.contains("href=\"https://tintin.mudhalla.net/protocols/mssp/\""));
    // Without a contact (dev), the page still renders with a neutral fallback.
    let dev = fake_app().await;
    let (_, body) = get(&dev, "/about/crawler", &[]).await;
    assert!(body.contains("contact the site admin"));
}
