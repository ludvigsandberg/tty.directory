//! The `https` claim method (SPEC §9.2): `https://<host>/.well-known/tty-directory.txt`
//! contains the token line. Port 443 only, through `net_guard`, 5 s in total, 16 KB at
//! most, and no redirects except same-host HTTPS ones (at most 2). Strict certificate
//! validation: an operator who controls the host can serve a valid certificate.

use std::time::Duration;

use tokio::time::Instant;

use super::{MethodResult, Seen, WELL_KNOWN_PATH, failure_words, seen_in_text};
use crate::domain::ClaimMethod;
use crate::net_guard::{DynResolver, FetchError, FetchLimits, Guard, HttpsRequest};

/// Largest file we read (§9.2).
pub const MAX_BODY: usize = 16 * 1024;
/// Same-host redirects followed at most (§9.2).
pub const MAX_REDIRECTS: usize = 2;

fn file_url(host: &str, port: u16) -> String {
    let h = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    if port == 443 {
        format!("https://{h}{WELL_KNOWN_PATH}")
    } else {
        format!("https://{h}:{port}{WELL_KNOWN_PATH}")
    }
}

fn fetch_words(e: &FetchError) -> String {
    match e {
        FetchError::BadUrl => "the address isn't valid".into(),
        FetchError::Guard(g) => {
            let s = g.to_string();
            s.trim_end_matches('.').to_string()
        }
        FetchError::Connect(c) if c.kind == crate::domain::ErrorKind::Tls => {
            "the certificate isn't valid for this name, or the TLS handshake failed".into()
        }
        FetchError::Connect(c) => failure_words(c.kind).into(),
        FetchError::Http(_) => "the answer wasn't valid HTTP".into(),
        FetchError::TooLarge => format!("the file is larger than {} KB", MAX_BODY / 1024),
        FetchError::Timeout => "it took longer than 5 seconds".into(),
    }
}

/// Fetches the file (following same-host HTTPS redirects) and looks for the token line.
pub async fn check(
    guard: &Guard<DynResolver>,
    host: &str,
    port: u16,
    token: &str,
    budget: Duration,
) -> MethodResult {
    let shown = file_url(host, 443);
    let r = |found: bool, note: String| MethodResult {
        method: ClaimMethod::Https,
        found,
        note,
    };
    let deadline = Instant::now() + budget;
    let Ok(mut url) = url::Url::parse(&file_url(host, port)) else {
        return r(
            false,
            format!("Couldn't fetch {shown}: the address isn't valid."),
        );
    };
    for hop in 0..=MAX_REDIRECTS {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return r(
                false,
                format!("Couldn't fetch {shown}: it took longer than 5 seconds."),
            );
        }
        let resp = guard
            .fetch_https_limited(
                HttpsRequest {
                    method: "GET",
                    url: url.as_str(),
                    headers: &[("Accept", "text/plain")],
                    body: None,
                },
                FetchLimits {
                    timeout: left,
                    max_body: MAX_BODY,
                },
            )
            .await;
        let resp = match resp {
            Ok(x) => x,
            Err(e) => {
                return r(
                    false,
                    format!("Couldn't fetch {shown}: {}.", fetch_words(&e)),
                );
            }
        };
        match resp.status {
            200 => {
                let text = String::from_utf8_lossy(&resp.body);
                return match seen_in_text(&text, token) {
                    Seen::Match => r(true, format!("Found the token at {shown}.")),
                    Seen::OtherToken => r(
                        false,
                        format!("{shown} has a verification line, but with a different token."),
                    ),
                    Seen::Nothing => r(
                        false,
                        format!("{shown} is there, but doesn't contain the verification line."),
                    ),
                };
            }
            301 | 302 | 303 | 307 | 308 => {
                if hop == MAX_REDIRECTS {
                    return r(
                        false,
                        format!(
                            "{shown} redirects more than {MAX_REDIRECTS} times; at most {MAX_REDIRECTS} same-site redirects are followed."
                        ),
                    );
                }
                let next = resp.location.as_deref().and_then(|l| url.join(l).ok());
                match next {
                    Some(n)
                        if n.scheme() == "https"
                            && n.host_str() == url.host_str()
                            && n.port_or_known_default() == url.port_or_known_default() =>
                    {
                        url = n;
                    }
                    _ => {
                        return r(
                            false,
                            format!(
                                "{shown} redirects to another site or to plain HTTP. Only same-site HTTPS redirects are followed."
                            ),
                        );
                    }
                }
            }
            s => return r(false, format!("{shown} answered with HTTP {s}.")),
        }
    }
    r(false, format!("Couldn't fetch {shown}."))
}
