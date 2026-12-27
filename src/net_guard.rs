//! SSRF protection (SPEC §7). The ONLY way to open outbound connections to user-supplied
//! hosts.
//!
//! * Validation (M1, D14): hostname rules, port denylist, resolution and address checks,
//!   producing a [`Validated`] target.
//! * Connecting (M3): [`connect_tcp`] and [`connect_tls`] accept only a `Validated` target
//!   and connect to its already-checked IPs, never re-resolving. So no connection can skip
//!   validation, and DNS rebinding between check and connect is impossible.
//! * HTTPS (M7, D33): [`Guard::fetch_https`], the only HTTP client in the codebase, over
//!   the same path, with strict certificate validation (GitHub login; M8 claims).
//!
//! Loopback can be allowed for in-crate tests only ([`Guard::allow_loopback_for_tests`] is
//! `#[cfg(test)]`); no non-test build can enable it.

use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};

use tokio::net::TcpStream;
use tokio::time::{Instant, timeout_at};

use crate::domain::host::{self, Host};
use crate::domain::{ErrorKind, TlsNote};

/// Ports we never probe (SPEC §7.5).
pub const DENIED_PORTS: &[u16] = &[
    25, 465, 587, 111, 135, 136, 137, 138, 139, 445, 6379, 11211, 5432, 3306, 9200, 2375, 2376,
];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GuardError {
    #[error("That host isn't a valid public hostname.")]
    InvalidHost,
    #[error("{0}")]
    BlockedHost(&'static str),
    #[error("Port {0} is never probed.")]
    BlockedPort(u16),
    #[error("{reason} ({ip})")]
    BlockedAddress { ip: IpAddr, reason: &'static str },
    #[error("Couldn't look up {host}: {message}")]
    Resolve { host: String, message: String },
}

impl GuardError {
    /// `checks.error_kind` value for this failure.
    pub fn error_kind(&self) -> &'static str {
        self.kind().as_str()
    }

    pub fn kind(&self) -> ErrorKind {
        match self {
            GuardError::Resolve { .. } => ErrorKind::Dns,
            _ => ErrorKind::BlockedAddress,
        }
    }

    /// True if the target is refused by policy (as opposed to failing to resolve).
    pub fn is_blocked(&self) -> bool {
        !matches!(self, GuardError::Resolve { .. })
    }
}

/// A target that passed validation. Fields are private: only this module creates one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validated {
    host: Host,
    port: u16,
    addrs: Vec<IpAddr>,
}

impl Validated {
    pub fn host(&self) -> &Host {
        &self.host
    }
    pub fn port(&self) -> u16 {
        self.port
    }
    pub fn addrs(&self) -> &[IpAddr] {
        &self.addrs
    }
}

/// What a TXT lookup found (claims, SPEC §9.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TxtAnswer {
    /// The TXT records, each with its character-strings joined.
    Records(Vec<String>),
    /// The name exists with no TXT records, or doesn't exist.
    None,
    /// The lookup failed (timeout, server failure). Plain words.
    Failed(String),
}

type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// DNS resolution (A + AAAA, and TXT for claims). Abstracted so tests never touch the
/// network.
pub trait Resolve: Send + Sync {
    fn lookup(&self, host: &str) -> impl Future<Output = Result<Vec<IpAddr>, String>> + Send;

    /// TXT records at `name` (fully qualified without the trailing dot). Resolvers that
    /// don't support it (test fakes) find nothing.
    fn txt(&self, name: &str) -> impl Future<Output = TxtAnswer> + Send {
        let _ = name;
        async { TxtAnswer::None }
    }
}

/// Object-safe form of [`Resolve`], so one guard type can hold any resolver.
pub trait ResolveDyn: Send + Sync {
    fn lookup_dyn<'a>(&'a self, host: &'a str) -> BoxFuture<'a, Result<Vec<IpAddr>, String>>;
    fn txt_dyn<'a>(&'a self, name: &'a str) -> BoxFuture<'a, TxtAnswer>;
}

impl<R: Resolve> ResolveDyn for R {
    fn lookup_dyn<'a>(&'a self, host: &'a str) -> BoxFuture<'a, Result<Vec<IpAddr>, String>> {
        Box::pin(self.lookup(host))
    }

    fn txt_dyn<'a>(&'a self, name: &'a str) -> BoxFuture<'a, TxtAnswer> {
        Box::pin(self.txt(name))
    }
}

/// Any resolver behind one type: the web server's guard is `Guard<DynResolver>` (the system
/// resolver in production, a fake in tests).
#[derive(Clone)]
pub struct DynResolver(pub Arc<dyn ResolveDyn>);

impl DynResolver {
    pub fn new(r: impl Resolve + 'static) -> DynResolver {
        DynResolver(Arc::new(r))
    }
}

impl Resolve for DynResolver {
    fn lookup(&self, host: &str) -> impl Future<Output = Result<Vec<IpAddr>, String>> + Send {
        let (inner, host) = (self.0.clone(), host.to_string());
        async move { inner.lookup_dyn(&host).await }
    }

    fn txt(&self, name: &str) -> impl Future<Output = TxtAnswer> + Send {
        let (inner, name) = (self.0.clone(), name.to_string());
        async move { inner.txt_dyn(&name).await }
    }
}

/// Production resolver backed by `hickory-resolver` using the system configuration.
pub struct SystemResolver(hickory_resolver::TokioResolver);

