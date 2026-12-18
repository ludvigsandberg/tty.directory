//! Ownership claims (SPEC §9): tokens, the five verification methods, and the ownership
//! rules (verify, transfer protection, completing transfers, endpoint changes).
//!
//! Every check goes through `net_guard` (TXT lookups through the guard's resolver, HTTPS
//! through `Guard::fetch_https_limited`, MSSP and SSH through `connect_tcp`). Checks that
//! connect to the listed endpoint take it in the shared [`Endpoints`] set first, so a claim
//! check never overlaps a probe of the same host:port (§6.1). Nothing remote is ever shown
//! back: the notes say what was found in our own words.
//!
//! Matching is exact and constant-time. A token is `tty-directory-verify=` plus 32
//! URL-safe characters from the OS CSPRNG.

pub mod https;
pub mod ownership;
pub mod ssh;

use std::sync::Arc;
use std::time::Duration;

use crate::domain::host::Host;
use crate::domain::{ClaimMethod, Protocol};
use crate::net_guard::{DynResolver, Guard, TxtAnswer};
use crate::probe::mssp::{self, MetaOutcome, MetaTimeouts};
use crate::scheduler::Endpoints;
use crate::web::auth::ct_eq;

/// The part before the token, in every published form.
pub const PREFIX: &str = "tty-directory-verify=";
/// Token length (§9.1).
pub const TOKEN_LEN: usize = 32;
/// The MSSP variable (§9.2).
pub const MSSP_VAR: &str = "TTY_DIRECTORY_VERIFY";
/// Where the `dns` method looks: `_tty-directory.<host>`.
pub const DNS_LABEL: &str = "_tty-directory";
/// Where the `https` method looks.
pub const WELL_KNOWN_PATH: &str = "/.well-known/tty-directory.txt";

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// 32 URL-safe characters from the OS CSPRNG (6 bits per byte; 256 is a multiple of 64,
/// so every character is equally likely).
pub fn new_token() -> String {
    let mut b = [0u8; TOKEN_LEN];
    getrandom::fill(&mut b).expect("OS randomness");
    b.iter()
        .map(|x| ALPHABET[usize::from(x & 63)] as char)
        .collect()
}

/// The full line operators publish: `tty-directory-verify=<token>`.
pub fn token_line(token: &str) -> String {
    format!("{PREFIX}{token}")
}

/// What a piece of published text holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    /// The exact token line.
    Match,
    /// A verification line, but with another token (another user's, another app's, an old
    /// one, or a typo).
    OtherToken,
    /// No verification line at all.
    Nothing,
}

/// Looks at one candidate value (a TXT record, a line, a comment): the exact line matches;
/// anything else that starts with the prefix is another token.
fn seen_value(value: &str, line: &str) -> Seen {
    let v = value.trim().trim_start_matches('\u{feff}').trim();
    if ct_eq(v, line) {
        Seen::Match
    } else if v.starts_with(PREFIX) {
        Seen::OtherToken
    } else {
        Seen::Nothing
    }
}

/// The best of several sightings: a match beats another token beats nothing.
fn best(seen: impl IntoIterator<Item = Seen>) -> Seen {
    let mut out = Seen::Nothing;
    for s in seen {
        match s {
            Seen::Match => return Seen::Match,
            Seen::OtherToken => out = Seen::OtherToken,
            Seen::Nothing => {}
        }
    }
    out
}

/// Any line of `text` (HTTPS file, SSH banner) that is exactly the token line.
pub fn seen_in_text(text: &str, token: &str) -> Seen {
    let line = token_line(token);
    best(text.lines().map(|l| seen_value(l, &line)))
}

/// TXT records: each record's joined strings must be exactly the token line.
pub fn seen_in_txt(records: &[String], token: &str) -> Seen {
    let line = token_line(token);
    best(records.iter().map(|r| seen_value(r, &line)))
}

/// The MSSP variable may hold the bare token or the full line (your point 5); both exact.
pub fn seen_in_mssp(values: &[String], token: &str) -> Seen {
    let line = token_line(token);
    best(values.iter().map(|v| {
        let v = v.trim();
        if ct_eq(v, token) || ct_eq(v, &line) {
            Seen::Match
        } else if !v.is_empty() {
            Seen::OtherToken
        } else {
            Seen::Nothing
        }
    }))
}

/// The SSH identification line's comment (after the first space) must be exactly the token
/// line: `SSH-2.0-<software> tty-directory-verify=…`.
pub fn seen_in_ident(ident: &str, token: &str) -> Seen {
    let line = token_line(token);
    match ident.trim_end().split_once(' ') {
        Some((_, comment)) => seen_value(comment, &line),
        None => Seen::Nothing,
    }
}

