//! M5: app pages, fragments, discovery (Start here, New this week, /random, feed),
//! Open Graph, private connect markup, and `ttyd feature`.

use crate::common::*;
use axum::http::{StatusCode, header};
use ttyd::db::{self, OpenMode};
use ttyd::web::assets::Assets;

fn between<'a>(s: &'a str, start: &str, end: &str) -> &'a str {
    let i = s
        .find(start)
        .unwrap_or_else(|| panic!("{start:?} not found"))
        + start.len();
    let j = i + s[i..].find(end).unwrap();
    &s[i..j]
}

fn meta(body: &str, attr: &str, name: &str) -> String {
    between(body, &format!("{attr}=\"{name}\" content=\""), "\"").to_string()
}

#[tokio::test]
async fn app_page_has_title_canonical_and_og() {
    let app = app(
        &[
            ("TTYD_DEV_FAKE_DATA", "1"),
            ("TTYD_BASE_URL", "https://tty.directory"),
        ],
        Assets::embedded(),
    )
    .await;
    let (resp, body) = get(&app, "/a/pixelwar", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(body.contains("<title>pixelwar · tty.directory</title>"));
    assert!(body.contains("<link rel=\"canonical\" href=\"https://tty.directory/a/pixelwar\">"));
    assert_eq!(
        meta(&body, "property", "og:url"),
        "https://tty.directory/a/pixelwar"
    );
    assert_eq!(
        meta(&body, "property", "og:title"),
        "pixelwar · tty.directory"
    );
    assert!(meta(&body, "name", "description").starts_with("Shared 256x128 canvas"));
    let og_image = meta(&body, "property", "og:image");
    assert!(
        og_image.starts_with("https://tty.directory/static/og.") && og_image.ends_with(".png"),
        "{og_image}"
    );
    assert_eq!(meta(&body, "name", "twitter:card"), "summary_large_image");
    assert_eq!(meta(&body, "name", "twitter:image"), og_image);
    // The image itself is served (fingerprinted, immutable).
    let path = og_image.trim_start_matches("https://tty.directory");
    let (img, bytes) = get_bytes(&app, path, &[]).await;
    assert_eq!(img.status(), StatusCode::OK);
    assert_eq!(img.headers()[header::CONTENT_TYPE], "image/png");
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    // Content: status line with relative times in <time> elements, charts, details.
    assert!(body.contains("<p class=\"sl\"><span class=\"st-word\">Up</span>"));
    assert!(
        body.contains("<time datetime=\""),
        "times are <time datetime>"
    );
    assert!(body.contains(" UTC\">checked "), "exact UTC time in title");
    // D45: the uptime ribbon (`solo`, 8 px, when there's no players chart above it).
    assert!(body.contains("<figure class=\"sc-up") && body.contains("<svg class=\"sc-ribbon\""));
    assert!(body.contains("<dt>Access</dt>"));
    // Private connect form is present for SSH.
    assert!(body.contains("data-private=\"ssh -o PubkeyAuthentication=no -o ForwardAgent=no -p 2222 pixelwar.example\""));
}

#[tokio::test]
async fn every_page_has_og_image_and_twitter_card() {
    let app = fake_app().await;
    for path in [
        "/",
        "/about",
        "/about/crawler",
        "/about/connect",
        "/about/private-connect",
        "/a/aardwolf",
        "/nope",
    ] {
        let (_, body) = get(&app, path, &[]).await;
        assert!(
            body.contains("property=\"og:image\" content=\"http://localhost:8080/static/og."),
            "{path}"
        );
        assert!(
            body.contains("name=\"twitter:card\" content=\"summary_large_image\""),
            "{path}"
        );
    }
    let (_, body) = get(&app, "/nope", &[]).await;
    assert!(
        body.contains("name=\"robots\" content=\"noindex\""),
        "404 is not indexed"
    );
}

#[tokio::test]
async fn fragment_is_just_the_expanded_content() {
    let app = fake_app().await;
    let (resp, body) = get(&app, "/a/glasswater-shores/fragment", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(body.starts_with("<div class=\"xp\">"), "{}", &body[..60]);
    assert!(!body.contains("<html") && !body.contains("<head"));
    assert!(body.contains("1,284 online"));
    // D45: the compact players chart.
    assert!(
        body.contains("<figure class=\"sc players compact\""),
        "MSSP apps get the players chart"
    );
    let (_, ssh) = get(&app, "/a/pixelwar/fragment", &[]).await;
    assert!(!ssh.contains("class=\"sc players"), "SSH apps never do");
    // Uptime alone in the compact row: the 8 px ribbon.
    assert!(ssh.contains("<figure class=\"sc-up compact solo\""));
    let (resp, _) = get(&app, "/a/nope/fragment", &[]).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn dormant_down_and_key_identity_details() {
    let app = fake_app().await;
    let (_, body) = get(&app, "/a/old-gods-mush", &[]).await;
    assert!(body.contains("Dormant: this app has been down for more than 14 days"));
    assert!(
        body.contains("<span class=\"st-word\">Down</span> for <time"),
        "down for <relative>"
    );
    // Dormant = down for more than 14 days; the fixture has it down for 20 (D28 span).
    assert!(body.contains(">20 days</time>"), "relative span, D28");
    assert!(body.contains("last up <time"));
    let (_, body) = get(&app, "/a/ssh-chat", &[]).await;
    assert!(body.contains("This app uses your SSH key as your identity"));
    assert!(
        !body.contains("data-private="),
        "key-identity apps have no private form"
    );
    let (_, body) = get(&app, "/a/deepdelve", &[]).await;
    assert!(body.contains("<dt>TLS</dt>") && body.contains("Use a MUD client with TLS"));
}

/// Real DB: only live and dormant apps have pages; verifying/rejected/hidden 404; D20 bans.
#[tokio::test]
async fn app_pages_only_for_public_states() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.sqlite");
    let pool = db::open(&path, OpenMode::Create).await.unwrap();
    db::migrate(&pool).await.unwrap();
    for (slug, state) in [
        ("live-one", "live"),
        ("dormant-one", "dormant"),
        ("verifying-one", "verifying"),
        ("rejected-one", "rejected"),
        ("hidden-one", "hidden"),
    ] {
        sqlx::query(
            "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, created_at, updated_at, live_at)
             VALUES (?, ?, 'mud', 'open', 'telnet', ? || '.example', 23, ?, 0, 0, 0)",
        )
        .bind(slug)
        .bind(slug)
        .bind(slug)
        .bind(state)
        .execute(&pool)
        .await
        .unwrap();
    }
    // A live app submitted by a banned user is hidden (D20).
    sqlx::query("INSERT INTO users (id, github_id, github_login, github_created_at, created_at, is_banned) VALUES (1, 1, 'bad', 0, 0, 1)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, created_at, updated_at, submitted_by)
         VALUES ('banned-one', 'b', 'mud', 'open', 'telnet', 'b.example', 23, 'live', 0, 0, 1)",
    )
    .execute(&pool)
    .await
    .unwrap();

    let state = ttyd::web::AppState::new(
        pool,
        std::sync::Arc::new(ttyd::config::Config::from_lookup(|_| None).unwrap()),
        std::sync::Arc::new(Assets::embedded()),
        None,
    );
    let app = TestApp {
        router: ttyd::web::router(state),
        _dir: dir,
    };
    for (slug, want) in [
        ("live-one", StatusCode::OK),
        ("dormant-one", StatusCode::OK),
        ("verifying-one", StatusCode::NOT_FOUND),
        ("rejected-one", StatusCode::NOT_FOUND),
        ("hidden-one", StatusCode::NOT_FOUND),
        ("banned-one", StatusCode::NOT_FOUND),
    ] {
        let (resp, _) = get(&app, &format!("/a/{slug}"), &[]).await;
        assert_eq!(resp.status(), want, "{slug}");
    }
    let (_, body) = get(&app, "/a/live-one", &[]).await;
    assert!(body.contains("Not checked yet"), "no app_status yet");
    assert!(body.contains("No uptime data yet"));
}

#[tokio::test]
async fn random_only_picks_live_up_apps() {
    let app = fake_app().await;
    let (_, status) = get(&app, "/api/status.json", &[]).await;
    let v: serde_json::Value = serde_json::from_str(&status).unwrap();
    for _ in 0..40 {
        let (resp, _) = get(&app, "/random", &[]).await;
        assert_eq!(resp.status(), StatusCode::FOUND);
        let loc = resp.headers()[header::LOCATION]
            .to_str()
            .unwrap()
            .to_string();
        let slug = loc.strip_prefix("/a/").expect("redirects to an app page");
        assert_eq!(v["apps"][slug]["status"], "up", "{slug}");
        assert_ne!(slug, "old-gods-mush", "dormant apps are never picked");
    }
    // With nothing up, /random goes home.
    let empty = app_empty().await;
    let (resp, _) = get(&empty, "/random", &[]).await;
    assert_eq!(resp.headers()[header::LOCATION], "/");
}

async fn app_empty() -> TestApp {
    app(&[], Assets::embedded()).await
}

#[tokio::test]
async fn atom_feed_is_well_formed_and_correct() {
    use quick_xml::Reader;
    use quick_xml::events::Event;

    let app = app(
        &[
            ("TTYD_DEV_FAKE_DATA", "1"),
            ("TTYD_BASE_URL", "https://tty.directory"),
        ],
        Assets::embedded(),
    )
    .await;
    let (resp, body) = get(&app, "/feed.atom", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()[header::CONTENT_TYPE],
        "application/atom+xml; charset=utf-8"
    );

    // Well-formed XML: parse it fully.
    let mut reader = Reader::from_str(&body);
    let mut names: Vec<String> = Vec::new();
    let mut entry_titles: Vec<String> = Vec::new();
    // A title arrives as text pieces and entity references (&lt; etc.); join them.
    let mut title: Option<String> = None;
    loop {
        match reader.read_event().unwrap() {
            Event::Eof => break,
            Event::Start(e) => {
                let n = e.name().as_ref().to_string();
                if n == "title" && names.last().is_some_and(|p| p == "entry") {
                    title = Some(String::new());
                }
                names.push(n);
            }
            Event::End(_) => {
                names.pop();
                if let Some(t) = title.take() {
                    entry_titles.push(t);
                }
            }
            Event::Text(t) => {
                if let Some(cur) = title.as_mut() {
                    cur.push_str(&t.xml10_content());
                }
            }
            Event::GeneralRef(r) => {
                if let Some(cur) = title.as_mut() {
                    let name = r.xml10_content();
                    cur.push_str(match name.as_ref() {
                        "lt" => "<",
                        "gt" => ">",
                        "amp" => "&",
                        "quot" => "\"",
                        "apos" => "'",
                        other => panic!("unexpected entity &{other};"),
                    });
                }
            }
            _ => {}
        }
    }
    for required in [
        "<id>https://tty.directory/</id>",
        "<updated>",
        "<link rel=\"self\" type=\"application/atom+xml\" href=\"https://tty.directory/feed.atom\"/>",
    ] {
        assert!(body.contains(required), "{required}");
    }
    assert!(!entry_titles.is_empty() && entry_titles.len() <= 50);
    // Imported (seed) apps never appear (D11); the hostile name is escaped, not raw.
    assert!(
        !entry_titles.iter().any(|t| t == "Aardwolf"),
        "imported apps excluded"
    );
    assert!(
        entry_titles.iter().any(|t| t.starts_with("<script>")),
        "{entry_titles:?}"
    );
    assert!(!body.contains("<script>"), "escaped in the XML");
    // Entry text is declared plain text, so readers don't treat `&lt;…&gt;` as HTML.
    assert!(!body.contains("<entry>\n    <title>") && body.contains("<title type=\"text\">"));
    assert!(!body.contains("<summary>") && body.contains("<summary type=\"text\">"));
    assert!(body.contains("<entry>") && body.contains("<id>https://tty.directory/a/pixelwar</id>"));
}

#[tokio::test]
async fn picks_tab_new_this_week_and_private_attrs_in_list() {
    // D47: no Start here or New sections on list pages. Picks are a tab (featured live apps
    // in rank order, with their notes); New this week is a number in the stat strip.
    let app = fake_app().await;
    let (_, body) = get(&app, "/", &[]).await;
    assert!(!body.contains("class=\"start\"") && !body.contains("class=\"newline\""));
    assert!(
        body.contains("data-picks=\"1\" href=\"/?picks=1\"")
            || body.contains("href=\"/?picks=1\" data-picks=\"1\"")
    );
    let mut picks: Vec<(i64, String)> = body
        .split("<li class=\"row\" id=\"")
        .skip(1)
        .filter_map(|r| {
            let tag = &r[..r.find('>').unwrap()];
            let rank = tag.split("data-pick=\"").nth(1)?;
            let rank: i64 = rank[..rank.find('"').unwrap()].parse().unwrap();
            Some((rank, r[..r.find('"').unwrap()].to_string()))
        })
        .collect();
    picks.sort();
    let expected = [
        "aardwolf",
        "pixelwar",
        "sdf-public-access-unix-system",
        "lambdamoo",
        "vertrauen",
    ];
    assert_eq!(
        picks.iter().map(|p| p.1.as_str()).collect::<Vec<_>>(),
        expected
    );
    // `?picks=1` shows exactly those, in rank order, with their notes shown.
    let (_, page) = get(&app, "/?picks=1", &[]).await;
    assert!(page.contains("<main class=\"dir\" aria-label=\"Apps\" data-picks=\"1\">"));
    let shown: Vec<&str> = page
        .split("<li class=\"row\" id=\"")
        .skip(1)
        .filter(|r| !r[..r.find('>').unwrap()].contains(" hidden"))
        .map(|r| &r[..r.find('"').unwrap()])
        .collect();
    assert_eq!(shown, expected);
    let aard = between(&page, "<li class=\"row\" id=\"aardwolf\"", "</li>");
    assert!(aard.contains("<span class=\"note\">"), "{aard}");
    // New this week: a number in the strip (imported apps never count, D11: the listing
    // rule itself is tested in domain::listing).
    assert!(
        body.contains("</span> <span class=\"l\">new<span class=\"lw\"> this week</span></span>")
    );
    // SSH rows carry the private form; key-identity rows carry the note instead.
    assert!(body.contains("data-copy=\"ssh new@sdf.org\" data-private=\"ssh -o PubkeyAuthentication=no -o ForwardAgent=no new@sdf.org\""));
    let chat = between(&body, "<li class=\"row\" id=\"ssh-chat\"", "</li>");
    assert!(!chat.contains("data-private") && chat.contains("class=\"kid\""));
    let aard = between(&body, "<li class=\"row\" id=\"aardwolf\"", "</li>");
    assert!(
        aard.contains("data-copy=\"telnet aardmud.org\""),
        "anchored on the right row"
    );
    assert!(!aard.contains("data-private"), "telnet has no private form");
    // The toggle is rendered hidden (JS reveals it) with its Why? link.
    assert!(
        body.contains("<div class=\"pc\" id=\"pc\" hidden>")
            || body.contains("id=\"pc\" class=\"pc\" hidden>")
    );
    assert!(body.contains("href=\"/about/private-connect\""));
}

#[tokio::test]
async fn about_pages_render() {
    let app = fake_app().await;
    for (path, needle) in [
        ("/about", "What gets listed"),
        ("/about/connect", "brew install telnet"),
        (
            "/about/private-connect",
            "-o PubkeyAuthentication=no -o ForwardAgent=no",
        ),
    ] {
        let (resp, body) = get(&app, path, &[]).await;
        assert_eq!(resp.status(), StatusCode::OK, "{path}");
        assert!(body.contains(needle), "{path}");
    }
}

#[tokio::test]
async fn feature_sets_rank_and_audits() {
    let dir = tempfile::tempdir().unwrap();
    let pool = db::open(&dir.path().join("t.sqlite"), OpenMode::Create)
        .await
        .unwrap();
    db::migrate(&pool).await.unwrap();
    sqlx::query("INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, created_at, updated_at) VALUES ('x', 'X', 'mud', 'open', 'telnet', 'x.example', 23, 'live', 0, 0)")
        .execute(&pool)
        .await
        .unwrap();
    use ttyd::db::apps::NoteChange;
    let state = |pool: sqlx::SqlitePool| async move {
        sqlx::query_as::<_, (Option<i64>, Option<String>)>(
            "SELECT featured_rank, featured_note FROM apps WHERE slug = 'x'",
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    assert_eq!(
        db::apps::set_featured(&pool, "nope", Some(1), NoteChange::Keep, None, "cli", 5)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        db::apps::set_featured(&pool, "x", Some(2), NoteChange::Keep, None, "cli", 5)
            .await
            .unwrap(),
        Some(ttyd::domain::State::Live)
    );
    assert_eq!(state(pool.clone()).await, (Some(2), None));

    // A note (D31), kept when only the rank changes.
    let note = NoteChange::Set("Good first MUD".into());
    db::apps::set_featured(&pool, "x", Some(2), note, None, "cli", 6)
        .await
        .unwrap();
    db::apps::set_featured(&pool, "x", Some(1), NoteChange::Keep, None, "cli", 7)
        .await
        .unwrap();
    assert_eq!(
        state(pool.clone()).await,
        (Some(1), Some("Good first MUD".into()))
    );
    // The listing carries it, and Start here shows it.
    let rows = db::listing::load(&pool, 8, 0).await.unwrap();
    assert_eq!(
        ttyd::domain::listing::start_here_note(&rows[0]),
        "Good first MUD"
    );

    // Taking the app out clears the note too.
    db::apps::set_featured(&pool, "x", None, NoteChange::Keep, None, "cli", 8)
        .await
        .unwrap();
    assert_eq!(state(pool.clone()).await, (None, None));

    // The column enforces the 32-character cap even if a caller skipped validation.
    let too_long = sqlx::query("UPDATE apps SET featured_note = ? WHERE slug = 'x'")
        .bind("x".repeat(33))
        .execute(&pool)
        .await;
    assert!(too_long.is_err());

    let log: Vec<(String, String)> =
        sqlx::query_as("SELECT action, detail FROM audit_log ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        log,
        [
            ("feature".into(), "slug=x rank=2 via=cli".into()),
            (
                "feature".into(),
                "slug=x rank=2 note=\"Good first MUD\" via=cli".into()
            ),
            ("feature".into(), "slug=x rank=1 via=cli".into()),
            ("unfeature".into(), "slug=x via=cli".into())
        ]
    );
}