impl SystemResolver {
    pub fn new() -> anyhow::Result<Self> {
        let resolver = hickory_resolver::Resolver::builder_tokio()
            .map_err(|e| anyhow::anyhow!("reading system DNS configuration: {e}"))?
            .build()
            .map_err(|e| anyhow::anyhow!("building DNS resolver: {e}"))?;
        Ok(Self(resolver))
    }
}

impl Resolve for SystemResolver {
    async fn lookup(&self, host: &str) -> Result<Vec<IpAddr>, String> {
        // Fully qualified, so search domains from the system config are never appended.
        let fqdn = format!("{host}.");
        match self.0.lookup_ip(fqdn.as_str()).await {
            Ok(l) => Ok(l.iter().collect()),
            // Plain words for users (SPEC §8); details go to the log.
            Err(e) if e.is_no_records_found() => Err("the name doesn't exist".to_string()),
            Err(e) => {
                tracing::debug!(host, error = %e, "dns lookup failed");
                Err("the DNS lookup failed".to_string())
            }
        }
    }

    async fn txt(&self, name: &str) -> TxtAnswer {
        let fqdn = format!("{name}.");
        match self.0.txt_lookup(fqdn.as_str()).await {
            Ok(l) => TxtAnswer::Records(
                l.answers()
                    .iter()
                    .filter_map(|r| match &r.data {
                        hickory_resolver::proto::rr::RData::TXT(t) => Some(
                            t.txt_data
                                .iter()
                                .map(|s| String::from_utf8_lossy(s))
                                .collect::<String>(),
                        ),
                        _ => None,
                    })
                    .collect(),
            ),
            Err(e) if e.is_no_records_found() || e.is_nx_domain() => TxtAnswer::None,
            Err(e) => {
                tracing::debug!(name, error = %e, "txt lookup failed");
                TxtAnswer::Failed("the DNS lookup failed".to_string())
            }
        }
    }
}

pub struct Guard<R> {
    resolver: R,
    self_ips: Vec<IpAddr>,
    /// Only ever true in `#[cfg(test)]` builds (see `allow_loopback_for_tests`).
    allow_loopback: bool,
    /// HTTPS trust store override; only settable in `#[cfg(test)]` builds.
    test_roots: Option<rustls::RootCertStore>,
}

impl<R: Resolve> Guard<R> {
    pub fn new(resolver: R, self_ips: Vec<IpAddr>) -> Self {
        Self {
            resolver,
            self_ips,
            allow_loopback: false,
            test_roots: None,
        }
    }

    /// Lets probe tests talk to fake servers on 127.0.0.1 / ::1. Compiled only into this
    /// crate's own unit tests: no binary or integration test can call it.
    #[cfg(test)]
    pub fn allow_loopback_for_tests(mut self) -> Self {
        self.allow_loopback = true;
        self
    }

    /// Trusts these roots for HTTPS instead of Mozilla's (test CAs). Test builds only.
    #[cfg(test)]
    pub fn with_test_roots(mut self, roots: rustls::RootCertStore) -> Self {
        self.test_roots = Some(roots);
        self
    }

    /// TXT records at `name` (claims, §9.2). The name gets the same hostname rules as any
    /// connection target (no `localhost`, `.local`, single labels…). 5 s at most.
    pub async fn txt(&self, name: &str) -> TxtAnswer {
        if let Err(e) = check_hostname(name) {
            return TxtAnswer::Failed(e.to_string());
        }
        match tokio::time::timeout(std::time::Duration::from_secs(5), self.resolver.txt(name)).await
        {
            Ok(a) => a,
            Err(_) => TxtAnswer::Failed("the DNS lookup timed out".to_string()),
        }
    }

    /// Validates `raw_host:port`. Call on every probe: results must never be cached (DNS
    /// rebinding), and the connect step must use the returned addresses, never re-resolve.
    pub async fn validate(&self, raw_host: &str, port: u16) -> Result<Validated, GuardError> {
        check_port(port)?;
        let host = host::normalize(raw_host).map_err(|_| GuardError::InvalidHost)?;
        let addrs =
            match &host {
                Host::Ip(ip) => vec![*ip],
                Host::Name(name) => {
                    check_hostname(name)?;
                    let addrs = self.resolver.lookup(name).await.map_err(|message| {
                        GuardError::Resolve {
                            host: name.clone(),
                            message,
                        }
                    })?;
                    if addrs.is_empty() {
                        return Err(GuardError::Resolve {
                            host: name.clone(),
                            message: "no addresses".into(),
                        });
                    }
                    addrs
                }
            };
        // Reject if ANY address is blocked: a client could connect to any of them.
        for ip in &addrs {
            if self.allow_loopback && canonical(*ip).is_loopback() {
                continue;
            }
            check_ip(*ip)?;
            if self
                .self_ips
                .iter()
                .any(|s| canonical(*s) == canonical(*ip))
            {
                return Err(GuardError::BlockedAddress {
                    ip: *ip,
                    reason: "That address is this server's own address.",
                });
            }
        }
        Ok(Validated { host, port, addrs })
    }
}

// ---- Connecting (M3) ------------------------------------------------------------------

/// A failed outbound connection, already classified for `checks.error_kind`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectError {
    pub kind: ErrorKind,
    pub detail: String,
}

pub fn classify_io(e: &std::io::Error) -> ErrorKind {
    use std::io::ErrorKind as K;
    match e.kind() {
        K::ConnectionRefused => ErrorKind::Refused,
        K::TimedOut => ErrorKind::Timeout,
        K::HostUnreachable | K::NetworkUnreachable | K::AddrNotAvailable | K::NetworkDown => {
            ErrorKind::Unreachable
        }
        _ => ErrorKind::Other,
    }
}

