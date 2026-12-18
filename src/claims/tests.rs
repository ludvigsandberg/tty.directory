//! Claim tests (SPEC §20 "Claims"): matching rules, and every method against local fake
//! servers or a mocked resolver. Each method passes with the right token and fails with a
//! near-miss, another user's or another app's token. Expired claims and transfer protection
//! are tested in `ownership_tests`.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;
use crate::net_guard::{Resolve, TxtAnswer};
use crate::probe::liveness::tests::server;
use crate::probe::telnet_proto::{DO, IAC, SB, SE, WILL};

pub(crate) const T1: &str = "AAAAbbbbCCCCddddEEEEffffGGGGhhhh";
/// Another valid token (another user's or another app's).
pub(crate) const T2: &str = "ZZZZyyyyXXXXwwwwVVVVuuuuTTTTssss";
/// T1 with its last character changed.
pub(crate) const NEAR: &str = "AAAAbbbbCCCCddddEEEEffffGGGGhhhH";

// ---- Matching ------------------------------------------------------------------------------

#[test]
fn tokens_are_32_url_safe_characters_and_unique() {
    let a = new_token();
    let b = new_token();
    assert_eq!(a.len(), TOKEN_LEN);
    assert!(
        a.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    );
    assert_ne!(a, b);
    assert_eq!(token_line(&a), format!("tty-directory-verify={a}"));
}

#[test]
fn text_matching_is_exact_per_line() {
    let line = token_line(T1);
    assert_eq!(seen_in_text(&line, T1), Seen::Match);
    assert_eq!(
        seen_in_text(&format!("hello\r\n  {line}  \r\nbye"), T1),
        Seen::Match
    );
    assert_eq!(seen_in_text(&format!("\u{feff}{line}\n"), T1), Seen::Match);
    assert_eq!(seen_in_text(&token_line(NEAR), T1), Seen::OtherToken);
    assert_eq!(seen_in_text(&token_line(T2), T1), Seen::OtherToken);
    // Not a line of its own: no match (the line must be exactly the token line).
    assert_eq!(seen_in_text(&format!("x {line}"), T1), Seen::Nothing);
    assert_eq!(seen_in_text(&format!("{line}x"), T1), Seen::OtherToken);
    assert_eq!(seen_in_text("", T1), Seen::Nothing);
    // A token alone (without the prefix) isn't the line.
    assert_eq!(seen_in_text(T1, T1), Seen::Nothing);
}

#[test]
fn txt_records_must_equal_the_line() {
    let line = token_line(T1);
    assert_eq!(
        seen_in_txt(&["v=spf1 -all".into(), line.clone()], T1),
        Seen::Match
    );
    assert_eq!(seen_in_txt(&[token_line(T2)], T1), Seen::OtherToken);
    assert_eq!(seen_in_txt(&["v=spf1 -all".into()], T1), Seen::Nothing);
}

#[test]
fn mssp_accepts_the_bare_token_or_the_full_line() {
    assert_eq!(seen_in_mssp(&[T1.into()], T1), Seen::Match);
    assert_eq!(seen_in_mssp(&[token_line(T1)], T1), Seen::Match);
    assert_eq!(seen_in_mssp(&[format!(" {T1} ")], T1), Seen::Match);
    assert_eq!(seen_in_mssp(&[NEAR.into()], T1), Seen::OtherToken);
    assert_eq!(seen_in_mssp(&[token_line(T2)], T1), Seen::OtherToken);
    assert_eq!(seen_in_mssp(&[format!("{T1}x")], T1), Seen::OtherToken);
}

#[test]
fn ident_comment_must_be_the_line() {
    let line = token_line(T1);
    assert_eq!(
        seen_in_ident(&format!("SSH-2.0-OpenSSH_9.6 {line}"), T1),
        Seen::Match
    );
    assert_eq!(
        seen_in_ident(&format!("SSH-2.0-OpenSSH_9.6 {}", token_line(NEAR)), T1),
        Seen::OtherToken
    );
    assert_eq!(seen_in_ident("SSH-2.0-OpenSSH_9.6", T1), Seen::Nothing);
    assert_eq!(
        seen_in_ident("SSH-2.0-OpenSSH_9.6 Ubuntu-3ubuntu13", T1),
        Seen::Nothing
    );
}