/// The methods that apply to an endpoint (§9.2), in order. `dns` and `https` need a domain
/// name, not an IP address.
pub fn applicable(protocol: Protocol, host: &str) -> Vec<ClaimMethod> {
    let is_name = matches!(crate::domain::host::normalize(host), Ok(Host::Name(_)));
    ClaimMethod::ALL
        .iter()
        .copied()
        .filter(|m| match m {
            ClaimMethod::Dns | ClaimMethod::Https => is_name,
            ClaimMethod::Mssp => matches!(protocol, Protocol::Telnet | Protocol::TelnetTls),
            ClaimMethod::SshBanner | ClaimMethod::SshIdent => protocol == Protocol::Ssh,
        })
        .collect()
}

/// One method's result, in plain words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodResult {
    pub method: ClaimMethod,
    pub found: bool,
    /// What we found, for the claim page. Never contains remote text.
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Report {
    /// In §9.2 order.
    pub results: Vec<MethodResult>,
}

impl Report {
    /// The first method (in §9.2 order) that found the token.
    pub fn matched(&self) -> Option<ClaimMethod> {
        self.results.iter().find(|r| r.found).map(|r| r.method)
    }
}

/// An endpoint to check.
#[derive(Debug, Clone, Copy)]
pub struct Endpoint<'a> {
    pub protocol: Protocol,
    pub host: &'a str,
    pub port: u16,
}

/// Runs claim checks. One per server, shared by the web handlers and the transfer task.
pub struct Checker {
    pub guard: Arc<Guard<DynResolver>>,
    pub endpoints: Arc<Endpoints>,
    /// The `https` method's port: 443 (§9.2). Only tests change it.
    pub https_port: u16,
    /// Time budget for each method (§9.2: 5 s).
    pub timeout: Duration,
    /// How long to wait for the endpoint if a probe is connected right now.
    pub endpoint_wait: Duration,
    pub mssp: MetaTimeouts,
}

impl Checker {
    pub fn new(guard: Arc<Guard<DynResolver>>, endpoints: Arc<Endpoints>) -> Checker {
        Checker {
            guard,
            endpoints,
            https_port: 443,
            timeout: Duration::from_secs(5),
            endpoint_wait: Duration::from_secs(5),
            mssp: MetaTimeouts {
                offer: Duration::from_secs(4),
                data: Duration::from_secs(1),
                // Claim checks never capture (D46); the field is unused here.
                capture: crate::probe::mssp::CAPTURE_WINDOW,
            },
        }
    }

    /// Checks `methods` (restricted to the applicable ones) for `token`, concurrently, and
    /// reports in §9.2 order.
    pub async fn check(&self, ep: Endpoint<'_>, token: &str, methods: &[ClaimMethod]) -> Report {
        let wanted: Vec<ClaimMethod> = applicable(ep.protocol, ep.host)
            .into_iter()
            .filter(|m| methods.contains(m))
            .collect();
        let has = |m: ClaimMethod| wanted.contains(&m);
        let dns = async {
            if has(ClaimMethod::Dns) {
                vec![self.check_dns(ep.host, token).await]
            } else {
                vec![]
            }
        };
        let https = async {
            if has(ClaimMethod::Https) {
                vec![https::check(&self.guard, ep.host, self.https_port, token, self.timeout).await]
            } else {
                vec![]
            }
        };
        let mssp = async {
            if has(ClaimMethod::Mssp) {
                vec![self.check_mssp(ep, token).await]
            } else {
                vec![]
            }
        };
        let ssh = async {
            let (banner, ident) = (has(ClaimMethod::SshBanner), has(ClaimMethod::SshIdent));
            if banner || ident {
                self.check_ssh(ep, token, banner, ident).await
            } else {
                vec![]
            }
        };
        let (a, b, c, d) = tokio::join!(dns, https, mssp, ssh);
        let mut results: Vec<MethodResult> = [a, b, c, d].into_iter().flatten().collect();
        results.sort_by_key(|r| ClaimMethod::ALL.iter().position(|m| *m == r.method));
        Report { results }
    }

    async fn check_dns(&self, host: &str, token: &str) -> MethodResult {
        let name = format!("{DNS_LABEL}.{host}");
        let r = |found: bool, note: String| MethodResult {
            method: ClaimMethod::Dns,
            found,
            note,
        };
        match self.guard.txt(&name).await {
            TxtAnswer::Records(recs) if recs.is_empty() => {
                r(false, format!("There's no TXT record at {name}."))
            }
            TxtAnswer::Records(recs) => match seen_in_txt(&recs, token) {
                Seen::Match => r(true, format!("Found the TXT record at {name}.")),
                Seen::OtherToken => r(
                    false,
                    format!("There's a TXT record at {name}, but it holds a different token."),
                ),
                Seen::Nothing => r(
                    false,
                    format!(
                        "There are TXT records at {name}, but none of them is the verification line."
                    ),
                ),
            },
            TxtAnswer::None => r(false, format!("There's no TXT record at {name}.")),
            TxtAnswer::Failed(why) => r(false, format!("Couldn't look up {name}: {why}.")),
        }
    }

