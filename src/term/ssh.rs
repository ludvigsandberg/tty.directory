//! SSH transport (SPEC §13), on russh. Transport only; the session does the rest.
//!
//! * Auth: `none`, password, publickey and keyboard-interactive are accepted for any user,
//!   and credentials are ignored and never logged. OpenSSH tries `none` first, so a client
//!   connecting here never offers its keys at all.
//! * One session channel per connection: `pty-req`, `shell` and `window-change` are
//!   handled; `exec`, `subsystem`, `x11`, `env`, agent forwarding, port forwarding and every
//!   other channel type are refused.
//! * The host key is Ed25519, created on first run at `TTYD_SSH_HOST_KEY` and kept on disk.

use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use russh::keys::PrivateKey;
use russh::keys::ssh_key::LineEnding;
use russh::keys::ssh_key::private::Ed25519Keypair;
use russh::server::{self, Auth, ChannelOpenHandle, Msg, Session as SshSession};
use russh::{Channel, ChannelId, MethodKind, MethodSet, Pty, SshId};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

use super::Ctx;
use super::limits::{IDLE, MAX_SESSION, Permit, Refused};
use super::session::{self, Input, Out, Session};

/// The identification string we send (RFC 4253 §4.2).
pub const SERVER_ID: &str = "SSH-2.0-ttydirectory";
/// A refused connection gets this long to read the message before we hang up.
const REFUSED_GRACE: Duration = Duration::from_secs(15);

/// Loads the host key, or creates an Ed25519 key there on first run (0600 on Unix).
pub fn load_or_create_host_key(path: &Path) -> Result<PrivateKey> {
    if path.exists() {
        return PrivateKey::read_openssh_file(path)
            .with_context(|| format!("reading SSH host key {}", path.display()));
    }
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| anyhow::anyhow!("no OS randomness: {e}"))?;
    let key = PrivateKey::from(Ed25519Keypair::from_seed(&seed));
    seed.fill(0);
    key.write_openssh_file(path, LineEnding::LF)
        .with_context(|| format!("writing SSH host key {}", path.display()))?;
    tracing::info!(path = %path.display(), "generated a new SSH host key");
    Ok(key)
}

pub fn config(key: PrivateKey) -> server::Config {
    let mut methods = MethodSet::empty();
    for m in [
        MethodKind::None,
        MethodKind::Password,
        MethodKind::PublicKey,
        MethodKind::KeyboardInteractive,
    ] {
        methods.push(m);
    }
    server::Config {
        server_id: SshId::Standard(SERVER_ID.into()),
        methods,
        auth_rejection_time: Duration::from_millis(300),
        auth_rejection_time_initial: Some(Duration::ZERO),
        keys: vec![key],
        // The session has its own 10-minute idle limit; this catches connections that
        // never open a shell.
        inactivity_timeout: Some(IDLE + Duration::from_secs(60)),
        nodelay: true,
        ..Default::default()
    }
}

