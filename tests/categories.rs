//! M9.7 (D40 extension): category pages, the `?kind=` redirect, /stats, the guides, the
//! sitemap and llms.txt additions, and IndexNow's key file.

use axum::http::{StatusCode, header};

use crate::common::*;

const BASE: &str = "http://localhost:8080";

fn canonical(body: &str) -> String {
    let tag = body
        .split("<link rel=\"canonical\"")
        .nth(1)
        .expect("a canonical link");
    attr(&tag[..tag.find('>').unwrap()], "href").unwrap()
}

fn title(body: &str) -> &str {
    let s = body.split("<title>").nth(1).unwrap();
    &s[..s.find("</title>").unwrap()]
}

/// The `div.cat` block for `kind` ("" = home) and whether it is hidden.
fn cat_block(body: &str, kind: &str) -> (String, bool) {
    let needle = format!("<div class=\"cat\" data-kind=\"{kind}\"");
    let rest = body.split(&needle).nth(1).expect("a category block");
    let tag = &rest[..rest.find('>').unwrap()];
    let hidden = tag.split_whitespace().any(|t| t == "hidden");
    (rest[..rest.find("</div>").unwrap()].to_string(), hidden)
}

#[tokio::test]
async fn category_pages_have_their_own_heading_title_and_canonical() {
    let app = fake_app().await;
    for (path, kind, h1) in [
        ("/muds", "mud", "MUDs you can connect to right now"),
        ("/bbs", "bbs", "BBSes you can connect to right now"),
        ("/apps", "app", "Terminal apps you can try right now"),
        ("/pubnix", "pubnix", "Pubnixes you can join"),
    ] {
        let (resp, body) = get(&app, path, &[]).await;
        assert_eq!(resp.status(), StatusCode::OK, "{path}");
        assert_eq!(title(&body), format!("{h1} · tty.directory"));
        assert_eq!(canonical(&body), format!("{BASE}{path}"));
        // Exactly one H1, the category's, shown; the others are rendered hidden for the tabs.
        let (block, hidden) = cat_block(&body, kind);
        assert!(!hidden, "{path}");
        assert!(
            block.contains(&format!("<h1 class=\"cat-h1\">{h1}</h1>")),
            "{block}"
        );
        // D47: one line of intro ending with the guide link, then the kind's stat strip.
        assert!(block.contains("</span> <a href=\"/guides/"), "{block}");
        let after = body
            .split(&format!("<div class=\"cat\" data-kind=\"{kind}\""))
            .nth(1)
            .unwrap();
        let section = &after[..after.find("<form").unwrap()];
        let section = section.split("<div class=\"cat\"").next().unwrap();
        assert!(
            section.contains("<p class=\"strip\">")
                && section.contains("<span class=\"l\">live</span>"),
            "{path}: the kind's stat strip"
        );
        assert!(
            !section.contains("id=\"live-n\""),
            "only the home strip updates live"
        );
        assert!(cat_block(&body, "").1, "home heading hidden on {path}");
        // Only that kind's rows are visible.
        let v = visible(&body);
        assert!(!v.is_empty(), "{path}");
        for slug in &v {
            let row = body
                .split(&format!("<li class=\"row\" id=\"{slug}\""))
                .nth(1)
                .unwrap();
            let tag = &row[..row.find('>').unwrap()];
            assert_eq!(
                attr(tag, "data-kind").as_deref(),
                Some(kind),
                "{slug} on {path}"
            );
        }
        // The tab is a real link to the page, marked current.
        assert!(
            body.contains(&format!(
                "<a class=\"tab\" href=\"{path}\" data-kind=\"{kind}\" aria-current=\"true\">"
            )),
            "{path}"
        );
        // JSON-LD: a CollectionPage, part of the Dataset.
        assert!(body.contains("\"@type\":\"CollectionPage\""), "{path}");
        // No New / Start here sections on list pages (D47).
        assert!(!body.contains("class=\"newline\"") && !body.contains("class=\"start\""));
    }
}

