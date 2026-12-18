//! M6.5 (D32): single-user apps are in scope. The "Multi-user only" filter on the web, the
//! `Users` line, the new tagline everywhere, and no "multi-user" claims left in
//! user-facing copy except where it describes the `multi_user` flag.

use crate::common::*;
use ttyd::dev_fixture;
use ttyd::term::render;

const TAGLINE: &str = "Every live app you can ssh or telnet into.";

/// Phrases allowed to say "multi-user": they describe the flag (D32). Lowercase.
const ALLOWED: &[&str] = &[
    "multi-user only", // the filter (web) and the terminal `m` messages
    "[m]ulti-user",    // terminal help
    "<dt>users</dt><dd>multi-user</dd>", // the Users line, web
    "users     multi-user", // the Users line, terminal
    "whether it's multi-user", // /about explains the flag
    "whether it&#39;s multi-user",
];

fn no_multi_user_claims(text: &str, context: &str) {
    let mut t = text.to_lowercase();
    for a in ALLOWED {
        t = t.replace(a, "");
    }
    for banned in ["multi-user", "multiuser", "shared live with other users"] {
        assert!(
            !t.contains(banned),
            "{context}: \"{banned}\" outside the flag's own wording, near {:?}",
            t.find(banned)
                .map(|i| &t[i.saturating_sub(60)..(i + 40).min(t.len())])
        );
    }
}

#[tokio::test]
async fn web_copy_has_the_new_tagline_and_no_multi_user_claims() {
    let app = fake_app().await;
    let mut pages = vec![
        "/".to_string(),
        "/?multi=1".to_string(),
        "/about".to_string(),
        "/about/connect".to_string(),
        "/about/private-connect".to_string(),
        "/about/crawler".to_string(),
        "/feed.atom".to_string(),
        "/api/status.json".to_string(),
        "/nope".to_string(),
    ];
    for r in dev_fixture::rows(1_000_000, 0) {
        pages.push(format!("/a/{}", r.slug));
        pages.push(format!("/a/{}/fragment", r.slug));
    }
    for p in &pages {
        let (_, body) = get(&app, p, &[]).await;
        no_multi_user_claims(&body, p);
    }

    let (_, home) = get(&app, "/", &[]).await;
    assert!(home.contains(TAGLINE), "header sentence");
    assert!(
        home.contains("<title>tty.directory: every live app you can ssh or telnet into</title>")
    );
    assert!(home.contains("content=\"tty.directory: every live app you can ssh or telnet into. MUD, BBS, apps, pubnix. ssh tty.directory\""), "og:image:alt");
    let (_, about) = get(&app, "/about", &[]).await;
    assert!(
        about.contains("towel.blinkenlights.nl"),
        "§1.3 streaming example"
    );
    let (_, feed) = get(&app, "/feed.atom", &[]).await;
    assert!(feed.contains(&format!("<subtitle>{TAGLINE} New listings")));
}

#[tokio::test]
async fn multi_user_only_filter_and_users_line() {
    let app = fake_app().await;
    let (_, all) = get(&app, "/", &[]).await;
    let (_, multi) = get(&app, "/?multi=1", &[]).await;
    assert!(
        visible(&all).contains(&"haiku".to_string()),
        "single-user apps are listed (D32)"
    );
    assert!(
        !visible(&multi).contains(&"haiku".to_string()),
        "hidden by Multi-user only"
    );
    assert_eq!(visible(&all).len(), visible(&multi).len() + 1);
    // The checkbox is in the Filters panel, checked, and counted.
    assert!(multi.contains("<input type=\"checkbox\" name=\"multi\" value=\"1\" checked>"));
    assert!(
        multi.contains("<span class=\"fcount\" id=\"fcount\"> 1</span>")
            || multi.contains("id=\"fcount\" class=\"fcount\"> 1</span>"),
        "Filters count includes it"
    );
    assert!(all.contains("<input type=\"checkbox\" name=\"multi\" value=\"1\">"));
    // The row carries the flag for app.js; no visible marker in the list (your call).
    assert!(all.contains("data-slug=\"haiku\"") && all.contains("data-m=\"0\""));

    let (_, haiku) = get(&app, "/a/haiku", &[]).await;
    assert!(haiku.contains("<dt>Users</dt><dd>Single-user</dd>"));
    let (_, aard) = get(&app, "/a/aardwolf/fragment", &[]).await;
    assert!(aard.contains("<dt>Users</dt><dd>Multi-user</dd>"));
}

#[test]
fn terminal_copy_has_the_new_title_and_no_multi_user_claims() {
    let now = 1_000_000;
    let rows = dev_fixture::rows(now, 0);
    let ev = dev_fixture::back_up_events(now);
    let welcome = render::welcome(&rows, &ev, 80, 24, now).text();
    assert!(welcome.starts_with("tty.directory - every live app you can ssh or telnet into\n"));
    no_multi_user_claims(&welcome, "welcome");
    no_multi_user_claims(&render::help(80, "https://tty.directory").text(), "help");
    let live: Vec<_> = rows.iter().collect();
    no_multi_user_claims(&render::list("x", &live, 0, 80, 24).text(), "list");
    for r in &rows {
        let d = dev_fixture::detail(&r.slug, now, 0).unwrap();
        let text = render::details(&d, 80, now, "https://tty.directory").text();
        no_multi_user_claims(&text, &r.slug);
        let users = if r.multi_user {
            "Multi-user"
        } else {
            "Single-user"
        };
        assert!(
            text.contains(&format!("\nUsers     {users}\n")),
            "{}",
            r.slug
        );
    }
}
