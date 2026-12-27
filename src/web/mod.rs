//! HTTP server (SPEC §12). Server-rendered pages, static assets, security headers.

pub mod account;
pub mod admin;
pub mod assets;
pub mod auth;
pub mod badge;
mod badge_widths;
pub mod chart;
pub mod claim;
pub mod findability;
#[cfg(test)]
mod flow_tests;
pub mod github;
pub mod pages;
pub mod pageviews;
pub mod preview;
pub mod rate_limit;

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::Mutex;

use anyhow::{Context, Result};
use axum::Router;
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::http::header::{self, HeaderMap, HeaderName, HeaderValue};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use sqlx::SqlitePool;
use tower_http::compression::CompressionLayer;
use tower_http::set_header::SetResponseHeaderLayer;

use crate::config::{Config, Env};
use crate::db::users::SessionUser;
use crate::domain::listing::{ListingRow, Query};
use crate::domain::now;
use crate::net_guard::{DynResolver, Guard};
use assets::Assets;
use auth::Viewer;
use github::GitHub;
use pages::app::{Like, LikeBox};
use pages::layout::Site;
use rate_limit::RateLimiter;

/// SPEC §14.2. Applied to every response. No third-party images: no avatars (D33).
pub const CSP: &str = "default-src 'self'; img-src 'self'; \
                       script-src 'self'; style-src 'self'; frame-ancestors 'none'; base-uri 'none'; \
                       form-action 'self'";

/// How long a loaded listing is reused (SPEC §12.10: "cache the rendered list for up to 30s").
pub const LISTING_TTL: Duration = Duration::from_secs(30);
/// How long `/listings.json` and `/sitemap.xml` are reused (D35).
pub const EXPORT_TTL: Duration = Duration::from_secs(60);
/// Largest request body accepted (forms are a few KB).
pub const MAX_BODY: usize = 64 * 1024;
/// Longest a request may take, claim checks included (≈ 5 s each).
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// SPEC §14.2 additions (M9): no powerful browser features, own browsing context group.
/// `interest-cohort` and `browsing-topics` were removed: current browsers no longer know
/// them and log an error on every page; with no third-party scripts there is nothing for
/// them to block.
pub const PERMISSIONS_POLICY: &str = "accelerometer=(), camera=(), geolocation=(), gyroscope=(), \
                                      magnetometer=(), microphone=(), payment=(), usb=()";

type Cached = Option<(Instant, Arc<Vec<ListingRow>>)>;

/// A logged-out directory page, finished and compressed (0.3.2). With ~1,000 listings
/// rendering `/` and gzipping its ~0.9 MB took ~20 ms per request; these are built once per
/// listing (at most [`LISTING_TTL`] old) and served as bytes.
struct CachedPage {
    /// The listing it was rendered from: a newer listing means a rebuild.
    listing: Arc<Vec<ListingRow>>,
    etag: String,
    html: axum::body::Bytes,
    gzip: axum::body::Bytes,
}
/// Rendered `/listings.json` and `/sitemap.xml`.
type CachedText = Option<(Instant, Arc<(String, String)>)>;

#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub config: Arc<Config>,
    pub assets: Arc<Assets>,
    /// Scheduler heartbeat (unix seconds); `None` when probes are off.
    pub heartbeat: Option<Arc<AtomicI64>>,
    cache: Arc<Mutex<Cached>>,
    /// Logged-out `/` and category pages without a query, by path (a handful of entries).
    pages: Arc<std::sync::Mutex<std::collections::HashMap<&'static str, Arc<CachedPage>>>>,
    export_cache: Arc<Mutex<CachedText>>,
    /// Address checks for submissions (§8 step 3). `None`: submissions are unavailable.
    pub guard: Option<Arc<Guard<DynResolver>>>,
    /// GitHub login (M7). `None` without `TTYD_GITHUB_CLIENT_ID` / `_SECRET`.
    pub github: Option<Arc<dyn GitHub>>,
    pub limiter: Arc<RateLimiter>,
    /// Set to make the scheduler reload its app list on its next tick (new submissions).
    pub reload_probes: Option<Arc<AtomicBool>>,
    /// Claim checks (M8). `None`: claims are unavailable.
    pub checker: Option<Arc<crate::claims::Checker>>,
    /// The time the rate limits use (unix seconds). The wall clock, except in tests, which
    /// inject one so Retry-After values never depend on when a second ticks over.
    clock: Clock,
    /// Page views for the self-hosted GoatCounter (D60). `None` without its config.
    pub pageviews: Option<Arc<pageviews::Reporter>>,
    /// The built `/previews.json` (0.3.8, `preview::BUNDLE_TTL`).
    previews: Arc<Mutex<Option<Arc<preview::Bundle>>>>,
}

/// A source of "now" in unix seconds.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

impl AppState {
    pub fn new(
        pool: SqlitePool,
        config: Arc<Config>,
        assets: Arc<Assets>,
        heartbeat: Option<Arc<AtomicI64>>,
    ) -> Self {
        // The session key salts the rate-limit IP hashes (§15). Without one (tests), a
        // random key: hashes then don't survive a restart, which is fine.
        let key = match &config.session_key {
            Some(k) => k.0.to_vec(),
            None => auth::random_hex().into_bytes(),
        };
        let limiter = Arc::new(RateLimiter::new(&key, config.limits));
        let pageviews = config.goatcounter.clone().map(pageviews::Reporter::spawn);
        AppState {
            pageviews,
            previews: Arc::new(Mutex::new(None)),
            pool,
            config,
            assets,
            heartbeat,
            cache: Arc::new(Mutex::new(None)),
            pages: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            export_cache: Arc::new(Mutex::new(None)),
            guard: None,
            github: None,
            limiter,
            reload_probes: None,
            checker: None,
            clock: Arc::new(now),
        }
    }

