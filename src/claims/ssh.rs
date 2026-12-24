//! The `ssh-ident` and `ssh-banner` claim methods (SPEC §9.2), from one connection:
//!
//! 1. Read the server's identification line ourselves (`ssh-ident` needs nothing more, so it
//!    works even when key exchange can't).
//! 2. Hand the connection, with the bytes already read replayed, to the russh client: key
//!    exchange (any host key is accepted: we only read a banner, and nothing secret is
//!    sent), then **`none` authentication only**, which is what makes servers send their
//!    pre-login banner (`SSH_MSG_USERAUTH_BANNER`). No password, key or other credential is
//!    ever sent. Then disconnect.
//!
//! Our russh build has no RSA (see PROGRESS.md, crates): a server that offers only `ssh-rsa`
//! host keys fails key exchange, and the banner note says so in plain words.

use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf};
use tokio::time::{Instant, timeout_at};

use super::failure_words;
use crate::net_guard::{DynResolver, Guard, classify_io, connect_tcp};
use crate::probe::liveness::SSH_IDENT;

const MAX_LINE: usize = 255;
const MAX_PRE_IDENT: usize = 8 * 1024;
/// Most banner text we keep.
const MAX_BANNER: usize = 8 * 1024;
/// The user name sent with `none` authentication. Not a real account anywhere.
pub const NONE_AUTH_USER: &str = "tty-directory";

/// What one connection showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    /// The server's identification line, without the line ending.
    pub ident: String,
    /// The pre-login banner (`Ok(None)`: none sent), or why it couldn't be read.
    pub banner: Result<Option<String>, String>,
}

/// Connects (through `net_guard`) and reads the identification line, then (if
/// `want_banner`) the banner. `Err`: nothing could be read, in plain words.
pub async fn read(
    guard: &Guard<DynResolver>,
    host: &str,
    port: u16,
    budget: Duration,
    want_banner: bool,
) -> Result<Seen, String> {
    let deadline = Instant::now() + budget;
    let target = match timeout_at(deadline, guard.validate(host, port)).await {
        Err(_) => return Err("Couldn't look up the server: the DNS lookup timed out.".into()),
        Ok(Err(e)) => return Err(format!("Couldn't connect: {e}")),
        Ok(Ok(v)) => v,
    };
    let mut tcp = connect_tcp(&target, deadline).await.map_err(|e| {
        format!(
            "Couldn't connect to the server ({}).",
            failure_words(e.kind)
        )
    })?;
    let (ident, consumed) = read_ident(&mut tcp, deadline).await?;
    let banner = if want_banner {
        read_banner(tcp, consumed, deadline).await
    } else {
        Ok(None)
    };
    Ok(Seen { ident, banner })
}

/// Reads up to and including the identification line. Returns the line and every byte read
/// (which may run past the line), so the SSH client can be handed the stream unchanged.
/// Shared with the SSH identity read (`probe::ssh_identity`, D48).
pub(crate) async fn read_ident<S: AsyncRead + Unpin>(
    s: &mut S,
    deadline: Instant,
) -> Result<(String, Vec<u8>), String> {
    let bad = || Err("The server didn't answer with an SSH identification line.".to_string());
    let mut consumed = Vec::new();
    let mut line: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 512];
    loop {
        let n = match timeout_at(deadline, s.read(&mut chunk)).await {
            Err(_) => return Err("The server sent no SSH identification line in time.".into()),
            Ok(Err(e)) => {
                return Err(format!(
                    "Couldn't read from the server ({}).",
                    failure_words(classify_io(&e))
                ));
            }
            Ok(Ok(0)) => return bad(),
            Ok(Ok(n)) => n,
        };
        let start = consumed.len();
        consumed.extend_from_slice(&chunk[..n]);
        for &b in &consumed[start..] {
            if b != b'\n' {
                line.push(b);
                if line.len() > MAX_LINE {
                    return bad();
                }
                continue;
            }
            if line.starts_with(b"SSH-") {
                let text = String::from_utf8_lossy(&line)
                    .trim_end_matches('\r')
                    .to_string();
                return Ok((text, consumed));
            }
            line.clear(); // RFC 4253 §4.2: other lines may come first
        }
        if consumed.len() > MAX_PRE_IDENT {
            return bad();
        }
    }
}

/// A stream that first replays bytes already read from it.
pub(crate) struct Replay<S> {
    pre: Vec<u8>,
    pos: usize,
    inner: S,
}

impl<S> Replay<S> {
    pub(crate) fn new(pre: Vec<u8>, inner: S) -> Replay<S> {
        Replay { pre, pos: 0, inner }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Replay<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.pos < self.pre.len() {
            let n = (self.pre.len() - self.pos).min(buf.remaining());
            let start = self.pos;
            buf.put_slice(&self.pre[start..start + n]);
            self.pos += n;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Replay<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Collects `SSH_MSG_USERAUTH_BANNER` text. Accepts any host key (nothing secret is sent;
/// we only read a banner).
struct BannerCatcher(Arc<Mutex<Option<String>>>);

impl russh::client::Handler for BannerCatcher {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        _key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }

    async fn auth_banner(
        &mut self,
        banner: &str,
        _session: &mut russh::client::Session,
    ) -> Result<(), Self::Error> {
        let mut g = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let text = g.get_or_insert_with(String::new);
        for c in banner.chars() {
            if text.len() + c.len_utf8() > MAX_BANNER {
                break;
            }
            text.push(c);
        }
        Ok(())
    }
}

async fn read_banner(
    tcp: tokio::net::TcpStream,
    consumed: Vec<u8>,
    deadline: Instant,
) -> Result<Option<String>, String> {
    let stream = Replay {
        pre: consumed,
        pos: 0,
        inner: tcp,
    };
    let config = Arc::new(russh::client::Config {
        client_id: russh::SshId::Standard(SSH_IDENT.into()),
        inactivity_timeout: Some(Duration::from_secs(5)),
        ..Default::default()
    });
    let caught = Arc::new(Mutex::new(None));
    let handler = BannerCatcher(caught.clone());
    let mut handle = match timeout_at(
        deadline,
        russh::client::connect_stream(config, stream, handler),
    )
    .await
    {
        Err(_) => return Err("Couldn't read the banner: the SSH handshake timed out.".into()),
        Ok(Err(russh::Error::NoCommonAlgo { .. })) => {
            return Err("Couldn't read the banner: this server's SSH key or cipher types aren't supported here. Use DNS, HTTPS or the identification line instead.".into());
        }
        Ok(Err(e)) => {
            tracing::debug!(error = %e, "claim check: ssh handshake failed");
            return Err("Couldn't read the banner: the SSH handshake failed.".into());
        }
        Ok(Ok(h)) => h,
    };
    // `none` only: it never carries a credential (RFC 4252 §5.2). Success or failure doesn't
    // matter; the banner, if any, arrives before the reply.
    let auth = timeout_at(deadline, handle.authenticate_none(NONE_AUTH_USER)).await;
    let _ = timeout_at(
        deadline.max(Instant::now() + Duration::from_millis(200)),
        handle.disconnect(russh::Disconnect::ByApplication, "", "en"),
    )
    .await;
    let banner = caught.lock().unwrap_or_else(|p| p.into_inner()).take();
    match (auth, banner) {
        (_, Some(b)) => Ok(Some(b)),
        (Err(_), None) => Err("Couldn't read the banner: the server didn't answer in time.".into()),
        (Ok(_), None) => Ok(None),
    }
}