#[tokio::test]
async fn the_home_page_keeps_its_heading_and_tabs_link_to_categories() {
    let app = fake_app().await;
    let (_, body) = get(&app, "/", &[]).await;
    assert_eq!(canonical(&body), format!("{BASE}/"));
    // D47: the home heading is the stat strip, with the old lede's sentence as the
    // (visually hidden) H1.
    let (home, hidden) = cat_block(&body, "");
    assert!(!hidden, "{home}");
    assert!(home.contains("<h1 class=\"sr\">Every live app you can ssh or telnet into.</h1>"));
    assert!(home.contains("<p class=\"strip\">") && home.contains("id=\"live-n\""));
    for kind in ["mud", "bbs", "app", "pubnix"] {
        assert!(cat_block(&body, kind).1, "{kind} heading hidden on /");
    }
    for (path, kind) in [
        ("/muds", "mud"),
        ("/bbs", "bbs"),
        ("/apps", "app"),
        ("/pubnix", "pubnix"),
    ] {
        assert!(
            body.contains(&format!(
                "<a class=\"tab\" href=\"{path}\" data-kind=\"{kind}\">"
            )),
            "{kind} tab links to {path}"
        );
    }
    // No /other page.
    let (resp, _) = get(&app, "/other", &[]).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn bare_kind_queries_redirect_and_filtered_ones_render_with_the_category_canonical() {
    let app = fake_app().await;
    for (q, to) in [
        ("/?kind=mud", "/muds"),
        ("/?kind=bbs", "/bbs"),
        ("/?kind=app", "/apps"),
        ("/?kind=ssh-app", "/apps"),
        ("/?kind=pubnix", "/pubnix"),
    ] {
        let (resp, _) = get(&app, q, &[]).await;
        assert_eq!(resp.status(), StatusCode::MOVED_PERMANENTLY, "{q}");
        assert_eq!(resp.headers()[header::LOCATION], to, "{q}");
    }
    // `other` has no page: it filters in place.
    let (resp, _) = get(&app, "/?kind=other", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    // With other filters it renders, canonical to the category page.
    let (resp, body) = get(&app, "/?kind=mud&sort=uptime", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(canonical(&body), format!("{BASE}/muds"));
    assert!(!cat_block(&body, "mud").1);
    // And the category page takes the same filters.
    let (_, a) = get(&app, "/?kind=mud&q=fantasy", &[]).await;
    let (_, b) = get(&app, "/muds?q=fantasy", &[]).await;
    assert_eq!(visible(&a), visible(&b));
    assert!(!visible(&b).is_empty());
}

#[tokio::test]
async fn app_pages_open_with_a_generated_sentence() {
    let app = fake_app().await;
    let (_, body) = get(&app, "/a/aardwolf", &[]).await;
    assert!(body.contains(
        "<p class=\"first\">Aardwolf is a MUD you can connect to with <code>telnet aardmud.org</code>. As of <time datetime=\""
    ), "first sentence");
    // Imported: no tagline or description, so the sentence is the meta description too.
    let meta = body
        .split("<meta name=\"description\" content=\"")
        .nth(1)
        .unwrap();
    assert!(
        meta.starts_with("Aardwolf is a MUD you can connect to with telnet aardmud.org. As of ")
    );
    // JSON-LD carries the same description.
    assert!(body.contains(
        "\"description\":\"Aardwolf is a MUD you can connect to with telnet aardmud.org. As of "
    ));
    // A human-written description wins (tagline-only is covered in the app.rs unit tests);
    // the sentence still shows.
    let (_, body) = get(&app, "/a/neon-undercity", &[]).await;
    let meta = body
        .split("<meta name=\"description\" content=\"")
        .nth(1)
        .unwrap();
    assert!(
        meta.starts_with("Cyberpunk MUD with a player-run economy. This description is fake data"),
        "{}",
        &meta[..200]
    );
    assert!(body.contains("<p class=\"first\">Neon Undercity is a MUD"));
}

#[tokio::test]
async fn stats_page() {
    let app = fake_app().await;
    let (resp, body) = get(&app, "/stats", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(canonical(&body), format!("{BASE}/stats"));
    assert!(
        body.contains("<dt>Live apps</dt><dd>43</dd>"),
        "same live count as /"
    );
    assert!(body.contains("<dt>Submitted in the last 30 days</dt>"));
    assert!(body.contains("<a href=\"/muds\">MUDs</a>"));
    // The fixture reports players, so the online line shows (D27), labelled as MSSP.
    assert!(body.contains("<dt>People online</dt>"));
    assert!(body.contains("counted from MUDs that report players via MSSP"));
}

#[tokio::test]
async fn guides_render_and_link_back() {
    let app = fake_app().await;
    let (resp, index) = get(&app, "/guides", &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    for slug in ["first-mud", "pubnix", "bbs", "ssh-apps"] {
        assert!(
            index.contains(&format!("href=\"/guides/{slug}\"")),
            "{slug} listed"
        );
        let (resp, body) = get(&app, &format!("/guides/{slug}"), &[]).await;
        assert_eq!(resp.status(), StatusCode::OK, "{slug}");
        assert_eq!(canonical(&body), format!("{BASE}/guides/{slug}"));
        assert!(body.contains("<h2>Try one now</h2>"), "{slug}");
        assert!(body.contains("rel=\"license\""), "{slug}: CC BY 4.0 note");
        assert!(body.contains("\"@type\":\"Article\""), "{slug}");
    }
    let (resp, _) = get(&app, "/guides/nope", &[]).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    // The SSH guide mentions Private connect.
    let (_, ssh) = get(&app, "/guides/ssh-apps", &[]).await;
    assert!(ssh.contains("href=\"/about/private-connect\""));
    // Try one now never suggests something that isn't up: Level 29 (down) and Old Gods
    // (dormant) are never there; ssh-chat (degraded) neither.
    let (_, bbs) = get(&app, "/guides/bbs", &[]).await;
    let (_, mud) = get(&app, "/guides/first-mud", &[]).await;
    let trynow = |b: &str| {
        b.split("<section class=\"trynow\">")
            .nth(1)
            .unwrap()
            .to_string()
    };
    assert!(!trynow(&bbs).contains("/a/level-29\""));
    assert!(!trynow(&mud).contains("/a/old-gods-mush\""));
    assert!(!trynow(&ssh).contains("/a/ssh-chat\""));
    // Linked from /about and the category pages.
    let (_, about) = get(&app, "/about", &[]).await;
    assert!(about.contains("href=\"/guides\""));
}

#[tokio::test]
async fn sitemap_and_llms_list_the_new_pages() {
    let app = fake_app().await;
    let (_, sitemap) = get(&app, "/sitemap.xml", &[]).await;
    for p in [
        "/muds",
        "/bbs",
        "/apps",
        "/pubnix",
        "/stats",
        "/guides",
        "/guides/first-mud",
        "/guides/pubnix",
        "/guides/bbs",
        "/guides/ssh-apps",
    ] {
        assert!(
            sitemap.contains(&format!("<loc>{BASE}{p}</loc>")),
            "{p} in sitemap"
        );
    }
    assert!(!sitemap.contains("/other"));
    let (_, llms) = get(&app, "/llms.txt", &[]).await;
    for p in ["/muds", "/bbs", "/apps", "/pubnix", "/stats", "/guides"] {
        assert!(llms.contains(&format!("({BASE}{p})")), "{p} in llms.txt");
    }
}

#[tokio::test]
async fn indexnow_key_file_only_when_configured() {
    let key = "0123abcd-4567-efgh";
    let app = app(
        &[("TTYD_DEV_FAKE_DATA", "1"), ("TTYD_INDEXNOW_KEY", key)],
        ttyd::web::assets::Assets::embedded(),
    )
    .await;
    let (resp, body) = get(&app, &format!("/{key}.txt"), &[]).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(body, key);
    assert!(
        resp.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/plain")
    );
    let (resp, _) = get(&app, "/wrong-key-1234.txt", &[]).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    let plain = fake_app().await;
    let (resp, _) = get(&plain, &format!("/{key}.txt"), &[]).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}