#[test]
fn methods_per_endpoint() {
    use ClaimMethod::*;
    assert_eq!(
        applicable(Protocol::Ssh, "example.com"),
        [Dns, Https, SshBanner, SshIdent]
    );
    assert_eq!(
        applicable(Protocol::Telnet, "mud.example"),
        [Dns, Https, Mssp]
    );
    assert_eq!(
        applicable(Protocol::TelnetTls, "mud.example"),
        [Dns, Https, Mssp]
    );
    // IP literals: no DNS name to publish under.
    assert_eq!(
        applicable(Protocol::Ssh, "93.184.215.14"),
        [SshBanner, SshIdent]
    );
    assert_eq!(applicable(Protocol::Telnet, "2001:db8::1"), [Mssp]);
    // Raw TCP (D38): only the operator-controlled web and DNS methods; nothing in-band.
    assert_eq!(applicable(Protocol::Tcp, "games.example"), [Dns, Https]);
    assert!(applicable(Protocol::Tcp, "93.184.215.14").is_empty());
}

// ---- Test plumbing -------------------------------------------------------------------------

/// A resolver with fixed A records and changeable TXT records.
#[derive(Clone, Default)]
pub(crate) struct Dns {
    pub a: Arc<HashMap<String, Vec<IpAddr>>>,
    pub txt: Arc<Mutex<HashMap<String, Vec<String>>>>,
}

impl Dns {
    pub(crate) fn with_hosts(hosts: &[&str]) -> Dns {
        Dns {
            a: Arc::new(
                hosts
                    .iter()
                    .map(|h| (h.to_string(), vec!["127.0.0.1".parse().unwrap()]))
                    .collect(),
            ),
            txt: Default::default(),
        }
    }

    pub(crate) fn set_txt(&self, name: &str, records: &[String]) {
        self.txt
            .lock()
            .unwrap()
            .insert(name.to_string(), records.to_vec());
    }

    pub(crate) fn clear_txt(&self, name: &str) {
        self.txt.lock().unwrap().remove(name);
    }
}

impl Resolve for Dns {
    async fn lookup(&self, host: &str) -> Result<Vec<IpAddr>, String> {
        self.a
            .get(host)
            .cloned()
            .ok_or_else(|| "the name doesn't exist".to_string())
    }

    async fn txt(&self, name: &str) -> TxtAnswer {
        match self.txt.lock().unwrap().get(name) {
            Some(r) => TxtAnswer::Records(r.clone()),
            None => TxtAnswer::None,
        }
    }
}

pub(crate) fn checker(dns: &Dns, roots: Option<rustls::RootCertStore>) -> Checker {
    let mut g = Guard::new(DynResolver::new(dns.clone()), vec![]).allow_loopback_for_tests();
    if let Some(r) = roots {
        g = g.with_test_roots(r);
    }
    let mut c = Checker::new(Arc::new(g), Arc::new(Endpoints::default()));
    c.timeout = Duration::from_secs(3);
    c.endpoint_wait = Duration::from_millis(300);
    c.mssp = MetaTimeouts {
        offer: Duration::from_millis(800),
        data: Duration::from_millis(800),
        capture: Duration::from_millis(800),
    };
    c
}

fn ep(protocol: Protocol, host: &str, port: u16) -> Endpoint<'_> {
    Endpoint {
        protocol,
        host,
        port,
    }
}

fn only(report: &Report, m: ClaimMethod) -> &MethodResult {
    report
        .results
        .iter()
        .find(|r| r.method == m)
        .unwrap_or_else(|| panic!("no {m} result in {report:?}"))
}