    /// Replaces the rate-limit clock (tests).
    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    /// "Now" for the rate limiter.
    pub fn rate_now(&self) -> f64 {
        (self.clock)() as f64
    }

    /// Drops the built `/previews.json`, so a greeting hidden by an admin or turned off by
    /// its owner leaves the hover popup at once.
    pub async fn clear_previews(&self) {
        *self.previews.lock().await = None;
    }

    /// Replaces where page views go (tests: a queue to read them from).
    pub fn with_pageviews(mut self, reporter: Arc<pageviews::Reporter>) -> Self {
        self.pageviews = Some(reporter);
        self
    }

    pub fn with_checker(mut self, checker: Arc<crate::claims::Checker>) -> Self {
        self.checker = Some(checker);
        self
    }

    pub fn with_guard(mut self, guard: Arc<Guard<DynResolver>>) -> Self {
        self.guard = Some(guard);
        self
    }

    pub fn with_github(mut self, github: Arc<dyn GitHub>) -> Self {
        self.github = Some(github);
        self
    }

    pub fn with_reload(mut self, flag: Arc<AtomicBool>) -> Self {
        self.reload_probes = Some(flag);
        self
    }

    /// After a write that changes what the listing shows (likes, submissions, edits).
    async fn invalidate_listing(&self) {
        *self.cache.lock().await = None;
    }

    /// New or re-verifying apps: have the scheduler pick them up now, not in ≤ 30 s.
    fn wake_scheduler(&self) {
        if let Some(f) = &self.reload_probes {
            f.store(true, Ordering::Relaxed);
        }
    }

    /// The Like control for this viewer and app (D33).
    async fn like_box(
        &self,
        viewer: Option<&SessionUser>,
        slug: &str,
        count: i64,
        back: String,
    ) -> LikeBox {
        if self.config.dev_fake_data.is_some() {
            return LikeBox::count_only(count); // fixture apps aren't in the DB
        }
        let like = match viewer {
            None => Like::LoggedOut,
            Some(u) => match crate::submit::may_act(u, self.config.min_account_age_days, now()) {
                Err(why) => Like::NotAllowed(why),
                Ok(()) => Like::Can {
                    liked: crate::db::users::likes_slug(&self.pool, u.user_id, slug)
                        .await
                        .unwrap_or(false),
                    csrf: u.csrf.clone(),
                },
            },
        };
        LikeBox { count, like, back }
    }

    /// Listing rows: the in-memory fixture when `TTYD_DEV_FAKE_DATA` is set, else the DB
    /// (reused for up to [`LISTING_TTL`]; probe results show up within that window).
    async fn listing(&self, now: i64) -> Result<Arc<Vec<ListingRow>>> {
        if let Some(n) = self.config.dev_fake_data {
            return Ok(Arc::new(crate::dev_fixture::rows(now, n)));
        }
        let mut cache = self.cache.lock().await;
        if let Some((at, rows)) = cache.as_ref()
            && at.elapsed() < LISTING_TTL
        {
            return Ok(rows.clone());
        }
        let min_age = self.config.min_account_age_days as i64 * 86400;
        let rows = Arc::new(crate::db::listing::load(&self.pool, now, min_age).await?);
        *cache = Some((Instant::now(), rows.clone()));
        Ok(rows)
    }

    /// `(listings.json, sitemap.xml)`, built from the public listing and reused for
    /// [`EXPORT_TTL`] (D35).
    async fn export_texts(&self, now: i64) -> Result<Arc<(String, String)>> {
        let mut cache = self.export_cache.lock().await;
        if let Some((at, t)) = cache.as_ref()
            && at.elapsed() < EXPORT_TTL
        {
            return Ok(t.clone());
        }
        let rows = self.listing(now).await?;
        let extras = if self.config.dev_fake_data.is_some() {
            Default::default()
        } else {
            crate::db::export::extras(&self.pool).await?
        };
        let base = &self.config.base_url;
        let t = Arc::new((
            findability::export(&rows, &extras, base, now),
            findability::sitemap(&rows, &extras, base),
        ));
        *cache = Some((Instant::now(), t.clone()));
        Ok(t)
    }

    /// One public app's details (fixture in fake-data mode).
    async fn detail(&self, slug: &str, now: i64) -> Result<Option<crate::db::detail::Detail>> {
        if let Some(n) = self.config.dev_fake_data {
            return Ok(crate::dev_fixture::detail(slug, now, n));
        }
        let min_age = self.config.min_account_age_days as i64 * 86400;
        Ok(crate::db::detail::load(&self.pool, slug, now, min_age).await?)
    }

