//! Page views for the self-hosted GoatCounter, reported server-side (0.3.7, D60). No script
//! in any page, no cookies, no CSP change: the server tells GoatCounter, on this machine,
//! about real navigations to public pages.
//!
//! - **What counts:** a GET answered 200 with HTML, sent by a browser navigating to a
//!   document (`Sec-Fetch-Mode: navigate` and `Sec-Fetch-Dest: document`; requests without
//!   them never count, nor prefetches), to an allowlisted public page ([`countable_path`]).
//!   Never fragments, the chart swap, the live refresh, JSON, feeds, HEAD, redirects,
//!   errors, admin, owner, submit, login or OAuth pages. GoatCounter filters bots by user
//!   agent on top.
//! - **What is sent:** the path (never the query string), the referrer when it is another
//!   site, the user agent, and the IP (for GoatCounter's country lookup and its in-memory
//!   session; GoatCounter never writes IPs or user agents to disk).
//! - **Never slower:** [`Reporter::report`] puts the view on a bounded queue and returns;
//!   a background task sends batches with a short timeout. A full queue, or GoatCounter
//!   being down, drops views: counted in `metrics`, never logged one by one.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use serde::Serialize;
use tokio::sync::mpsc;

use super::AppState;
use crate::config::GoatCounter;

/// How many views may wait to be sent.
pub const QUEUE: usize = 1024;
/// Views per request to GoatCounter (its API takes up to 500).
pub const BATCH: usize = 100;
/// A request to GoatCounter gives up after this long.
pub const TIMEOUT: Duration = Duration::from_secs(2);
/// At most four requests a second (GoatCounter's API rate limit).
const MIN_GAP: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct View {
    pub path: String,
    #[serde(rename = "ref", skip_serializing_if = "Option::is_none")]
    pub referrer: Option<String>,
    pub user_agent: String,
    pub ip: String,
}

/// The queue in front of GoatCounter.
pub struct Reporter {
    tx: mpsc::Sender<View>,
}

impl Reporter {
    /// Starts the sender. Call inside the tokio runtime.
    pub fn spawn(cfg: GoatCounter) -> Arc<Reporter> {
        let (tx, rx) = mpsc::channel(QUEUE);
        tokio::spawn(send_loop(cfg, rx));
        Arc::new(Reporter { tx })
    }

    /// A reporter whose views land in `rx` instead of GoatCounter (tests).
    pub fn for_tests(capacity: usize) -> (Arc<Reporter>, mpsc::Receiver<View>) {
        let (tx, rx) = mpsc::channel(capacity);
        (Arc::new(Reporter { tx }), rx)
    }

    /// Queues a view and returns at once; a full queue drops it (counted).
    pub fn report(&self, v: View) {
        if self.tx.try_send(v).is_err() {
            crate::metrics::pageviews_dropped(1);
        }
    }
}

async fn send_loop(cfg: GoatCounter, mut rx: mpsc::Receiver<View>) {
    let auth = format!("Bearer {}", cfg.token.0);
    while let Some(first) = rx.recv().await {
        let mut hits = vec![first];
        while hits.len() < BATCH {
            match rx.try_recv() {
                Ok(v) => hits.push(v),
                Err(_) => break,
            }
        }
        let n = hits.len() as u64;
        let body = serde_json::json!({ "hits": hits }).to_string().into_bytes();
        let sent = crate::net_guard::post_loopback(
            cfg.addr,
            &cfg.host,
            "/api/v0/count",
            &[
                ("authorization", auth.as_str()),
                ("content-type", "application/json"),
            ],
            body,
            TIMEOUT,
        )
        .await;
        match sent {
            Ok(202) | Ok(200) => crate::metrics::pageviews_sent(n),
            _ => crate::metrics::pageviews_dropped(n),
        }
        tokio::time::sleep(MIN_GAP).await;
    }
}

/// Public pages whose views count (an allowlist: anything new stays uncounted until added).
pub fn countable_path(path: &str) -> bool {
    const PAGES: &[&str] = &[
        "/",
        "/about",
        "/about/crawler",
        "/about/connect",
        "/about/private-connect",
        "/privacy",
        "/muds",
        "/bbs",
        "/apps",
        "/pubnix",
        "/stats",
        "/guides",
    ];
    if PAGES.contains(&path) {
        return true;
    }
    // `/a/<slug>` and `/guides/<slug>`: one more segment, nothing after it.
    for prefix in ["/a/", "/guides/"] {
        if let Some(rest) = path.strip_prefix(prefix) {
            return !rest.is_empty()
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        }
    }
    false
}

/// A browser's navigation to a page (before the response is known).
pub fn is_navigation(method: &Method, path: &str, headers: &HeaderMap) -> bool {
    let h = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    method == Method::GET
        && h("sec-fetch-mode") == Some("navigate")
        && h("sec-fetch-dest") == Some("document")
        && !h("sec-purpose").is_some_and(|p| p.contains("prefetch"))
        && !h("purpose").is_some_and(|p| p.contains("prefetch"))
        && countable_path(path)
}

