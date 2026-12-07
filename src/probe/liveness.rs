//! Liveness probes (SPEC §6.2): ssh, telnet, telnet+tls.
//!
//! * ssh: read lines until the server identification line, which starts with `SSH-`
//!   (≤ 255 bytes, ends in LF). Per RFC 4253 §4.2 a server may send other lines first;
//!   they are skipped (each ≤ 255 bytes, ≤ 8 KB in total). Then send our own
//!   identification line and close. Never authenticate.
//! * telnet: up if any byte arrives within the quiet window (3 s), or if the connection
//!   stays open that long. Closed immediately = down.
//! * telnet+tls: TLS handshake (SNI = host), then the same as telnet. A certificate that
//!   fails validation is still up, with a `tls_note`.
//!
//! Latency = connect start → first byte (incl. the TLS handshake), or → end of the quiet
//! window's connect/handshake if the server stays silent.

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::{Instant, timeout_at};

use crate::domain::{ErrorKind, Protocol, TlsNote};
use crate::net_guard::{
    ConnectError, Guard, Resolve, Validated, classify_io, connect_tcp, connect_tls,
};

pub const SSH_IDENT: &str = "SSH-2.0-ttydirectory_probe";
/// Longest line we accept, identification or otherwise (RFC 4253: 255 incl. CR LF).
const MAX_LINE: usize = 255;
/// Most data we read before the identification line (pre-identification lines).
const MAX_PRE_IDENT: usize = 8 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct Timeouts {
    /// Whole probe, including DNS (§6.2: 5 s).
    pub overall: Duration,
    /// telnet: how long a silent-but-open connection must survive to count as up (3 s).
    pub quiet: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts {
            overall: Duration::from_secs(5),
            quiet: Duration::from_secs(3),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub ok: bool,
    pub latency_ms: Option<i64>,
    pub error: Option<ErrorKind>,
    /// Plain-language reason for failures (SPEC §8 wording); `None` when ok.
    pub message: Option<String>,
    pub tls_note: Option<TlsNote>,
}

impl Outcome {
    fn up(latency: Duration, tls_note: Option<TlsNote>) -> Outcome {
        Outcome {
            ok: true,
            latency_ms: Some(latency.as_millis() as i64),
            error: None,
            message: None,
            tls_note,
        }
    }

    fn down(kind: ErrorKind, message: String) -> Outcome {
        Outcome {
            ok: false,
            latency_ms: None,
            error: Some(kind),
            message: Some(message),
            tls_note: None,
        }
    }
}

fn endpoint(target: &Validated) -> String {
    let h = target.host().as_string();
    if h.contains(':') {
        format!("[{h}]:{}", target.port())
    } else {
        format!("{h}:{}", target.port())
    }
}

/// Plain-language message for a failure (SPEC §8 examples).
fn message(kind: ErrorKind, ep: &str, detail: &str) -> String {
    match kind {
        ErrorKind::Timeout => format!("Couldn't connect to {ep}: the connection timed out."),
        ErrorKind::Refused => format!("Couldn't connect to {ep}: the connection was refused."),
        ErrorKind::Unreachable => format!("Couldn't connect to {ep}: the host is unreachable."),
        ErrorKind::Tls => format!("Connected to {ep}, but the TLS handshake failed ({detail})."),
        ErrorKind::BadBanner => "The server answered, but not with an SSH greeting.".to_string(),
        _ => format!("Couldn't connect to {ep}: {detail}."),
    }
}

fn fail(e: ConnectError, ep: &str) -> Outcome {
    Outcome::down(e.kind, message(e.kind, ep, &e.detail))
}

/// Runs one liveness probe. Never panics; every failure becomes an `Outcome`.
pub async fn check<R: Resolve>(
    guard: &Guard<R>,
    protocol: Protocol,
    host: &str,
    port: u16,
    t: Timeouts,
) -> Outcome {
    let deadline = Instant::now() + t.overall;
    let target = match timeout_at(deadline, guard.validate(host, port)).await {
        Err(_) => {
            return Outcome::down(
                ErrorKind::Dns,
                format!("Couldn't look up {host}: the DNS lookup timed out."),
            );
        }
        Ok(Err(e)) => return Outcome::down(e.kind(), e.to_string()),
        Ok(Ok(v)) => v,
    };
    let ep = endpoint(&target);
    let start = Instant::now();
    let tcp = match connect_tcp(&target, deadline).await {
        Ok(s) => s,
        Err(e) => return fail(e, &ep),
    };
    match protocol {
        Protocol::Ssh => ssh(tcp, start, deadline, &ep).await,
        // Raw TCP (M9.6): judged like telnet, and like telnet it never sends a byte; the
        // TCP close at the end is the only thing we do on the connection.
        Protocol::Telnet | Protocol::Tcp => telnet(tcp, start, deadline, t.quiet, None, &ep).await,
        Protocol::TelnetTls => match connect_tls(tcp, &target, deadline).await {
            Ok((tls, note)) => telnet(tls, start, deadline, t.quiet, note, &ep).await,
            Err(e) => fail(e, &ep),
        },
    }
}

async fn ssh<S: AsyncRead + AsyncWrite + Unpin>(
    mut s: S,
    start: Instant,
    deadline: Instant,
    ep: &str,
) -> Outcome {
    let bad = || Outcome::down(ErrorKind::BadBanner, message(ErrorKind::BadBanner, ep, ""));
    // `line` holds the current, unfinished line; `total` counts everything read so far.
    let mut line: Vec<u8> = Vec::with_capacity(MAX_LINE);
    let mut total = 0usize;
    let mut first_byte: Option<Duration> = None;
    let mut chunk = [0u8; 512];
    loop {
        let n = match timeout_at(deadline, s.read(&mut chunk)).await {
            // Silence. If the server already said something that wasn't SSH (e.g. an SMTP
            // or FTP greeting), it's the wrong protocol rather than a slow server.
            Err(_) if total > 0 => return bad(),
            Err(_) => {
                return Outcome::down(
                    ErrorKind::Timeout,
                    message(ErrorKind::Timeout, ep, "no greeting"),
                );
            }
            Ok(Err(e)) => {
                let k = classify_io(&e);
                return Outcome::down(k, message(k, ep, &e.to_string()));
            }
            Ok(Ok(0)) if total == 0 => {
                return Outcome::down(
                    ErrorKind::Other,
                    message(
                        ErrorKind::Other,
                        ep,
                        "the server closed the connection without a greeting",
                    ),
                );
            }
            Ok(Ok(0)) => return bad(),
            Ok(Ok(n)) => n,
        };
        first_byte.get_or_insert_with(|| start.elapsed());
        total += n;
        for &b in &chunk[..n] {
            if b != b'\n' {
                line.push(b);
                if line.len() > MAX_LINE {
                    return bad();
                }
                continue;
            }
            if line.starts_with(b"SSH-") {
                // Identify ourselves, then leave. Never authenticate. Best effort.
                let _ =
                    timeout_at(deadline, s.write_all(format!("{SSH_IDENT}\r\n").as_bytes())).await;
                let _ = timeout_at(deadline, s.shutdown()).await;
                return Outcome::up(first_byte.unwrap_or_default(), None);
            }
            // RFC 4253 §4.2: other lines may precede the identification line. Skip them.
            line.clear();
        }
        if total > MAX_PRE_IDENT {
            return bad();
        }
    }
}

async fn telnet<S: AsyncRead + AsyncWrite + Unpin>(
    mut s: S,
    start: Instant,
    deadline: Instant,
    quiet: Duration,
    tls_note: Option<TlsNote>,
    ep: &str,
) -> Outcome {
    let connected = start.elapsed();
    let wait_until = (Instant::now() + quiet).min(deadline);
    let mut b = [0u8; 512];
    let out = match timeout_at(wait_until, s.read(&mut b)).await {
        // Still open and silent for the whole window: up.
        Err(_) => Outcome::up(connected, tls_note),
        Ok(Ok(0)) => Outcome::down(
            ErrorKind::Other,
            message(
                ErrorKind::Other,
                ep,
                "the server closed the connection immediately",
            ),
        ),
        Ok(Ok(_)) => Outcome::up(start.elapsed(), tls_note),
        Ok(Err(e)) => {
            let k = classify_io(&e);
            Outcome::down(k, message(k, ep, &e.to_string()))
        }
    };
    // Close politely.
    let _ = timeout_at(
        deadline.max(Instant::now() + Duration::from_millis(200)),
        s.shutdown(),
    )
    .await;
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::net::IpAddr;
    use std::sync::Arc;
    use tokio::net::TcpListener;

    pub(crate) struct NoDns;
    impl Resolve for NoDns {
        async fn lookup(&self, _host: &str) -> Result<Vec<IpAddr>, String> {
            Err("no DNS in tests".into())
        }
    }

    pub(crate) fn guard() -> Guard<NoDns> {
        Guard::new(NoDns, vec![]).allow_loopback_for_tests()
    }

    pub(crate) const FAST: Timeouts = Timeouts {
        overall: Duration::from_millis(1500),
        quiet: Duration::from_millis(300),
    };

    /// Starts a one-connection-at-a-time fake server; `serve` handles each accepted socket.
    pub(crate) async fn server<F, Fut>(serve: F) -> u16
    where
        F: Fn(tokio::net::TcpStream) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let serve = Arc::new(serve);
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                let serve = serve.clone();
                tokio::spawn(async move { serve(s).await });
            }
        });
        port
    }

    /// Keeps the connection open, silent, for `secs` (the socket must be moved in, or it
    /// would be dropped, i.e. closed, as soon as the handler returns).
    pub(crate) async fn hold(s: tokio::net::TcpStream, secs: u64) {
        tokio::time::sleep(Duration::from_secs(secs)).await;
        drop(s);
    }

    async fn run(protocol: Protocol, port: u16, t: Timeouts) -> Outcome {
        check(&guard(), protocol, "127.0.0.1", port, t).await
    }

    #[tokio::test]
    async fn ssh_good_banner_and_we_identify() {
        let (tx, rx) = tokio::sync::oneshot::channel::<String>();
        let tx = Arc::new(std::sync::Mutex::new(Some(tx)));
        let port = server(move |mut s| {
            let tx = tx.clone();
            async move {
                s.write_all(b"SSH-2.0-OpenSSH_9.6\r\n").await.unwrap();
                let mut b = vec![0u8; 64];
                let n = s.read(&mut b).await.unwrap_or(0);
                if let Some(tx) = tx.lock().unwrap().take() {
                    let _ = tx.send(String::from_utf8_lossy(&b[..n]).into_owned());
                }
            }
        })
        .await;
        let o = run(Protocol::Ssh, port, FAST).await;
        assert!(o.ok, "{o:?}");
        assert!(o.latency_ms.is_some());
        assert_eq!(rx.await.unwrap(), format!("{SSH_IDENT}\r\n"));
    }

    #[tokio::test]
    async fn ssh_bad_banner() {
        // An SMTP server greets, then waits for us: wrong protocol, not a timeout.
        let port = server(|mut s| async move {
            let _ = s.write_all(b"220 smtp.example ESMTP\r\n").await;
            tokio::time::sleep(Duration::from_secs(2)).await;
        })
        .await;
        let o = run(Protocol::Ssh, port, FAST).await;
        assert_eq!(o.error, Some(ErrorKind::BadBanner), "{o:?}");
        assert_eq!(
            o.message.as_deref(),
            Some("The server answered, but not with an SSH greeting.")
        );
    }

    #[tokio::test]
    async fn ssh_lines_before_identification_are_skipped() {
        // RFC 4253 §4.2: servers may send other lines before the version string.
        let port = server(|mut s| async move {
            let _ = s
                .write_all(b"Welcome to example.org\r\nPlease be nice.\r\n")
                .await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            let _ = s.write_all(b"SSH-2.0-OpenSSH_9.6 Ubuntu\r\n").await;
            let mut b = [0u8; 64];
            let _ = s.read(&mut b).await;
        })
        .await;
        let o = run(Protocol::Ssh, port, FAST).await;
        assert!(o.ok, "{o:?}");
    }

    #[tokio::test]
    async fn ssh_endless_non_ssh_lines_are_a_bad_banner() {
        let port = server(|mut s| async move {
            for _ in 0..400 {
                if s.write_all(b"just some chatter, no greeting\r\n")
                    .await
                    .is_err()
                {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        })
        .await;
        assert_eq!(
            run(Protocol::Ssh, port, FAST).await.error,
            Some(ErrorKind::BadBanner)
        );
    }

    #[tokio::test]
    async fn ssh_overlong_line_without_newline() {
        let port = server(|mut s| async move {
            let _ = s.write_all(&[b'S'; 300]).await;
            tokio::time::sleep(Duration::from_secs(2)).await;
        })
        .await;
        assert_eq!(
            run(Protocol::Ssh, port, FAST).await.error,
            Some(ErrorKind::BadBanner)
        );
    }

    #[tokio::test]
    async fn ssh_silent_server_times_out() {
        let port = server(|s| async move { hold(s, 3).await }).await;
        let o = run(Protocol::Ssh, port, FAST).await;
        assert_eq!(o.error, Some(ErrorKind::Timeout), "{o:?}");
    }

    #[tokio::test]
    async fn telnet_talking_server_is_up() {
        let port = server(|mut s| async move {
            let _ = s.write_all(b"\xff\xfb\x01Welcome to Example MUD\r\n").await;
            tokio::time::sleep(Duration::from_secs(1)).await;
        })
        .await;
        let o = run(Protocol::Telnet, port, FAST).await;
        assert!(o.ok, "{o:?}");
    }

    /// A server that greets (or stays silent) and records how many bytes the client sent
    /// before closing.
    async fn recording_server(greet: &'static [u8]) -> (u16, Arc<std::sync::Mutex<Vec<usize>>>) {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let s2 = seen.clone();
        let port = server(move |mut s| {
            let seen = s2.clone();
            async move {
                let _ = s.write_all(greet).await;
                let mut got = 0usize;
                let mut b = [0u8; 256];
                // Until the client closes (or 3 s).
                while let Ok(Ok(n)) =
                    tokio::time::timeout(Duration::from_secs(3), s.read(&mut b)).await
                {
                    if n == 0 {
                        break;
                    }
                    got += n;
                }
                seen.lock().unwrap().push(got);
            }
        })
        .await;
        (port, seen)
    }

    #[tokio::test]
    async fn tcp_probe_is_like_telnet_and_never_sends_a_byte() {
        // D38: a raw TCP app is up if it talks or stays open, and gets nothing from us.
        for greet in [&b"Welcome to a plain-text game\r\n> "[..], &b""[..]] {
            let (port, seen) = recording_server(greet).await;
            let o = run(Protocol::Tcp, port, FAST).await;
            assert!(o.ok, "{o:?}");
            tokio::time::sleep(Duration::from_millis(400)).await;
            assert_eq!(*seen.lock().unwrap(), [0], "no bytes sent to a tcp app");
        }
        // Closed immediately: down, as for telnet.
        let port = server(|s| async move { drop(s) }).await;
        assert!(!run(Protocol::Tcp, port, FAST).await.ok);
        // MSSP never even connects to a tcp app.
        let (port, seen) = recording_server(b"").await;
        let m = crate::probe::mssp::probe(
            &guard(),
            Protocol::Tcp,
            "127.0.0.1",
            port,
            crate::probe::mssp::MetaTimeouts::default(),
        )
        .await;
        assert_eq!(m, crate::probe::mssp::MetaOutcome::NoMssp);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(seen.lock().unwrap().is_empty(), "no connection at all");
    }

    #[tokio::test]
    async fn telnet_silent_but_open_is_up() {
        let port = server(|s| async move { hold(s, 3).await }).await;
        let o = run(Protocol::Telnet, port, FAST).await;
        assert!(o.ok, "{o:?}");
    }

    #[tokio::test]
    async fn telnet_immediate_close_is_down() {
        let port = server(|s| async move { drop(s) }).await;
        let o = run(Protocol::Telnet, port, FAST).await;
        assert!(!o.ok, "{o:?}");
        assert!(
            matches!(o.error, Some(ErrorKind::Other) | Some(ErrorKind::Refused)),
            "{o:?}"
        );
    }

    #[tokio::test]
    async fn refused_port() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        // Windows retries SYNs to a closed local port for ~2 s before refusing.
        let t = Timeouts {
            overall: Duration::from_secs(4),
            quiet: Duration::from_millis(300),
        };
        let o = run(Protocol::Telnet, port, t).await;
        assert_eq!(o.error, Some(ErrorKind::Refused), "{o:?}");
        assert!(o.message.unwrap().ends_with("the connection was refused."));
    }

    #[tokio::test]
    async fn blocked_and_invalid_targets_never_connect() {
        // The production guard (no loopback allowance) refuses loopback before connecting.
        let g = Guard::new(NoDns, vec![]);
        let o = check(&g, Protocol::Telnet, "127.0.0.1", 23, FAST).await;
        assert_eq!(o.error, Some(ErrorKind::BlockedAddress), "{o:?}");
        let o = check(&g, Protocol::Telnet, "mud.example", 23, FAST).await;
        assert_eq!(o.error, Some(ErrorKind::Dns), "{o:?}");
        let o = check(&g, Protocol::Telnet, "8.8.8.8", 25, FAST).await;
        assert_eq!(o.error, Some(ErrorKind::BlockedAddress), "{o:?}");
    }

    fn tls_acceptor() -> tokio_rustls::TlsAcceptor {
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
        let der = rustls::pki_types::CertificateDer::from(cert.cert.der().to_vec());
        let key =
            rustls::pki_types::PrivateKeyDer::try_from(cert.signing_key.serialize_der()).unwrap();
        let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![der], key)
        .unwrap();
        tokio_rustls::TlsAcceptor::from(Arc::new(cfg))
    }

    #[tokio::test]
    async fn tls_self_signed_is_up_with_note() {
        let acceptor = tls_acceptor();
        let port = server(move |s| {
            let acceptor = acceptor.clone();
            async move {
                if let Ok(mut tls) = acceptor.accept(s).await {
                    let _ = tls.write_all(b"Welcome over TLS\r\n").await;
                    let _ = tls.flush().await;
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        })
        .await;
        let o = run(Protocol::TelnetTls, port, FAST).await;
        assert!(o.ok, "{o:?}");
        assert_eq!(o.tls_note, Some(TlsNote::Untrusted));
    }

    #[tokio::test]
    async fn plaintext_on_tls_port_is_a_tls_error() {
        let port = server(|mut s| async move {
            let _ = s
                .write_all(b"Welcome to Example MUD (no TLS here)\r\n")
                .await;
            tokio::time::sleep(Duration::from_secs(1)).await;
        })
        .await;
        let o = run(Protocol::TelnetTls, port, FAST).await;
        assert_eq!(o.error, Some(ErrorKind::Tls), "{o:?}");
    }

    #[tokio::test]
    async fn hanging_tls_handshake_times_out() {
        let port = server(|s| async move { hold(s, 3).await }).await;
        let o = run(Protocol::TelnetTls, port, FAST).await;
        assert_eq!(o.error, Some(ErrorKind::Timeout), "{o:?}");
    }
}