    /// The expanded listing's history chart for a public app (0.3.0): one indexed query
    /// (a second only when the requested range isn't offered and falls back). `None` for an
    /// app that isn't public.
    async fn chart(
        &self,
        slug: &str,
        requested: crate::domain::range::Range,
        now: i64,
    ) -> Result<Option<maud::Markup>> {
        use crate::domain::range::{available, build, effective};
        let rows = self.listing(now).await?;
        let Some(row) = rows.iter().find(|r| r.slug == slug) else {
            return Ok(None);
        };
        let load = |r| async move {
            match self.config.dev_fake_data {
                Some(n) => Ok(crate::dev_fixture::chart_rows(slug, r, now, n).unwrap_or_default()),
                None => crate::db::chart::rows(&self.pool, slug, r, now).await,
            }
        };
        let mut data = load(requested).await?;
        let offered = available(data.oldest, now);
        let range = effective(requested, &offered);
        if range != requested {
            data = load(range).await?;
        }
        let series = build(range, &data, now);
        Ok(Some(chart::range_chart(
            slug,
            &series,
            &offered,
            row.uptime30.is_none(),
        )))
    }

    pub fn site(&self) -> Site<'_> {
        self.site_for(None)
    }

    pub fn site_for<'a>(&'a self, viewer: Option<&'a SessionUser>) -> Site<'a> {
        Site {
            assets: &self.assets,
            base_url: &self.config.base_url,
            viewer,
        }
    }
}

/// The 500 page: plain, no internal details (they go to the log).
fn server_error(what: &str, e: anyhow::Error) -> Response {
    tracing::error!(error = %e, "{what}");
    let body = maud::html! {
        (maud::DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { "Something went wrong · tty.directory" }
                meta name="robots" content="noindex";
            }
            body {
                h1 { "Something went wrong" }
                p { "That's on our side. Try again in a moment. " a href="/" { "Back to the directory" } "." }
            }
        }
    };
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        [(header::CACHE_CONTROL, "no-store")],
        body,
    )
        .into_response()
}

pub fn router(state: AppState) -> Router {
    let prod = state.config.env == Env::Prod;
    let indexnow_key = state.config.indexnow_key.clone();
    let routes = Router::new()
        .route("/", get(index))
        .route("/api/status.json", get(status_json))
        .route("/api/copy/{slug}", post(copy_count))
        .route("/about", get(about_page))
        .route("/about/crawler", get(about_crawler))
        .route("/about/connect", get(about_connect))
        .route("/about/private-connect", get(about_private_connect))
        .route("/a/{slug}", get(app_page))
        .route("/a/{slug}/fragment", get(app_fragment))
        .route("/a/{slug}/chart", get(app_chart))
        .route("/a/{slug}/like", post(account::like))
        .route(
            "/a/{slug}/edit",
            get(account::edit_form).post(account::edit_post),
        )
        .route(
            "/a/{slug}/claim",
            get(claim::claim_form).post(claim::claim_verify),
        )
        .route("/a/{slug}/owner", post(account::owner_action))
        .route("/admin", get(admin::index))
        .route("/admin/stats", get(admin::stats))
        .route("/admin/a/{slug}", get(admin::app))
        .route("/admin/a/{slug}/{action}", post(admin::app_action))
        .route(
            "/admin/transfers/{id}/{action}",
            post(admin::transfer_action),
        )
        .route("/admin/users/{id}/{action}", post(admin::user_action))
        .route(
            "/submit",
            get(account::submit_form).post(account::submit_post),
        )
        .route("/submissions/{id}", get(account::submission))
        .route("/submissions/{id}/status", get(account::submission_status))
        .route("/me", get(account::me))
        .route("/me/delete", post(account::delete_account))
        .route("/login", get(auth::login))
        .route("/auth/github/callback", get(auth::callback))
        .route("/logout", post(auth::logout))
        .route("/random", get(random))
        .route("/feed.atom", get(feed))
        .route("/privacy", get(privacy_page))
        .route("/muds", get(muds_page))
        .route("/bbs", get(bbs_page))
        .route("/apps", get(apps_page))
        .route("/pubnix", get(pubnix_page))
        .route("/stats", get(stats_page))
        .route("/guides", get(guides_index))
        .route("/guides/{slug}", get(guide))
        .route("/sitemap.xml", get(sitemap))
        .route("/robots.txt", get(robots))
        .route("/llms.txt", get(llms))
        .route("/listings.json", get(listings_json))
        .route("/previews.json", get(preview::bundle))
        .route("/static/{*path}", get(static_file))
        .route("/healthz", get(healthz))
        .route("/badge/{file}", get(badge_file));
    // IndexNow's key file (D40): `/<key>.txt` containing the key. The key is checked to be
    // 8–128 of [A-Za-z0-9-] in config, so it is a safe path segment.
    let routes = match indexnow_key {
        Some(k) => {
            let path = format!("/{k}.txt");
            routes.route(
                &path,
                get(move || {
                    let k = k.clone();
                    async move { text("text/plain; charset=utf-8", "public, max-age=3600", k) }
                }),
            )
        }
        None => routes,
    };
    let mut app = routes
        .fallback(not_found)
        // D60: page views for GoatCounter, decided per request, sent in the background.
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            pageviews::count,
        ))
        .with_state(state)
        .layer(axum::extract::DefaultBodyLimit::max(MAX_BODY))
        .layer(tower_http::timeout::TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            REQUEST_TIMEOUT,
        ))
        .layer(CompressionLayer::new().gzip(true))
        .layer(header_layer(header::CONTENT_SECURITY_POLICY, CSP))
        .layer(header_layer(header::X_CONTENT_TYPE_OPTIONS, "nosniff"))
        .layer(header_layer(
            header::REFERRER_POLICY,
            "strict-origin-when-cross-origin",
        ))
        .layer(header_layer(
            HeaderName::from_static("permissions-policy"),
            PERMISSIONS_POLICY,
        ))
        .layer(header_layer(
            HeaderName::from_static("cross-origin-opener-policy"),
            "same-origin",
        ));
    if prod {
        app = app.layer(header_layer(
            header::STRICT_TRANSPORT_SECURITY,
            "max-age=31536000; includeSubDomains",
        ));
    }
    app
}