// ---- dns -----------------------------------------------------------------------------------

#[tokio::test]
async fn dns_method() {
    let dns = Dns::with_hosts(&["claim.test"]);
    let c = checker(&dns, None);
    let e = ep(Protocol::Telnet, "claim.test", 1);
    let name = "_tty-directory.claim.test";

    let r = c.check(e, T1, &[ClaimMethod::Dns]).await;
    assert_eq!(r.matched(), None);
    assert_eq!(
        only(&r, ClaimMethod::Dns).note,
        "There's no TXT record at _tty-directory.claim.test."
    );

    dns.set_txt(name, &["v=spf1 -all".into(), token_line(T1)]);
    let r = c.check(e, T1, &[ClaimMethod::Dns]).await;
    assert_eq!(r.matched(), Some(ClaimMethod::Dns), "{r:?}");

    // Near-miss, and another user's / another app's token.
    for t in [NEAR, T2] {
        let r = c.check(e, t, &[ClaimMethod::Dns]).await;
        assert_eq!(r.matched(), None);
        assert!(
            only(&r, ClaimMethod::Dns).note.contains("different token"),
            "{r:?}"
        );
    }
    // The record must be at _tty-directory.<host>, not at the host itself.
    dns.clear_txt(name);
    dns.set_txt("claim.test", &[token_line(T1)]);
    assert_eq!(c.check(e, T1, &[ClaimMethod::Dns]).await.matched(), None);
}

// ---- https ---------------------------------------------------------------------------------

/// An HTTPS server on loopback with a certificate for `name` from a fresh test CA. `route`
/// maps a request path to a full HTTP response.
async fn https_server(
    name: &str,
    route: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static,
) -> (u16, rustls::RootCertStore) {
    https_server_raw(name, move |req| {
        let req = String::from_utf8_lossy(req);
        route(req.split_whitespace().nth(1).unwrap_or("/"))
    })
    .await
}

/// A local HTTPS server for `name` whose `route` sees the whole request (head and a
/// `Content-Length` body). Returns its port and the roots that trust it.
pub(crate) async fn https_server_raw(
    name: &str,
    route: impl Fn(&[u8]) -> Vec<u8> + Send + Sync + 'static,
) -> (u16, rustls::RootCertStore) {
    let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca = rcgen::CertifiedIssuer::self_signed(ca_params, rcgen::KeyPair::generate().unwrap())
        .unwrap();
    let leaf_key = rcgen::KeyPair::generate().unwrap();
    let leaf = rcgen::CertificateParams::new(vec![name.to_string()])
        .unwrap()
        .signed_by(&leaf_key, &ca)
        .unwrap();
    let key = rustls::pki_types::PrivateKeyDer::try_from(leaf_key.serialize_der()).unwrap();
    let mut cfg = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![leaf.der().clone()], key)
    .unwrap();
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let route = Arc::new(route);
    tokio::spawn(async move {
        while let Ok((s, _)) = listener.accept().await {
            let (acceptor, route) = (acceptor.clone(), route.clone());
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(s).await else {
                    return;
                };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match tls.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let head_end = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                let head = String::from_utf8_lossy(&buf[..head_end]).to_ascii_lowercase();
                let body_len: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0);
                while buf.len() < head_end + body_len {
                    match tls.read(&mut chunk).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let _ = tls.write_all(&route(&buf)).await;
                let _ = tls.shutdown().await;
            });
        }
    });
    let mut roots = rustls::RootCertStore::empty();
    roots.add(ca.der().clone()).unwrap();
    (port, roots)
}