fn timed_out() -> ConnectError {
    ConnectError {
        kind: ErrorKind::Timeout,
        detail: "timed out".into(),
    }
}

/// Opens a TCP connection to one of the target's validated addresses (IPv4 first, then
/// IPv6, in order), giving up at `deadline`. Never resolves anything.
pub async fn connect_tcp(target: &Validated, deadline: Instant) -> Result<TcpStream, ConnectError> {
    let mut addrs: Vec<IpAddr> = target.addrs.clone();
    addrs.sort_by_key(|a| a.is_ipv6());
    let mut last = ConnectError {
        kind: ErrorKind::Other,
        detail: "no addresses".into(),
    };
    for ip in addrs {
        let sa = SocketAddr::new(ip, target.port);
        match timeout_at(deadline, TcpStream::connect(sa)).await {
            Err(_) => return Err(timed_out()),
            Ok(Ok(s)) => {
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Ok(Err(e)) => {
                last = ConnectError {
                    kind: classify_io(&e),
                    detail: e.to_string(),
                }
            }
        }
    }
    Err(last)
}

/// Verifier that checks certificates normally but, for liveness, accepts a certificate
/// that fails validation and records why (§6.2). Handshake signatures are still verified.
#[derive(Debug)]
struct RecordingVerifier {
    inner: Arc<rustls::client::WebPkiServerVerifier>,
    note: Arc<Mutex<Option<TlsNote>>>,
}

fn tls_note_for(e: &rustls::Error) -> TlsNote {
    use rustls::CertificateError as C;
    match e {
        rustls::Error::InvalidCertificate(c) => match c {
            C::UnknownIssuer => TlsNote::Untrusted,
            C::Expired | C::NotValidYet => TlsNote::Expired,
            C::NotValidForName => TlsNote::NameMismatch,
            other => {
                // Context-carrying variants (e.g. ExpiredContext) vary across rustls versions.
                let s = format!("{other:?}");
                if s.starts_with("Expired") || s.starts_with("NotValidYet") {
                    TlsNote::Expired
                } else if s.starts_with("NotValidForName") {
                    TlsNote::NameMismatch
                } else {
                    TlsNote::Invalid
                }
            }
        },
        _ => TlsNote::Invalid,
    }
}

impl rustls::client::danger::ServerCertVerifier for RecordingVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        intermediates: &[rustls::pki_types::CertificateDer<'_>],
        server_name: &rustls::pki_types::ServerName<'_>,
        ocsp_response: &[u8],
        now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        if let Err(e) = self.inner.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        ) {
            *self.note.lock().unwrap_or_else(|p| p.into_inner()) = Some(tls_note_for(&e));
        }
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

pub type TlsStream = tokio_rustls::client::TlsStream<TcpStream>;

/// TLS handshake over a stream from [`connect_tcp`], with SNI = the target's hostname.
/// Returns the stream and a note if the certificate failed validation (still "up").
pub async fn connect_tls(
    tcp: TcpStream,
    target: &Validated,
    deadline: Instant,
) -> Result<(TlsStream, Option<TlsNote>), ConnectError> {
    let tls_err = |detail: String| ConnectError {
        kind: ErrorKind::Tls,
        detail,
    };
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let roots = Arc::new(rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    });
    let inner =
        rustls::client::WebPkiServerVerifier::builder_with_provider(roots, provider.clone())
            .build()
            .map_err(|e| tls_err(e.to_string()))?;
    let note = Arc::new(Mutex::new(None));
    let verifier = Arc::new(RecordingVerifier {
        inner,
        note: note.clone(),
    });
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| tls_err(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    let name = match &target.host {
        Host::Ip(ip) => rustls::pki_types::ServerName::IpAddress((*ip).into()),
        Host::Name(n) => rustls::pki_types::ServerName::try_from(n.clone())
            .map_err(|e| tls_err(e.to_string()))?,
    };
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    match timeout_at(deadline, connector.connect(name, tcp)).await {
        Err(_) => Err(timed_out()),
        Ok(Err(e)) => Err(tls_err(e.to_string())),
        Ok(Ok(s)) => {
            let n = *note.lock().unwrap_or_else(|p| p.into_inner());
            Ok((s, n))
        }
    }
}

// ---- HTTPS (M7, D33) -------------------------------------------------------------------

/// Overall deadline for one HTTPS request (connect, handshake, request, body).
pub const HTTPS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// Responses larger than this are refused.
pub const HTTPS_MAX_BODY: usize = 1024 * 1024;
/// Sent on every HTTPS request (GitHub's API requires one). No contact details (privacy).
pub const HTTPS_USER_AGENT: &str = "tty.directory";

/// One HTTPS request. Only `https://` URLs; the host goes through [`Guard::validate`].
#[derive(Debug, Clone)]
pub struct HttpsRequest<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpsResponse {
    pub status: u16,
    pub body: Vec<u8>,
    /// The `Location` header, if any (redirects are never followed here; callers decide).
    pub location: Option<String>,
}

/// Time and size limits for one HTTPS request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FetchLimits {
    pub timeout: std::time::Duration,
    pub max_body: usize,
}

impl Default for FetchLimits {
    fn default() -> Self {
        FetchLimits {
            timeout: HTTPS_TIMEOUT,
            max_body: HTTPS_MAX_BODY,
        }
    }
}