fn header_layer(name: HeaderName, value: &'static str) -> SetResponseHeaderLayer<HeaderValue> {
    SetResponseHeaderLayer::if_not_present(name, HeaderValue::from_static(value))
}

/// HTML response with `no-cache` + a content ETag; answers 304 when it matches. Pages
/// depend on who's logged in (the header, Like), so they vary on `Cookie`, and a page
/// for a logged-in viewer is `private` so no shared cache keeps it (§14.2).
fn html_response(
    req_headers: &HeaderMap,
    status: StatusCode,
    body: String,
    viewer: Option<&SessionUser>,
) -> Response {
    let mut h = std::hash::DefaultHasher::new();
    body.hash(&mut h);
    let etag = format!("\"{:016x}\"", h.finish());
    let not_modified = req_headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag));
    let cache = if viewer.is_some() {
        "private, no-cache"
    } else {
        "no-cache"
    };
    let headers = [
        (header::CONTENT_TYPE, "text/html; charset=utf-8".to_string()),
        (header::CACHE_CONTROL, cache.to_string()),
        (header::VARY, "Cookie".to_string()),
        (header::ETAG, etag),
    ];
    if status == StatusCode::OK && not_modified {
        (StatusCode::NOT_MODIFIED, headers).into_response()
    } else {
        (status, headers, body).into_response()
    }
}

/// The cached logged-out page for `key` rendered from `rows`, or a new one from `render`.
/// Built at most once per listing; the rest of the time it's a lookup.
fn cached_page(
    state: &AppState,
    key: &'static str,
    rows: &Arc<Vec<ListingRow>>,
    render: impl FnOnce() -> String,
) -> Arc<CachedPage> {
    if let Some(p) = state
        .pages
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(key)
        && Arc::ptr_eq(&p.listing, rows)
    {
        return p.clone();
    }
    let html = render();
    let mut h = std::hash::DefaultHasher::new();
    html.hash(&mut h);
    let etag = format!("\"{:016x}\"", h.finish());
    let gzip = {
        use std::io::Write;
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let _ = enc.write_all(html.as_bytes());
        enc.finish().unwrap_or_default()
    };
    let page = Arc::new(CachedPage {
        listing: rows.clone(),
        etag,
        html: html.into(),
        gzip: gzip.into(),
    });
    state
        .pages
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(key, page.clone());
    page
}

/// A cached logged-out page: what [`html_response`] sends for a logged-out viewer, plus the
/// stored gzip when the client accepts it (the compression layer leaves a response that is
/// already encoded alone).
fn cached_page_response(req_headers: &HeaderMap, page: &CachedPage) -> Response {
    let not_modified = req_headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == page.etag));
    let gzip_ok = req_headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',').any(|t| {
                let mut parts = t.trim().split(';');
                parts
                    .next()
                    .is_some_and(|e| e.trim().eq_ignore_ascii_case("gzip"))
                    && !parts.any(|q| q.trim().replace(' ', "") == "q=0")
            })
        });
    let base = [
        (header::CONTENT_TYPE, "text/html; charset=utf-8".to_string()),
        (header::CACHE_CONTROL, "no-cache".to_string()),
        (header::VARY, "Cookie, Accept-Encoding".to_string()),
        (header::ETAG, page.etag.clone()),
    ];
    if not_modified {
        (StatusCode::NOT_MODIFIED, base).into_response()
    } else if gzip_ok {
        let mut r = (StatusCode::OK, base, page.gzip.clone()).into_response();
        r.headers_mut()
            .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        r
    } else {
        (StatusCode::OK, base, page.html.clone()).into_response()
    }
}

fn parse_query(raw: Option<&str>) -> Query {
    let pairs: Vec<(String, String)> = url::form_urlencoded::parse(raw.unwrap_or("").as_bytes())
        .into_owned()
        .collect();
    Query::from_pairs(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())))
}

async fn index(
    State(state): State<AppState>,
    Viewer(viewer): Viewer,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
) -> Response {
    let now = now();
    let rows = match state.listing(now).await {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(error = %e, "loading listing");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Something went wrong loading the directory.",
            )
                .into_response();
        }
    };
    let q = parse_query(raw.as_deref());
    // D40: `/?kind=mud` alone redirects to its category page; with other filters it renders
    // here, with the category page as canonical.
    if q.is_bare_category() {
        return (
            StatusCode::MOVED_PERMANENTLY,
            [(header::LOCATION, q.href())],
        )
            .into_response();
    }
    // 0.3.2: logged out and no query, the common case, is served from the page cache.
    if viewer.is_none() && raw.as_deref().unwrap_or("").is_empty() {
        let page = cached_page(&state, "/", &rows, || {
            pages::directory::render(state.site_for(None), &rows, &q, now).into_string()
        });
        return cached_page_response(&headers, &page);
    }
    let body =
        pages::directory::render(state.site_for(viewer.as_ref()), &rows, &q, now).into_string();
    html_response(&headers, StatusCode::OK, body, viewer.as_ref())
}

