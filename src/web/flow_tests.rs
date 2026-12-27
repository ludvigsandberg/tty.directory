//! M7 end to end: login, sessions, CSRF, likes, submit → verifying → live / rejected,
//! edit, limits and account deletion, through the real router and the real scheduler.
//!
//! In-crate (not `tests/`) because only crate tests may let the guard reach loopback
//! (`Guard::allow_loopback_for_tests` is `#[cfg(test)]`), where the fake servers run.
//! GitHub is a fake: no network.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode, header};
use http_body_util::BodyExt;
use sqlx::SqlitePool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;

use super::github::{BoxFut, GitHub, GitHubError, GitHubUser};
use super::{AppState, assets::Assets, router};
use crate::config::Config;
use crate::db::{self, OpenMode};
use crate::domain::now;
use crate::net_guard::{DynResolver, Guard, Resolve};

/// A GitHub account created long enough ago to submit and like.
const OLD: i64 = 1_300_000_000;

struct FakeGitHub;

impl GitHub for FakeGitHub {
    fn authorize_url(&self, state: &str, _redirect_uri: &str) -> String {
        format!("https://github.example/login/oauth/authorize?state={state}")
    }

    fn login<'a>(
        &'a self,
        code: &'a str,
        _redirect_uri: &'a str,
    ) -> BoxFut<'a, Result<GitHubUser, GitHubError>> {
        Box::pin(async move {
            let u = |id: i64, login: &str, created_at: i64| GitHubUser {
                id,
                login: login.into(),
                created_at,
            };
            match code {
                "octo" => Ok(u(1, "octo", OLD)),
                "other" => Ok(u(2, "other", OLD)),
                "young" => Ok(u(3, "newbie", now() - 86400)),
                "boss" => Ok(u(4, "boss", OLD)),
                _ => Err(GitHubError("bad code".into())),
            }
        })
    }
}

struct FakeResolver(HashMap<&'static str, Vec<IpAddr>>);

impl Resolve for FakeResolver {
    async fn lookup(&self, host: &str) -> Result<Vec<IpAddr>, String> {
        self.0
            .get(host)
            .cloned()
            .ok_or_else(|| "the name doesn't exist".to_string())
    }
}

struct H {
    router: Router,
    pool: SqlitePool,
    guard: Arc<Guard<DynResolver>>,
    reload: Arc<AtomicBool>,
    endpoints: Arc<crate::scheduler::Endpoints>,
    /// The rate limiter's clock (unix seconds): fixed at the harness's start and moved only
    /// by tests, so limits and Retry-After never depend on wall-clock timing.
    clock: Arc<AtomicI64>,
    _dir: tempfile::TempDir,
}

async fn harness(env: &[(&str, &str)]) -> H {
    let dir = tempfile::tempdir().unwrap();
    let pool = db::open(&dir.path().join("t.sqlite"), OpenMode::Create)
        .await
        .unwrap();
    db::migrate(&pool).await.unwrap();
    let mut map: HashMap<String, String> = [("TTYD_ADMIN_GITHUB_IDS", "4")]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    for (k, v) in env {
        map.insert(k.to_string(), v.to_string());
    }
    let config = Config::from_lookup(|k| map.get(k).cloned()).unwrap();
    let resolver = FakeResolver(HashMap::from([
        ("intranet.example", vec!["10.0.0.7".parse().unwrap()]),
        ("public.example", vec!["93.184.215.14".parse().unwrap()]),
    ]));
    let guard = Arc::new(Guard::new(DynResolver::new(resolver), vec![]).allow_loopback_for_tests());
    let reload = Arc::new(AtomicBool::new(false));
    let endpoints = Arc::new(crate::scheduler::Endpoints::default());
    let mut checker = crate::claims::Checker::new(guard.clone(), endpoints.clone());
    checker.timeout = Duration::from_secs(2);
    checker.mssp.offer = Duration::from_millis(500);
    let clock = Arc::new(AtomicI64::new(now()));
    let c = clock.clone();
    let state = AppState::new(
        pool.clone(),
        Arc::new(config),
        Arc::new(Assets::embedded()),
        None,
    )
    .with_guard(guard.clone())
    .with_github(Arc::new(FakeGitHub))
    .with_reload(reload.clone())
    .with_checker(Arc::new(checker))
    .with_clock(Arc::new(move || {
        c.load(std::sync::atomic::Ordering::SeqCst)
    }));
    H {
        router: router(state),
        pool,
        guard,
        reload,
        endpoints,
        clock,
        _dir: dir,
    }
}

/// The real scheduler with fast timings, sharing the harness's guard and reload flag.
fn start_scheduler(h: &H) -> tokio::task::JoinHandle<()> {
    let config = Config::from_lookup(|_| None).unwrap();
    let mut settings = crate::scheduler::Settings::from_config(&config);
    settings.verify_gap = Duration::from_millis(200);
    settings.tick = Duration::from_millis(20);
    settings.startup_spread = Duration::ZERO;
    settings.first_aggregation = Duration::from_secs(3600);
    // Windows answers a closed loopback port with "refused" only after ~2 s of retries.
    settings.timeouts.overall = Duration::from_secs(4);
    settings.timeouts.quiet = Duration::from_millis(300);
    let sched = crate::scheduler::Scheduler {
        pool: h.pool.clone(),
        guard: h.guard.clone(),
        settings,
        heartbeat: Arc::new(AtomicI64::new(0)),
        reload_now: h.reload.clone(),
        endpoints: h.endpoints.clone(),
    };
    tokio::spawn(sched.run())
}

/// A fake SSH server on loopback that greets every connection.
async fn ssh_server() -> u16 {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move {
                let _ = s.write_all(b"SSH-2.0-fake_1.0\r\n").await;
                let mut b = [0u8; 256];
                let _ = tokio::time::timeout(Duration::from_secs(2), s.read(&mut b)).await;
            });
        }
    });
    port
}

/// A port with nothing listening.
async fn closed_port() -> u16 {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    l.local_addr().unwrap().port()
}

