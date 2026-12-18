//! Client/server parity (M2): for each query, the client core in static/app.js, applied to
//! the server-rendered default page's rows, must show the same set of apps in the same
//! order as the server renders for that query.
//!
//! Requires Node (`node` on PATH). Set TTYD_SKIP_NODE_TESTS=1 to skip explicitly; without
//! that, a missing Node fails the test rather than silently passing.

use std::collections::HashMap;
use std::process::Command;

use crate::common::*;

const QUERIES: &[&str] = &[
    "",
    "q=mud",
    "q=SSH%20chat",
    "q=%20%20Fantasy%20%20GAME%20",
    "q=kolm%C3%A5rd",  // "kolmård", composed å
    "q=kolma%CC%8Ard", // decomposed a + U+030A: NFC-normalized on both sides
    "q=%3Cscript",
    "q=.example",
    "q=zzzz-nothing",
    "kind=bbs",
    "kind=moo", // invalid: ignored by both
    "protocol=telnet%2Btls",
    "protocol=ssh&sort=popular",
    "access=registration&sort=newest",
    "status=down",
    "status=down&dormant=1",
    "dormant=1",
    "dormant=1&sort=uptime",
    "sort=popular",
    "sort=newest",
    "sort=uptime",
    "sort=bogus",
    "kind=mud&kind=bbs", // last value wins on both sides
    "q=retro&kind=bbs&status=up&sort=popular",
    // D32: "Multi-user only".
    "multi=1",
    "multi=1&kind=ssh-app", // the pre-M9.6 name: `app` on both sides (D38)
    "kind=app",
    "multi=1&q=haiku", // the single-user fixture app: hidden on both sides
    "multi=0&q=haiku",
    "multi=yes", // only "1" turns it on, on both sides
    // D47: the Picks tab and the Added sort (`newest` is its old name).
    "picks=1",
    "picks=1&sort=uptime",
    "picks=1&q=mud",
    "picks=1&kind=bbs", // a kind wins over Picks, on both sides
    "picks=yes",
    "sort=added",
];

#[tokio::test]
async fn the_served_script_still_parses() {
    // D47: the served app.js has its comment lines stripped; it must still be valid JS.
    if std::env::var("TTYD_SKIP_NODE_TESTS").is_ok_and(|v| v == "1") {
        eprintln!("skipped: TTYD_SKIP_NODE_TESTS=1");
        return;
    }
    assert!(
        node_available(),
        "Node is required (or set TTYD_SKIP_NODE_TESTS=1)"
    );
    let app = fake_app().await;
    let (_, page) = get(&app, "/", &[]).await;
    let url = page
        .split("<script src=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_string();
    let (_, js) = get(&app, &url, &[]).await;
    assert!(
        !js.lines().any(|l| l.trim_start().starts_with("//")),
        "served with comments"
    );
    let mut child = Command::new("node")
        .args(["-e", "new Function(require('fs').readFileSync(0, 'utf8'))"])
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(js.as_bytes())
            .unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "served app.js doesn't parse: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn node_available() -> bool {
    Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

#[tokio::test]
async fn client_matches_server_for_every_query() {
    if std::env::var("TTYD_SKIP_NODE_TESTS").is_ok_and(|v| v == "1") {
        eprintln!("skipped: TTYD_SKIP_NODE_TESTS=1");
        return;
    }
    assert!(
        node_available(),
        "Node is required for the parity test (or set TTYD_SKIP_NODE_TESTS=1)"
    );

    let app = fake_app().await;
    let (_, default_page) = get(&app, "/", &[]).await;

    let dir = tempfile::tempdir().unwrap();
    let page_path = dir.path().join("page.html");
    let q_path = dir.path().join("queries.json");
    std::fs::write(&page_path, &default_page).unwrap();
    let json = format!(
        "[{}]",
        QUERIES
            .iter()
            .map(|q| format!("\"{q}\""))
            .collect::<Vec<_>>()
            .join(",")
    );
    std::fs::write(&q_path, json).unwrap();

    let out = Command::new("node")
        .arg("tests/js/parity.cjs")
        .arg(&page_path)
        .arg(&q_path)
        .output()
        .expect("running node");
    assert!(
        out.status.success(),
        "node failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let client = parse_result(&String::from_utf8(out.stdout).unwrap());

    let mut empty = Vec::new();
    let mut redirected = Vec::new();
    for q in QUERIES {
        let uri = if q.is_empty() {
            "/".to_string()
        } else {
            format!("/?{q}")
        };
        let (resp, mut page) = get(&app, &uri, &[]).await;
        // A bare `?kind=` redirects to its category page (D40); follow it like a browser.
        if resp.status() == 301 {
            let to = resp.headers()["location"].to_str().unwrap().to_string();
            redirected.push(*q);
            page = get(&app, &to, &[]).await.1;
        }
        let server = visible(&page);
        if server.is_empty() {
            empty.push(*q);
        }
        assert_eq!(client[*q], server, "parity failed for query {q:?}");
        // The tab and sort links the client computes match the server's (D40 paths).
        assert_eq!(
            client[&format!("links:{q}")],
            link_hrefs(&page),
            "link parity failed for query {q:?}"
        );
        // Where the client puts this state is the active tab's link on the server.
        assert_eq!(
            client[&format!("href:{q}")],
            [active_tab_href(&page)],
            "URL parity failed for query {q:?}"
        );
    }
    // `kind=mud&kind=bbs` is a bare `bbs` (last value wins), so it redirects too.
    assert_eq!(
        redirected,
        // `picks=1&kind=bbs` too: a kind wins over Picks (D47).
        [
            "kind=bbs",
            "kind=mud&kind=bbs",
            "kind=app",
            "picks=1&kind=bbs"
        ],
        "bare kinds redirect"
    );
    // Guard against a vacuous pass: only the deliberate no-match queries may be empty.
    assert_eq!(
        empty,
        ["q=zzzz-nothing", "multi=1&q=haiku"],
        "unexpectedly empty queries"
    );
}

fn unescape(s: &str) -> String {
    s.replace("&amp;", "&")
}

/// hrefs of the kind tabs and sort links, in document order.
fn link_hrefs(page: &str) -> Vec<String> {
    page.split("<a class=\"")
        .skip(1)
        .filter(|c| c.starts_with("tab\" ") || c.starts_with("sort\" "))
        .map(|c| unescape(&attr(&c[c.find(' ').unwrap()..], "href").unwrap()))
        .collect()
}

fn active_tab_href(page: &str) -> String {
    // Kind tabs (`tab`) and the Picks tab (`tab tab-picks`, D47).
    page.split("<a class=\"tab")
        .skip(1)
        .map(|c| &c[..c.find('>').unwrap()])
        .find(|t| t.contains("aria-current=\"true\""))
        .map(|t| unescape(&attr(t, "href").unwrap()))
        .expect("an active tab")
}

/// Minimal parser for {"query": ["slug", ...], ...} (slugs and our queries need no escapes).
fn parse_result(s: &str) -> HashMap<String, Vec<String>> {
    let mut out = HashMap::new();
    let body = s.trim().trim_start_matches('{').trim_end_matches('}');
    for entry in body.split("],") {
        let entry = entry.trim_end_matches(']');
        let (k, v) = entry.split_once(":[").expect("entry");
        let key = k.trim().trim_matches('"').to_string();
        let slugs = v
            .split(',')
            .filter(|x| !x.is_empty())
            .map(|x| x.trim_matches('"').to_string())
            .collect();
        out.insert(key, slugs);
    }
    out
}