/// `/muds`, `/bbs`, `/apps`, `/pubnix` (D40): the directory filtered to one kind. The path
/// sets the kind; other filters come from the query string as usual.
async fn category_page(
    state: AppState,
    viewer: Option<SessionUser>,
    raw: Option<String>,
    headers: HeaderMap,
    kind: crate::domain::Kind,
) -> Response {
    let now = now();
    let rows = match state.listing(now).await {
        Ok(r) => r,
        Err(e) => return server_error("loading listing for a category page", e),
    };
    let mut q = parse_query(raw.as_deref());
    q.kind = Some(kind);
    // 0.3.2: logged out and no query comes from the page cache (keyed by the kind).
    if viewer.is_none() && raw.as_deref().unwrap_or("").is_empty() {
        let page = cached_page(&state, kind.as_str(), &rows, || {
            pages::directory::render(state.site_for(None), &rows, &q, now).into_string()
        });
        return cached_page_response(&headers, &page);
    }
    let body =
        pages::directory::render(state.site_for(viewer.as_ref()), &rows, &q, now).into_string();
    html_response(&headers, StatusCode::OK, body, viewer.as_ref())
}

macro_rules! category_route {
    ($name:ident, $kind:expr) => {
        async fn $name(
            State(state): State<AppState>,
            Viewer(viewer): Viewer,
            RawQuery(raw): RawQuery,
            headers: HeaderMap,
        ) -> Response {
            category_page(state, viewer, raw, headers, $kind).await
        }
    };
}
category_route!(muds_page, crate::domain::Kind::Mud);
category_route!(bbs_page, crate::domain::Kind::Bbs);
category_route!(apps_page, crate::domain::Kind::App);
category_route!(pubnix_page, crate::domain::Kind::Pubnix);

/// `/stats` (D40).
async fn stats_page(
    State(state): State<AppState>,
    Viewer(v): Viewer,
    headers: HeaderMap,
) -> Response {
    let now = now();
    let rows = match state.listing(now).await {
        Ok(r) => r,
        Err(e) => return server_error("loading listing for /stats", e),
    };
    let s = pages::stats::compute(&rows, now);
    let body = pages::stats::page_for(state.site_for(v.as_ref()), &s, now).into_string();
    html_response(&headers, StatusCode::OK, body, v.as_ref())
}

/// `/guides` (M9.7).
async fn guides_index(
    State(state): State<AppState>,
    Viewer(v): Viewer,
    headers: HeaderMap,
) -> Response {
    let body = pages::guides::index_page(state.site_for(v.as_ref())).into_string();
    html_response(&headers, StatusCode::OK, body, v.as_ref())
}

/// `/guides/<slug>` (M9.7).
async fn guide(
    State(state): State<AppState>,
    Viewer(v): Viewer,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(g) = pages::guides::by_slug(&slug) else {
        return not_found(State(state), Viewer(v), headers).await;
    };
    let rows = match state.listing(now()).await {
        Ok(r) => r,
        Err(e) => return server_error("loading listing for a guide", e),
    };
    let body = pages::guides::guide_page(state.site_for(v.as_ref()), g, &rows).into_string();
    html_response(&headers, StatusCode::OK, body, v.as_ref())
}

/// `?range=` for the history chart (0.3.0); anything else is the default, 24h.
fn range_param(raw: Option<&str>) -> crate::domain::range::Range {
    url::form_urlencoded::parse(raw.unwrap_or("").as_bytes())
        .filter(|(k, _)| k == "range")
        .last()
        .and_then(|(_, v)| crate::domain::range::Range::parse(&v))
        .unwrap_or_default()
}

/// `/a/<slug>`: live and dormant apps; everything else 404s (§12.1), except that the
/// submitter and admins see a notice for an app that isn't public yet.
async fn app_page(
    State(state): State<AppState>,
    Viewer(viewer): Viewer,
    Path(slug): Path<String>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
) -> Response {
    let now = now();
    match state.detail(&slug, now).await {
        Ok(Some(d)) => {
            let lb = state
                .like_box(viewer.as_ref(), &slug, d.row.likes, format!("/a/{slug}"))
                .await;
            let chart = match state.chart(&slug, range_param(raw.as_deref()), now).await {
                Ok(c) => c.unwrap_or_default(),
                Err(e) => return server_error("loading the history chart", e),
            };
            html_response(
                &headers,
                StatusCode::OK,
                pages::app::page_for(state.site_for(viewer.as_ref()), &d, now, &lb, &chart)
                    .into_string(),
                viewer.as_ref(),
            )
        }
        Ok(None) => {
            if let Some(u) = &viewer
                && let Ok(Some(app)) = crate::db::apps::get_by_slug(&state.pool, &slug).await
                && (u.is_admin
                    || app.submitted_by == Some(u.user_id)
                    || app.verified_owner() == Some(u.user_id))
            {
                return pages::account::not_public(state.site_for(Some(u)), &app);
            }
            not_found(State(state), Viewer(viewer), headers).await
        }
        Err(e) => server_error("loading app page", e),
    }
}

