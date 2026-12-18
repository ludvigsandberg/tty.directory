//! History endpoints (D44). Charts are rendered on the server only:
//!
//! * `/a/<slug>?range=…` and `/stats?range=…`: the pages, with the range bar (plain links).
//! * `/a/<slug>/charts?range=…` and `/stats/charts?range=…`: just the history section, so
//!   the script can switch ranges in place with the same renderer.
//! * `/a/<slug>/history.json?range=…` and `/stats/history.json?range=…`: the data behind
//!   the charts, CC BY 4.0 like the listing data.
//!
//! Each (app or directory, range) is computed once a minute at most ([`HISTORY_TTL`]); the
//! partials and JSON are rate-limited per IP ([`rate_limit::Action::History`]).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use super::{AppState, auth, rate_limit, server_error};
use crate::domain::history::{
    APP_DEFAULT, AppHistory, DirectoryHistory, Line, Range, STATS_DEFAULT, Source,
};
use crate::domain::listing::ListingRow;
use crate::domain::now;
use crate::domain::text::{rfc3339, ymd};
use crate::web::findability::{LICENSE_NAME, LICENSE_URL};

/// How long a computed history is reused.
pub const HISTORY_TTL: Duration = Duration::from_secs(60);
/// Entries kept before expired ones are dropped (and, if still over, all of them).
const MAX_ENTRIES: usize = 2000;

#[derive(Clone)]
enum Cached {
    App(Arc<AppHistory>),
    Directory(Arc<DirectoryHistory>),
}

/// `(slug, range)` → history; the directory under the empty slug (slugs are never empty).
#[derive(Default)]
pub struct HistoryCache(Mutex<HashMap<(String, Range), (Instant, Cached)>>);

impl HistoryCache {
    async fn get(&self, key: &(String, Range)) -> Option<Cached> {
        let map = self.0.lock().await;
        map.get(key)
            .filter(|(at, _)| at.elapsed() < HISTORY_TTL)
            .map(|(_, c)| c.clone())
    }

    async fn put(&self, key: (String, Range), value: Cached) {
        let mut map = self.0.lock().await;
        if map.len() >= MAX_ENTRIES {
            map.retain(|_, (at, _)| at.elapsed() < HISTORY_TTL);
            if map.len() >= MAX_ENTRIES {
                map.clear();
            }
        }
        map.insert(key, (Instant::now(), value));
    }
}

impl AppState {
    /// A public app's history for `range` (the fixture in fake-data mode).
    pub(crate) async fn app_history(
        &self,
        row: &ListingRow,
        range: Range,
        now: i64,
    ) -> anyhow::Result<Option<Arc<AppHistory>>> {
        let key = (row.slug.clone(), range);
        if let Some(Cached::App(a)) = self.history_cache.get(&key).await {
            return Ok(Some(a));
        }
        let hist = if self.config.dev_fake_data.is_some() {
            Some(crate::dev_fixture::app_history(row, range, now))
        } else {
            let facts = crate::db::history::AppFacts {
                current_players: row.players,
                collecting: row.uptime30.is_none(),
                ssh: row.protocol == crate::domain::Protocol::Ssh,
            };
            crate::db::history::app(&self.pool, &row.slug, range, now, facts).await?
        };
        let Some(hist) = hist.map(Arc::new) else {
            return Ok(None);
        };
        self.history_cache.put(key, Cached::App(hist.clone())).await;
        Ok(Some(hist))
    }

    /// The directory's history for `range` (the fixture in fake-data mode).
    pub(crate) async fn directory_history(
        &self,
        range: Range,
        now: i64,
    ) -> anyhow::Result<Arc<DirectoryHistory>> {
        let key = (String::new(), range);
        if let Some(Cached::Directory(d)) = self.history_cache.get(&key).await {
            return Ok(d);
        }
        let rows = self.listing(now).await?;
        let hist = Arc::new(if self.config.dev_fake_data.is_some() {
            crate::dev_fixture::directory_history(&rows, range, now)
        } else {
            let totals = crate::domain::listing::totals(&rows);
            crate::db::history::directory(&self.pool, range, now, &totals).await?
        });
        self.history_cache
            .put(key, Cached::Directory(hist.clone()))
            .await;
        Ok(hist)
    }