    async fn check_mssp(&self, ep: Endpoint<'_>, token: &str) -> MethodResult {
        let r = |found: bool, note: String| MethodResult {
            method: ClaimMethod::Mssp,
            found,
            note,
        };
        let Some(_permit) = self
            .endpoints
            .take(ep.host, i64::from(ep.port), self.endpoint_wait)
            .await
        else {
            return r(false, busy_note());
        };
        match mssp::probe(&self.guard, ep.protocol, ep.host, ep.port, self.mssp).await {
            MetaOutcome::Mssp(m) => match m.raw.get(MSSP_VAR) {
                None => r(
                    false,
                    format!("MSSP works, but the server doesn't send {MSSP_VAR}."),
                ),
                Some(values) => match seen_in_mssp(values, token) {
                    Seen::Match => r(true, format!("Found {MSSP_VAR} in the server's MSSP data.")),
                    _ => r(
                        false,
                        format!("The server sends {MSSP_VAR}, but with a different value."),
                    ),
                },
            },
            MetaOutcome::NoMssp => r(
                false,
                "The server didn't offer MSSP within 4 seconds.".to_string(),
            ),
            MetaOutcome::Failed(kind, _) => r(
                false,
                format!("Couldn't connect to the server ({}).", failure_words(kind)),
            ),
        }
    }

    async fn check_ssh(
        &self,
        ep: Endpoint<'_>,
        token: &str,
        want_banner: bool,
        want_ident: bool,
    ) -> Vec<MethodResult> {
        let r = |method: ClaimMethod, found: bool, note: String| MethodResult {
            method,
            found,
            note,
        };
        let both = |note: String| {
            let mut v = Vec::new();
            if want_banner {
                v.push(r(ClaimMethod::SshBanner, false, note.clone()));
            }
            if want_ident {
                v.push(r(ClaimMethod::SshIdent, false, note));
            }
            v
        };
        let Some(_permit) = self
            .endpoints
            .take(ep.host, i64::from(ep.port), self.endpoint_wait)
            .await
        else {
            return both(busy_note());
        };
        let seen = ssh::read(&self.guard, ep.host, ep.port, self.timeout, want_banner).await;
        let ident = match seen {
            Err(note) => return both(note),
            Ok(s) => s,
        };
        let mut out = Vec::new();
        if want_banner {
            out.push(match &ident.banner {
                Ok(Some(text)) => match seen_in_text(text, token) {
                    Seen::Match => r(
                        ClaimMethod::SshBanner,
                        true,
                        "Found the token in the pre-login banner.".into(),
                    ),
                    Seen::OtherToken => r(
                        ClaimMethod::SshBanner,
                        false,
                        "The pre-login banner has a verification line, but with a different token."
                            .into(),
                    ),
                    Seen::Nothing => r(
                        ClaimMethod::SshBanner,
                        false,
                        "The pre-login banner doesn't contain the verification line.".into(),
                    ),
                },
                Ok(None) => r(
                    ClaimMethod::SshBanner,
                    false,
                    "The server sent no pre-login banner.".into(),
                ),
                Err(note) => r(ClaimMethod::SshBanner, false, note.clone()),
            });
        }
        if want_ident {
            out.push(match seen_in_ident(&ident.ident, token) {
                Seen::Match => r(
                    ClaimMethod::SshIdent,
                    true,
                    "Found the token in the identification line.".into(),
                ),
                Seen::OtherToken => r(
                    ClaimMethod::SshIdent,
                    false,
                    "The identification line has a verification comment, but with a different token."
                        .into(),
                ),
                Seen::Nothing if ident.ident.trim_end().contains(' ') => r(
                    ClaimMethod::SshIdent,
                    false,
                    "The identification line has a comment, but it isn't the verification line."
                        .into(),
                ),
                Seen::Nothing => r(
                    ClaimMethod::SshIdent,
                    false,
                    "The identification line has no comment.".into(),
                ),
            });
        }
        out
    }
}

fn busy_note() -> String {
    "Couldn't check right now: tty.directory is already connected to this server. Try again in a minute.".into()
}

/// Plain words for a connection failure.
pub fn failure_words(kind: crate::domain::ErrorKind) -> &'static str {
    use crate::domain::ErrorKind as K;
    match kind {
        K::Timeout => "the connection timed out",
        K::Refused => "the connection was refused",
        K::Dns => "the name couldn't be looked up",
        K::Unreachable => "the host is unreachable",
        K::Tls => "the TLS handshake failed",
        K::BadBanner => "it didn't answer as expected",
        K::BlockedAddress => "the address isn't allowed",
        K::Other => "the connection failed",
    }
}

#[cfg(test)]
mod ownership_tests;
#[cfg(test)]
pub(crate) mod tests;