/// `/a/<slug>/fragment`: the expanded-row HTML only, for inline expand (§12.6).
async fn app_fragment(
    State(state): State<AppState>,
    Viewer(viewer): Viewer,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Response {
    let now = now();
    match state.detail(&slug, now).await {
        Ok(Some(d)) => {
            let lb = state
                .like_box(viewer.as_ref(), &slug, d.row.likes, format!("/#{slug}"))
                .await;
            let chart = match state.chart(&slug, Default::default(), now).await {
                Ok(c) => c.unwrap_or_default(),
                Err(e) => return server_error("loading the history chart", e),
            };
            html_response(
                &headers,
                StatusCode::OK,
                pages::app::expanded(&d, now, &lb, &chart).into_string(),
                viewer.as_ref(),
            )
        }
        Ok(None) => (StatusCode::NOT_FOUND, "Not found").into_response(),
        Err(e) => server_error("loading app fragment", e),
    }
}

/// `/a/<slug>/chart?range=`: the history chart alone (0.3.0), for switching ranges in place.
/// The same for everyone, so cached publicly for a minute; one indexed query.
async fn app_chart(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    RawQuery(raw): RawQuery,
) -> Response {
    match state.chart(&slug, range_param(raw.as_deref()), now()).await {
        Ok(Some(c)) => (
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CACHE_CONTROL, "public, max-age=60"),
            ],
            c.into_string(),
        )
            .into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "Not found").into_response(),
        Err(e) => server_error("loading the history chart", e),
    }
}

/// `/random` (§10, D23): a uniformly random live app whose status is up; `/` if none.
async fn random(State(state): State<AppState>) -> Response {
    let rows = match state.listing(now()).await {
        Ok(r) => r,
        Err(e) => return server_error("loading listing for /random", e),
    };
    let up: Vec<&ListingRow> = rows
        .iter()
        .filter(|r| r.state == crate::domain::State::Live && r.status == crate::domain::Status::Up)
        .collect();
    let target = if up.is_empty() {
        "/".to_string()
    } else {
        let mut b = [0u8; 8];
        let _ = getrandom::fill(&mut b);
        format!(
            "/a/{}",
            up[(u64::from_le_bytes(b) % up.len() as u64) as usize].slug
        )
    };
    (
        StatusCode::FOUND,
        [
            (header::LOCATION, target),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
    )
        .into_response()
}

/// `/feed.atom` (§10): newest 50 non-imported live apps.
async fn feed(State(state): State<AppState>) -> Response {
    let now = now();
    let rows = match state.listing(now).await {
        Ok(r) => r,
        Err(e) => return server_error("loading listing for the feed", e),
    };
    (
        [
            (header::CONTENT_TYPE, "application/atom+xml; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        pages::feed::atom(&rows, &state.config.base_url, now),
    )
        .into_response()
}

async fn about_page(
    State(state): State<AppState>,
    Viewer(v): Viewer,
    headers: HeaderMap,
) -> Response {
    let live = live_count(&state).await;
    let body = pages::about::about(state.site_for(v.as_ref()), &state.config, live).into_string();
    html_response(&headers, StatusCode::OK, body, v.as_ref())
}

async fn live_count(state: &AppState) -> usize {
    state
        .listing(now())
        .await
        .map(|rows| {
            rows.iter()
                .filter(|r| r.state == crate::domain::State::Live)
                .count()
        })
        .unwrap_or(0)
}

async fn privacy_page(
    State(state): State<AppState>,
    Viewer(v): Viewer,
    headers: HeaderMap,
) -> Response {
    let body = pages::privacy::privacy(state.site_for(v.as_ref()), &state.config).into_string();
    html_response(&headers, StatusCode::OK, body, v.as_ref())
}

fn text(content_type: &'static str, cache: &'static str, body: String) -> Response {
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, cache),
        ],
        body,
    )
        .into_response()
}

/// `/robots.txt` (D35): every crawler allowed.
async fn robots(State(state): State<AppState>) -> Response {
    text(
        "text/plain; charset=utf-8",
        "public, max-age=3600",
        findability::robots(&state.config.base_url),
    )
}

/// `/llms.txt` (D35).
async fn llms(State(state): State<AppState>) -> Response {
    let live = live_count(&state).await;
    text(
        "text/plain; charset=utf-8",
        "public, max-age=3600",
        findability::llms(
            &state.config.base_url,
            live,
            state.config.probe_interval_secs,
        ),
    )
}

/// `/sitemap.xml` (D35): live and dormant listings with `lastmod`.
async fn sitemap(State(state): State<AppState>) -> Response {
    match state.export_texts(now()).await {
        Ok(t) => text(
            "application/xml; charset=utf-8",
            "public, max-age=3600",
            t.1.clone(),
        ),
        Err(e) => server_error("building sitemap", e),
    }
}

/// `/listings.json` (D35): every public listing, CC BY 4.0, cached for a minute and
/// rate-limited per IP.
async fn listings_json(
    State(state): State<AppState>,
    auth::ClientIp(ip): auth::ClientIp,
) -> Response {
    if let Err(r) = state
        .limiter
        .check(rate_limit::Action::Export, ip, state.rate_now())
    {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [
                (header::RETRY_AFTER, r.0.to_string()),
                (header::CONTENT_TYPE, "application/json".to_string()),
            ],
            serde_json::json!({
                "error": format!("Too many downloads from your network. Try again in {}. The file changes at most once a minute.", rate_limit::retry_text(r.0))
            })
            .to_string(),
        )
            .into_response();
    }
    match state.export_texts(now()).await {
        Ok(t) => text(
            "application/json; charset=utf-8",
            "public, max-age=60",
            t.0.clone(),
        ),
        Err(e) => server_error("building listings.json", e),
    }
}

async fn about_connect(
    State(state): State<AppState>,
    Viewer(v): Viewer,
    headers: HeaderMap,
) -> Response {
    let body = pages::about::connect(state.site_for(v.as_ref())).into_string();
    html_response(&headers, StatusCode::OK, body, v.as_ref())
}