/// A failed HTTPS request. The text is for logs; never show it to users verbatim.
#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error("not an https:// URL")]
    BadUrl,
    #[error(transparent)]
    Guard(#[from] GuardError),
    #[error("connect ({:?}): {}", .0.kind, .0.detail)]
    Connect(ConnectError),
    #[error("http: {0}")]
    Http(String),
    #[error("the response is too large")]
    TooLarge,
    #[error("timed out")]
    Timeout,
}

/// Mozilla's roots (webpki-roots): the trust store for HTTPS requests.
fn web_roots() -> rustls::RootCertStore {
    rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    }
}

fn server_name(target: &Validated) -> Result<rustls::pki_types::ServerName<'static>, String> {
    match &target.host {
        Host::Ip(ip) => Ok(rustls::pki_types::ServerName::IpAddress((*ip).into())),
        Host::Name(n) => {
            rustls::pki_types::ServerName::try_from(n.clone()).map_err(|e| e.to_string())
        }
    }
}

/// TLS with full certificate validation (unlike [`connect_tls`], which tolerates bad
/// certificates for liveness). For HTTPS requests that carry or receive anything that matters.
async fn connect_tls_strict(
    tcp: TcpStream,
    target: &Validated,
    roots: rustls::RootCertStore,
    deadline: Instant,
) -> Result<TlsStream, ConnectError> {
    let tls_err = |detail: String| ConnectError {
        kind: ErrorKind::Tls,
        detail,
    };
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| tls_err(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let name = server_name(target).map_err(tls_err)?;
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    match timeout_at(deadline, connector.connect(name, tcp)).await {
        Err(_) => Err(timed_out()),
        Ok(Err(e)) => Err(tls_err(e.to_string())),
        Ok(Ok(s)) => Ok(s),
    }
}

impl<R: Resolve> Guard<R> {
    /// One HTTPS request through the guard: the host is validated (and never re-resolved),
    /// the connection goes to a checked IP with SNI = hostname and strict certificate
    /// validation, and the response body is capped. HTTP/1.1, no redirects, no pooling.
    pub async fn fetch_https(&self, req: HttpsRequest<'_>) -> Result<HttpsResponse, FetchError> {
        self.fetch_https_limited(req, FetchLimits::default()).await
    }

    /// [`Guard::fetch_https`] with its own time and size limits (claim checks: 5 s, 16 KB).
    pub async fn fetch_https_limited(
        &self,
        req: HttpsRequest<'_>,
        limits: FetchLimits,
    ) -> Result<HttpsResponse, FetchError> {
        let roots = self.test_roots.clone().unwrap_or_else(web_roots);
        self.fetch_https_with_roots(req, roots, limits).await
    }

    async fn fetch_https_with_roots(
        &self,
        req: HttpsRequest<'_>,
        roots: rustls::RootCertStore,
        limits: FetchLimits,
    ) -> Result<HttpsResponse, FetchError> {
        use http_body_util::BodyExt;
        use hyper::body::Bytes;

        let url = url::Url::parse(req.url).map_err(|_| FetchError::BadUrl)?;
        if url.scheme() != "https" {
            return Err(FetchError::BadUrl);
        }
        let host = url.host_str().ok_or(FetchError::BadUrl)?.to_string();
        // IPv6 literals come bracketed from `url`; the guard wants the bare address.
        let host = host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .map(str::to_string)
            .unwrap_or(host);
        let port = url.port_or_known_default().unwrap_or(443);
        let deadline = Instant::now() + limits.timeout;

        let target = self.validate(&host, port).await?;
        let tcp = connect_tcp(&target, deadline)
            .await
            .map_err(FetchError::Connect)?;
        let tls = connect_tls_strict(tcp, &target, roots, deadline)
            .await
            .map_err(FetchError::Connect)?;

        let io = hyper_util::rt::TokioIo::new(tls);
        let (mut sender, conn) = timeout_at(deadline, hyper::client::conn::http1::handshake(io))
            .await
            .map_err(|_| FetchError::Timeout)?
            .map_err(|e| FetchError::Http(e.to_string()))?;
        let conn = tokio::spawn(conn);

        let host_header = match url.port() {
            Some(p) => format!("{host}:{p}"),
            None => host.clone(),
        };
        let mut builder = hyper::Request::builder()
            .method(req.method)
            .uri(&url[url::Position::BeforePath..])
            .header(hyper::header::HOST, host_header)
            .header(hyper::header::USER_AGENT, HTTPS_USER_AGENT);
        for (k, v) in req.headers {
            builder = builder.header(*k, *v);
        }
        let body = http_body_util::Full::new(Bytes::from(req.body.unwrap_or_default()));
        let request = builder
            .body(body)
            .map_err(|e| FetchError::Http(e.to_string()))?;

        let result = async {
            let resp = timeout_at(deadline, sender.send_request(request))
                .await
                .map_err(|_| FetchError::Timeout)?
                .map_err(|e| FetchError::Http(e.to_string()))?;
            let status = resp.status().as_u16();
            let location = resp
                .headers()
                .get(hyper::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let limited = http_body_util::Limited::new(resp.into_body(), limits.max_body);
            let collected = timeout_at(deadline, limited.collect())
                .await
                .map_err(|_| FetchError::Timeout)?
                .map_err(|e| {
                    if e.is::<http_body_util::LengthLimitError>() {
                        FetchError::TooLarge
                    } else {
                        FetchError::Http(e.to_string())
                    }
                })?;
            Ok(HttpsResponse {
                status,
                body: collected.to_bytes().to_vec(),
                location,
            })
        }
        .await;
        conn.abort();
        result
    }
}

/// One plain-HTTP POST to a service on this machine (0.3.7: the self-hosted GoatCounter).
/// `addr` comes from the operator's configuration, never from users, and must be a loopback
/// address: anything else is refused without connecting. Returns the status code; the body
/// is read and dropped (at most 64 KB). HTTP/1.1, no redirects, no pooling.
pub async fn post_loopback(
    addr: SocketAddr,
    host_header: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
    timeout: std::time::Duration,
) -> Result<u16, FetchError> {
    use http_body_util::BodyExt;
    use hyper::body::Bytes;

    if !canonical(addr.ip()).is_loopback() || !path.starts_with('/') {
        return Err(FetchError::BadUrl);
    }
    let deadline = Instant::now() + timeout;
    let tcp = match timeout_at(deadline, TcpStream::connect(addr)).await {
        Err(_) => return Err(FetchError::Timeout),
        Ok(Err(e)) => return Err(FetchError::Http(e.to_string())),
        Ok(Ok(s)) => s,
    };
    let io = hyper_util::rt::TokioIo::new(tcp);
    let (mut sender, conn) = timeout_at(deadline, hyper::client::conn::http1::handshake(io))
        .await
        .map_err(|_| FetchError::Timeout)?
        .map_err(|e| FetchError::Http(e.to_string()))?;
    let conn = tokio::spawn(conn);
    let mut builder = hyper::Request::builder()
        .method("POST")
        .uri(path)
        .header(hyper::header::HOST, host_header)
        .header(hyper::header::USER_AGENT, HTTPS_USER_AGENT);
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let request = builder
        .body(http_body_util::Full::new(Bytes::from(body)))
        .map_err(|e| FetchError::Http(e.to_string()))?;
    let result = async {
        let resp = timeout_at(deadline, sender.send_request(request))
            .await
            .map_err(|_| FetchError::Timeout)?
            .map_err(|e| FetchError::Http(e.to_string()))?;
        let status = resp.status().as_u16();
        let limited = http_body_util::Limited::new(resp.into_body(), 64 * 1024);
        let _ = timeout_at(deadline, limited.collect()).await;
        Ok(status)
    }
    .await;
    conn.abort();
    result
}

pub fn check_port(port: u16) -> Result<(), GuardError> {
    if port == 0 || DENIED_PORTS.contains(&port) {
        return Err(GuardError::BlockedPort(port));
    }
    Ok(())
}

/// Hostname rules (SPEC §7.3). Expects a normalized (lowercase, no trailing dot) name.
pub fn check_hostname(name: &str) -> Result<(), GuardError> {
    let blocked_suffix = |suffix: &str| name == suffix || name.ends_with(&format!(".{suffix}"));
    if blocked_suffix("localhost") {
        return Err(GuardError::BlockedHost(
            "That's a local hostname and can't be listed.",
        ));
    }
    // .home.arpa (RFC 8375) is a private-use domain like .local.
    if blocked_suffix("local") || blocked_suffix("internal") || blocked_suffix("home.arpa") {
        return Err(GuardError::BlockedHost(
            "That's a private network hostname and can't be listed.",
        ));
    }
    if !name.contains('.') {
        return Err(GuardError::BlockedHost(
            "Use a full domain name, not a single-label hostname.",
        ));
    }
    Ok(())
}

/// Maps IPv4-mapped IPv6 addresses to IPv4 so comparisons are form-independent.
fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    }
}

