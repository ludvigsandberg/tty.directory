//! Login with GitHub, server-side sessions and CSRF (M7; SPEC §14.2, D33).
//!
//! * Session cookie `ttyd_session`: a random 256-bit token (hex). The DB stores only its
//!   SHA-256, so a copy of the DB can't be used to log in. `HttpOnly`, `SameSite=Lax`,
//!   `Secure` in prod, 30 days. A new session is created on every login.
//! * OAuth `state`: random, kept in a 10-minute `ttyd_oauth` cookie with the return path,
//!   compared in constant time on the callback.
//! * CSRF: every POST carries the session's token (`_csrf`), and a present `Origin` must be
//!   ours. A missing `Origin` is accepted only together with a valid token.

use axum::extract::{FromRequestParts, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::AppState;
use super::pages;
use super::rate_limit::{Action, client_ip, retry_text};
use crate::config::Env;
use crate::db::users::{self, SessionUser};
use crate::domain::now;

pub const SESSION_COOKIE: &str = "ttyd_session";
pub const OAUTH_COOKIE: &str = "ttyd_oauth";
pub const SESSION_SECS: i64 = 30 * 86400;
pub const OAUTH_SECS: i64 = 600;
/// The hidden form field carrying the CSRF token.
pub const CSRF_FIELD: &str = "_csrf";

/// 32 random bytes as 64 lowercase hex characters.
pub fn random_hex() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("OS randomness");
    hex(&b)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn sha256_hex(s: &str) -> String {
    hex(&Sha256::digest(s.as_bytes()))
}

/// Constant-time equality for tokens.
pub fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn is_token(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn get_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
}

/// A `Set-Cookie` value. `max_age = 0` deletes the cookie.
pub fn cookie(name: &str, value: &str, max_age: i64, env: Env) -> HeaderValue {
    let secure = if env == Env::Prod { "; Secure" } else { "" };
    HeaderValue::from_str(&format!(
        "{name}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}"
    ))
    .expect("cookie values are ASCII")
}

/// The logged-in user, if any. Never fails: a bad or unknown cookie is just "logged out".
pub struct Viewer(pub Option<SessionUser>);

impl FromRequestParts<AppState> for Viewer {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let Some(token) = get_cookie(&parts.headers, SESSION_COOKIE).filter(|t| is_token(t)) else {
            return Ok(Viewer(None));
        };
        match users::session_user(&state.pool, &sha256_hex(&token), now()).await {
            Ok(u) => Ok(Viewer(u)),
            Err(e) => {
                tracing::error!(error = %e, "loading session");
                Ok(Viewer(None))
            }
        }
    }
}

/// The client IP (D19), as an extractor.
pub struct ClientIp(pub std::net::IpAddr);

impl FromRequestParts<AppState> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        Ok(ClientIp(client_ip(
            &parts.extensions,
            &parts.headers,
            &state.config.trusted_proxies,
        )))
    }
}

/// Why a POST was refused by the CSRF checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CsrfError {
    ForeignOrigin,
    BadToken,
}

/// §14.2: a present `Origin` must be ours; the token must match the session's.
pub fn check_csrf(
    headers: &HeaderMap,
    base_url: &str,
    user: &SessionUser,
    token: &str,
) -> Result<(), CsrfError> {
    if let Some(origin) = headers.get(header::ORIGIN) {
        let ours = url::Url::parse(base_url)
            .map(|u| u.origin().ascii_serialization())
            .unwrap_or_default();
        if origin.to_str().ok() != Some(ours.as_str()) {
            return Err(CsrfError::ForeignOrigin);
        }
    }
    if ct_eq(token, &user.csrf) && is_token(token) {
        Ok(())
    } else {
        Err(CsrfError::BadToken)
    }
}

/// The 403 page for a refused POST.
pub fn csrf_refused(state: &AppState, viewer: Option<&SessionUser>) -> Response {
    pages::account::message(
        state.site_for(viewer),
        StatusCode::FORBIDDEN,
        "That didn't work",
        "The form was out of date or came from another site. Go back, reload the page and try again.",
    )
}

/// Only paths on this site: `/…`, never `//host` or anything with a scheme or backslash.
pub fn safe_return_to(raw: Option<&str>) -> String {
    match raw {
        Some(p)
            if p.starts_with('/')
                && !p.starts_with("//")
                && !p.contains('\\')
                && p.len() <= 512
                && p.chars().all(|c| !c.is_control()) =>
        {
            p.to_string()
        }
        _ => "/".to_string(),
    }
}

pub fn redirect_uri(state: &AppState) -> String {
    format!("{}/auth/github/callback", state.config.base_url)
}

#[derive(Deserialize)]
pub struct LoginQuery {
    return_to: Option<String>,
}

