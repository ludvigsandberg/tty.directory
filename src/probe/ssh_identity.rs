//! The SSH identity read (0.3.0, D48): once a day per live SSH app, one connection through
//! `net_guard` that reads the server's identification line and runs key exchange to learn
//! the host key the server proves, then disconnects. **No authentication of any kind is
//! attempted** (not even `none`): nothing about us or anyone else is ever sent beyond our
//! own identification line and the key exchange.
//!
//! Our russh build has no RSA (PROGRESS.md, crates): a server with only `ssh-rsa` keys
//! still gives its version line, but no host key.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::time::{Instant, timeout_at};

use crate::claims::ssh::{Replay, read_ident};
use crate::net_guard::{Guard, Resolve, connect_tcp};
use crate::probe::liveness::SSH_IDENT;

/// What one connection showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshIdentity {
    /// The identification line ("SSH-2.0-OpenSSH_9.6"), without the line ending.
    pub version: String,
    /// "<algorithm> SHA256:<base64>", when key exchange completed.
    pub host_key: Option<String>,
}

/// The `ssh_host_key` value for a key: its algorithm and SHA-256 fingerprint, as
/// `ssh-keygen -l` and OpenSSH's warnings show it.
pub fn key_value(key: &russh::keys::PublicKeyOrCertificate) -> String {
    use russh::keys::{HashAlg, PublicKeyOrCertificate as K};
    match key {
        K::PublicKey { key, .. } => format!(
            "{} {}",
            key.algorithm().as_str(),
            key.fingerprint(HashAlg::Sha256)
        ),
        K::Certificate(c) => format!(
            "{} {}",
            c.algorithm().as_str(),
            c.public_key().fingerprint(HashAlg::Sha256)
        ),
    }
}

/// Remembers the host key; accepts it (we only look at it, nothing secret follows).
struct KeyCatcher(Arc<Mutex<Option<String>>>);

impl russh::client::Handler for KeyCatcher {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        *self.0.lock().unwrap_or_else(|p| p.into_inner()) = Some(key_value(key));
        Ok(true)
    }
}

/// Reads the identity, all within `budget`. `None`: no connection or no identification
/// line.
pub async fn read<R: Resolve>(
    guard: &Guard<R>,
    host: &str,
    port: u16,
    budget: Duration,
) -> Option<SshIdentity> {
    let deadline = Instant::now() + budget;
    let target = timeout_at(deadline, guard.validate(host, port))
        .await
        .ok()?
        .ok()?;
    let mut tcp = connect_tcp(&target, deadline).await.ok()?;
    let (version, consumed) = read_ident(&mut tcp, deadline).await.ok()?;
    let version = crate::sanitize::clean_line(&version);
    let config = Arc::new(russh::client::Config {
        client_id: russh::SshId::Standard(SSH_IDENT.into()),
        inactivity_timeout: Some(Duration::from_secs(5)),
        ..Default::default()
    });
    let caught = Arc::new(Mutex::new(None));
    let connected = timeout_at(
        deadline,
        russh::client::connect_stream(
            config,
            Replay::new(consumed, tcp),
            KeyCatcher(caught.clone()),
        ),
    )
    .await;
    if let Ok(Ok(handle)) = connected {
        let _ = timeout_at(
            Instant::now() + Duration::from_millis(500),
            handle.disconnect(russh::Disconnect::ByApplication, "", "en"),
        )
        .await;
    }
    let host_key = caught.lock().unwrap_or_else(|p| p.into_inner()).take();
    Some(SshIdentity { version, host_key })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claims::tests::banner_server;
    use crate::probe::liveness::tests::guard;

    #[tokio::test]
    async fn reads_version_and_host_key_without_authenticating() {
        // A real russh server (Ed25519 host key) that counts every authentication attempt.
        let (port, seen) = banner_server(Some("hello".into())).await;
        let id = read(&guard(), "127.0.0.1", port, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(id.version, "SSH-2.0-FakeBanner_1.0");
        let key = id.host_key.clone().unwrap();
        assert!(key.starts_with("ssh-ed25519 SHA256:"), "{key}");
        let again = read(&guard(), "127.0.0.1", port, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(again.host_key, Some(key), "the same key, the same value");
        let tried = {
            let s = seen.lock().unwrap();
            (s.none, s.credentials)
        };
        assert_eq!(tried, (0, 0), "no authentication at all");
        // Nothing answering: nothing read.
        let dead = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let p = dead.local_addr().unwrap().port();
        drop(dead);
        assert!(
            read(&guard(), "127.0.0.1", p, Duration::from_secs(2))
                .await
                .is_none()
        );
    }
}