const PRIVATE: &str = "That address is a private network address and can't be listed.";
const LOOPBACK: &str = "That address points at the local machine and can't be listed.";
const RESERVED: &str = "That address is reserved and can't be listed.";
const LINK_LOCAL: &str = "That address is a link-local address and can't be listed.";
const MULTICAST: &str = "That address is a multicast or broadcast address and can't be listed.";
const DOCUMENTATION: &str = "That address is reserved for documentation and can't be listed.";

fn in_v4(ip: Ipv4Addr, net: [u8; 4], prefix: u32) -> bool {
    let mask = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - prefix)
    };
    (u32::from(ip) & mask) == (u32::from(Ipv4Addr::from(net)) & mask)
}

fn in_v6(ip: Ipv6Addr, net: Ipv6Addr, prefix: u32) -> bool {
    let mask = if prefix == 0 {
        0
    } else {
        u128::MAX << (128 - prefix)
    };
    (u128::from(ip) & mask) == (u128::from(net) & mask)
}

fn v6(s: &str) -> Ipv6Addr {
    s.parse().expect("valid IPv6 constant")
}

/// Address policy (SPEC §7.2). Pure; unit-tested for every range.
pub fn check_ip(ip: IpAddr) -> Result<(), GuardError> {
    let reason = match ip {
        IpAddr::V4(v4) => blocked_v4(v4),
        IpAddr::V6(v6) => blocked_v6(v6),
    };
    match reason {
        Some(reason) => Err(GuardError::BlockedAddress { ip, reason }),
        None => Ok(()),
    }
}

