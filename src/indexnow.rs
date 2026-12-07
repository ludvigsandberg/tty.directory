//! IndexNow (D40): tell search engines which pages changed, so new and edited listings are
//! recrawled within minutes instead of whenever the sitemap is next read.
//!
//! Every 5 minutes the sitemap's entries (URL and `lastmod`) are compared with the previous
//! run; URLs that are new, changed or gone are sent in one batched POST to
//! `api.indexnow.org`, through `net_guard` like every other outbound request. The first run
//! after a start only records the state (the sitemap covers anything older). On a failed
//! ping the previous state is kept, so the same changes are sent again next time.
//!
//! Only enabled in prod, with an https base URL that isn't localhost, and with
//! `TTYD_INDEXNOW_KEY` set; the key is served at `/<key>.txt` (see `web`).

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use sqlx::SqlitePool;

use crate::config::{Config, Env};
use crate::net_guard::{FetchLimits, Guard, HttpsRequest, Resolve};

pub const ENDPOINT: &str = "https://api.indexnow.org/indexnow";
pub const INTERVAL: Duration = Duration::from_secs(300);
/// IndexNow accepts at most 10,000 URLs per request.
pub const MAX_BATCH: usize = 10_000;

/// URL → `lastmod` (as in the sitemap).
pub type Snapshot = HashMap<String, Option<i64>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub endpoint: String,
    /// The base URL's host, e.g. `tty.directory`.
    pub host: String,
    pub base_url: String,
    pub key: String,
}

impl Settings {
    pub fn key_location(&self) -> String {
        format!("{}/{}.txt", self.base_url, self.key)
    }
}

/// `Some` only when pings should be sent: prod, an https base URL whose host isn't
/// localhost or a loopback address, and a key.
pub fn settings(config: &Config) -> Option<Settings> {
    if config.env != Env::Prod {
        return None;
    }
    let key = config.indexnow_key.clone()?;
    let host = public_https_host(&config.base_url)?;
    Some(Settings {
        endpoint: ENDPOINT.into(),
        host,
        base_url: config.base_url.trim_end_matches('/').to_string(),
        key,
    })
}

fn public_https_host(base_url: &str) -> Option<String> {
    let u = url::Url::parse(base_url).ok()?;
    if u.scheme() != "https" {
        return None;
    }
    let local = match u.host()? {
        url::Host::Domain(d) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            d == "localhost" || d.ends_with(".localhost")
        }
        url::Host::Ipv4(ip) => ip.is_loopback() || ip.is_unspecified(),
        url::Host::Ipv6(ip) => ip.is_loopback() || ip.is_unspecified(),
    };
    if local {
        None
    } else {
        u.host_str().map(str::to_string)
    }
}

/// URLs that are new, have a different `lastmod`, or are gone, sorted.
pub fn changed(prev: &Snapshot, next: &Snapshot) -> Vec<String> {
    let mut out: BTreeSet<&String> = BTreeSet::new();
    for (url, lastmod) in next {
        if prev.get(url) != Some(lastmod) {
            out.insert(url);
        }
    }
    for url in prev.keys() {
        if !next.contains_key(url) {
            out.insert(url);
        }
    }
    out.into_iter().cloned().collect()
}

/// The JSON body for one batch.
pub fn body(s: &Settings, urls: &[String]) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "host": s.host,
        "key": s.key,
        "keyLocation": s.key_location(),
        "urlList": urls,
    }))
    .unwrap_or_default()
}

#[derive(Debug, PartialEq, Eq)]
pub enum PingOutcome {
    /// Accepted (200 or 202).
    Accepted,
    /// Rejected for good (bad request, key not verified…): don't send these again.
    Rejected(u16),
    /// Rate-limited, server error or network failure: try again next run.
    Retry(String),
}

/// Sends `urls` in batches of [`MAX_BATCH`]. The worst outcome wins.
pub async fn ping<R: Resolve>(guard: &Guard<R>, s: &Settings, urls: &[String]) -> PingOutcome {
    let mut outcome = PingOutcome::Accepted;
    for batch in urls.chunks(MAX_BATCH) {
        let req = HttpsRequest {
            method: "POST",
            url: &s.endpoint,
            headers: &[("content-type", "application/json; charset=utf-8")],
            body: Some(body(s, batch)),
        };
        let limits = FetchLimits {
            timeout: Duration::from_secs(20),
            max_body: 16 * 1024,
        };
        let this = match guard.fetch_https_limited(req, limits).await {
            Ok(r) if r.status == 200 || r.status == 202 => PingOutcome::Accepted,
            Ok(r) if r.status == 429 || r.status >= 500 => {
                PingOutcome::Retry(format!("HTTP {}", r.status))
            }
            Ok(r) => PingOutcome::Rejected(r.status),
            Err(e) => PingOutcome::Retry(e.to_string()),
        };
        match (&outcome, this) {
            (PingOutcome::Retry(_), _) => {}
            (_, t @ PingOutcome::Retry(_)) => outcome = t,
            (PingOutcome::Accepted, t) => outcome = t,
            _ => {}
        }
    }
    outcome
}