    /// The listing row of a public app, if `slug` is one.
    async fn public_row(&self, slug: &str, now: i64) -> anyhow::Result<Option<ListingRow>> {
        Ok(self
            .listing(now)
            .await?
            .iter()
            .find(|r| r.slug == slug)
            .cloned())
    }
}

/// 429 for the history endpoints: JSON or plain text.
fn too_many(retry: u64, json_body: bool) -> Response {
    let msg = format!(
        "Too many history requests from your network. Try again in {}. History changes at most once a minute.",
        rate_limit::retry_text(retry)
    );
    let (ct, body) = if json_body {
        ("application/json", json!({ "error": msg }).to_string())
    } else {
        ("text/plain; charset=utf-8", msg)
    };
    (
        StatusCode::TOO_MANY_REQUESTS,
        [
            (header::RETRY_AFTER, retry.to_string()),
            (header::CONTENT_TYPE, ct.to_string()),
        ],
        body,
    )
        .into_response()
}

fn limited(state: &AppState, ip: std::net::IpAddr, json_body: bool) -> Option<Response> {
    state
        .limiter
        .check(rate_limit::Action::History, ip, state.rate_now())
        .err()
        .map(|r| too_many(r.0, json_body))
}

/// Same for everyone and cached for a minute, so a shared cache may keep it too.
fn public(content_type: &'static str, body: String) -> Response {
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "public, max-age=60"),
        ],
        body,
    )
        .into_response()
}

fn json_not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        [(header::CONTENT_TYPE, "application/json")],
        json!({ "error": "No public listing with that slug." }).to_string(),
    )
        .into_response()
}

/// `/a/<slug>/charts?range=…`: the app page's history section alone.
pub async fn app_charts(
    State(state): State<AppState>,
    auth::ClientIp(ip): auth::ClientIp,
    Path(slug): Path<String>,
    RawQuery(raw): RawQuery,
) -> Response {
    if let Some(r) = limited(&state, ip, false) {
        return r;
    }
    let now = now();
    let range = Range::from_query(raw.as_deref(), APP_DEFAULT);
    let row = match state.public_row(&slug, now).await {
        Ok(Some(r)) => r,
        Ok(None) => return (StatusCode::NOT_FOUND, "Not found").into_response(),
        Err(e) => return server_error("loading listing for app charts", e),
    };
    match state.app_history(&row, range, now).await {
        Ok(Some(hist)) => public(
            "text/html; charset=utf-8",
            super::chart::app_history(&row.slug, &hist).into_string(),
        ),
        Ok(None) => (StatusCode::NOT_FOUND, "Not found").into_response(),
        Err(e) => server_error("loading app history", e),
    }
}

/// `/stats/charts?range=…`: the `/stats` history section alone.
pub async fn stats_charts(
    State(state): State<AppState>,
    auth::ClientIp(ip): auth::ClientIp,
    RawQuery(raw): RawQuery,
) -> Response {
    if let Some(r) = limited(&state, ip, false) {
        return r;
    }
    let range = Range::from_query(raw.as_deref(), STATS_DEFAULT);
    match state.directory_history(range, now()).await {
        Ok(hist) => public(
            "text/html; charset=utf-8",
            super::chart::directory_history(&hist).into_string(),
        ),
        Err(e) => server_error("loading directory history", e),
    }
}

/// `/a/<slug>/history.json?range=…`
pub async fn app_json(
    State(state): State<AppState>,
    auth::ClientIp(ip): auth::ClientIp,
    Path(slug): Path<String>,
    RawQuery(raw): RawQuery,
) -> Response {
    if let Some(r) = limited(&state, ip, true) {
        return r;
    }
    let now = now();
    let range = Range::from_query(raw.as_deref(), APP_DEFAULT);
    let row = match state.public_row(&slug, now).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_not_found(),
        Err(e) => return server_error("loading listing for history.json", e),
    };
    match state.app_history(&row, range, now).await {
        Ok(Some(hist)) => public(
            "application/json; charset=utf-8",
            app_value(&row, &hist, &state.config.base_url).to_string(),
        ),
        Ok(None) => json_not_found(),
        Err(e) => server_error("loading app history.json", e),
    }
}

