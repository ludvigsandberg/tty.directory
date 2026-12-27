//! Telnet transport (SPEC §13). Negotiation and framing only; the session does the rest.
//!
//! On connect we send `WILL ECHO`, `WILL SUPPRESS-GO-AHEAD` (character mode with server
//! echo) and `DO NAWS` (window size), and refuse every other option once. Output uses CRLF
//! and escapes IAC. Built on the same protocol layer as the MSSP probe.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::OwnedWriteHalf;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, mpsc};

use super::Ctx;
use super::session::{self, Input, Out, Session, wire};
use crate::probe::telnet_proto::{Event, Negotiator, Parser, escape};

pub const ECHO: u8 = 1;
pub const SGA: u8 = 3;
pub const NAWS: u8 = 31;
/// How long the welcome waits for the client's window size before using 80x24.
pub const NAWS_WAIT: Duration = Duration::from_millis(200);
/// Subnegotiations are tiny here (NAWS is 4 bytes); anything bigger is discarded.
const SB_CAP: usize = 64;

pub async fn serve(listener: TcpListener, ctx: Arc<Ctx>) {
    loop {
        match listener.accept().await {
            Ok((sock, peer)) => {
                let ctx = ctx.clone();
                tokio::spawn(async move { handle(sock, peer.ip(), ctx).await });
            }
            Err(e) => {
                tracing::warn!(error = %e, "telnet accept failed");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

struct TelnetOut {
    wr: Arc<Mutex<OwnedWriteHalf>>,
}

impl Out for TelnetOut {
    async fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        let mut w = self.wr.lock().await;
        w.write_all(&escape(bytes)).await
    }
}

/// Window size from a NAWS subnegotiation payload (RFC 1073): width, height as u16 BE.
pub fn naws_size(payload: &[u8]) -> Option<(u32, u32)> {
    match payload {
        [w1, w0, h1, h0, ..] => Some((
            u32::from(u16::from_be_bytes([*w1, *w0])),
            u32::from(u16::from_be_bytes([*h1, *h0])),
        )),
        _ => None,
    }
}

/// One telnet connection, start to end.
pub async fn handle(mut sock: TcpStream, ip: IpAddr, ctx: Arc<Ctx>) {
    let opened = Instant::now();
    let _ = sock.set_nodelay(true);
    let _permit = match ctx.limiter.try_acquire(ip) {
        Ok(p) => p,
        Err(refused) => {
            tracing::info!(reason = ?refused, "telnet: connection refused by session limits");
            let _ = sock
                .write_all(&wire(&format!("{}\n", refused.message())))
                .await;
            let _ = sock.shutdown().await;
            return;
        }
    };

    let (mut rd, wr) = sock.into_split();
    let wr = Arc::new(Mutex::new(wr));
    let mut neg = Negotiator::new(&[NAWS], &[ECHO, SGA]);
    let mut hello = Vec::new();
    hello.extend(neg.offer_local(ECHO));
    hello.extend(neg.offer_local(SGA));
    hello.extend(neg.request_remote(NAWS));
    if wr.lock().await.write_all(&hello).await.is_err() {
        return;
    }

    let (tx, rx) = mpsc::channel::<Input>(64);
    let reader_wr = wr.clone();
    let reader = tokio::spawn(async move {
        let mut parser = Parser::new(SB_CAP);
        let mut buf = [0u8; 1024];
        let mut events = Vec::new();
        loop {
            let n = match rd.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            events.clear();
            parser.feed(&buf[..n], &mut events);
            for ev in events.drain(..) {
                let msg = match &ev {
                    Event::Data(d) => Some(Input::Data(d.clone())),
                    Event::Subneg(NAWS, payload) => {
                        naws_size(payload).map(|(w, h)| Input::Resize(w, h))
                    }
                    Event::Will(_) | Event::Wont(_) | Event::Do(_) | Event::Dont(_) => {
                        if let Some(reply) = neg.respond(&ev) {
                            let _ = reader_wr.lock().await.write_all(&reply).await;
                        }
                        match ev {
                            Event::Do(ECHO) | Event::Dont(ECHO) => {
                                Some(Input::Echo(neg.local_enabled(ECHO)))
                            }
                            // No window size coming: render the welcome at the default
                            // size now instead of waiting out NAWS_WAIT.
                            Event::Wont(NAWS) => Some(Input::Resize(0, 0)),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                if let Some(m) = msg
                    && tx.send(m).await.is_err()
                {
                    return;
                }
            }
        }
    });

    let mut out = TelnetOut { wr: wr.clone() };
    // 0.3.7: a session to tty.directory itself (aggregate daily counts only).
    ctx.count_session(ip, "telnet");
    let s = Session::new(0, 0, true);
    let end = session::drive(ctx, s, rx, &mut out, Some(NAWS_WAIT), opened).await;
    tracing::debug!(?end, "telnet session ended");
    reader.abort();
    let _ = wr.lock().await.shutdown().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn naws_parsing() {
        assert_eq!(naws_size(&[0, 132, 0, 43]), Some((132, 43)));
        assert_eq!(naws_size(&[1, 0, 0, 24]), Some((256, 24)));
        assert_eq!(naws_size(&[0, 80]), None);
    }
}