/// `GET /login`: start the GitHub login.
pub async fn login(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Viewer(viewer): Viewer,
    Query(q): Query<LoginQuery>,
) -> Response {
    let return_to = safe_return_to(q.return_to.as_deref());
    if viewer.is_some() {
        return redirect(&return_to);
    }
    let Some(github) = state.github.clone() else {
        return pages::account::message(
            state.site_for(None),
            StatusCode::SERVICE_UNAVAILABLE,
            "Login isn't available",
            "This server has no GitHub login configured (TTYD_GITHUB_CLIENT_ID and TTYD_GITHUB_CLIENT_SECRET).",
        );
    };
    if let Err(r) = state.limiter.check(Action::Login, ip, state.rate_now()) {
        return too_many(&state, None, r.0);
    }
    let st = random_hex();
    let value = format!(
        "{st}.{}",
        url::form_urlencoded::byte_serialize(return_to.as_bytes()).collect::<String>()
    );
    let mut resp = redirect(&github.authorize_url(&st, &redirect_uri(&state)));
    resp.headers_mut().append(
        header::SET_COOKIE,
        cookie(OAUTH_COOKIE, &value, OAUTH_SECS, state.config.env),
    );
    resp
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

/// `GET /auth/github/callback`.
pub async fn callback(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<CallbackQuery>,
) -> Response {
    let site = state.site_for(None);
    let clear_oauth = cookie(OAUTH_COOKIE, "", 0, state.config.env);
    let fail = |status: StatusCode, title: &str, text: &str| {
        let mut r = pages::account::message(site, status, title, text);
        r.headers_mut()
            .append(header::SET_COOKIE, clear_oauth.clone());
        r
    };
    let Some(github) = state.github.clone() else {
        return fail(
            StatusCode::SERVICE_UNAVAILABLE,
            "Login isn't available",
            "This server has no GitHub login configured.",
        );
    };
    // The state cookie: "<state>.<return_to, url-encoded>".
    let Some((expected, return_to)) = get_cookie(&headers, OAUTH_COOKIE).and_then(|v| {
        let (s, r) = v.split_once('.')?;
        let r: String = url::form_urlencoded::parse(format!("r={r}").as_bytes())
            .next()
            .map(|(_, v)| v.into_owned())?;
        Some((s.to_string(), safe_return_to(Some(&r))))
    }) else {
        return fail(
            StatusCode::BAD_REQUEST,
            "Login expired",
            "The login took more than 10 minutes, or started in another browser. Try logging in again.",
        );
    };
    let got = q.state.unwrap_or_default();
    if !(is_token(&expected) && ct_eq(&got, &expected)) {
        return fail(
            StatusCode::BAD_REQUEST,
            "Login didn't match",
            "This login response doesn't belong to the login you started. Try logging in again.",
        );
    }
    if q.error.is_some() {
        return fail(
            StatusCode::OK,
            "Login cancelled",
            "You didn't authorize tty.directory on GitHub, so you're not logged in.",
        );
    }
    let Some(code) = q.code.filter(|c| !c.is_empty() && c.len() <= 256) else {
        return fail(
            StatusCode::BAD_REQUEST,
            "Login failed",
            "GitHub didn't send a login code. Try again.",
        );
    };
    let gh = match github.login(&code, &redirect_uri(&state)).await {
        Ok(u) => u,
        Err(e) => {
            // Never logs the code or a token: GitHubError carries neither.
            tracing::warn!(error = %e, "github login failed");
            return fail(
                StatusCode::BAD_GATEWAY,
                "Login failed",
                "GitHub didn't confirm the login. Try again in a moment.",
            );
        }
    };
    let t = now();
    let is_admin = state.config.admin_github_ids.contains(&gh.id);
    let user_id =
        match users::upsert_on_login(&state.pool, gh.id, &gh.login, gh.created_at, is_admin, t)
            .await
        {
            Ok(id) => id,
            Err(e) => return super::server_error("saving user on login", e.into()),
        };
    // Rotate: any session this browser had is ended; a fresh one starts.
    if let Some(old) = get_cookie(&headers, SESSION_COOKIE).filter(|v| is_token(v)) {
        let _ = users::delete_session(&state.pool, &sha256_hex(&old)).await;
    }
    let token = random_hex();
    if let Err(e) = users::create_session(
        &state.pool,
        user_id,
        &sha256_hex(&token),
        &random_hex(),
        t,
        t + SESSION_SECS,
    )
    .await
    {
        return super::server_error("creating session", e.into());
    }
    tracing::info!(user_id, "login");
    let mut resp = redirect(&return_to);
    let h = resp.headers_mut();
    h.append(
        header::SET_COOKIE,
        cookie(SESSION_COOKIE, &token, SESSION_SECS, state.config.env),
    );
    h.append(header::SET_COOKIE, clear_oauth);
    resp
}

#[derive(Deserialize)]
pub struct CsrfForm {
    #[serde(rename = "_csrf", default)]
    pub csrf: String,
}

/// `POST /logout`.
pub async fn logout(
    State(state): State<AppState>,
    Viewer(viewer): Viewer,
    headers: HeaderMap,
    axum::Form(form): axum::Form<CsrfForm>,
) -> Response {
    let Some(user) = viewer else {
        return redirect("/");
    };
    if check_csrf(&headers, &state.config.base_url, &user, &form.csrf).is_err() {
        return csrf_refused(&state, Some(&user));
    }
    if let Err(e) = users::delete_session(&state.pool, &user.id_hash).await {
        return super::server_error("ending session", e.into());
    }
    let mut resp = redirect("/");
    resp.headers_mut().append(
        header::SET_COOKIE,
        cookie(SESSION_COOKIE, "", 0, state.config.env),
    );
    resp
}

/// 303 See Other (after a POST, the browser GETs the target).
pub fn redirect(to: &str) -> Response {
    (
        StatusCode::SEE_OTHER,
        [
            (header::LOCATION, to.to_string()),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
    )
        .into_response()
}

/// The 429 page (§14.3), with `Retry-After`.
pub fn too_many(state: &AppState, viewer: Option<&SessionUser>, retry_secs: u64) -> Response {
    let mut r = pages::account::message(
        state.site_for(viewer),
        StatusCode::TOO_MANY_REQUESTS,
        "Slow down a little",
        &format!(
            "There have been too many attempts from your network. Try again in {}.",
            retry_text(retry_secs)
        ),
    );
    if let Ok(v) = HeaderValue::from_str(&retry_secs.to_string()) {
        r.headers_mut().insert(header::RETRY_AFTER, v);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user() -> SessionUser {
        SessionUser {
            user_id: 1,
            github_id: 9,
            login: "x".into(),
            is_admin: false,
            is_banned: false,
            github_created_at: 0,
            csrf: "a".repeat(64),
            id_hash: "b".repeat(64),
        }
    }

    #[test]
    fn csrf_rules() {
        let base = "https://tty.directory";
        let ok_token = "a".repeat(64);
        let mut h = HeaderMap::new();
        assert_eq!(
            check_csrf(&h, base, &user(), &ok_token),
            Ok(()),
            "no Origin + valid token"
        );
        assert_eq!(
            check_csrf(&h, base, &user(), "nope"),
            Err(CsrfError::BadToken)
        );
        assert_eq!(
            check_csrf(&h, base, &user(), &"c".repeat(64)),
            Err(CsrfError::BadToken)
        );
        h.insert(header::ORIGIN, "https://tty.directory".parse().unwrap());
        assert_eq!(check_csrf(&h, base, &user(), &ok_token), Ok(()));
        h.insert(header::ORIGIN, "https://evil.example".parse().unwrap());
        assert_eq!(
            check_csrf(&h, base, &user(), &ok_token),
            Err(CsrfError::ForeignOrigin)
        );
        h.insert(header::ORIGIN, "null".parse().unwrap());
        assert_eq!(
            check_csrf(&h, base, &user(), &ok_token),
            Err(CsrfError::ForeignOrigin)
        );
        h.insert(header::ORIGIN, "http://localhost:8080".parse().unwrap());
        assert_eq!(
            check_csrf(&h, "http://localhost:8080", &user(), &ok_token),
            Ok(())
        );
    }

    #[test]
    fn return_paths_stay_on_site() {
        assert_eq!(safe_return_to(Some("/a/aardwolf?x=1")), "/a/aardwolf?x=1");
        for bad in [
            "//evil.example",
            "https://evil.example",
            "/\\evil",
            "evil",
            "/a\nb",
        ] {
            assert_eq!(safe_return_to(Some(bad)), "/", "{bad:?}");
        }
        assert_eq!(safe_return_to(None), "/");
    }

    #[test]
    fn cookies() {
        let mut h = HeaderMap::new();
        h.insert(
            header::COOKIE,
            "a=1; ttyd_session=abc; b=2".parse().unwrap(),
        );
        assert_eq!(get_cookie(&h, SESSION_COOKIE).as_deref(), Some("abc"));
        assert_eq!(get_cookie(&h, "nope"), None);
        let c = cookie(SESSION_COOKIE, "t", 60, Env::Prod);
        assert_eq!(
            c,
            "ttyd_session=t; Path=/; HttpOnly; SameSite=Lax; Max-Age=60; Secure"
        );
        assert!(
            !cookie(SESSION_COOKIE, "t", 60, Env::Dev)
                .to_str()
                .unwrap()
                .contains("Secure")
        );
    }

    #[test]
    fn tokens() {
        let t = random_hex();
        assert!(is_token(&t) && t != random_hex());
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(ct_eq("abc", "abc") && !ct_eq("abc", "abd") && !ct_eq("abc", "ab"));
    }
}