pub(crate) fn http(status: &str, headers: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

async fn https_check(
    route: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static,
    token: &str,
) -> MethodResult {
    let dns = Dns::with_hosts(&["claim.test"]);
    let (port, roots) = https_server("claim.test", route).await;
    let mut c = checker(&dns, Some(roots));
    c.https_port = port;
    let r = c
        .check(
            ep(Protocol::Ssh, "claim.test", 22),
            token,
            &[ClaimMethod::Https],
        )
        .await;
    only(&r, ClaimMethod::Https).clone()
}

#[tokio::test]
async fn https_method_finds_the_line() {
    let body = format!("# tty.directory\n{}\n", token_line(T1));
    let route = move |p: &str| {
        if p == WELL_KNOWN_PATH {
            http("200 OK", "Content-Type: text/plain\r\n", &body)
        } else {
            http("404 Not Found", "", "")
        }
    };
    let r = https_check(route.clone(), T1).await;
    assert!(r.found, "{r:?}");
    assert_eq!(
        r.note,
        "Found the token at https://claim.test/.well-known/tty-directory.txt."
    );
    for t in [NEAR, T2] {
        let r = https_check(route.clone(), t).await;
        assert!(!r.found && r.note.contains("different token"), "{r:?}");
    }
}

#[tokio::test]
async fn https_method_failures_in_plain_words() {
    let r = https_check(|_| http("404 Not Found", "", "nope"), T1).await;
    assert!(!r.found);
    assert!(r.note.ends_with("answered with HTTP 404."), "{}", r.note);

    let r = https_check(|_| http("200 OK", "", "hello"), T1).await;
    assert!(
        r.note.contains("doesn't contain the verification line"),
        "{}",
        r.note
    );

    // Over 16 KB.
    let big = format!("{}\n{}", token_line(T1), "x".repeat(17 * 1024));
    let r = https_check(move |_| http("200 OK", "", &big), T1).await;
    assert!(
        !r.found && r.note.contains("larger than 16 KB"),
        "{}",
        r.note
    );
}

#[tokio::test]
async fn https_redirects_only_same_host_https_at_most_two() {
    let line = token_line(T1);
    // Two same-host hops: followed.
    let l2 = line.clone();
    let r = https_check(
        move |p| match p {
            WELL_KNOWN_PATH => http("301 Moved", "Location: /a\r\n", ""),
            "/a" => http("302 Found", "Location: /b\r\n", ""),
            "/b" => http("200 OK", "", &l2),
            _ => http("404 Not Found", "", ""),
        },
        T1,
    )
    .await;
    assert!(r.found, "{r:?}");

    // Three hops: refused.
    let l3 = line.clone();
    let r = https_check(
        move |p| match p {
            WELL_KNOWN_PATH => http("301 Moved", "Location: /a\r\n", ""),
            "/a" => http("301 Moved", "Location: /b\r\n", ""),
            "/b" => http("301 Moved", "Location: /c\r\n", ""),
            "/c" => http("200 OK", "", &l3),
            _ => http("404 Not Found", "", ""),
        },
        T1,
    )
    .await;
    assert!(
        !r.found && r.note.contains("redirects more than 2 times"),
        "{r:?}"
    );

    // Another host, or plain HTTP: refused without following.
    for loc in [
        "https://evil.test/.well-known/tty-directory.txt",
        "http://claim.test/.well-known/tty-directory.txt",
    ] {
        let header = format!("Location: {loc}\r\n");
        let r = https_check(move |_| http("302 Found", &header, ""), T1).await;
        assert!(
            !r.found && r.note.contains("another site or to plain HTTP"),
            "{r:?}"
        );
    }
}

#[tokio::test]
async fn https_needs_a_valid_certificate() {
    // The server's CA isn't trusted (no test roots): refused before any request.
    let dns = Dns::with_hosts(&["claim.test"]);
    let line = token_line(T1);
    let (port, _roots) = https_server("claim.test", move |_| http("200 OK", "", &line)).await;
    let mut c = checker(&dns, None);
    c.https_port = port;
    let r = c
        .check(
            ep(Protocol::Ssh, "claim.test", 22),
            T1,
            &[ClaimMethod::Https],
        )
        .await;
    let m = only(&r, ClaimMethod::Https);
    assert!(!m.found && m.note.contains("certificate"), "{m:?}");
}

// ---- mssp ----------------------------------------------------------------------------------

/// A MUD that offers MSSP and sends `vars` (name, value) when asked.
pub(crate) async fn mssp_mud(vars: Vec<(&'static str, String)>) -> u16 {
    let vars = Arc::new(vars);
    server(move |mut s| {
        let vars = vars.clone();
        async move {
            let _ = s.write_all(&[IAC, WILL, 70]).await;
            let _ = s.write_all(b"Welcome!\r\n").await;
            let mut got = Vec::new();
            let mut b = [0u8; 64];
            let until = tokio::time::Instant::now() + Duration::from_secs(2);
            while let Ok(Ok(n)) = tokio::time::timeout_at(until, s.read(&mut b)).await {
                if n == 0 {
                    break;
                }
                got.extend_from_slice(&b[..n]);
                if got.windows(3).any(|w| w == [IAC, DO, 70]) {
                    let mut sb = vec![IAC, SB, 70];
                    for (k, v) in vars.iter() {
                        sb.push(1);
                        sb.extend(k.as_bytes());
                        sb.push(2);
                        sb.extend(v.as_bytes());
                    }
                    sb.extend([IAC, SE]);
                    let _ = s.write_all(&sb).await;
                    let _ = tokio::time::timeout(Duration::from_millis(500), s.read(&mut b)).await;
                    break;
                }
            }
        }
    })
    .await
}

async fn mssp_check(vars: Vec<(&'static str, String)>, token: &str) -> MethodResult {
    let port = mssp_mud(vars).await;
    let c = checker(&Dns::default(), None);
    let r = c
        .check(
            ep(Protocol::Telnet, "127.0.0.1", port),
            token,
            &[ClaimMethod::Mssp],
        )
        .await;
    only(&r, ClaimMethod::Mssp).clone()
}

#[tokio::test]
async fn mssp_method() {
    // Bare token and full line both work (point 5).
    for v in [T1.to_string(), token_line(T1)] {
        let r = mssp_check(vec![("NAME", "Test".into()), (MSSP_VAR, v)], T1).await;
        assert!(r.found, "{r:?}");
    }
    for t in [NEAR, T2] {
        let r = mssp_check(vec![(MSSP_VAR, T1.into())], t).await;
        assert!(!r.found && r.note.contains("different value"), "{r:?}");
    }
    let r = mssp_check(vec![("PLAYERS", "3".into())], T1).await;
    assert!(
        !r.found && r.note.contains("doesn't send TTY_DIRECTORY_VERIFY"),
        "{r:?}"
    );
}

#[tokio::test]
async fn mssp_ignores_in_band_text() {
    // §9.2: a token in the login screen doesn't count, only the MSSP variable.
    let line = token_line(T1);
    let port = server(move |mut s| {
        let line = line.clone();
        async move {
            let _ = s
                .write_all(format!("Welcome!\r\n{line}\r\n").as_bytes())
                .await;
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    })
    .await;
    let c = checker(&Dns::default(), None);
    let r = c
        .check(
            ep(Protocol::Telnet, "127.0.0.1", port),
            T1,
            &[ClaimMethod::Mssp],
        )
        .await;
    let m = only(&r, ClaimMethod::Mssp);
    assert!(!m.found && m.note.contains("didn't offer MSSP"), "{m:?}");
}

// ---- ssh-ident -----------------------------------------------------------------------------

async fn ident_server(ident: String) -> u16 {
    server(move |mut s| {
        let ident = ident.clone();
        async move {
            let _ = s.write_all(format!("{ident}\r\n").as_bytes()).await;
            let mut b = [0u8; 512];
            let _ = tokio::time::timeout(Duration::from_secs(2), s.read(&mut b)).await;
        }
    })
    .await
}

#[tokio::test]
async fn ssh_ident_method() {
    let c = checker(&Dns::default(), None);
    let port = ident_server(format!("SSH-2.0-FakeSSH_1.0 {}", token_line(T1))).await;
    let e = ep(Protocol::Ssh, "127.0.0.1", port);
    let r = c.check(e, T1, &[ClaimMethod::SshIdent]).await;
    assert_eq!(r.matched(), Some(ClaimMethod::SshIdent), "{r:?}");
    for t in [NEAR, T2] {
        let r = c.check(e, t, &[ClaimMethod::SshIdent]).await;
        assert_eq!(r.matched(), None);
        assert!(
            only(&r, ClaimMethod::SshIdent)
                .note
                .contains("different token")
        );
    }
    // Lines before the identification line don't count (RFC 4253 §4.2 pre-lines are
    // in-band text).
    let port = ident_server(format!("{}\r\nSSH-2.0-FakeSSH_1.0", token_line(T1))).await;
    let r = c
        .check(
            ep(Protocol::Ssh, "127.0.0.1", port),
            T1,
            &[ClaimMethod::SshIdent],
        )
        .await;
    assert_eq!(r.matched(), None, "{r:?}");
}

// ---- ssh-banner ----------------------------------------------------------------------------

/// What the fake SSH server saw of authentication.
#[derive(Default, Debug)]
pub(crate) struct AuthSeen {
    pub none: usize,
    /// Any credential-carrying method: password, public key, keyboard-interactive.
    pub credentials: usize,
}

struct BannerServer {
    banner: Option<String>,
    seen: Arc<Mutex<AuthSeen>>,
}

impl russh::server::Handler for BannerServer {
    type Error = russh::Error;

    async fn authentication_banner(&mut self) -> Result<Option<String>, Self::Error> {
        Ok(self.banner.clone())
    }

    async fn auth_none(&mut self, _user: &str) -> Result<russh::server::Auth, Self::Error> {
        self.seen.lock().unwrap().none += 1;
        Ok(russh::server::Auth::reject())
    }

    async fn auth_password(
        &mut self,
        _user: &str,
        _password: &str,
    ) -> Result<russh::server::Auth, Self::Error> {
        self.seen.lock().unwrap().credentials += 1;
        Ok(russh::server::Auth::reject())
    }

    async fn auth_publickey_offered(
        &mut self,
        _user: &str,
        _offer: russh::server::PublicKeyOffer<'_>,
    ) -> Result<russh::server::Auth, Self::Error> {
        self.seen.lock().unwrap().credentials += 1;
        Ok(russh::server::Auth::reject())
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        _user: &str,
        _submethods: &str,
        _response: Option<russh::server::Response<'a>>,
    ) -> Result<russh::server::Auth, Self::Error> {
        self.seen.lock().unwrap().credentials += 1;
        Ok(russh::server::Auth::reject())
    }
}

/// A real SSH server (russh, Ed25519 host key) that sends `banner` before authentication
/// and rejects every method, counting what was tried.
pub(crate) async fn banner_server(banner: Option<String>) -> (u16, Arc<Mutex<AuthSeen>>) {
    use russh::keys::PrivateKey;
    use russh::keys::ssh_key::private::Ed25519Keypair;
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).unwrap();
    let key = PrivateKey::from(Ed25519Keypair::from_seed(&seed));
    let mut methods = russh::MethodSet::empty();
    for m in [
        russh::MethodKind::None,
        russh::MethodKind::Password,
        russh::MethodKind::PublicKey,
        russh::MethodKind::KeyboardInteractive,
    ] {
        methods.push(m);
    }
    let config = Arc::new(russh::server::Config {
        server_id: russh::SshId::Standard("SSH-2.0-FakeBanner_1.0".into()),
        methods,
        auth_rejection_time: Duration::from_millis(10),
        auth_rejection_time_initial: Some(Duration::ZERO),
        keys: vec![key],
        ..Default::default()
    });
    let seen = Arc::new(Mutex::new(AuthSeen::default()));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let s2 = seen.clone();
    tokio::spawn(async move {
        while let Ok((sock, _)) = l.accept().await {
            let handler = BannerServer {
                banner: banner.clone(),
                seen: s2.clone(),
            };
            let config = config.clone();
            tokio::spawn(async move {
                if let Ok(running) = russh::server::run_stream(config, sock, handler).await {
                    let _ = tokio::time::timeout(Duration::from_secs(5), running).await;
                }
            });
        }
    });
    (port, seen)
}

#[tokio::test]
async fn ssh_banner_method_sends_none_auth_only() {
    let c = checker(&Dns::default(), None);
    let banner = format!("Welcome to the test server\r\n{}\r\n", token_line(T1));
    let (port, seen) = banner_server(Some(banner)).await;
    let e = ep(Protocol::Ssh, "127.0.0.1", port);
    let r = c
        .check(e, T1, &[ClaimMethod::SshBanner, ClaimMethod::SshIdent])
        .await;
    assert_eq!(r.matched(), Some(ClaimMethod::SshBanner), "{r:?}");
    assert!(!only(&r, ClaimMethod::SshIdent).found);
    {
        let s = seen.lock().unwrap();
        assert_eq!(s.none, 1, "{s:?}");
        assert_eq!(s.credentials, 0, "no credentials, ever: {s:?}");
    }
    for t in [NEAR, T2] {
        let r = c.check(e, t, &[ClaimMethod::SshBanner]).await;
        assert_eq!(r.matched(), None);
        assert!(
            only(&r, ClaimMethod::SshBanner)
                .note
                .contains("different token"),
            "{r:?}"
        );
    }
    assert_eq!(seen.lock().unwrap().credentials, 0);

    let (port, _) = banner_server(None).await;
    let r = c
        .check(
            ep(Protocol::Ssh, "127.0.0.1", port),
            T1,
            &[ClaimMethod::SshBanner],
        )
        .await;
    assert_eq!(
        only(&r, ClaimMethod::SshBanner).note,
        "The server sent no pre-login banner."
    );
}

#[tokio::test]
async fn one_connection_per_endpoint_with_probes() {
    // A probe holds the endpoint: the claim check waits, then gives up in plain words.
    let c = checker(&Dns::default(), None);
    let port = ident_server(format!("SSH-2.0-X {}", token_line(T1))).await;
    assert!(c.endpoints.try_take("127.0.0.1", i64::from(port)));
    let r = c
        .check(
            ep(Protocol::Ssh, "127.0.0.1", port),
            T1,
            &[ClaimMethod::SshIdent],
        )
        .await;
    assert!(
        only(&r, ClaimMethod::SshIdent)
            .note
            .contains("already connected")
    );
    c.endpoints.release("127.0.0.1", i64::from(port));
    let r = c
        .check(
            ep(Protocol::Ssh, "127.0.0.1", port),
            T1,
            &[ClaimMethod::SshIdent],
        )
        .await;
    assert_eq!(r.matched(), Some(ClaimMethod::SshIdent));
    // Released again after the check.
    assert!(c.endpoints.try_take("127.0.0.1", i64::from(port)));
}

#[tokio::test]
async fn first_match_in_spec_order_wins() {
    // Both DNS and the identification line carry the token: DNS is reported (§9.2 order).
    let dns = Dns::with_hosts(&["ssh.test"]);
    dns.set_txt("_tty-directory.ssh.test", &[token_line(T1)]);
    let c = checker(&dns, None);
    let port = ident_server(format!("SSH-2.0-X {}", token_line(T1))).await;
    let r = c
        .check(ep(Protocol::Ssh, "ssh.test", port), T1, ClaimMethod::ALL)
        .await;
    assert_eq!(r.matched(), Some(ClaimMethod::Dns), "{r:?}");
    let order: Vec<ClaimMethod> = r.results.iter().map(|x| x.method).collect();
    assert_eq!(
        order,
        [
            ClaimMethod::Dns,
            ClaimMethod::Https,
            ClaimMethod::SshBanner,
            ClaimMethod::SshIdent
        ]
    );
}