/// The referrer worth sending: another site's, without its query string. Our own pages
/// (moving around the site) are not referrers.
pub fn referrer(headers: &HeaderMap, base_url: &str) -> Option<String> {
    let r = headers.get(header::REFERER)?.to_str().ok()?;
    let u = url::Url::parse(r).ok()?;
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    let base = url::Url::parse(base_url).ok();
    if base.as_ref().and_then(|b| b.host_str()) == u.host_str() {
        return None;
    }
    let mut u = u;
    u.set_query(None);
    u.set_fragment(None);
    Some(crate::sanitize::truncate_chars(u.as_str(), 500).to_string())
}

/// The middleware: decides before the handler runs, reports after a 200 HTML response.
pub async fn count(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let Some(reporter) = state.pageviews.clone() else {
        return next.run(req).await;
    };
    let path = req.uri().path().to_string();
    let view = is_navigation(req.method(), &path, req.headers()).then(|| {
        let headers = req.headers();
        View {
            referrer: referrer(headers, &state.config.base_url),
            user_agent: headers
                .get(header::USER_AGENT)
                .and_then(|v| v.to_str().ok())
                .map(|s| crate::sanitize::truncate_chars(s, 500).to_string())
                .unwrap_or_default(),
            ip: super::rate_limit::client_ip(
                req.extensions(),
                headers,
                &state.config.trusted_proxies,
            )
            .to_string(),
            path,
        }
    });
    let resp = next.run(req).await;
    if let Some(v) = view {
        let html = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|c| c.to_str().ok())
            .is_some_and(|c| c.starts_with("text/html"));
        if resp.status() == StatusCode::OK && html {
            reporter.report(v);
        }
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nav() -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("sec-fetch-mode", "navigate".parse().unwrap());
        h.insert("sec-fetch-dest", "document".parse().unwrap());
        h
    }

    #[test]
    fn only_public_pages_count() {
        for p in [
            "/",
            "/muds",
            "/a/aardwolf",
            "/a/mud-pkuxkx-net",
            "/guides/first-mud",
            "/privacy",
        ] {
            assert!(countable_path(p), "{p}");
        }
        for p in [
            "/a/aardwolf/fragment",
            "/a/aardwolf/chart",
            "/a/aardwolf/edit",
            "/a/aardwolf/claim",
            "/a/",
            "/admin",
            "/admin/a/x",
            "/me",
            "/submit",
            "/submissions/3",
            "/login",
            "/auth/github/callback",
            "/api/status.json",
            "/listings.json",
            "/previews.json",
            "/feed.atom",
            "/sitemap.xml",
            "/badge/x.svg",
            "/static/app.css",
            "/random",
            "/healthz",
            "/nope",
        ] {
            assert!(!countable_path(p), "{p}");
        }
    }

    #[test]
    fn only_real_navigations_count() {
        assert!(is_navigation(&Method::GET, "/", &nav()));
        assert!(!is_navigation(&Method::HEAD, "/", &nav()));
        assert!(!is_navigation(&Method::POST, "/", &nav()));
        assert!(
            !is_navigation(&Method::GET, "/", &HeaderMap::new()),
            "no Sec-Fetch headers"
        );
        let mut fetch = nav();
        fetch.insert("sec-fetch-mode", "cors".parse().unwrap());
        fetch.insert("sec-fetch-dest", "empty".parse().unwrap());
        assert!(
            !is_navigation(&Method::GET, "/", &fetch),
            "the live refresh is a fetch"
        );
        let mut frame = nav();
        frame.insert("sec-fetch-dest", "iframe".parse().unwrap());
        assert!(!is_navigation(&Method::GET, "/", &frame));
        let mut pre = nav();
        pre.insert("sec-purpose", "prefetch".parse().unwrap());
        assert!(!is_navigation(&Method::GET, "/", &pre));
    }

    #[test]
    fn referrers_are_other_sites_without_queries() {
        let mut h = HeaderMap::new();
        h.insert(
            header::REFERER,
            "https://news.example/item?id=3#c".parse().unwrap(),
        );
        assert_eq!(
            referrer(&h, "https://tty.directory").as_deref(),
            Some("https://news.example/item")
        );
        h.insert(
            header::REFERER,
            "https://tty.directory/muds?q=x".parse().unwrap(),
        );
        assert_eq!(referrer(&h, "https://tty.directory"), None, "our own pages");
        h.insert(header::REFERER, "android-app://x".parse().unwrap());
        assert_eq!(referrer(&h, "https://tty.directory"), None);
    }

    #[test]
    fn a_full_queue_drops_without_waiting() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(async {
            let (r, mut rx) = Reporter::for_tests(1);
            let v = View {
                path: "/".into(),
                referrer: None,
                user_agent: String::new(),
                ip: "192.0.2.1".into(),
            };
            r.report(v.clone());
            r.report(v.clone()); // full: dropped, returns at once
            assert_eq!(rx.try_recv().unwrap(), v);
            assert!(rx.try_recv().is_err());
        });
    }
}