async fn about_private_connect(
    State(state): State<AppState>,
    Viewer(v): Viewer,
    headers: HeaderMap,
) -> Response {
    let body = pages::about::private_connect(state.site_for(v.as_ref())).into_string();
    html_response(&headers, StatusCode::OK, body, v.as_ref())
}

async fn static_file(State(state): State<AppState>, Path(path): Path<String>) -> Response {
    match state.assets.get(&path) {
        Some(f) => (
            [
                (header::CONTENT_TYPE, f.content_type),
                (header::CACHE_CONTROL, f.cache_control),
            ],
            f.bytes.into_owned(),
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "Not found").into_response(),
    }
}

/// One app in `/api/status.json`. Display strings come from the server so the client
/// never re-implements formatting (thousands separators, the 99.9 % rule, "N min ago").
#[derive(Serialize)]
struct AppStatusJson {
    status: &'static str,
    label: &'static str,
    title: String,
    /// Present only for apps with fresh MSSP data (§12.8).
    #[serde(skip_serializing_if = "Option::is_none")]
    players: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    players_text: Option<String>,
    /// The count hasn't changed in 48 hours (D52): shown dimmed, left out of the total.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    players_static: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    uptime30: Option<f64>,
    /// Absent = new: under 24 hours of checks, shown as "new" (D54).
    #[serde(skip_serializing_if = "Option::is_none")]
    uptime_text: Option<String>,
    /// How many days the figure covers (1–30), with a figure only.
    #[serde(skip_serializing_if = "Option::is_none")]
    uptime_days: Option<i64>,
}

#[derive(Serialize)]
struct StatusJson {
    online_total: i64,
    online_total_text: String,
    live_count: usize,
    live_count_text: String,
    up_count: usize,
    up_count_text: String,
    /// "online" or "counts" (D27). The page switches form only on reload, never in place.
    headline: &'static str,
    apps: BTreeMap<String, AppStatusJson>,
}

/// `POST /api/copy/<slug>` (0.3.7, D61): one connect-command copy, counted per listing per
/// day. Always 204, so a refused or uncounted copy never shows up as an error. Counted only
/// when the request comes from our own pages (`Sec-Fetch-Site: same-origin`, or a matching
/// `Origin`), within the per-IP limit, for a public listing. Nothing per user is kept.
async fn copy_count(
    State(state): State<AppState>,
    auth::ClientIp(ip): auth::ClientIp,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> StatusCode {
    let h = |n: &str| headers.get(n).and_then(|v| v.to_str().ok());
    let ours = match h("sec-fetch-site") {
        Some(site) => site == "same-origin",
        None => h("origin").is_some_and(|o| o == state.config.base_url.trim_end_matches('/')),
    };
    if !ours || state.config.dev_fake_data.is_some() || slug.len() > 200 {
        return StatusCode::NO_CONTENT;
    }
    if state
        .limiter
        .check(rate_limit::Action::Copy, ip, state.rate_now())
        .is_err()
    {
        return StatusCode::NO_CONTENT;
    }
    if let Err(e) = crate::db::usage::record_copy(&state.pool, &slug, now()).await {
        tracing::warn!(error = %e, "counting a copy");
    }
    StatusCode::NO_CONTENT
}

/// `/api/status.json` (§12.8): slug → status, players, 30-day uptime, polled every 60 s.
async fn status_json(State(state): State<AppState>) -> Response {
    use crate::domain::text::{percent, thousands};
    let now = now();
    let rows = match state.listing(now).await {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(error = %e, "loading listing for status.json");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let totals = crate::domain::listing::totals(&rows);
    let apps = rows
        .iter()
        .map(|r| {
            let (label, title) = pages::directory::status_text(r, now);
            let v = AppStatusJson {
                status: r.status.as_str(),
                label,
                title,
                players: r.players,
                players_text: r.players.map(thousands),
                players_static: r.players.is_some() && r.players_static,
                uptime30: r.uptime30.map(|u| (u * 10.0).round() / 10.0),
                uptime_text: r.uptime30.map(|u| format!("{}%", percent(u))),
                uptime_days: r.uptime30.map(|_| r.uptime_days),
            };
            (r.slug.clone(), v)
        })
        .collect();
    let body = StatusJson {
        online_total: totals.online_total,
        online_total_text: thousands(totals.online_total),
        live_count: totals.live_count,
        live_count_text: thousands(totals.live_count as i64),
        up_count: totals.up_count,
        up_count_text: thousands(totals.up_count as i64),
        headline: match crate::domain::listing::headline(&totals) {
            crate::domain::listing::Headline::Online { .. } => "online",
            crate::domain::listing::Headline::Counts { .. } => "counts",
        },
        apps,
    };
    (
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        serde_json::to_string(&body).unwrap_or_else(|_| "{}".into()),
    )
        .into_response()
}

async fn about_crawler(
    State(state): State<AppState>,
    Viewer(v): Viewer,
    headers: HeaderMap,
) -> Response {
    let body = pages::about::crawler(state.site_for(v.as_ref()), &state.config).into_string();
    html_response(&headers, StatusCode::OK, body, v.as_ref())
}

/// Seconds without a scheduler heartbeat before `/healthz` reports unhealthy.
pub const HEARTBEAT_MAX_AGE: i64 = 120;

/// `/healthz` for the uptime monitor: the database answers, the scheduler is alive, and
/// (with `TTYD_BACKUP_MAX_AGE_HOURS`) the nightly job verified every backup layer recently.
/// `?backup=skip` leaves the backup out: `update.sh` judges only the new binary, so a
/// backup problem can't roll back an upgrade (the monitor still sees it).
async fn healthz(State(state): State<AppState>, RawQuery(raw): RawQuery) -> Response {
    if let Err(e) = sqlx::query_scalar::<_, i64>("SELECT 1")
        .fetch_one(&state.pool)
        .await
    {
        tracing::error!(error = %e, "healthz db check");
        return (StatusCode::SERVICE_UNAVAILABLE, "db unavailable\n").into_response();
    }
    let mut ok = match &state.heartbeat {
        None => "ok db; probes off".to_string(),
        Some(hb) => {
            let last = hb.load(Ordering::Relaxed);
            let age = now() - last;
            if last > 0 && age <= HEARTBEAT_MAX_AGE {
                format!("ok db; scheduler heartbeat {age}s ago")
            } else {
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    format!("scheduler stalled: last heartbeat {age}s ago\n"),
                )
                    .into_response();
            }
        }
    };
    let skip = url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes())
        .any(|(k, v)| k == "backup" && v == "skip");
    if let (Some(max_h), false) = (state.config.backup_max_age_hours, skip) {
        let max = max_h * 3600;
        let marker = &state.config.backup_marker;
        match crate::backup::verified_age(marker, std::time::SystemTime::now()) {
            Some(age) if age <= max => {
                ok.push_str(&format!("; backups verified {}h ago", age / 3600))
            }
            Some(age) => {
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    format!(
                        "backups not verified for {}h (allowed {max_h}h): see journalctl -u ttyd-backup\n",
                        age / 3600
                    ),
                )
                    .into_response();
            }
            None => {
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    format!(
                        "backups never verified (no {}): run systemctl start ttyd-backup\n",
                        marker.display()
                    ),
                )
                    .into_response();
            }
        }
    }
    (StatusCode::OK, format!("{ok}\n")).into_response()
}

