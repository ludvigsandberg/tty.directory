//! GitHub OAuth (M7; SPEC §14.2, D33). No scopes: we only read the public profile's id,
//! login and account creation date. The access token is used for one request and dropped:
//! never stored, never logged. All traffic goes through `net_guard` (`Guard::fetch_https`).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde::Deserialize;

use crate::config::Secret;
use crate::net_guard::{DynResolver, Guard, HttpsRequest};

pub const AUTHORIZE_URL: &str = "https://github.com/login/oauth/authorize";
pub const TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
pub const USER_URL: &str = "https://api.github.com/user";

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What we keep from a GitHub profile (§15: id, login, account creation date).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubUser {
    pub id: i64,
    pub login: String,
    /// Unix seconds.
    pub created_at: i64,
}

/// Why a login couldn't be completed. Details go to the log; users see a plain message.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct GitHubError(pub String);

/// The OAuth provider. The real one talks to GitHub; tests use a fake.
pub trait GitHub: Send + Sync {
    /// Where to send the browser to start a login.
    fn authorize_url(&self, state: &str, redirect_uri: &str) -> String;
    /// Exchanges the callback `code` and reads the profile.
    fn login<'a>(
        &'a self,
        code: &'a str,
        redirect_uri: &'a str,
    ) -> BoxFut<'a, Result<GitHubUser, GitHubError>>;
}

pub struct GitHubHttp {
    guard: Arc<Guard<DynResolver>>,
    client_id: String,
    client_secret: Secret<String>,
}

impl GitHubHttp {
    pub fn new(
        guard: Arc<Guard<DynResolver>>,
        client_id: String,
        client_secret: Secret<String>,
    ) -> GitHubHttp {
        GitHubHttp {
            guard,
            client_id,
            client_secret,
        }
    }

    async fn exchange(&self, code: &str, redirect_uri: &str) -> Result<String, GitHubError> {
        #[derive(Deserialize)]
        struct Token {
            access_token: Option<String>,
            error: Option<String>,
        }
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("client_id", &self.client_id)
            .append_pair("client_secret", &self.client_secret.0)
            .append_pair("code", code)
            .append_pair("redirect_uri", redirect_uri)
            .finish();
        let resp = self
            .guard
            .fetch_https(HttpsRequest {
                method: "POST",
                url: TOKEN_URL,
                headers: &[
                    ("Accept", "application/json"),
                    ("Content-Type", "application/x-www-form-urlencoded"),
                ],
                body: Some(body.into_bytes()),
            })
            .await
            .map_err(|e| GitHubError(format!("token request: {e}")))?;
        if resp.status != 200 {
            return Err(GitHubError(format!("token request: HTTP {}", resp.status)));
        }
        let t: Token = serde_json::from_slice(&resp.body)
            .map_err(|_| GitHubError("token response wasn't JSON".into()))?;
        match (t.access_token, t.error) {
            (Some(tok), _) if !tok.is_empty() => Ok(tok),
            (_, Some(err)) => Err(GitHubError(format!(
                "token request refused: {}",
                crate::sanitize::clean_line(&err)
            ))),
            _ => Err(GitHubError("token response had no token".into())),
        }
    }

    async fn user(&self, token: &str) -> Result<GitHubUser, GitHubError> {
        let auth = format!("Bearer {token}");
        let resp = self
            .guard
            .fetch_https(HttpsRequest {
                method: "GET",
                url: USER_URL,
                headers: &[
                    ("Accept", "application/vnd.github+json"),
                    ("X-GitHub-Api-Version", "2022-11-28"),
                    ("Authorization", &auth),
                ],
                body: None,
            })
            .await
            .map_err(|e| GitHubError(format!("user request: {e}")))?;
        if resp.status != 200 {
            return Err(GitHubError(format!("user request: HTTP {}", resp.status)));
        }
        parse_user(&resp.body)
    }
}

impl GitHub for GitHubHttp {
    fn authorize_url(&self, state: &str, redirect_uri: &str) -> String {
        let q = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("client_id", &self.client_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("state", state)
            .append_pair("allow_signup", "true")
            .finish();
        format!("{AUTHORIZE_URL}?{q}")
    }

    fn login<'a>(
        &'a self,
        code: &'a str,
        redirect_uri: &'a str,
    ) -> BoxFut<'a, Result<GitHubUser, GitHubError>> {
        Box::pin(async move {
            let token = self.exchange(code, redirect_uri).await?;
            self.user(&token).await
            // `token` is dropped here: never stored or logged.
        })
    }
}

/// A GitHub login is 1–39 characters of letters, digits and single hyphens. Anything else
/// is refused rather than stored (it's shown on pages as `@login`).
pub fn valid_login(s: &str) -> bool {
    (1..=39).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !s.starts_with('-')
}

/// Parses `/user` (id, login, created_at). Untrusted: the login is sanitized and checked.
pub fn parse_user(body: &[u8]) -> Result<GitHubUser, GitHubError> {
    #[derive(Deserialize)]
    struct User {
        id: i64,
        login: String,
        created_at: String,
    }
    let u: User = serde_json::from_slice(body)
        .map_err(|_| GitHubError("user response wasn't the expected JSON".into()))?;
    let login = crate::sanitize::clean_line(&u.login);
    if !valid_login(&login) || u.id <= 0 {
        return Err(GitHubError(
            "user response had an unexpected id or login".into(),
        ));
    }
    let created_at = crate::domain::text::parse_rfc3339_utc(&u.created_at)
        .ok_or_else(|| GitHubError("user response had an unreadable created_at".into()))?;
    Ok(GitHubUser {
        id: u.id,
        login,
        created_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_user_response() {
        let u = parse_user(
            br#"{"login":"octocat","id":583231,"avatar_url":"x","created_at":"2011-01-25T18:44:36Z","name":"The Octocat"}"#,
        )
        .unwrap();
        assert_eq!(
            u,
            GitHubUser {
                id: 583231,
                login: "octocat".into(),
                created_at: 1_295_981_076
            }
        );
        for bad in [
            br#"{"login":"<script>","id":1,"created_at":"2011-01-25T18:44:36Z"}"#.as_slice(),
            br#"{"login":"ok","id":0,"created_at":"2011-01-25T18:44:36Z"}"#,
            br#"{"login":"ok","id":1,"created_at":"yesterday"}"#,
            br#"not json"#,
        ] {
            assert!(parse_user(bad).is_err(), "{}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn logins() {
        assert!(valid_login("octocat") && valid_login("a-b-1"));
        assert!(
            !valid_login("")
                && !valid_login("-x")
                && !valid_login("a b")
                && !valid_login(&"x".repeat(40))
        );
    }
}
