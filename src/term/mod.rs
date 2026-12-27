//! The read-only terminal interfaces: `ssh` and `telnet` (SPEC §13).
//!
//! * [`render`]: plain-ASCII views for a given width. Pure.
//! * [`session`]: the line editor and command loop shared by both transports.
//! * [`snapshot`]: the in-memory data the connect path reads (no DB query on connect).
//! * [`telnet`], [`ssh`]: transports only.
//! * [`limits`]: per-IP and total session limits shared by both.
//!
//! Never relays anything to listed apps (CLAUDE.md): sessions only print text.

pub mod limits;
pub mod render;
pub mod session;
pub mod snapshot;
pub mod ssh;
pub mod telnet;

use std::sync::Arc;

use anyhow::Result;
use sqlx::SqlitePool;

use crate::config::Config;
use crate::db::detail::Detail;
use crate::domain::listing::ListingRow;
use crate::domain::rightnow::BackUpEvent;
use limits::Limiter;
use snapshot::Store;

/// Where the terminal's data comes from: the database, or the dev fixture
/// (`TTYD_DEV_FAKE_DATA`, never in prod).
#[derive(Clone, Debug)]
pub enum Source {
    Db {
        pool: SqlitePool,
        min_like_account_age_secs: i64,
    },
    Fixture(usize),
}

impl Source {
    pub fn from_config(pool: SqlitePool, config: &Config) -> Source {
        match config.dev_fake_data {
            Some(n) => Source::Fixture(n),
            None => Source::Db {
                pool,
                min_like_account_age_secs: config.min_account_age_days as i64 * 86400,
            },
        }
    }

    pub async fn rows(&self, now: i64) -> Result<Vec<ListingRow>> {
        Ok(match self {
            Source::Db {
                pool,
                min_like_account_age_secs,
            } => crate::db::listing::load(pool, now, *min_like_account_age_secs).await?,
            Source::Fixture(n) => crate::dev_fixture::rows(now, *n),
        })
    }

    pub async fn back_up_events(&self, now: i64) -> Result<Vec<BackUpEvent>> {
        Ok(match self {
            Source::Db { pool, .. } => crate::db::rightnow::back_up_events(pool, now).await?,
            Source::Fixture(_) => crate::dev_fixture::back_up_events(now),
        })
    }

    pub async fn detail(&self, slug: &str, now: i64) -> Result<Option<Detail>> {
        Ok(match self {
            Source::Db {
                pool,
                min_like_account_age_secs,
            } => crate::db::detail::load(pool, slug, now, *min_like_account_age_secs).await?,
            Source::Fixture(n) => crate::dev_fixture::detail(slug, now, *n),
        })
    }
}

/// Shared by every terminal session.
#[derive(Debug, Clone)]
pub struct Ctx {
    pub store: Store,
    pub source: Source,
    pub base_url: String,
    pub limiter: Limiter,
}

impl Ctx {
    /// Builds the first snapshot (so the first connection already has data) and returns
    /// the context. Call [`Ctx::spawn_refresh`] to keep it current.
    pub async fn new(source: Source, base_url: String, limiter: Limiter) -> Result<Arc<Ctx>> {
        let store = Store::default();
        store.refresh(&source).await?;
        Ok(Arc::new(Ctx {
            store,
            source,
            base_url,
            limiter,
        }))
    }

    /// Counts a session to tty.directory itself (0.3.7, D61) in the background: the day's
    /// total and its unique clients (a salted hash of the IP, the salt discarded with the
    /// day). Never slows the session; failures are logged once per failure, without the IP.
    pub fn count_session(&self, ip: std::net::IpAddr, via: &'static str) {
        if let Source::Db { pool, .. } = &self.source {
            let pool = pool.clone();
            tokio::spawn(async move {
                if let Err(e) =
                    crate::db::usage::record_session(&pool, crate::domain::now(), ip, via).await
                {
                    tracing::warn!(error = %e, "counting a terminal session");
                }
            });
        }
    }

    pub fn spawn_refresh(self: &Arc<Self>) {
        let store = self.store.clone();
        let source = self.source.clone();
        tokio::spawn(store.run(source));
    }
}

/// Starts both terminal servers on the configured addresses. Returns once both are bound.
/// Starts the telnet and SSH servers. Returns the shared context (for the session count in
/// the §18 counters).
pub async fn start(pool: SqlitePool, config: &Config) -> Result<std::sync::Arc<Ctx>> {
    let source = Source::from_config(pool, config);
    let ctx = Ctx::new(source, config.base_url.clone(), Limiter::default()).await?;
    ctx.spawn_refresh();

    let telnet = tokio::net::TcpListener::bind(config.telnet_addr)
        .await
        .map_err(|e| anyhow::anyhow!("binding telnet on {}: {e}", config.telnet_addr))?;
    tracing::info!(addr = %config.telnet_addr, "telnet listening");
    tokio::spawn(telnet::serve(telnet, ctx.clone()));

    let key = ssh::load_or_create_host_key(&config.ssh_host_key)?;
    let ssh = tokio::net::TcpListener::bind(config.ssh_addr)
        .await
        .map_err(|e| anyhow::anyhow!("binding ssh on {}: {e}", config.ssh_addr))?;
    tracing::info!(
        addr = %config.ssh_addr,
        host_key = %key.fingerprint(russh::keys::HashAlg::Sha256),
        "ssh listening"
    );
    tokio::spawn(ssh::serve(ssh, ctx.clone(), key));
    Ok(ctx)
}