fn blocked_v4(ip: Ipv4Addr) -> Option<&'static str> {
    const RANGES: &[([u8; 4], u32, &str)] = &[
        ([0, 0, 0, 0], 8, RESERVED), // "this network", includes 0.0.0.0 unspecified
        ([127, 0, 0, 0], 8, LOOPBACK),
        ([10, 0, 0, 0], 8, PRIVATE),
        ([172, 16, 0, 0], 12, PRIVATE),
        ([192, 168, 0, 0], 16, PRIVATE),
        ([100, 64, 0, 0], 10, PRIVATE), // CGNAT
        ([169, 254, 0, 0], 16, LINK_LOCAL),
        ([192, 0, 0, 0], 24, RESERVED),   // IETF protocol assignments
        ([192, 88, 99, 0], 24, RESERVED), // deprecated 6to4 relay anycast
        ([192, 0, 2, 0], 24, DOCUMENTATION),
        ([198, 51, 100, 0], 24, DOCUMENTATION),
        ([203, 0, 113, 0], 24, DOCUMENTATION),
        ([198, 18, 0, 0], 15, RESERVED), // benchmarking
        ([224, 0, 0, 0], 4, MULTICAST),
        ([240, 0, 0, 0], 4, RESERVED), // includes 255.255.255.255 broadcast
    ];
    if ip == Ipv4Addr::BROADCAST {
        return Some(MULTICAST);
    }
    RANGES
        .iter()
        .find(|(net, prefix, _)| in_v4(ip, *net, *prefix))
        .map(|(_, _, r)| *r)
}

fn embedded_v4(bits: u128, shift: u32) -> Ipv4Addr {
    Ipv4Addr::from(((bits >> shift) & 0xFFFF_FFFF) as u32)
}