/// One run: returns the snapshot to keep for the next one.
pub async fn run_once<R: Resolve>(
    guard: &Guard<R>,
    s: &Settings,
    prev: Option<Snapshot>,
    next: Snapshot,
) -> Snapshot {
    let Some(prev) = prev else {
        tracing::info!(urls = next.len(), "indexnow: first run, state recorded");
        return next;
    };
    let urls = changed(&prev, &next);
    if urls.is_empty() {
        return next;
    }
    match ping(guard, s, &urls).await {
        PingOutcome::Accepted => {
            tracing::info!(urls = urls.len(), "indexnow: ping accepted");
            next
        }
        PingOutcome::Rejected(status) => {
            tracing::warn!(
                urls = urls.len(),
                status,
                "indexnow: ping rejected; not retrying these"
            );
            next
        }
        PingOutcome::Retry(why) => {
            tracing::warn!(urls = urls.len(), error = %why, "indexnow: ping failed; will retry");
            prev
        }
    }
}

async fn snapshot(pool: &SqlitePool, config: &Config) -> anyhow::Result<Snapshot> {
    let now = crate::domain::now();
    let min_age = config.min_account_age_days as i64 * 86400;
    let rows = crate::db::listing::load(pool, now, min_age).await?;
    let extras = crate::db::export::extras(pool).await?;
    Ok(
        crate::web::findability::sitemap_entries(&rows, &extras, &config.base_url)
            .into_iter()
            .collect(),
    )
}