pub async fn serve(listener: TcpListener, ctx: Arc<Ctx>, key: PrivateKey) {
    let config = Arc::new(config(key));
    loop {
        match listener.accept().await {
            Ok((sock, peer)) => {
                let ctx = ctx.clone();
                let config = config.clone();
                tokio::spawn(async move { handle(sock, peer.ip(), ctx, config).await });
            }
            Err(e) => {
                tracing::warn!(error = %e, "ssh accept failed");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

/// One SSH connection, start to end.
pub async fn handle(sock: TcpStream, ip: IpAddr, ctx: Arc<Ctx>, config: Arc<server::Config>) {
    let (permit, refused) = match ctx.limiter.try_acquire(ip) {
        Ok(p) => (Some(p), None),
        Err(r) => {
            tracing::info!(reason = ?r, "ssh: connection refused by session limits");
            (None, Some(r))
        }
    };
    let conn = Conn {
        ctx,
        ip,
        refused,
        _permit: permit,
        channel: None,
        size: (0, 0),
        pty: false,
        tx: None,
    };
    let limit = if refused.is_some() {
        REFUSED_GRACE
    } else {
        MAX_SESSION + Duration::from_secs(60)
    };
    match server::run_stream(config, sock, conn).await {
        Ok(running) => {
            let _ = tokio::time::timeout(limit, running).await;
        }
        Err(e) => tracing::debug!(error = %e, "ssh: connection setup failed"),
    }
}

struct SshOut {
    handle: server::Handle,
    channel: ChannelId,
}

impl Out for SshOut {
    async fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.handle
            .data(self.channel, bytes.to_vec())
            .await
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "channel closed"))
    }
}

struct Conn {
    ctx: Arc<Ctx>,
    /// The client's address: for the daily unique-client count only (0.3.7), never stored.
    ip: IpAddr,
    /// Over the session limits: show the reason as the auth banner and refuse all auth.
    refused: Option<Refused>,
    _permit: Option<Permit>,
    channel: Option<ChannelId>,
    size: (u32, u32),
    pty: bool,
    /// Input to the running session, once the shell has started.
    tx: Option<mpsc::Sender<Input>>,
}

impl Conn {
    fn auth(&self) -> Auth {
        if self.refused.is_some() {
            Auth::reject()
        } else {
            Auth::Accept
        }
    }

    fn ours(&self, channel: ChannelId) -> bool {
        self.channel == Some(channel)
    }
}

impl server::Handler for Conn {
    type Error = russh::Error;

    async fn authentication_banner(&mut self) -> Result<Option<String>, Self::Error> {
        Ok(self.refused.map(|r| format!("{}\r\n", r.message())))
    }

    // Credentials are ignored and never logged (CLAUDE.md).
    async fn auth_none(&mut self, _user: &str) -> Result<Auth, Self::Error> {
        Ok(self.auth())
    }

    async fn auth_password(&mut self, _user: &str, _password: &str) -> Result<Auth, Self::Error> {
        Ok(self.auth())
    }

    async fn auth_publickey_offered(
        &mut self,
        _user: &str,
        _offer: server::PublicKeyOffer<'_>,
    ) -> Result<Auth, Self::Error> {
        Ok(self.auth())
    }

    async fn auth_publickey(
        &mut self,
        _user: &str,
        _key: server::VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        Ok(self.auth())
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        _user: &str,
        _submethods: &str,
        _response: Option<server::Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        Ok(self.auth())
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut SshSession,
    ) -> Result<(), Self::Error> {
        // One session channel per connection, so the session limits mean something.
        if self.refused.is_some() || self.channel.is_some() {
            reply
                .reject(russh::ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        }
        self.channel = Some(channel.id());
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        col_width: u32,
        row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _modes: &[(Pty, u32)],
        session: &mut SshSession,
    ) -> Result<(), Self::Error> {
        if !self.ours(channel) || self.tx.is_some() {
            return session.channel_failure(channel);
        }
        self.size = (col_width, row_height);
        self.pty = true;
        session.channel_success(channel)
    }

    async fn window_change_request(
        &mut self,
        channel: ChannelId,
        col_width: u32,
        row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _session: &mut SshSession,
    ) -> Result<(), Self::Error> {
        if self.ours(channel) {
            self.size = (col_width, row_height);
            if let Some(tx) = &self.tx {
                let _ = tx.send(Input::Resize(col_width, row_height)).await;
            }
        }
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut SshSession,
    ) -> Result<(), Self::Error> {
        if !self.ours(channel) || self.tx.is_some() {
            return session.channel_failure(channel);
        }
        let opened = Instant::now();
        session.channel_success(channel)?;
        // 0.3.7: a session to tty.directory itself (aggregate daily counts only).
        self.ctx.count_session(self.ip, "ssh");
        let (tx, rx) = mpsc::channel::<Input>(64);
        self.tx = Some(tx);
        let handle = session.handle();
        let ctx = self.ctx.clone();
        // Without a PTY the client's terminal echoes lines itself (e.g. `ssh -T`).
        let s = Session::new(self.size.0, self.size.1, self.pty);
        tokio::spawn(async move {
            let mut out = SshOut {
                handle: handle.clone(),
                channel,
            };
            let end = session::drive(ctx, s, rx, &mut out, None, opened).await;
            tracing::debug!(?end, "ssh session ended");
            let _ = handle.exit_status_request(channel, 0).await;
            let _ = handle.eof(channel).await;
            let _ = handle.close(channel).await;
        });
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        _data: &[u8],
        session: &mut SshSession,
    ) -> Result<(), Self::Error> {
        session.channel_failure(channel)
    }

    async fn subsystem_request(
        &mut self,
        channel: ChannelId,
        _name: &str,
        session: &mut SshSession,
    ) -> Result<(), Self::Error> {
        session.channel_failure(channel)
    }

    async fn x11_request(
        &mut self,
        channel: ChannelId,
        _single_connection: bool,
        _x11_auth_protocol: &str,
        _x11_auth_cookie: &str,
        _x11_screen_number: u32,
        session: &mut SshSession,
    ) -> Result<(), Self::Error> {
        session.channel_failure(channel)
    }

    async fn env_request(
        &mut self,
        channel: ChannelId,
        _variable_name: &str,
        _variable_value: &str,
        session: &mut SshSession,
    ) -> Result<(), Self::Error> {
        session.channel_failure(channel)
    }

    async fn agent_request(
        &mut self,
        _channel: ChannelId,
        _session: &mut SshSession,
    ) -> Result<bool, Self::Error> {
        Ok(false)
    }

    async fn tcpip_forward(
        &mut self,
        _address: &str,
        _port: &mut u32,
        _session: &mut SshSession,
    ) -> Result<bool, Self::Error> {
        Ok(false)
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        _session: &mut SshSession,
    ) -> Result<(), Self::Error> {
        if self.ours(channel)
            && let Some(tx) = &self.tx
        {
            let _ = tx.send(Input::Data(data.to_vec())).await;
        }
        Ok(())
    }

    async fn channel_eof(
        &mut self,
        channel: ChannelId,
        _session: &mut SshSession,
    ) -> Result<(), Self::Error> {
        if self.ours(channel) {
            self.tx = None; // the session sees its input close and ends
        }
        Ok(())
    }

    async fn channel_close(
        &mut self,
        channel: ChannelId,
        _session: &mut SshSession,
    ) -> Result<(), Self::Error> {
        if self.ours(channel) {
            self.tx = None;
        }
        Ok(())
    }
}