fn blocked_v6(ip: Ipv6Addr) -> Option<&'static str> {
    let bits = u128::from(ip);
    if ip.is_unspecified() {
        return Some(RESERVED);
    }
    if ip.is_loopback() {
        return Some(LOOPBACK);
    }
    // Forms that embed an IPv4 address: blocked iff the embedded address is.
    // IPv4-mapped ::ffff:a.b.c.d and the deprecated IPv4-compatible ::a.b.c.d.
    if in_v6(ip, v6("::ffff:0:0"), 96) || in_v6(ip, v6("::"), 96) {
        return blocked_v4(embedded_v4(bits, 0));
    }
    // NAT64 well-known prefix (RFC 6052).
    if in_v6(ip, v6("64:ff9b::"), 96) {
        return blocked_v4(embedded_v4(bits, 0));
    }
    // Local-use NAT64 prefix (RFC 8215): translates into the operator's own network.
    if in_v6(ip, v6("64:ff9b:1::"), 48) {
        return Some(PRIVATE);
    }
    // 6to4: 2002:AABB:CCDD::/48 embeds a.b.c.d in bits 16..48.
    if in_v6(ip, v6("2002::"), 16) {
        return blocked_v4(embedded_v4(bits, 80));
    }
    // Teredo 2001:0::/32: server IPv4 in bits 32..64, client IPv4 obfuscated (XOR) in the last 32.
    if in_v6(ip, v6("2001::"), 32) {
        let server = embedded_v4(bits, 64);
        let client = Ipv4Addr::from(!((bits & 0xFFFF_FFFF) as u32));
        return blocked_v4(server).or_else(|| blocked_v4(client));
    }
    const RANGES: &[(&str, u32, &str)] = &[
        ("fe80::", 10, LINK_LOCAL),
        ("fec0::", 10, PRIVATE), // deprecated site-local
        ("fc00::", 7, PRIVATE),  // unique local
        ("ff00::", 8, MULTICAST),
        ("2001:db8::", 32, DOCUMENTATION),
        ("3fff::", 20, DOCUMENTATION), // RFC 9637
        ("2001:2::", 48, RESERVED),    // benchmarking
        ("100::", 64, RESERVED),       // discard-only
    ];
    if let Some((_, _, r)) = RANGES
        .iter()
        .find(|(net, prefix, _)| in_v6(ip, v6(net), *prefix))
    {
        return Some(r);
    }
    // Everything outside global unicast 2000::/3 is unallocated or special-purpose.
    if !in_v6(ip, v6("2000::"), 3) {
        return Some(RESERVED);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn blocked(s: &str) -> bool {
        check_ip(s.parse().unwrap()).is_err()
    }

    #[test]
    fn ipv4_blocked_ranges() {
        for ip in [
            "0.0.0.0",
            "0.1.2.3",
            "127.0.0.1",
            "127.255.255.254",
            "10.0.0.1",
            "10.255.255.255",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "100.64.0.1",
            "100.127.255.255",
            "169.254.169.254", // cloud metadata
            "224.0.0.1",
            "239.255.255.250",
            "255.255.255.255",
            "192.0.2.1",
            "198.51.100.7",
            "203.0.113.200",
            "198.18.0.1",
            "198.19.255.255",
            "240.0.0.1",
            "192.0.0.8",
        ] {
            assert!(blocked(ip), "{ip} should be blocked");
        }
    }

    #[test]
    fn ipv4_allowed_edges() {
        for ip in [
            "1.1.1.1",
            "8.8.8.8",
            "172.15.255.255",
            "172.32.0.0",
            "100.63.255.255",
            "100.128.0.0",
            "198.17.255.255",
            "198.20.0.0",
            "223.255.255.255",
            "11.0.0.1",
        ] {
            assert!(!blocked(ip), "{ip} should be allowed");
        }
    }

    #[test]
    fn ipv6_blocked_ranges() {
        for ip in [
            "::",
            "::1",
            "fe80::1",
            "febf::1",
            "fec0::1",
            "fc00::1",
            "fd12:3456::1",
            "ff02::1",
            "2001:db8::1",
            "2001:2::1",
            "100::1",
            "3fff::1",
            "64:ff9b:1::1",
            "4000::1", // outside 2000::/3
        ] {
            assert!(blocked(ip), "{ip} should be blocked");
        }
    }

    #[test]
    fn ipv6_allowed() {
        for ip in ["2606:4700:4700::1111", "2a00:1450:4001::1"] {
            assert!(!blocked(ip), "{ip} should be allowed");
        }
    }

    #[test]
    fn ipv4_mapped_and_compatible() {
        assert!(blocked("::ffff:127.0.0.1"));
        assert!(blocked("::ffff:10.0.0.1"));
        assert!(blocked("::ffff:169.254.169.254"));
        assert!(!blocked("::ffff:1.1.1.1"));
        assert!(blocked("::127.0.0.1"));
        assert!(blocked("::10.1.2.3"));
        assert!(!blocked("::8.8.8.8"));
    }

    #[test]
    fn nat64() {
        assert!(blocked("64:ff9b::7f00:1")); // 127.0.0.1
        assert!(blocked("64:ff9b::a00:1")); // 10.0.0.1
        assert!(blocked("64:ff9b::192.168.0.1"));
        assert!(!blocked("64:ff9b::808:808")); // 8.8.8.8
    }

    #[test]
    fn six_to_four() {
        assert!(blocked("2002:7f00:1::1")); // 127.0.0.1
        assert!(blocked("2002:c0a8:101::1")); // 192.168.1.1
        assert!(blocked("2002:a9fe:a9fe::1")); // 169.254.169.254
        assert!(!blocked("2002:808:808::1")); // 8.8.8.8
    }

    #[test]
    fn teredo() {
        // Server 8.8.8.8, client 127.0.0.1 (obfuscated: !0x7f000001 = 0x80fffffe).
        assert!(blocked("2001:0:808:808::80ff:fffe"));
        // Server 10.0.0.1, client 8.8.8.8 (obfuscated: 0xf7f7f7f7).
        assert!(blocked("2001:0:a00:1::f7f7:f7f7"));
        // Server 8.8.8.8, client 8.8.8.8.
        assert!(!blocked("2001:0:808:808::f7f7:f7f7"));
    }

    #[test]
    fn hostnames() {
        for h in [
            "localhost",
            "foo.localhost",
            "printer.local",
            "db.internal",
            "nas.home.arpa",
            "intranet",
        ] {
            assert!(check_hostname(h).is_err(), "{h} should be blocked");
        }
        for h in [
            "aardmud.org",
            "localhost.example.com",
            "local.example.org",
            "internal.dev",
        ] {
            assert!(check_hostname(h).is_ok(), "{h} should be allowed");
        }
    }

    #[test]
    fn ports() {
        for p in [
            0, 25, 465, 587, 135, 137, 139, 445, 111, 6379, 11211, 5432, 3306, 9200, 2375, 2376,
        ] {
            assert_eq!(check_port(p), Err(GuardError::BlockedPort(p)));
        }
        for p in [22, 23, 992, 2222, 4000, 4242, 8888, 65535] {
            assert!(check_port(p).is_ok());
        }
    }

    struct FakeResolver(HashMap<&'static str, Vec<IpAddr>>);

    impl Resolve for FakeResolver {
        async fn lookup(&self, host: &str) -> Result<Vec<IpAddr>, String> {
            self.0
                .get(host)
                .cloned()
                .ok_or_else(|| "no such host".to_string())
        }
    }

    fn guard() -> Guard<FakeResolver> {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let map = HashMap::from([
            (
                "public.example",
                vec![ip("93.184.215.14"), ip("2606:2800:21f:cb07::1")],
            ),
            ("mixed.example", vec![ip("93.184.215.14"), ip("10.0.0.5")]),
            ("rebind.example", vec![ip("::ffff:127.0.0.1")]),
            ("me.example", vec![ip("::ffff:5.6.7.8")]),
            ("empty.example", vec![]),
        ]);
        Guard::new(FakeResolver(map), vec![ip("5.6.7.8")])
    }

    #[tokio::test]
    async fn validate_public_host() {
        let v = guard().validate("Public.Example.", 4000).await.unwrap();
        assert_eq!(v.host(), &Host::Name("public.example".into()));
        assert_eq!(v.port(), 4000);
        assert_eq!(v.addrs().len(), 2);
    }

    #[tokio::test]
    async fn any_blocked_address_rejects() {
        let e = guard().validate("mixed.example", 23).await.unwrap_err();
        assert!(e.is_blocked());
        assert_eq!(e.error_kind(), "blocked_address");
        assert!(guard().validate("rebind.example", 23).await.is_err());
    }

    #[tokio::test]
    async fn self_ips_blocked_in_any_form() {
        assert!(
            guard()
                .validate("me.example", 22)
                .await
                .unwrap_err()
                .is_blocked()
        );
        assert!(
            guard()
                .validate("5.6.7.8", 22)
                .await
                .unwrap_err()
                .is_blocked()
        );
    }

    #[tokio::test]
    async fn ip_literals_skip_dns() {
        assert!(guard().validate("8.8.8.8", 23).await.is_ok());
        assert!(
            guard()
                .validate("[::1]", 23)
                .await
                .unwrap_err()
                .is_blocked()
        );
        assert!(
            guard()
                .validate("127.0.0.1", 23)
                .await
                .unwrap_err()
                .is_blocked()
        );
    }

    #[tokio::test]
    async fn resolve_failures_are_not_blocks() {
        let e = guard().validate("nope.example", 23).await.unwrap_err();
        assert!(!e.is_blocked());
        assert_eq!(e.error_kind(), "dns");
        assert!(
            !guard()
                .validate("empty.example", 23)
                .await
                .unwrap_err()
                .is_blocked()
        );
    }

    // ---- HTTPS client ----

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A test CA, and a TLS server for 127.0.0.1 signed by it that answers every request
    /// with `response`. Returns (port, CA certificate, received requests).
    async fn https_server(
        response: Vec<u8>,
    ) -> (
        u16,
        rustls::pki_types::CertificateDer<'static>,
        Arc<Mutex<Vec<String>>>,
    ) {
        let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca =
            rcgen::CertifiedIssuer::self_signed(ca_params, rcgen::KeyPair::generate().unwrap())
                .unwrap();
        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let leaf = rcgen::CertificateParams::new(vec!["127.0.0.1".to_string()])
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
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        tokio::spawn(async move {
            while let Ok((s, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                let response = response.clone();
                let seen = seen2.clone();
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
                    seen.lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&buf).into_owned());
                    let _ = tls.write_all(&response).await;
                    let _ = tls.shutdown().await;
                });
            }
        });
        (port, ca.der().clone(), seen)
    }

    fn ok_response(body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn trusting(ca: rustls::pki_types::CertificateDer<'static>) -> rustls::RootCertStore {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(ca).unwrap();
        roots
    }

    #[tokio::test]
    async fn https_request_through_the_guard() {
        let (port, ca, seen) = https_server(ok_response("{\"id\":1}")).await;
        let g = guard().allow_loopback_for_tests();
        let url = format!("https://127.0.0.1:{port}/user?x=1");
        let resp = g
            .fetch_https_with_roots(
                HttpsRequest {
                    method: "GET",
                    url: &url,
                    headers: &[("Accept", "application/json")],
                    body: None,
                },
                trusting(ca),
                FetchLimits::default(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, b"{\"id\":1}");
        let req = seen.lock().unwrap()[0].to_lowercase();
        assert!(req.starts_with("get /user?x=1 http/1.1\r\n"), "{req}");
        assert!(req.contains(&format!("host: 127.0.0.1:{port}\r\n")));
        assert!(req.contains("user-agent: tty.directory\r\n"));
        assert!(req.contains("accept: application/json\r\n"));
    }

    #[tokio::test]
    async fn https_post_sends_the_body() {
        let (port, ca, seen) = https_server(ok_response("{}")).await;
        let g = guard().allow_loopback_for_tests();
        let url = format!("https://127.0.0.1:{port}/token");
        g.fetch_https_with_roots(
            HttpsRequest {
                method: "POST",
                url: &url,
                headers: &[("Content-Type", "application/x-www-form-urlencoded")],
                body: Some(b"code=abc".to_vec()),
            },
            trusting(ca),
            FetchLimits::default(),
        )
        .await
        .unwrap();
        let req = seen.lock().unwrap()[0].to_lowercase();
        assert!(
            req.starts_with("post /token http/1.1\r\n") && req.contains("content-length: 8\r\n"),
            "{req}"
        );
    }

    #[tokio::test]
    async fn https_refuses_untrusted_certificates() {
        // Strict validation: the test CA isn't in Mozilla's roots, so the handshake fails.
        let (port, _ca, seen) = https_server(ok_response("{}")).await;
        let g = guard().allow_loopback_for_tests();
        let url = format!("https://127.0.0.1:{port}/");
        let e = g
            .fetch_https(HttpsRequest {
                method: "GET",
                url: &url,
                headers: &[],
                body: None,
            })
            .await
            .unwrap_err();
        assert!(
            matches!(
                e,
                FetchError::Connect(ConnectError {
                    kind: ErrorKind::Tls,
                    ..
                })
            ),
            "{e}"
        );
        assert!(seen.lock().unwrap().is_empty(), "no request was sent");
    }

    #[tokio::test]
    async fn https_caps_the_body() {
        let big = "x".repeat(HTTPS_MAX_BODY + 10);
        let (port, ca, _) = https_server(ok_response(&big)).await;
        let g = guard().allow_loopback_for_tests();
        let url = format!("https://127.0.0.1:{port}/");
        let e = g
            .fetch_https_with_roots(
                HttpsRequest {
                    method: "GET",
                    url: &url,
                    headers: &[],
                    body: None,
                },
                trusting(ca),
                FetchLimits::default(),
            )
            .await
            .unwrap_err();
        assert!(matches!(e, FetchError::TooLarge), "{e}");
    }

    #[tokio::test]
    async fn https_only_and_guarded() {
        let req = |url: &'static str| HttpsRequest {
            method: "GET",
            url,
            headers: &[],
            body: None,
        };
        assert!(matches!(
            guard().fetch_https(req("http://public.example/")).await,
            Err(FetchError::BadUrl)
        ));
        // Without the test-only loopback allowance, 127.0.0.1 is refused before connecting.
        assert!(matches!(
            guard().fetch_https(req("https://127.0.0.1/")).await,
            Err(FetchError::Guard(e)) if e.is_blocked()
        ));
        assert!(matches!(
            guard().fetch_https(req("https://mixed.example/")).await,
            Err(FetchError::Guard(e)) if e.is_blocked()
        ));
    }

    #[tokio::test]
    async fn port_and_hostname_checked_before_dns() {
        assert_eq!(
            guard().validate("public.example", 25).await,
            Err(GuardError::BlockedPort(25))
        );
        assert!(
            guard()
                .validate("localhost", 23)
                .await
                .unwrap_err()
                .is_blocked()
        );
        assert_eq!(
            guard().validate("bad host", 23).await,
            Err(GuardError::InvalidHost)
        );
    }
}