/// Starts the 5-minute loop when [`settings`] allows it; logs either way.
pub fn spawn<R: Resolve + Send + Sync + 'static>(
    pool: SqlitePool,
    config: Arc<Config>,
    guard: Arc<Guard<R>>,
) {
    let Some(s) = settings(&config) else {
        tracing::info!(
            "indexnow off (needs TTYD_ENV=prod, an https base URL and TTYD_INDEXNOW_KEY)"
        );
        return;
    };
    tracing::info!(host = %s.host, "indexnow on");
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(INTERVAL);
        let mut prev: Option<Snapshot> = None;
        loop {
            tick.tick().await;
            match snapshot(&pool, &config).await {
                Ok(next) => prev = Some(run_once(&guard, &s, prev.take(), next).await),
                Err(e) => tracing::error!(error = %e, "indexnow: loading the sitemap entries"),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::claims::tests::{Dns, http, https_server_raw};
    use crate::net_guard::DynResolver;

    fn cfg(pairs: &[(&str, &str)]) -> Config {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Config::from_lookup(|k| m.get(k).cloned()).unwrap()
    }

    const KEY: &str = "0123abcd-4567-efgh";

    #[test]
    fn enabled_only_in_prod_with_a_public_https_base_and_a_key() {
        let on = cfg(&[
            ("TTYD_ENV", "prod"),
            ("TTYD_BASE_URL", "https://tty.directory"),
            ("TTYD_INDEXNOW_KEY", KEY),
        ]);
        let s = settings(&on).expect("enabled");
        assert_eq!(s.host, "tty.directory");
        assert_eq!(s.key_location(), format!("https://tty.directory/{KEY}.txt"));

        // Dev, no key, http, localhost, loopback: off.
        for pairs in [
            vec![
                ("TTYD_BASE_URL", "https://tty.directory"),
                ("TTYD_INDEXNOW_KEY", KEY),
            ],
            vec![
                ("TTYD_ENV", "prod"),
                ("TTYD_BASE_URL", "https://tty.directory"),
            ],
            vec![
                ("TTYD_ENV", "prod"),
                ("TTYD_BASE_URL", "http://tty.directory"),
                ("TTYD_INDEXNOW_KEY", KEY),
            ],
            vec![
                ("TTYD_ENV", "prod"),
                ("TTYD_BASE_URL", "https://localhost:8443"),
                ("TTYD_INDEXNOW_KEY", KEY),
            ],
            vec![
                ("TTYD_ENV", "prod"),
                ("TTYD_BASE_URL", "https://127.0.0.1"),
                ("TTYD_INDEXNOW_KEY", KEY),
            ],
            vec![
                ("TTYD_ENV", "prod"),
                ("TTYD_BASE_URL", "https://[::1]"),
                ("TTYD_INDEXNOW_KEY", KEY),
            ],
        ] {
            assert_eq!(settings(&cfg(&pairs)), None, "{pairs:?}");
        }
    }

    #[test]
    fn key_format_is_checked() {
        let bad = |k: &str| {
            let m: HashMap<String, String> =
                [("TTYD_INDEXNOW_KEY".to_string(), k.to_string())].into();
            Config::from_lookup(|x| m.get(x).cloned()).is_err()
        };
        assert!(bad("short"));
        assert!(bad("has a space in it"));
        assert!(bad("slash/../../etc"));
        assert!(bad(&"a".repeat(129)));
        assert!(!bad(KEY));
        assert!(!bad(&"a".repeat(128)));
    }

    fn snap(pairs: &[(&str, Option<i64>)]) -> Snapshot {
        pairs.iter().map(|(u, t)| (u.to_string(), *t)).collect()
    }

    #[test]
    fn changes_are_new_edited_and_removed_urls() {
        let prev = snap(&[("/a/x", Some(1)), ("/a/y", Some(1)), ("/about", None)]);
        let next = snap(&[
            ("/a/x", Some(1)),
            ("/a/y", Some(2)),
            ("/a/z", None),
            ("/about", None),
        ]);
        assert_eq!(changed(&prev, &next), ["/a/y", "/a/z"]);
        let gone = snap(&[("/a/x", Some(1)), ("/about", None)]);
        assert_eq!(changed(&prev, &gone), ["/a/y"]);
        assert!(changed(&prev, &prev).is_empty());
    }

    fn test_settings(port: u16) -> Settings {
        Settings {
            endpoint: format!("https://indexnow.test:{port}/indexnow"),
            host: "tty.directory".into(),
            base_url: "https://tty.directory".into(),
            key: KEY.into(),
        }
    }

    fn test_guard(roots: rustls::RootCertStore) -> Guard<DynResolver> {
        Guard::new(
            DynResolver::new(Dns::with_hosts(&["indexnow.test"])),
            vec![],
        )
        .allow_loopback_for_tests()
        .with_test_roots(roots)
    }

    #[tokio::test]
    async fn first_run_records_then_changes_are_posted_once() {
        let seen: Arc<Mutex<Vec<String>>> = Default::default();
        let log = seen.clone();
        let (port, roots) = https_server_raw("indexnow.test", move |req| {
            log.lock()
                .unwrap()
                .push(String::from_utf8_lossy(req).into_owned());
            http("202 Accepted", "", "")
        })
        .await;
        let (guard, s) = (test_guard(roots), test_settings(port));

        let a = snap(&[("https://tty.directory/a/x", Some(1))]);
        let kept = run_once(&guard, &s, None, a.clone()).await;
        assert_eq!(kept, a);
        assert!(
            seen.lock().unwrap().is_empty(),
            "the first run only records state"
        );

        let b = snap(&[
            ("https://tty.directory/a/x", Some(2)),
            ("https://tty.directory/a/new", Some(5)),
        ]);
        let kept = run_once(&guard, &s, Some(kept), b.clone()).await;
        assert_eq!(kept, b);
        let reqs = seen.lock().unwrap().clone();
        assert_eq!(reqs.len(), 1, "one batched POST");
        let req = &reqs[0];
        assert!(req.starts_with("POST /indexnow HTTP/1.1"), "{req}");
        let json: serde_json::Value =
            serde_json::from_str(req.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(json["host"], "tty.directory");
        assert_eq!(json["key"], KEY);
        assert_eq!(
            json["keyLocation"],
            format!("https://tty.directory/{KEY}.txt")
        );
        assert_eq!(
            json["urlList"],
            json!(["https://tty.directory/a/new", "https://tty.directory/a/x"])
        );

        // Nothing changed: nothing sent.
        run_once(&guard, &s, Some(kept), b).await;
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn failures_are_retried_and_rejections_are_not() {
        let status: Arc<Mutex<&'static str>> = Arc::new(Mutex::new("503 Service Unavailable"));
        let st = status.clone();
        let (port, roots) =
            https_server_raw("indexnow.test", move |_| http(*st.lock().unwrap(), "", "")).await;
        let (guard, s) = (test_guard(roots), test_settings(port));
        let a = snap(&[("https://tty.directory/a/x", Some(1))]);
        let b = snap(&[("https://tty.directory/a/x", Some(2))]);

        // 503: keep the old state, so the change is sent again.
        assert_eq!(run_once(&guard, &s, Some(a.clone()), b.clone()).await, a);
        *status.lock().unwrap() = "429 Too Many Requests";
        assert_eq!(run_once(&guard, &s, Some(a.clone()), b.clone()).await, a);
        // 403 (key not verified): give up on these URLs.
        *status.lock().unwrap() = "403 Forbidden";
        assert_eq!(run_once(&guard, &s, Some(a.clone()), b.clone()).await, b);
        // Network failure (nothing listening): retry.
        let dead = test_settings(1);
        assert_eq!(run_once(&guard, &dead, Some(a.clone()), b).await, a);
    }
}