/// `/badge/<slug>.svg` and `/badge/<slug>.json` (D42). Always answers with a badge (200),
/// never an error page: unknown and non-public slugs get "not listed" (the same answer, so
/// hidden listings can't be probed), and over the badge rate limit or on a server error a
/// gray "try later" with a short cache. Rendered from the in-memory listing. Nothing is
/// logged per request (no IPs, §15); only a counter.
async fn badge_file(
    State(state): State<AppState>,
    auth::ClientIp(ip): auth::ClientIp,
    Path(file): Path<String>,
    headers: HeaderMap,
) -> Response {
    // No session lookup: a badge is the same for everyone (and cached publicly).
    let (slug, json) = if let Some(s) = file.strip_suffix(".svg") {
        (s, false)
    } else if let Some(s) = file.strip_suffix(".json") {
        (s, true)
    } else {
        return not_found(State(state), Viewer(None), headers).await;
    };
    crate::metrics::badge_served();
    let (b, max_age) = if state
        .limiter
        .check(rate_limit::Action::Badge, ip, state.rate_now())
        .is_err()
    {
        (badge::try_later(), badge::TRY_LATER_MAX_AGE)
    } else {
        match state.listing(now()).await {
            Ok(rows) => (
                badge::for_row(rows.iter().find(|r| r.slug == slug)),
                badge::MAX_AGE,
            ),
            Err(e) => {
                tracing::error!(error = %e, "loading listing for a badge");
                (badge::try_later(), badge::TRY_LATER_MAX_AGE)
            }
        }
    };
    let (content_type, body) = if json {
        ("application/json; charset=utf-8", badge::shields_json(&b))
    } else {
        ("image/svg+xml; charset=utf-8", badge::svg(&b))
    };
    // A strong ETag from the body: identical badges revalidate with 304.
    use sha2::Digest;
    let digest = sha2::Sha256::digest(body.as_bytes());
    let etag = format!(
        "\"{}\"",
        digest[..12]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let not_modified = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag));
    let resp_headers = [
        (header::CONTENT_TYPE, content_type.to_string()),
        (header::CACHE_CONTROL, format!("public, max-age={max_age}")),
        (header::ETAG, etag),
    ];
    if not_modified {
        (StatusCode::NOT_MODIFIED, resp_headers).into_response()
    } else {
        (StatusCode::OK, resp_headers, body).into_response()
    }
}

async fn not_found(
    State(state): State<AppState>,
    Viewer(v): Viewer,
    headers: HeaderMap,
) -> Response {
    let body = pages::layout::not_found(state.site_for(v.as_ref())).into_string();
    html_response(&headers, StatusCode::NOT_FOUND, body, v.as_ref())
}

pub async fn serve(state: AppState) -> Result<()> {
    let addr = state.config.http_addr;
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("binding {addr}"))?;
    tracing::info!(%addr, fake_data = ?state.config.dev_fake_data, "web listening");
    // ConnectInfo: the TCP peer, for client IPs (D19) and rate limits.
    axum::serve(
        listener,
        router(state).into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .context("web server")
}

/// Ctrl-C, or SIGTERM (what Docker and systemd send on stop). When it fires, the web server
/// finishes in-flight requests and `serve` returns; the process then exits, which closes
/// the SSH and telnet listeners and sessions with it.
pub async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = term => {},
    }
    tracing::info!("shutting down");
}