struct Resp {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

async fn send(
    h: &H,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    body: Option<String>,
    extra: &[(&str, &str)],
) -> Resp {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if body.is_some() {
        b = b.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    }
    for (k, v) in extra {
        b = b.header(*k, *v);
    }
    let resp = h
        .router
        .clone()
        .oneshot(b.body(Body::from(body.unwrap_or_default())).unwrap())
        .await
        .unwrap();
    let (parts, body) = resp.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes();
    Resp {
        status: parts.status,
        headers: parts.headers,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

fn location(r: &Resp) -> String {
    r.headers
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string()
}

/// `name=value` of a Set-Cookie for `name`.
fn set_cookie(r: &Resp, name: &str) -> Option<String> {
    r.headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with(&format!("{name}=")))
        .map(|v| v.split(';').next().unwrap().to_string())
}

struct Session {
    cookie: String,
    csrf: String,
}

fn csrf_in(html: &str) -> String {
    let i = html.find("name=\"_csrf\" value=\"").expect("a CSRF field") + 20;
    html[i..i + 64].to_string()
}

/// The whole login: /login → (GitHub) → callback, as a browser does it. `existing`: a
/// session cookie the browser still sends on the callback (e.g. an old session).
async fn login_with(h: &H, code: &str, return_to: &str, existing: Option<&str>) -> Resp {
    let start = send(
        h,
        "GET",
        &format!("/login?return_to={return_to}"),
        None,
        None,
        &[],
    )
    .await;
    assert_eq!(start.status, StatusCode::SEE_OTHER, "{}", start.body);
    let authorize = location(&start);
    assert!(authorize.starts_with("https://github.example/login/oauth/authorize?state="));
    let state = authorize.rsplit('=').next().unwrap().to_string();
    let oauth = set_cookie(&start, "ttyd_oauth").expect("state cookie");
    let cookies = match existing {
        Some(c) => format!("{c}; {oauth}"),
        None => oauth,
    };
    send(
        h,
        "GET",
        &format!("/auth/github/callback?code={code}&state={state}"),
        Some(&cookies),
        None,
        &[],
    )
    .await
}

async fn login(h: &H, code: &str) -> Session {
    let r = login_with(h, code, "/me", None).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(location(&r), "/me");
    let cookie = set_cookie(&r, "ttyd_session").expect("session cookie");
    let me = send(h, "GET", "/me", Some(&cookie), None, &[]).await;
    Session {
        csrf: csrf_in(&me.body),
        cookie,
    }
}

fn form(pairs: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish()
}

fn ssh_app(name: &str, host: &str, port: u16, csrf: &str) -> String {
    let port = port.to_string();
    form(&[
        ("_csrf", csrf),
        ("name", name),
        ("kind", "ssh-app"),
        ("protocol", "ssh"),
        ("host", host),
        ("port", &port),
        ("access", "open"),
        ("multi_user", "no"),
        ("tagline", "A test app"),
        ("tags", "game"),
        ("tags", "tool"),
    ])
}

async fn submit(h: &H, s: &Session, body: String) -> Resp {
    send(h, "POST", "/submit", Some(&s.cookie), Some(body), &[]).await
}

fn submission_id(r: &Resp) -> i64 {
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    location(r)
        .trim_start_matches("/submissions/")
        .parse()
        .unwrap()
}

async fn wait_for_state(h: &H, s: &Session, id: i64, want: &str) -> serde_json::Value {
    for _ in 0..200 {
        let r = send(
            h,
            "GET",
            &format!("/submissions/{id}/status"),
            Some(&s.cookie),
            None,
            &[],
        )
        .await;
        let j: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        if j["state"] == want {
            return j;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("submission {id} never became {want}");
}

async fn scalar(h: &H, sql: &str) -> i64 {
    // Test-only SQL built from constants and numbers.
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_string()))
        .fetch_one(&h.pool)
        .await
        .unwrap()
}

// ---- Login and sessions ------------------------------------------------------------------

#[tokio::test]
async fn login_creates_a_session_and_logout_ends_it() {
    let h = harness(&[]).await;
    let s = login(&h, "octo").await;
    let home = send(&h, "GET", "/", Some(&s.cookie), None, &[]).await;
    assert!(
        home.body
            .contains("<a class=\"me wide\" href=\"/me\" title=\"@octo\">@octo</a>"),
        "header shows @login, no avatar"
    );
    // 0.3.9: up to 600 px the header says Account instead (CSS picks one), and /me, where
    // it leads, has Log out, so Log out is reachable at every width.
    assert!(
        home.body
            .contains("<a class=\"acct\" href=\"/me\">Account</a>")
    );
    assert!(
        home.body
            .contains("<form class=\"inline wide\" method=\"post\" action=\"/logout\">")
    );
    let me = send(&h, "GET", "/me", Some(&s.cookie), None, &[]).await;
    let main = &me.body[me.body.find("<main").expect("main")..];
    assert!(main.contains("action=\"/logout\"") && main.contains(">Log out</button>"));
    assert!(!home.body.contains("<img"), "no avatars (D33)");
    assert_eq!(home.headers[header::CACHE_CONTROL], "private, no-cache");
    assert_eq!(home.headers[header::VARY], "Cookie");
    let anon = send(&h, "GET", "/", None, None, &[]).await;
    assert_eq!(anon.headers[header::CACHE_CONTROL], "no-cache");
    assert!(anon.body.contains(">Log in</a>"));
    // The cookie holds a token; the DB only its hash.
    let token = s.cookie.trim_start_matches("ttyd_session=");
    assert_eq!(scalar(&h, "SELECT COUNT(*) FROM sessions").await, 1);
    let stored: String = sqlx::query_scalar("SELECT id_hash FROM sessions")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_ne!(stored, token);
    assert_eq!(stored, super::auth::sha256_hex(token));
    // Admin flag from TTYD_ADMIN_GITHUB_IDS; nobody else.
    assert_eq!(
        scalar(&h, "SELECT is_admin FROM users WHERE github_login = 'octo'").await,
        0
    );
    assert_eq!(
        scalar(
            &h,
            "SELECT COUNT(*) FROM users WHERE avatar_url IS NOT NULL"
        )
        .await,
        0,
        "§15: no avatar stored"
    );

    // Logout needs the CSRF token.
    let bad = send(
        &h,
        "POST",
        "/logout",
        Some(&s.cookie),
        Some(form(&[("_csrf", "x")])),
        &[],
    )
    .await;
    assert_eq!(bad.status, StatusCode::FORBIDDEN);
    let out = send(
        &h,
        "POST",
        "/logout",
        Some(&s.cookie),
        Some(form(&[("_csrf", &s.csrf)])),
        &[],
    )
    .await;
    assert_eq!(out.status, StatusCode::SEE_OTHER);
    assert!(
        set_cookie(&out, "ttyd_session").unwrap().ends_with('='),
        "cookie cleared"
    );
    assert_eq!(scalar(&h, "SELECT COUNT(*) FROM sessions").await, 0);
    let after = send(&h, "GET", "/me", Some(&s.cookie), None, &[]).await;
    assert!(
        after.body.contains("Log in to see your account"),
        "the old cookie no longer works"
    );
}

#[tokio::test]
async fn admins_come_from_config() {
    let h = harness(&[]).await;
    login(&h, "boss").await;
    assert_eq!(
        scalar(&h, "SELECT is_admin FROM users WHERE github_login = 'boss'").await,
        1
    );
}

#[tokio::test]
async fn login_rotates_the_session() {
    let h = harness(&[]).await;
    let first = login(&h, "octo").await;
    let r = login_with(&h, "octo", "/", Some(&first.cookie)).await;
    let second = set_cookie(&r, "ttyd_session").unwrap();
    assert_ne!(first.cookie, second);
    assert_eq!(
        scalar(&h, "SELECT COUNT(*) FROM sessions").await,
        1,
        "the old session was ended"
    );
    let old = send(&h, "GET", "/me", Some(&first.cookie), None, &[]).await;
    assert!(old.body.contains("Log in to see your account"));
}

#[tokio::test]
async fn callback_refuses_bad_state_and_foreign_return_paths() {
    let h = harness(&[]).await;
    // No state cookie (expired, or another browser).
    let r = send(
        &h,
        "GET",
        "/auth/github/callback?code=octo&state=abc",
        None,
        None,
        &[],
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.body.contains("Login expired"));
    // A state that doesn't match the cookie.
    let start = send(&h, "GET", "/login", None, None, &[]).await;
    let oauth = set_cookie(&start, "ttyd_oauth").unwrap();
    let r = send(
        &h,
        "GET",
        &format!("/auth/github/callback?code=octo&state={}", "f".repeat(64)),
        Some(&oauth),
        None,
        &[],
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.body.contains("Login didn't match"));
    assert_eq!(scalar(&h, "SELECT COUNT(*) FROM users").await, 0);
    // GitHub refuses the code.
    let r = login_with(&h, "nonsense", "/", None).await;
    assert_eq!(r.status, StatusCode::BAD_GATEWAY);
    // Open redirect attempt: back to "/" instead.
    let r = login_with(&h, "octo", "//evil.example/x", None).await;
    assert_eq!(location(&r), "/");
    let r = login_with(&h, "octo", "https://evil.example/", None).await;
    assert_eq!(location(&r), "/");
}

#[tokio::test]
async fn login_without_github_configured_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let pool = db::open(&dir.path().join("t.sqlite"), OpenMode::Create)
        .await
        .unwrap();
    db::migrate(&pool).await.unwrap();
    let state = AppState::new(
        pool,
        Arc::new(Config::from_lookup(|_| None).unwrap()),
        Arc::new(Assets::embedded()),
        None,
    );
    let resp = router(state)
        .oneshot(Request::get("/login").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
}

// ---- CSRF --------------------------------------------------------------------------------

#[tokio::test]
async fn posts_need_the_token_and_our_origin() {
    let h = harness(&[]).await;
    let s = login(&h, "octo").await;
    let port = ssh_server().await;
    let no_token = submit(&h, &s, ssh_app("A", "127.0.0.1", port, "")).await;
    assert_eq!(no_token.status, StatusCode::FORBIDDEN);
    let wrong = submit(&h, &s, ssh_app("A", "127.0.0.1", port, &"0".repeat(64))).await;
    assert_eq!(wrong.status, StatusCode::FORBIDDEN);
    let foreign = send(
        &h,
        "POST",
        "/submit",
        Some(&s.cookie),
        Some(ssh_app("A", "127.0.0.1", port, &s.csrf)),
        &[("origin", "https://evil.example")],
    )
    .await;
    assert_eq!(foreign.status, StatusCode::FORBIDDEN);
    assert_eq!(
        scalar(&h, "SELECT COUNT(*) FROM apps").await,
        0,
        "nothing was created"
    );
    // Our own Origin (or none) with the right token works.
    let ok = send(
        &h,
        "POST",
        "/submit",
        Some(&s.cookie),
        Some(ssh_app("A", "127.0.0.1", port, &s.csrf)),
        &[("origin", "http://localhost:8080")],
    )
    .await;
    submission_id(&ok);
    // Another user's token is not ours.
    let other = login(&h, "other").await;
    let cross = submit(&h, &s, ssh_app("B", "127.0.0.1", port + 1, &other.csrf)).await;
    assert_eq!(cross.status, StatusCode::FORBIDDEN);
}

// ---- Submit → verifying → live / rejected (the M7 acceptance flow) --------------------------

#[tokio::test]
async fn submit_verify_live_end_to_end() {
    let h = harness(&[]).await;
    let _sched = start_scheduler(&h);
    let s = login(&h, "octo").await;
    let port = ssh_server().await;

    let form_page = send(&h, "GET", "/submit", Some(&s.cookie), None, &[]).await;
    assert!(form_page.body.contains("Submit an app") && form_page.body.contains("name=\"_csrf\""));

    let id = submission_id(&submit(&h, &s, ssh_app("Loop Game", "127.0.0.1", port, &s.csrf)).await);
    let status = send(
        &h,
        "GET",
        &format!("/submissions/{id}"),
        Some(&s.cookie),
        None,
        &[],
    )
    .await;
    assert!(
        status.body.contains("Verifying") || status.body.contains("Live"),
        "{}",
        status.body
    );
    // Only the submitter (and admins) see it, and it isn't public yet.
    let other = login(&h, "other").await;
    assert_eq!(
        send(
            &h,
            "GET",
            &format!("/submissions/{id}"),
            Some(&other.cookie),
            None,
            &[]
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    let anon = send(&h, "GET", &format!("/submissions/{id}"), None, None, &[]).await;
    assert!(anon.body.contains("Log in to see this submission"));

    let j = wait_for_state(&h, &s, id, "live").await;
    assert_eq!(
        j["passed"], 2,
        "2 of 3 checks passed, 2 needed: decided early (D16)"
    );
    let done = send(
        &h,
        "GET",
        &format!("/submissions/{id}"),
        Some(&s.cookie),
        None,
        &[],
    )
    .await;
    assert!(
        done.body.contains("It passed and is listed"),
        "{}",
        done.body
    );
    assert!(
        done.body
            .contains("Check 1</span><span class=\"ok\">passed</span>")
            || done.body.contains(">passed<")
    );
    // Public now, with the submitter shown as @login (no avatar).
    let page = send(&h, "GET", "/a/loop-game", None, None, &[]).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("<dt>Submitted by</dt><dd>@octo</dd>"));
    assert!(page.body.contains("<dt>Users</dt><dd>Single-user</dd>"));
    // In New this week (not imported) and the feed.
    let feed = send(&h, "GET", "/feed.atom", None, None, &[]).await;
    assert!(feed.body.contains("/a/loop-game"));
    let me = send(&h, "GET", "/me", Some(&s.cookie), None, &[]).await;
    assert!(me.body.contains("Loop Game") && me.body.contains("live"));
}

#[tokio::test]
async fn closed_port_is_rejected_with_a_readable_reason() {
    let h = harness(&[]).await;
    let _sched = start_scheduler(&h);
    let s = login(&h, "octo").await;
    let port = closed_port().await;
    let id =
        submission_id(&submit(&h, &s, ssh_app("Nobody Home", "127.0.0.1", port, &s.csrf)).await);
    wait_for_state(&h, &s, id, "rejected").await;
    let page = send(
        &h,
        "GET",
        &format!("/submissions/{id}"),
        Some(&s.cookie),
        None,
        &[],
    )
    .await;
    assert!(page.body.contains("Not listed"));
    assert!(
        page.body.contains(&format!(
            "Couldn't connect to 127.0.0.1:{port}: the connection was refused."
        )),
        "{}",
        page.body
    );
    assert!(
        page.body
            .contains("failed</span>: the connection was refused")
    );
    assert!(page.body.contains("Edit and resubmit"));
    // Not public: 404 for others, a notice for the submitter.
    assert_eq!(
        send(&h, "GET", "/a/nobody-home", None, None, &[])
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let own = send(&h, "GET", "/a/nobody-home", Some(&s.cookie), None, &[]).await;
    assert!(own.body.contains("Only you can see this"));

    // Rounds are tracked in whole seconds (`checked_at >= verify_started_at`). With checks
    // 200 ms apart here instead of minutes, the old failures would count towards a new round
    // started in the same second, so let the second pass.
    tokio::time::sleep(Duration::from_millis(1100)).await;

    // Fix the port and resubmit: a new round, and it goes live.
    let good = ssh_server().await;
    let r = send(
        &h,
        "POST",
        "/a/nobody-home/edit",
        Some(&s.cookie),
        Some(ssh_app("Nobody Home", "127.0.0.1", good, &s.csrf)),
        &[],
    )
    .await;
    assert_eq!(location(&r), format!("/submissions/{id}"));
    wait_for_state(&h, &s, id, "live").await;
}

#[tokio::test]
async fn validation_dedupe_and_blocked_addresses() {
    let h = harness(&[]).await;
    let s = login(&h, "octo").await;
    // Field errors are shown next to the fields, and the values are kept.
    let mut body = ssh_app("", "127.0.0.1", 22, &s.csrf);
    body = body.replace("multi_user=no", "multi_user=");
    let r = submit(&h, &s, body).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        r.body.contains("This is required.") && r.body.contains("err-multi_user"),
        "{}",
        r.body
    );
    assert!(r.body.contains("value=\"A test app\""), "values kept");
    // A private address, named or literal.
    let r = submit(&h, &s, ssh_app("Intranet", "intranet.example", 22, &s.csrf)).await;
    assert!(
        r.body
            .contains("That address is a private network address and can't be listed."),
        "{}",
        r.body
    );
    let r = submit(&h, &s, ssh_app("Nope", "nowhere.example", 22, &s.csrf)).await;
    assert!(
        r.body
            .contains("Couldn't look up nowhere.example: the name doesn't exist"),
        "{}",
        r.body
    );
    // Dedupe: the same endpoint twice.
    let port = ssh_server().await;
    submission_id(&submit(&h, &s, ssh_app("First", "127.0.0.1", port, &s.csrf)).await);
    let r = submit(&h, &s, ssh_app("Second", "127.0.0.1", port, &s.csrf)).await;
    assert!(
        r.body.contains("That address is already being verified")
            && r.body.contains("href=\"/a/first\""),
        "{}",
        r.body
    );
    assert_eq!(scalar(&h, "SELECT COUNT(*) FROM apps").await, 1);
}

// ---- Limits --------------------------------------------------------------------------------

#[tokio::test]
async fn per_user_limits() {
    let h = harness(&[
        ("TTYD_LIMIT_SUBMISSIONS_PER_DAY", "2"),
        ("TTYD_LIMIT_VERIFYING", "5"),
    ])
    .await;
    let s = login(&h, "octo").await;
    for i in 0..2 {
        submission_id(
            &submit(
                &h,
                &s,
                ssh_app(&format!("App {i}"), "127.0.0.1", 20000 + i, &s.csrf),
            )
            .await,
        );
    }
    let r = submit(&h, &s, ssh_app("Third", "127.0.0.1", 20010, &s.csrf)).await;
    assert!(r.body.contains("You've submitted 2 apps in the last 24 hours, the most allowed. You can submit again in 24 hours."), "{}", r.body);

    let h = harness(&[("TTYD_LIMIT_VERIFYING", "1")]).await;
    let s = login(&h, "octo").await;
    submission_id(&submit(&h, &s, ssh_app("One", "127.0.0.1", 20001, &s.csrf)).await);
    let r = submit(&h, &s, ssh_app("Two", "127.0.0.1", 20002, &s.csrf)).await;
    assert!(
        r.body
            .contains("You have 1 app being verified right now, the most allowed."),
        "{}",
        r.body
    );
}

#[tokio::test]
async fn per_ip_limits_answer_429() {
    let h = harness(&[
        ("TTYD_LIMIT_SUBMIT_PER_HOUR", "1"),
        ("TTYD_LIMIT_LOGIN_PER_HOUR", "2"),
    ])
    .await;
    let s = login(&h, "octo").await; // login 1 of 2
    submission_id(&submit(&h, &s, ssh_app("One", "127.0.0.1", 20001, &s.csrf)).await);
    let r = submit(&h, &s, ssh_app("Two", "127.0.0.1", 20002, &s.csrf)).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(r.body.contains("Try again in 1 hour."), "{}", r.body);
    assert_eq!(r.headers[header::RETRY_AFTER], "3600");
    send(&h, "GET", "/login", None, None, &[]).await; // 2 of 2
    let r = send(&h, "GET", "/login", None, None, &[]).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(r.body.contains("Try again in 30 minutes."), "{}", r.body);
    assert_eq!(r.headers[header::RETRY_AFTER], "1800");

    // The injected clock (not the wall clock) decides when a token is back.
    let advance = |secs: i64| {
        h.clock.fetch_add(secs, std::sync::atomic::Ordering::SeqCst);
    };
    advance(1799);
    let r = send(&h, "GET", "/login", None, None, &[]).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        r.headers[header::RETRY_AFTER],
        "1",
        "one second short of a login token"
    );
    advance(1);
    let r = send(&h, "GET", "/login", None, None, &[]).await;
    assert_ne!(
        r.status,
        StatusCode::TOO_MANY_REQUESTS,
        "a login token is back after 30 minutes"
    );
    advance(1800); // 3600 s since the submits: a submit token is back too
    let r = submit(&h, &s, ssh_app("Three", "127.0.0.1", 20003, &s.csrf)).await;
    assert_ne!(r.status, StatusCode::TOO_MANY_REQUESTS, "{}", r.body);
}

// ---- Likes ----------------------------------------------------------------------------------

async fn public_app(h: &H, slug: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, created_at, updated_at, live_at)
         VALUES (?, 'X', 'mud', 'open', 'telnet', 'x.example', 23, 'live', 0, 0, 0) RETURNING id",
    )
    .bind(slug)
    .fetch_one(&h.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn likes_toggle_and_respect_who_may_like() {
    let h = harness(&[]).await;
    public_app(&h, "x").await;
    let json = [("accept", "application/json")];

    // Logged out: refused, and the page offers a login link instead of a button.
    let r = send(
        &h,
        "POST",
        "/a/x/like",
        None,
        Some(form(&[("_csrf", "")])),
        &json,
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let page = send(&h, "GET", "/a/x", None, None, &[]).await;
    assert!(page.body.contains("Log in to like") && !page.body.contains("class=\"likebtn\""));

    let s = login(&h, "octo").await;
    let page = send(&h, "GET", "/a/x", Some(&s.cookie), None, &[]).await;
    assert!(page.body.contains("aria-pressed=\"false\""));
    let r = send(
        &h,
        "POST",
        "/a/x/like",
        Some(&s.cookie),
        Some(form(&[("_csrf", &s.csrf)])),
        &json,
    )
    .await;
    assert_eq!(r.body, r#"{"count":1,"liked":true}"#);
    let page = send(&h, "GET", "/a/x", Some(&s.cookie), None, &[]).await;
    assert!(page.body.contains("aria-pressed=\"true\"") && page.body.contains("1 like"));
    let r = send(
        &h,
        "POST",
        "/a/x/like",
        Some(&s.cookie),
        Some(form(&[("_csrf", &s.csrf)])),
        &json,
    )
    .await;
    assert_eq!(r.body, r#"{"count":0,"liked":false}"#);
    // Without JS: a redirect back to where the form said.
    let r = send(
        &h,
        "POST",
        "/a/x/like",
        Some(&s.cookie),
        Some(form(&[("_csrf", &s.csrf), ("back", "/#x")])),
        &[],
    )
    .await;
    assert_eq!(
        (r.status, location(&r)),
        (StatusCode::SEE_OTHER, "/#x".to_string())
    );
    let r = send(
        &h,
        "POST",
        "/a/x/like",
        Some(&s.cookie),
        Some(form(&[("_csrf", &s.csrf), ("back", "//evil.example")])),
        &[],
    )
    .await;
    assert_eq!(location(&r), "/", "back stays on site");
    // Bad token.
    let r = send(
        &h,
        "POST",
        "/a/x/like",
        Some(&s.cookie),
        Some(form(&[("_csrf", "nope")])),
        &json,
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    // Unknown app.
    let r = send(
        &h,
        "POST",
        "/a/nope/like",
        Some(&s.cookie),
        Some(form(&[("_csrf", &s.csrf)])),
        &json,
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    // A GitHub account younger than 30 days can't like (§8), and says why.
    let young = login(&h, "young").await;
    let r = send(
        &h,
        "POST",
        "/a/x/like",
        Some(&young.cookie),
        Some(form(&[("_csrf", &young.csrf)])),
        &json,
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(
        r.body.contains("accounts need to be at least 30 days old"),
        "{}",
        r.body
    );
    // Banned users can log in but not act (D33).
    sqlx::query("UPDATE users SET is_banned = 1 WHERE github_login = 'octo'")
        .execute(&h.pool)
        .await
        .unwrap();
    let r = send(
        &h,
        "POST",
        "/a/x/like",
        Some(&s.cookie),
        Some(form(&[("_csrf", &s.csrf)])),
        &json,
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = send(&h, "GET", "/submit", Some(&s.cookie), None, &[]).await;
    assert!(r.body.contains("can't submit, like or edit"), "{}", r.body);
}

// ---- Editing ----------------------------------------------------------------------------------

#[tokio::test]
async fn edit_rules() {
    let h = harness(&[]).await;
    let s = login(&h, "octo").await;
    let port = ssh_server().await;
    let id = submission_id(&submit(&h, &s, ssh_app("Editable", "127.0.0.1", port, &s.csrf)).await);
    sqlx::query("UPDATE apps SET state = 'live', live_at = 1 WHERE id = ?")
        .bind(id)
        .execute(&h.pool)
        .await
        .unwrap();
    let started: i64 = scalar(
        &h,
        &format!("SELECT verify_started_at FROM apps WHERE id = {id}"),
    )
    .await;

    // A verifying submission's edit page has no badge (it would only say "not listed").
    let port2 = ssh_server().await; // its own endpoint (dedupe refuses a second listing)
    let other =
        submission_id(&submit(&h, &s, ssh_app("Pending", "127.0.0.1", port2, &s.csrf)).await);
    let pending: String = sqlx::query_scalar("SELECT slug FROM apps WHERE id = ?")
        .bind(other)
        .fetch_one(&h.pool)
        .await
        .unwrap();
    let p = send(
        &h,
        "GET",
        &format!("/a/{pending}/edit"),
        Some(&s.cookie),
        None,
        &[],
    )
    .await;
    assert_eq!(p.status, StatusCode::OK);
    assert!(
        !p.body.contains("<section class=\"badge\""),
        "no badge before the listing is public"
    );

    // The form is prefilled.
    let f = send(&h, "GET", "/a/editable/edit", Some(&s.cookie), None, &[]).await;
    assert!(f.body.contains("value=\"Editable\"") && f.body.contains(&format!("value=\"{port}\"")));
    // A tagline change keeps it live.
    let body = ssh_app("Editable", "127.0.0.1", port, &s.csrf)
        .replace("A+test+app", "Now+with+a+new+tagline");
    let r = send(
        &h,
        "POST",
        "/a/editable/edit",
        Some(&s.cookie),
        Some(body),
        &[],
    )
    .await;
    assert_eq!(location(&r), "/a/editable");
    let (state, tagline): (String, String) =
        sqlx::query_as("SELECT state, tagline FROM apps WHERE id = ?")
            .bind(id)
            .fetch_one(&h.pool)
            .await
            .unwrap();
    assert_eq!(
        (state.as_str(), tagline.as_str()),
        ("live", "Now with a new tagline")
    );
    // Changing the port sends it back to verifying, with a new round.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let other_port = ssh_server().await;
    let r = send(
        &h,
        "POST",
        "/a/editable/edit",
        Some(&s.cookie),
        Some(ssh_app("Editable", "127.0.0.1", other_port, &s.csrf)),
        &[],
    )
    .await;
    assert_eq!(location(&r), format!("/submissions/{id}"));
    assert_eq!(
        scalar(
            &h,
            &format!("SELECT state = 'verifying' FROM apps WHERE id = {id}")
        )
        .await,
        1
    );
    assert!(
        scalar(
            &h,
            &format!("SELECT verify_started_at FROM apps WHERE id = {id}")
        )
        .await
            > started
    );
    assert!(
        h.reload.load(std::sync::atomic::Ordering::Relaxed),
        "the scheduler was woken"
    );

    // Someone else can't; an admin can.
    let other = login(&h, "other").await;
    let r = send(
        &h,
        "GET",
        "/a/editable/edit",
        Some(&other.cookie),
        None,
        &[],
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = send(
        &h,
        "POST",
        "/a/editable/edit",
        Some(&other.cookie),
        Some(ssh_app("Mine now", "127.0.0.1", other_port, &other.csrf)),
        &[],
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let boss = login(&h, "boss").await;
    let r = send(&h, "GET", "/a/editable/edit", Some(&boss.cookie), None, &[]).await;
    assert_eq!(r.status, StatusCode::OK);
    // Once a verified owner holds it, the submitter can't edit any more (§8).
    sqlx::query("UPDATE apps SET owner_id = 2, owner_verified_at = 1 WHERE id = ?")
        .bind(id)
        .execute(&h.pool)
        .await
        .unwrap();
    let r = send(&h, "GET", "/a/editable/edit", Some(&s.cookie), None, &[]).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
}

// ---- Account deletion -----------------------------------------------------------------------

#[tokio::test]
async fn deleting_an_account() {
    let h = harness(&[]).await;
    let app = public_app(&h, "x").await;
    let s = login(&h, "octo").await;
    send(
        &h,
        "POST",
        "/a/x/like",
        Some(&s.cookie),
        Some(form(&[("_csrf", &s.csrf)])),
        &[("accept", "application/json")],
    )
    .await;
    let id = submission_id(&submit(&h, &s, ssh_app("Mine", "127.0.0.1", 20001, &s.csrf)).await);
    sqlx::query("UPDATE apps SET owner_id = (SELECT id FROM users WHERE github_login = 'octo'), owner_verified_at = 1 WHERE id = ?")
        .bind(app)
        .execute(&h.pool)
        .await
        .unwrap();

    // Needs the confirmation box.
    let r = send(
        &h,
        "POST",
        "/me/delete",
        Some(&s.cookie),
        Some(form(&[("_csrf", &s.csrf)])),
        &[],
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(scalar(&h, "SELECT COUNT(*) FROM users").await, 1);

    let r = send(
        &h,
        "POST",
        "/me/delete",
        Some(&s.cookie),
        Some(form(&[("_csrf", &s.csrf), ("confirm", "yes")])),
        &[],
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("Account deleted"));
    assert!(set_cookie(&r, "ttyd_session").unwrap().ends_with('='));
    assert_eq!(scalar(&h, "SELECT COUNT(*) FROM users").await, 0);
    assert_eq!(scalar(&h, "SELECT COUNT(*) FROM likes").await, 0);
    assert_eq!(scalar(&h, "SELECT COUNT(*) FROM sessions").await, 0);
    assert_eq!(
        scalar(
            &h,
            &format!("SELECT submitted_by IS NULL FROM apps WHERE id = {id}")
        )
        .await,
        1,
        "the listing stays, anonymized"
    );
    assert_eq!(
        scalar(
            &h,
            &format!(
                "SELECT owner_id IS NULL AND owner_verified_at IS NULL FROM apps WHERE id = {app}"
            )
        )
        .await,
        1,
        "ownership released"
    );
    let detail: String =
        sqlx::query_scalar("SELECT detail FROM audit_log WHERE action = 'delete_account'")
            .fetch_one(&h.pool)
            .await
            .unwrap();
    assert_eq!(detail, "login=octo released_apps=1");
}

// ---- M8: claims, owner controls, admin ------------------------------------------------------

async fn audit_actions(h: &H) -> Vec<String> {
    sqlx::query_scalar("SELECT action FROM audit_log ORDER BY id")
        .fetch_all(&h.pool)
        .await
        .unwrap()
}

async fn user_id(h: &H, login: &str) -> i64 {
    sqlx::query_scalar("SELECT id FROM users WHERE github_login = ?")
        .bind(login)
        .fetch_one(&h.pool)
        .await
        .unwrap()
}

async fn make_owner(h: &H, app: i64, login: &str) {
    sqlx::query(
        "UPDATE apps SET owner_id = (SELECT id FROM users WHERE github_login = ?),
                owner_verified_at = 1, owner_method = 'dns' WHERE id = ?",
    )
    .bind(login)
    .bind(app)
    .execute(&h.pool)
    .await
    .unwrap();
}

async fn post(h: &H, s: &Session, uri: &str, pairs: &[(&str, &str)]) -> Resp {
    let mut all = vec![("_csrf", s.csrf.as_str())];
    all.extend_from_slice(pairs);
    send(h, "POST", uri, Some(&s.cookie), Some(form(&all)), &[]).await
}

#[tokio::test]
async fn admin_pages_are_for_admins_only() {
    let h = harness(&[]).await;
    public_app(&h, "x").await;
    let r = send(&h, "GET", "/admin", None, None, &[]).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "logged out: 404");
    let octo = login(&h, "octo").await;
    let boss = login(&h, "boss").await;
    for uri in ["/admin", "/admin/a/x"] {
        let r = send(&h, "GET", uri, Some(&octo.cookie), None, &[]).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{uri}: not an admin");
        let r = send(&h, "GET", uri, Some(&boss.cookie), None, &[]).await;
        assert_eq!(r.status, StatusCode::OK, "{uri}");
    }
    let boss_id = user_id(&h, "boss").await;
    // Non-admin POSTs: 404, nothing changes, even with a valid token of their own.
    for uri in [
        format!("/admin/users/{boss_id}/ban"),
        "/admin/a/x/hide".into(),
        "/admin/a/x/delete".into(),
        "/admin/transfers/1/allow".into(),
    ] {
        let r = post(&h, &octo, &uri, &[("confirm", "yes")]).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{uri}");
    }
    // Admin POSTs need CSRF.
    let r = send(
        &h,
        "POST",
        "/admin/a/x/hide",
        Some(&boss.cookie),
        Some(form(&[("_csrf", "0".repeat(64).as_str())])),
        &[],
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = send(
        &h,
        "POST",
        "/admin/a/x/hide",
        Some(&boss.cookie),
        Some(form(&[("_csrf", &boss.csrf)])),
        &[("origin", "https://evil.example")],
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(scalar(&h, "SELECT COUNT(*) FROM audit_log").await, 0);
    assert_eq!(
        scalar(&h, "SELECT COUNT(*) FROM apps WHERE state = 'live'").await,
        1
    );
}

#[tokio::test]
async fn every_admin_action_is_logged_once() {
    let h = harness(&[]).await;
    let app = public_app(&h, "x").await;
    let boss = login(&h, "boss").await;
    let octo = login(&h, "octo").await;
    let octo_id = user_id(&h, "octo").await;
    let boss_id = user_id(&h, "boss").await;

    let r = post(&h, &boss, "/admin/a/x/hide", &[("reason", "Spam\u{202e}")]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert_eq!(
        scalar(
            &h,
            &format!("SELECT state = 'hidden' FROM apps WHERE id = {app}")
        )
        .await,
        1
    );
    let reason: String = sqlx::query_scalar("SELECT state_reason FROM apps WHERE id = ?")
        .bind(app)
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(reason, "Spam", "sanitized: no bidi controls");
    assert_eq!(
        send(&h, "GET", "/a/x", None, None, &[]).await.status,
        StatusCode::NOT_FOUND
    );
    // Hiding twice changes nothing and logs nothing.
    let r = post(&h, &boss, "/admin/a/x/hide", &[]).await;
    assert_eq!(r.status, StatusCode::CONFLICT);

    let r = post(&h, &boss, "/admin/a/x/unhide", &[]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(
        scalar(
            &h,
            &format!("SELECT state = 'verifying' FROM apps WHERE id = {app}")
        )
        .await,
        1,
        "unhidden apps are verified again"
    );

    let r = post(
        &h,
        &boss,
        "/admin/a/x/feature",
        &[("rank", "0"), ("note", "")],
    )
    .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "bad rank");
    let r = post(
        &h,
        &boss,
        "/admin/a/x/feature",
        &[("rank", "3"), ("note", "A good first stop")],
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(
        scalar(
            &h,
            &format!("SELECT featured_rank FROM apps WHERE id = {app}")
        )
        .await,
        3
    );

    let r = post(
        &h,
        &boss,
        &format!("/admin/users/{octo_id}/ban"),
        &[("reason", "abuse")],
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let r = post(&h, &boss, &format!("/admin/users/{octo_id}/ban"), &[]).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "already banned");
    let r = post(&h, &boss, &format!("/admin/users/{boss_id}/ban"), &[]).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "admins can't be banned");
    // A banned user can log in but can't claim.
    let r = send(&h, "GET", "/a/x/claim", Some(&octo.cookie), None, &[]).await;
    assert_ne!(r.status, StatusCode::OK);
    let r = post(&h, &boss, &format!("/admin/users/{octo_id}/unban"), &[]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);

    let r = post(&h, &boss, "/admin/a/x/delete", &[]).await;
    assert_eq!(
        r.status,
        StatusCode::BAD_REQUEST,
        "needs the confirmation box"
    );
    let r = post(&h, &boss, "/admin/a/x/delete", &[("confirm", "yes")]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(scalar(&h, "SELECT COUNT(*) FROM apps").await, 0);

    assert_eq!(
        audit_actions(&h).await,
        ["hide", "unhide", "feature", "ban", "unban", "admin_delete"]
    );
    let details: Vec<String> = sqlx::query_scalar("SELECT detail FROM audit_log ORDER BY id")
        .fetch_all(&h.pool)
        .await
        .unwrap();
    assert_eq!(details[0], "slug=x from=live reason=\"Spam\"");
    assert_eq!(details[3], "login=octo reason=\"abuse\"");
    assert_eq!(details[5], "slug=x by=boss", "the slug survives the delete");

    // The admin page shows the log, newest first.
    let page = send(&h, "GET", "/admin", Some(&boss.cookie), None, &[]).await;
    assert!(page.body.find("admin_delete").unwrap() < page.body.find("unhide").unwrap());
}

#[tokio::test]
async fn banning_hides_submissions_and_voids_likes_until_unbanned() {
    let h = harness(&[]).await;
    let boss = login(&h, "boss").await;
    let octo = login(&h, "octo").await;
    let octo_id = user_id(&h, "octo").await;
    let mine = public_app(&h, "mine").await;
    sqlx::query(
        "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, created_at, updated_at, live_at)
         VALUES ('liked', 'Y', 'mud', 'open', 'telnet', 'y.example', 23, 'live', 0, 0, 0)",
    )
    .execute(&h.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE apps SET submitted_by = ? WHERE id = ?")
        .bind(octo_id)
        .bind(mine)
        .execute(&h.pool)
        .await
        .unwrap();
    post(&h, &octo, "/a/liked/like", &[]).await;
    let listing = |h: &H| {
        let pool = h.pool.clone();
        async move {
            crate::db::listing::load(&pool, now(), 30 * 86400)
                .await
                .unwrap()
                .into_iter()
                .map(|r| (r.slug, r.likes))
                .collect::<HashMap<String, i64>>()
        }
    };
    let before = listing(&h).await;
    assert_eq!(before.get("liked"), Some(&1));
    assert!(before.contains_key("mine"));

    post(&h, &boss, &format!("/admin/users/{octo_id}/ban"), &[]).await;
    let banned = listing(&h).await;
    assert_eq!(banned.get("liked"), Some(&0), "likes voided");
    assert!(!banned.contains_key("mine"), "their submission is hidden");

    post(&h, &boss, &format!("/admin/users/{octo_id}/unban"), &[]).await;
    assert_eq!(listing(&h).await, before, "unban restores everything");
}

#[tokio::test]
async fn owner_controls() {
    let h = harness(&[]).await;
    let app = public_app(&h, "x").await;
    let octo = login(&h, "octo").await;
    let other = login(&h, "other").await;
    make_owner(&h, app, "octo").await;

    // The owner's edit page: settings, the ownership warning, and the MSSP hint (a telnet
    // app with no MSSP data that hasn't opted out).
    let page = send(&h, "GET", "/a/x/edit", Some(&octo.cookie), None, &[]).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Owner settings"));
    assert!(page.body.contains("Verified owner: @octo (dns)"));
    // D42: a live listing's edit page has the Badge section (preview in a fixed 20 px box,
    // snippets linking to the app page).
    assert!(
        page.body.contains("<section class=\"badge\""),
        "badge section"
    );
    assert!(
        page.body
            .contains("<img src=\"/badge/x.svg\" alt=\"tty.directory status\" height=\"20\">")
    );
    assert!(
        page.body
            .contains("/badge/x.svg)](http://localhost:8080/a/x)")
    );
    assert!(page.body.contains(
        "Publish your verification on the new address first, or you&#39;ll lose verified ownership."
    ) || page.body.contains(
        "Publish your verification on the new address first, or you'll lose verified ownership."
    ));
    assert!(page.body.contains("Show live player counts"));

    // Someone else: no controls, no edits.
    let r = post(&h, &other, "/a/x/owner", &[("action", "dormant")]).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    // MSSP opt-out hides the hint.
    let r = post(&h, &octo, "/a/x/owner", &[("action", "opt_out")]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let page = send(&h, "GET", "/a/x/edit", Some(&octo.cookie), None, &[]).await;
    assert!(!page.body.contains("Show live player counts"));
    assert!(page.body.contains("Turn MSSP back on"));
    post(&h, &octo, "/a/x/owner", &[("action", "opt_in")]).await;
    // MSSP data present: no hint either.
    sqlx::query("INSERT INTO app_meta (app_id, players, updated_at) VALUES (?, 3, 0)")
        .bind(app)
        .execute(&h.pool)
        .await
        .unwrap();
    let page = send(&h, "GET", "/a/x/edit", Some(&octo.cookie), None, &[]).await;
    assert!(!page.body.contains("Show live player counts"));

    // Owner-set dormant survives a successful check (point 1); setting it live works.
    post(&h, &octo, "/a/x/owner", &[("action", "dormant")]).await;
    let ok = crate::probe::liveness::Outcome {
        ok: true,
        latency_ms: Some(5),
        error: None,
        message: None,
        tls_note: None,
    };
    let rec = crate::db::probe::record(&h.pool, app, now(), &ok)
        .await
        .unwrap();
    assert_eq!(rec.state, crate::domain::State::Dormant);
    post(&h, &octo, "/a/x/owner", &[("action", "live")]).await;
    assert_eq!(
        scalar(
            &h,
            &format!("SELECT state = 'live' AND dormant_by_owner = 0 FROM apps WHERE id = {app}")
        )
        .await,
        1
    );
    // A dormant app that went dormant by itself still comes back on the first ok check.
    sqlx::query("UPDATE apps SET state = 'dormant' WHERE id = ?")
        .bind(app)
        .execute(&h.pool)
        .await
        .unwrap();
    let rec = crate::db::probe::record(&h.pool, app, now(), &ok)
        .await
        .unwrap();
    assert_eq!(rec.state, crate::domain::State::Live);

    // Release: the verified mark goes, and octo (not the submitter) can't edit any more.
    let r = post(&h, &octo, "/a/x/owner", &[("action", "release")]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(
        scalar(
            &h,
            &format!("SELECT owner_id IS NULL FROM apps WHERE id = {app}")
        )
        .await,
        1
    );
    let r = send(&h, "GET", "/a/x/edit", Some(&octo.cookie), None, &[]).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    // Delete, as the owner again.
    make_owner(&h, app, "octo").await;
    let r = post(&h, &octo, "/a/x/owner", &[("action", "delete")]).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = post(
        &h,
        &octo,
        "/a/x/owner",
        &[("action", "delete"), ("confirm", "yes")],
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(scalar(&h, "SELECT COUNT(*) FROM apps").await, 0);

    assert_eq!(
        audit_actions(&h).await,
        [
            "probe_opt_out",
            "probe_opt_out",
            "owner_state",
            "owner_state",
            "release",
            "owner_delete"
        ]
    );
}

#[tokio::test]
async fn the_mssp_hint_is_for_telnet_apps_only() {
    let h = harness(&[]).await;
    let octo = login(&h, "octo").await;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, multi_user, created_at, updated_at, live_at)
         VALUES ('s', 'S', 'app', 'open', 'ssh', 's.example', 22, 'live', 0, 0, 0, 0) RETURNING id",
    )
    .fetch_one(&h.pool)
    .await
    .unwrap();
    make_owner(&h, id, "octo").await;
    let page = send(&h, "GET", "/a/s/edit", Some(&octo.cookie), None, &[]).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Owner settings"));
    assert!(!page.body.contains("Show live player counts"));
    assert!(
        !page.body.contains("Player counts"),
        "no MSSP controls for ssh"
    );
}

/// An SSH-ish server whose identification line comment can be changed while it runs. It
/// hangs up after the client's first bytes, so the banner attempt fails fast.
async fn ident_server(ident: Arc<std::sync::Mutex<String>>) -> u16 {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let line = format!("{}\r\n", ident.lock().unwrap());
            tokio::spawn(async move {
                let _ = s.write_all(line.as_bytes()).await;
                let mut b = [0u8; 256];
                let _ = tokio::time::timeout(Duration::from_secs(2), s.read(&mut b)).await;
            });
        }
    });
    port
}

fn token_in(html: &str) -> String {
    let i = html.find("tty-directory-verify=").expect("a token") + 21;
    html[i..i + 32].to_string()
}

#[tokio::test]
async fn claiming_over_the_web() {
    let h = harness(&[]).await;
    let ident = Arc::new(std::sync::Mutex::new("SSH-2.0-Fake_1.0".to_string()));
    let port = ident_server(ident.clone()).await;
    sqlx::query(
        "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, multi_user, created_at, updated_at, live_at)
         VALUES ('sshy', 'Sshy', 'app', 'open', 'ssh', '127.0.0.1', ?, 'live', 0, 0, 0, 0)",
    )
    .bind(i64::from(port))
    .execute(&h.pool)
    .await
    .unwrap();

    // Logged out: asked to log in. The app page links to the claim page.
    let r = send(&h, "GET", "/a/sshy/claim", None, None, &[]).await;
    assert!(r.body.contains("Log in to claim this listing"));
    let r = send(&h, "GET", "/a/sshy", None, None, &[]).await;
    assert!(r.body.contains("href=\"/a/sshy/claim\""));

    let octo = login(&h, "octo").await;
    let page = send(&h, "GET", "/a/sshy/claim", Some(&octo.cookie), None, &[]).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("SSH pre-login banner"));
    assert!(page.body.contains("SSH identification line"));
    assert!(
        !page.body.contains("DNS TXT record"),
        "an IP address has no DNS name"
    );
    assert!(!page.body.contains("MSSP variable"));
    let token = token_in(&page.body);
    // The same token on reload.
    let again = send(&h, "GET", "/a/sshy/claim", Some(&octo.cookie), None, &[]).await;
    assert_eq!(token_in(&again.body), token);

    // Not published yet.
    let r = post(&h, &octo, "/a/sshy/claim", &[]).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(r.body.contains("Not verified yet"));
    assert!(r.body.contains("The identification line has no comment."));

    // CSRF.
    let r = send(
        &h,
        "POST",
        "/a/sshy/claim",
        Some(&octo.cookie),
        Some(form(&[("_csrf", "x")])),
        &[],
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    *ident.lock().unwrap() = format!("SSH-2.0-Fake_1.0 tty-directory-verify={token}");
    let r = post(&h, &octo, "/a/sshy/claim", &[]).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(r.body.contains("Verified."));
    assert!(
        r.body
            .contains("Keep the record published to keep your listing protected.")
    );
    let app = send(&h, "GET", "/a/sshy", None, None, &[]).await;
    assert!(app.body.contains("Verified owner @octo"), "{}", app.body);
    let me = send(&h, "GET", "/me", Some(&octo.cookie), None, &[]).await;
    assert!(me.body.contains("Your listings"));
    assert_eq!(audit_actions(&h).await, ["claim_verified"]);

    // 10 verify attempts per claim per hour (§9.1): 2 used so far.
    let mut statuses = Vec::new();
    for _ in 0..9 {
        statuses.push(post(&h, &octo, "/a/sshy/claim", &[]).await.status);
    }
    assert!(
        statuses[..8].iter().all(|s| *s == StatusCode::OK),
        "{statuses:?}"
    );
    assert_eq!(statuses[8], StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn what_can_be_claimed() {
    let h = harness(&[]).await;
    let octo = login(&h, "octo").await;
    let telnet = public_app(&h, "mud").await;
    let page = send(&h, "GET", "/a/mud/claim", Some(&octo.cookie), None, &[]).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("DNS TXT record"));
    assert!(page.body.contains("File on your website"));
    assert!(page.body.contains("MSSP variable"));
    assert!(page.body.contains("TTY_DIRECTORY_VERIFY"));
    // Verifying and rejected apps can't be claimed; hidden ones only by who can see them.
    for state in ["verifying", "rejected", "hidden"] {
        sqlx::query("UPDATE apps SET state = ? WHERE id = ?")
            .bind(state)
            .bind(telnet)
            .execute(&h.pool)
            .await
            .unwrap();
        let r = send(&h, "GET", "/a/mud/claim", Some(&octo.cookie), None, &[]).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{state}");
    }
    let boss = login(&h, "boss").await;
    let r = send(&h, "GET", "/a/mud/claim", Some(&boss.cookie), None, &[]).await;
    assert_eq!(r.status, StatusCode::OK, "admins see hidden apps");
}

// ---- M9 ---------------------------------------------------------------------------------

#[tokio::test]
async fn submit_and_edit_forms_carry_the_licence_consent() {
    // D35: user-written listing text is published under CC BY 4.0, with consent.
    let h = harness(&[]).await;
    let app = public_app(&h, "x").await;
    let octo = login(&h, "octo").await;
    make_owner(&h, app, "octo").await;
    for uri in ["/submit", "/a/x/edit"] {
        let r = send(&h, "GET", uri, Some(&octo.cookie), None, &[]).await;
        assert_eq!(r.status, StatusCode::OK, "{uri}");
        assert!(
            r.body.contains(
                "By submitting, you agree that the listing text is published under CC BY 4.0."
            ),
            "{uri}"
        );
    }
}

// ---- M9.6: raw TCP apps and the `app` kind -----------------------------------------------

#[tokio::test]
async fn a_raw_tcp_app_goes_live_without_being_sent_a_byte() {
    let h = harness(&[]).await;
    let sched = start_scheduler(&h);
    // A plain-text game on raw TCP that records whatever it receives.
    let received = Arc::new(std::sync::Mutex::new(0usize));
    let r2 = received.clone();
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let r = r2.clone();
            tokio::spawn(async move {
                let _ = s.write_all(b"Welcome, traveller.\r\n> ").await;
                let mut b = [0u8; 256];
                while let Ok(Ok(n)) =
                    tokio::time::timeout(Duration::from_secs(2), s.read(&mut b)).await
                {
                    if n == 0 {
                        break;
                    }
                    *r.lock().unwrap() += n;
                }
            });
        }
    });
    let s = login(&h, "octo").await;
    let port_s = port.to_string();
    let r = submit(
        &h,
        &s,
        form(&[
            ("_csrf", &s.csrf),
            ("name", "Plain Quest"),
            ("kind", "app"),
            ("protocol", "tcp"),
            ("host", "127.0.0.1"),
            ("port", &port_s),
            ("access", "open"),
            // multi_user left empty: raw TCP defaults to single-user (D38).
        ]),
    )
    .await;
    let id = submission_id(&r);
    wait_for_state(&h, &s, id, "live").await;
    sched.abort();
    assert_eq!(*received.lock().unwrap(), 0, "no bytes sent to a tcp app");
    let page = send(&h, "GET", "/a/plain-quest", None, None, &[]).await;
    assert!(
        page.body
            .contains(&format!("data-copy=\"nc 127.0.0.1 {port}\"")),
        "the connect command is nc"
    );
    assert!(page.body.contains("Single-user"));
    assert!(
        !page.body.contains("Private connect"),
        "no private form for nc"
    );
    // The "Apps" tab, and the old kind name in links still filters.
    let home = send(&h, "GET", "/", None, None, &[]).await;
    assert!(home.body.contains("data-kind=\"app\">Apps</a>"), "Apps tab");
    // Alone it redirects to the Apps category page (D40); with another filter it renders.
    let old = send(&h, "GET", "/?kind=ssh-app", None, None, &[]).await;
    assert_eq!(old.status, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(old.headers[header::LOCATION], "/apps");
    let old = send(&h, "GET", "/?kind=ssh-app&q=plain", None, None, &[]).await;
    assert!(old.body.contains("data-kind=\"app\" aria-current=\"true\""));
    assert!(old.body.contains("id=\"plain-quest\""));
    let apps = send(&h, "GET", "/apps", None, None, &[]).await;
    assert!(apps.body.contains("id=\"plain-quest\""));
}