/// `/stats/history.json?range=…`
pub async fn stats_json(
    State(state): State<AppState>,
    auth::ClientIp(ip): auth::ClientIp,
    RawQuery(raw): RawQuery,
) -> Response {
    if let Some(r) = limited(&state, ip, true) {
        return r;
    }
    let range = Range::from_query(raw.as_deref(), STATS_DEFAULT);
    match state.directory_history(range, now()).await {
        Ok(hist) => public(
            "application/json; charset=utf-8",
            directory_value(&hist, &state.config.base_url).to_string(),
        ),
        Err(e) => server_error("loading stats history.json", e),
    }
}

fn license() -> Value {
    json!({ "name": LICENSE_NAME, "url": LICENSE_URL, "attribution": "tty.directory" })
}

fn ranges(base: &str, path: &str) -> Value {
    Range::ALL
        .iter()
        .map(|r| format!("{base}{path}?range={}", r.as_str()))
        .collect()
}

/// The JSON for one app's history. Times are RFC 3339 UTC; days are `YYYY-MM-DD` UTC.
pub fn app_value(row: &ListingRow, hist: &AppHistory, base: &str) -> Value {
    let players = hist.players.as_ref().map(|p| {
        let series = match p.source {
            Source::Raw => json!({
                "samples": p.points.iter().map(|x| json!({ "time": rfc3339(x.t), "players": x.v })).collect::<Vec<_>>()
            }),
            Source::Daily => json!({
                "days": p.daily.iter().map(|d| json!({
                    "day": ymd(d.day), "average": d.avg, "peak": d.peak, "min": d.min, "samples": d.samples
                })).collect::<Vec<_>>()
            }),
        };
        let mut v = json!({
            "source": if p.source == Source::Raw { "samples" } else { "daily" },
            "current": p.current,
            "peak": p.peak,
            "average": p.avg,
        });
        if let (Value::Object(m), Value::Object(s)) = (&mut v, series) {
            m.extend(s);
        }
        v
    });
    json!({
        "slug": row.slug,
        "name": row.name,
        "url": format!("{base}/a/{}", row.slug),
        "range": hist.range.as_str(),
        "from": rfc3339(hist.start),
        "to": rfc3339(hist.now),
        "history_since": hist.since.map(ymd),
        "ranges": ranges(base, &format!("/a/{}/history.json", row.slug)),
        "license": license(),
        "uptime": {
            "percent": hist.uptime().map(|p| (p * 100.0).round() / 100.0),
            "bar": hist.grain.as_str(),
            "bars": hist.bars.iter().map(|b| json!({
                "start": rfc3339(b.start), "end": rfc3339(b.end), "checks": b.total, "ok": b.ok
            })).collect::<Vec<_>>(),
        },
        "players": players,
    })
}

fn line_value(l: &Line, value: &str, n: &str) -> Value {
    json!({
        "source": if l.source == Source::Raw { "samples" } else { "daily" },
        "history_since": l.since.map(ymd),
        "current": l.current,
        "peak": l.peak,
        "average": l.avg,
        "points": l.points.iter().map(|p| {
            let mut o = serde_json::Map::new();
            match l.source {
                Source::Raw => o.insert("time".into(), json!(rfc3339(p.t))),
                Source::Daily => o.insert("day".into(), json!(ymd(p.t))),
            };
            o.insert(value.into(), json!(p.v));
            o.insert(n.into(), json!(p.n));
            Value::Object(o)
        }).collect::<Vec<_>>(),
    })
}

/// The JSON for `/stats`' history. Daily points are averages over the day.
pub fn directory_value(hist: &DirectoryHistory, base: &str) -> Value {
    let mut online = line_value(&hist.online, "people_online", "reporting_apps");
    if let Value::Object(m) = &mut online {
        m.insert("reporting_apps_average".into(), json!(hist.online.n_avg));
        m.insert(
            "note".into(),
            json!("Counted from apps that report player numbers (MSSP); a lower bound."),
        );
    }
    json!({
        "range": hist.range.as_str(),
        "from": rfc3339(hist.start),
        "to": rfc3339(hist.now),
        "ranges": ranges(base, "/stats/history.json"),
        "license": license(),
        "people_online": online,
        "live_apps": line_value(&hist.live, "live_apps", "up_apps"),
    })
}
