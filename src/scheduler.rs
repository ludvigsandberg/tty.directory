//! The scheduler (SPEC §6.1): one loop that decides when each app is probed.
//!
//! * Liveness: each app's next run is its interval ± 10 % jitter: verifying apps every
//!   ~2 min (3 checks), live apps every `TTYD_PROBE_INTERVAL_SECS`, dormant apps every 6 h.
//! * MSSP (M4): every `TTYD_META_INTERVAL_SECS` ± 10 % for live telnet/telnet+tls apps
//!   without `probe_opt_out`, plus one run during verification (after the first passing
//!   check) so `app_meta` is filled when the app goes live (§8).
//! * Probes run on a bounded pool (`TTYD_PROBE_CONCURRENCY`), never more than one
//!   connection at a time per (host, port) across both kinds, and never a retry within the
//!   same interval.
//! * Hourly: `daily_uptime` and `players_daily` rebuilt from the raw rows (every complete
//!   day in the 7-day raw window on the first run after a start). Daily: retention and
//!   dormant transitions.
//! * Every tick stores a heartbeat for `/healthz`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use sqlx::SqlitePool;
use tokio::sync::{Semaphore, mpsc};
use tokio::time::Instant;

use crate::db::probe::{self as dbp, Target};
use crate::domain::liveness::{DORMANT_INTERVAL_SECS, VERIFY_GAP_SECS};
use crate::domain::{State, now};
use crate::net_guard::{Guard, Resolve};
use crate::probe::liveness::{self, Timeouts};
use crate::probe::mssp::{self, MetaOutcome, MetaTimeouts};

#[derive(Debug, Clone)]
pub struct Settings {
    pub interval: Duration,
    pub dormant_interval: Duration,
    pub verify_gap: Duration,
    pub meta_interval: Duration,
    pub concurrency: usize,
    pub timeouts: Timeouts,
    pub meta_timeouts: MetaTimeouts,
    /// How often the loop wakes up.
    pub tick: Duration,
    /// How often the app list is reloaded from the DB (new / changed / removed apps).
    pub reload_every: Duration,
    /// Startup: spread first probes of already-known apps over this window (politeness).
    pub startup_spread: Duration,
    /// Delay before the first `daily_uptime` aggregation (then hourly).
    pub first_aggregation: Duration,
}

impl Settings {
    pub fn from_config(c: &crate::config::Config) -> Settings {
        Settings {
            interval: Duration::from_secs(c.probe_interval_secs.max(30)),
            dormant_interval: Duration::from_secs(DORMANT_INTERVAL_SECS),
            verify_gap: Duration::from_secs(VERIFY_GAP_SECS),
            meta_interval: Duration::from_secs(c.meta_interval_secs.max(60)),
            concurrency: c.probe_concurrency,
            timeouts: Timeouts::default(),
            meta_timeouts: MetaTimeouts::default(),
            tick: Duration::from_secs(1),
            reload_every: Duration::from_secs(30),
            startup_spread: Duration::from_secs(60),
            first_aggregation: Duration::from_secs(300),
        }
    }

    fn interval_for(&self, state: State) -> Duration {
        match state {
            State::Verifying => self.verify_gap,
            State::Dormant => self.dormant_interval,
            _ => self.interval,
        }
    }
}

/// A random value in [0, 1).
fn unit_random() -> f64 {
    let mut b = [0u8; 8];
    if getrandom::fill(&mut b).is_err() {
        return 0.5;
    }
    (u64::from_le_bytes(b) >> 11) as f64 / (1u64 << 53) as f64
}

/// `d` ± 10 % (§6.1).
pub fn jitter(d: Duration) -> Duration {
    d.mul_f64(0.9 + 0.2 * unit_random())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Job {
    Liveness,
    Meta,
}

struct Entry {
    target: Target,
    /// Next liveness check.
    next_due: Instant,
    /// Next MSSP probe, if this app gets one.
    meta_due: Option<Instant>,
    /// The one MSSP probe of the current verification round has run.
    verify_meta_done: bool,
    in_flight: bool,
}

/// A finished job, reported back to the loop.
struct Done {
    id: i64,
    job: Job,
    /// Liveness only: the app's state after the check, and whether it passed.
    state: Option<State>,
    ok: bool,
}

fn endpoint_key(t: &Target) -> (String, i64) {
    (t.host.clone(), t.port)
}

/// Endpoints with one of our connections open right now (§6.1: never more than one at a
/// time per (host, port)). Shared by the scheduler and claim checks (M8 point 7).
#[derive(Debug, Default)]
pub struct Endpoints(std::sync::Mutex<HashSet<(String, i64)>>);

impl Endpoints {
    fn set(&self) -> std::sync::MutexGuard<'_, HashSet<(String, i64)>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Marks the endpoint busy if it's free. `false`: someone is connected already.
    pub fn try_take(&self, host: &str, port: i64) -> bool {
        self.set().insert((host.to_string(), port))
    }

    pub fn release(&self, host: &str, port: i64) {
        self.set().remove(&(host.to_string(), port));
    }

    /// Waits up to `wait` for the endpoint to be free, then holds it until the permit drops.
    pub async fn take(
        self: &Arc<Self>,
        host: &str,
        port: i64,
        wait: Duration,
    ) -> Option<EndpointPermit> {
        let until = Instant::now() + wait;
        loop {
            if self.try_take(host, port) {
                return Some(EndpointPermit {
                    set: self.clone(),
                    host: host.to_string(),
                    port,
                });
            }
            if Instant::now() >= until {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// An endpoint held by a claim check; released on drop.
#[derive(Debug)]
pub struct EndpointPermit {
    set: Arc<Endpoints>,
    host: String,
    port: i64,
}

impl Drop for EndpointPermit {
    fn drop(&mut self) {
        self.set.release(&self.host, self.port);
    }
}

pub struct Scheduler<R> {
    pub pool: SqlitePool,
    pub guard: Arc<Guard<R>>,
    pub settings: Settings,
    pub heartbeat: Arc<AtomicI64>,
    /// Set by the web server after a submission or edit: reload the app list on the next
    /// tick, so verification starts within a second instead of up to `reload_every`.
    pub reload_now: Arc<std::sync::atomic::AtomicBool>,
    /// Shared with claim checks (one connection per endpoint).
    pub endpoints: Arc<Endpoints>,
}

impl<R: Resolve + 'static> Scheduler<R> {
    pub async fn run(self) {
        let s = &self.settings;
        let sem = Arc::new(Semaphore::new(s.concurrency.max(1)));
        let (tx, mut rx) = mpsc::unbounded_channel::<Done>();
        let mut entries: HashMap<i64, Entry> = HashMap::new();
        let busy = self.endpoints.clone();
        let mut first_load = true;
        let mut next_reload = Instant::now();
        // First aggregation shortly after start (once some checks exist), then hourly.
        let mut next_hourly = Instant::now() + s.first_aggregation;
        let mut first_aggregation = true;
        let mut next_daily = Instant::now();
        let mut tick = tokio::time::interval(s.tick);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            tick.tick().await;
            let t = Instant::now();
            self.heartbeat.store(now(), Ordering::Relaxed);

            while let Ok(done) = rx.try_recv() {
                if let Some(e) = entries.get_mut(&done.id) {
                    e.in_flight = false;
                    busy.release(&e.target.host, e.target.port);
                    self.finished(e, &done);
                }
            }

            if self.reload_now.swap(false, Ordering::Relaxed) {
                next_reload = t;
            }
            if t >= next_reload {
                next_reload = t + s.reload_every;
                match dbp::targets(&self.pool).await {
                    Ok(list) => self.merge(&mut entries, list, first_load),
                    Err(e) => tracing::error!(error = %e, "scheduler: loading targets"),
                }
                first_load = false;
            }

            if t >= next_hourly {
                next_hourly = t + Duration::from_secs(3600);
                // The first run after a start rebuilds every complete day in the raw
                // window, so days cut short by a restart or downtime are completed.
                match dbp::aggregate_daily(&self.pool, now(), first_aggregation).await {
                    Ok(n) => tracing::debug!(days = n, "scheduler: daily history rebuilt"),
                    Err(e) => tracing::error!(error = %e, "scheduler: daily aggregation"),
                }
                first_aggregation = false;
            }
            if t >= next_daily {
                next_daily = t + Duration::from_secs(86400);
                match dbp::retention(&self.pool, now()).await {
                    Ok(n) => tracing::info!(rows = n, "scheduler: retention applied"),
                    Err(e) => tracing::error!(error = %e, "scheduler: retention"),
                }
                match dbp::apply_dormant(&self.pool, now()).await {
                    Ok(n) if n > 0 => tracing::info!(apps = n, "scheduler: apps became dormant"),
                    Ok(_) => {}
                    Err(e) => tracing::error!(error = %e, "scheduler: dormant transitions"),
                }
            }

            // Due jobs, oldest first; liveness before MSSP when both are due.
            let mut due: Vec<(Instant, Job, i64)> = Vec::new();
            for (id, e) in &entries {
                if e.in_flight {
                    continue;
                }
                if e.next_due <= t {
                    due.push((e.next_due, Job::Liveness, *id));
                } else if let Some(m) = e.meta_due.filter(|m| *m <= t) {
                    due.push((m, Job::Meta, *id));
                }
            }
            due.sort();
            for (_, job, id) in due {
                let e = entries.get_mut(&id).expect("entry exists");
                let Ok(permit) = sem.clone().try_acquire_owned() else {
                    break;
                };
                if !busy.try_take(&e.target.host, e.target.port) {
                    continue; // one connection per (host, port) at a time
                }
                e.in_flight = true;
                let target = e.target.clone();
                let (pool, guard, tx) = (self.pool.clone(), self.guard.clone(), tx.clone());
                let (timeouts, meta_timeouts) = (s.timeouts, s.meta_timeouts);
                tokio::spawn(async move {
                    let done = match job {
                        Job::Liveness => run_liveness(&pool, &guard, &target, timeouts).await,
                        Job::Meta => run_meta(&pool, &guard, &target, meta_timeouts).await,
                    };
                    drop(permit);
                    let _ = tx.send(done);
                });
            }
        }
    }

    /// Schedules what comes next after a job finished.
    fn finished(&self, e: &mut Entry, done: &Done) {
        let s = &self.settings;
        let now_i = Instant::now();
        match done.job {
            Job::Liveness => {
                let state = done.state.unwrap_or(e.target.state);
                e.target.state = state;
                e.next_due = now_i + jitter(s.interval_for(state));
                e.meta_due = match state {
                    // One MSSP probe per verification round, after the first passing check.
                    State::Verifying if done.ok && !e.verify_meta_done && e.target.wants_meta() => {
                        Some(now_i)
                    }
                    State::Verifying => e.meta_due,
                    // Keep an existing schedule. Just went live: if the verification round
                    // already ran MSSP, the next one is a full interval later (no second
                    // connection right away); if it never ran, probe now.
                    State::Live if e.target.wants_meta_job() => e.meta_due.or_else(|| {
                        Some(if e.verify_meta_done {
                            now_i + jitter(s.meta_interval)
                        } else {
                            now_i
                        })
                    }),
                    _ => None,
                };
            }
            Job::Meta => {
                if e.target.state == State::Verifying {
                    e.verify_meta_done = true;
                }
                e.meta_due = (e.target.wants_meta_job() && e.target.state != State::Dormant)
                    .then(|| now_i + jitter(s.meta_interval));
                if e.target.state == State::Verifying {
                    // The next one is scheduled once the app goes live (see above).
                    e.meta_due = None;
                }
            }
        }
    }

    /// Merges a fresh target list: new apps become due (verifying now, others spread on
    /// first load), endpoint changes reschedule, removed apps are dropped.
    fn merge(&self, entries: &mut HashMap<i64, Entry>, list: Vec<Target>, first_load: bool) {
        let now_i = Instant::now();
        let ids: HashSet<i64> = list.iter().map(|t| t.id).collect();
        entries.retain(|id, e| e.in_flight || ids.contains(id));
        for t in list {
            match entries.get_mut(&t.id) {
                Some(e) if e.in_flight => {}
                Some(e) => {
                    let endpoint_changed = endpoint_key(&e.target) != endpoint_key(&t)
                        || e.target.protocol != t.protocol;
                    let became_verifying =
                        t.state == State::Verifying && e.target.state != State::Verifying;
                    if endpoint_changed || became_verifying {
                        e.next_due = now_i;
                        e.verify_meta_done = false;
                        e.meta_due = None;
                    }
                    if !t.wants_meta_job() || t.state == State::Dormant {
                        e.meta_due = None;
                    } else if t.state == State::Live && e.meta_due.is_none() {
                        e.meta_due = Some(now_i);
                    }
                    e.target = t;
                }
                None => {
                    let spread = |w: Duration| {
                        if first_load {
                            w.mul_f64(unit_random())
                        } else {
                            Duration::ZERO
                        }
                    };
                    let delay = if t.state == State::Verifying {
                        Duration::ZERO
                    } else {
                        spread(self.settings.startup_spread)
                    };
                    let meta_due = (t.state == State::Live && t.wants_meta_job())
                        .then(|| now_i + spread(self.settings.startup_spread));
                    entries.insert(
                        t.id,
                        Entry {
                            target: t,
                            next_due: now_i + delay,
                            meta_due,
                            verify_meta_done: false,
                            in_flight: false,
                        },
                    );
                }
            }
        }
    }
}

async fn run_liveness<R: Resolve>(
    pool: &SqlitePool,
    guard: &Guard<R>,
    target: &Target,
    t: Timeouts,
) -> Done {
    let port = u16::try_from(target.port).unwrap_or(0);
    let outcome = liveness::check(guard, target.protocol, &target.host, port, t).await;
    crate::metrics::probe(outcome.ok, outcome.error);
    let state = match dbp::record(pool, target.id, now(), &outcome).await {
        Ok(r) => {
            if let Some((from, to)) = r.transition {
                tracing::info!(app = %target.slug, host = %target.host, %from, %to, "status changed");
            }
            Some(r.state)
        }
        Err(e) => {
            tracing::error!(app = %target.slug, error = %e, "recording check");
            None
        }
    };
    Done {
        id: target.id,
        job: Job::Liveness,
        state,
        ok: outcome.ok,
    }
}

/// The meta job: MSSP (telnet apps that haven't opted out) and, at most once a day for live
/// apps, a screen capture on the same connection (D46). A raw TCP app, or a telnet app
/// without MSSP, is connected to only when a capture is due, and then only read from (tcp)
/// or answered with the usual option refusals (telnet). Nothing else is ever sent, and no
/// credentials or keys are ever used.
async fn run_meta<R: Resolve>(
    pool: &SqlitePool,
    guard: &Guard<R>,
    target: &Target,
    t: MetaTimeouts,
) -> Done {
    let port = u16::try_from(target.port).unwrap_or(0);
    let done = Done {
        id: target.id,
        job: Job::Meta,
        state: None,
        ok: true,
    };
    if target.wants_identity() {
        run_ssh_identity(pool, guard, target, port).await;
        return done;
    }
    let capture = target.wants_capture()
        && target.state == State::Live
        && crate::db::preview::capture_due(pool, target.id, now())
            .await
            .unwrap_or(false);
    let mssp_on = target.wants_meta();
    if !mssp_on && !capture {
        return done;
    }
    let mssp::MetaProbe {
        outcome,
        screen,
        options,
    } = mssp::probe_full(
        guard,
        target.protocol,
        &target.host,
        port,
        t,
        mssp_on,
        capture,
    )
    .await;
    // D48: the telnet options the server offered, whenever a session took place.
    if let Some(o) = &options {
        let value = crate::db::identity::telnet_options_value(o);
        let kind = crate::db::identity::Kind::TelnetOptions;
        if let Err(e) = crate::db::identity::record(pool, target.id, kind, &value, now()).await {
            tracing::error!(app = %target.slug, error = %e, "recording telnet options");
        }
    }
    if capture {
        // 0.3.4: read the screen in the server's charset when it isn't UTF-8 (this probe's
        // MSSP CHARSET, the last one stored, or the directory's record).
        let mssp_vars = match &outcome {
            MetaOutcome::Mssp(m) => Some(&m.raw),
            _ => None,
        };
        let charset = crate::db::preview::charset_for(pool, target.id, mssp_vars)
            .await
            .unwrap_or(None);
        let result = crate::db::preview::Capture::from_read(screen.as_deref(), charset);
        if let Err(e) = crate::db::preview::record_capture(pool, target.id, now(), &result).await {
            tracing::error!(app = %target.slug, error = %e, "recording screen capture");
        }
    }
    if !mssp_on {
        return done;
    }
    match outcome {
        MetaOutcome::Mssp(m) => {
            if let Some(bad) = &m.players_rejected {
                tracing::warn!(app = %target.slug, value = %bad, "ignoring MSSP PLAYERS outside 0-100000");
            }
            if let Err(e) = dbp::record_meta(pool, target.id, now(), &m).await {
                tracing::error!(app = %target.slug, error = %e, "recording MSSP");
            }
        }
        MetaOutcome::NoMssp => tracing::debug!(app = %target.slug, "no MSSP offered"),
        MetaOutcome::Failed(kind, detail) => {
            tracing::debug!(app = %target.slug, %kind, %detail, "MSSP probe failed")
        }
    }
    done
}

/// The SSH identity read (D48): at most once a day for a live SSH app, the version line and
/// the host key from key exchange. Never authenticates.
async fn run_ssh_identity<R: Resolve>(
    pool: &SqlitePool,
    guard: &Guard<R>,
    target: &Target,
    port: u16,
) {
    use crate::db::identity::{self, Kind};
    if !identity::ssh_due(pool, target.id, now())
        .await
        .unwrap_or(false)
    {
        return;
    }
    if let Err(e) = identity::ssh_tried(pool, target.id, now()).await {
        tracing::error!(app = %target.slug, error = %e, "recording SSH identity attempt");
        return;
    }
    let Some(id) =
        crate::probe::ssh_identity::read(guard, &target.host, port, Duration::from_secs(10)).await
    else {
        return;
    };
    let mut values = vec![(Kind::SshVersion, id.version)];
    values.extend(id.host_key.map(|k| (Kind::SshHostKey, k)));
    for (kind, value) in values {
        if let Err(e) = identity::record(pool, target.id, kind, &value, now()).await {
            tracing::error!(app = %target.slug, error = %e, "recording SSH identity");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::probe::liveness::tests::{FAST, guard, server};
    use crate::probe::telnet_proto::{DO, IAC, SB, SE, WILL};
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn jitter_is_within_ten_percent() {
        for _ in 0..1000 {
            let j = jitter(Duration::from_secs(300)).as_secs_f64();
            assert!((270.0..=330.0).contains(&j), "{j}");
        }
    }

    async fn insert(pool: &SqlitePool, slug: &str, protocol: &str, port: u16, state: &str) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, created_at, updated_at, verify_started_at)
             VALUES (?, ?, 'mud', 'open', ?, '127.0.0.1', ?, ?, 0, 0, 0) RETURNING id",
        )
        .bind(slug)
        .bind(slug)
        .bind(protocol)
        .bind(i64::from(port))
        .bind(state)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn state_of(pool: &SqlitePool, id: i64) -> (String, Option<String>) {
        sqlx::query_as("SELECT state, state_reason FROM apps WHERE id = ?")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    fn settings() -> Settings {
        Settings {
            interval: Duration::from_secs(60),
            dormant_interval: Duration::from_secs(60),
            verify_gap: Duration::from_millis(200),
            meta_interval: Duration::from_secs(60),
            concurrency: 4,
            timeouts: Timeouts {
                overall: Duration::from_secs(4),
                ..FAST
            },
            meta_timeouts: MetaTimeouts {
                offer: Duration::from_millis(500),
                data: Duration::from_millis(500),
                capture: Duration::from_millis(500),
            },
            tick: Duration::from_millis(20),
            reload_every: Duration::from_millis(100),
            startup_spread: Duration::ZERO,
            first_aggregation: Duration::from_millis(1500),
        }
    }

    fn start(
        pool: &SqlitePool,
        settings: Settings,
    ) -> (tokio::task::JoinHandle<()>, Arc<AtomicI64>) {
        let heartbeat = Arc::new(AtomicI64::new(0));
        let sched = Scheduler {
            pool: pool.clone(),
            guard: Arc::new(guard()),
            settings,
            heartbeat: heartbeat.clone(),
            reload_now: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            endpoints: Arc::new(Endpoints::default()),
        };
        (tokio::spawn(sched.run()), heartbeat)
    }

    /// End to end against local fake servers: a talking telnet server goes live after
    /// 2 checks; a closed port gets rejected with a readable reason; an SSH port that
    /// speaks something else is rejected as a bad banner.
    #[tokio::test]
    async fn verifying_apps_go_live_or_get_rejected() {
        let pool = db::open_memory().await.unwrap();
        db::migrate(&pool).await.unwrap();

        let good = server(|mut s| async move {
            let _ = s.write_all(b"Welcome!\r\n").await;
            tokio::time::sleep(Duration::from_millis(500)).await;
        })
        .await;
        let wrong = server(|mut s| async move {
            let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
            tokio::time::sleep(Duration::from_millis(500)).await;
        })
        .await;
        let closed = {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            l.local_addr().unwrap().port()
        };

        let a = insert(&pool, "good", "telnet", good, "verifying").await;
        let b = insert(&pool, "closed", "telnet", closed, "verifying").await;
        let c = insert(&pool, "wrong", "ssh", wrong, "verifying").await;
        let (task, heartbeat) = start(&pool, settings());

        let deadline = Instant::now() + Duration::from_secs(25);
        loop {
            let states = [
                state_of(&pool, a).await.0,
                state_of(&pool, b).await.0,
                state_of(&pool, c).await.0,
            ];
            // The daily aggregation (asserted below) runs 1.5 s after the start, which can be
            // later than the last verdict: Linux refuses a closed port at once.
            let aggregated: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM daily_uptime")
                .fetch_one(&pool)
                .await
                .unwrap();
            if (states.iter().all(|s| s != "verifying") && aggregated > 0)
                || Instant::now() > deadline
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        task.abort();

        assert_eq!(state_of(&pool, a).await, ("live".to_string(), None));
        let (st, reason) = state_of(&pool, b).await;
        assert_eq!(st, "rejected");
        let reason = reason.unwrap();
        assert!(
            reason.starts_with("Couldn't connect to 127.0.0.1:")
                && reason.ends_with("the connection was refused."),
            "{reason}"
        );
        assert_eq!(
            state_of(&pool, c).await,
            (
                "rejected".into(),
                Some("The server answered, but not with an SSH greeting.".into())
            )
        );
        assert!(heartbeat.load(Ordering::Relaxed) > 0);

        let (status, failures): (String, i64) =
            sqlx::query_as("SELECT status, consecutive_failures FROM app_status WHERE app_id = ?")
                .bind(b)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!((status.as_str(), failures), ("down", 2));
        let transitions: Vec<(String, String)> = sqlx::query_as(
            "SELECT from_status, to_status FROM status_transitions WHERE app_id = ? ORDER BY id",
        )
        .bind(b)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            transitions,
            [
                ("unknown".into(), "degraded".into()),
                ("degraded".into(), "down".into())
            ]
        );
        let live_at: Option<i64> = sqlx::query_scalar("SELECT live_at FROM apps WHERE id = ?")
            .bind(a)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(live_at.is_some());
        let daily: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM daily_uptime")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(daily >= 1, "daily_uptime should have rows");
    }

    /// What a fake MUD saw: each connection's start time, kind and overlap.
    #[derive(Default)]
    struct Seen {
        active: usize,
        max_active: usize,
        liveness: Vec<Instant>,
        meta: Vec<Instant>,
    }

    /// A MUD that offers MSSP (PLAYERS=`players`), counts concurrent connections and tells
    /// liveness checks (which never send DO MSSP) from MSSP probes (which do).
    async fn counting_mud(players: &'static str) -> (u16, Arc<Mutex<Seen>>) {
        let seen = Arc::new(Mutex::new(Seen::default()));
        let s2 = seen.clone();
        let port = server(move |mut s| {
            let seen = s2.clone();
            async move {
                let started = Instant::now();
                {
                    let mut g = seen.lock().unwrap();
                    g.active += 1;
                    g.max_active = g.max_active.max(g.active);
                }
                let _ = s.write_all(&[IAC, WILL, 70]).await;
                let _ = s.write_all(b"Welcome to Countville\r\n").await;
                let mut got = Vec::new();
                let mut b = [0u8; 64];
                let until = Instant::now() + Duration::from_millis(800);
                let mut is_meta = false;
                while let Ok(Ok(n)) = tokio::time::timeout_at(until, s.read(&mut b)).await {
                    if n == 0 {
                        break;
                    }
                    got.extend_from_slice(&b[..n]);
                    if got.windows(3).any(|w| w == [IAC, DO, 70]) {
                        is_meta = true;
                        let mut sb = vec![IAC, SB, 70, 1];
                        sb.extend(b"PLAYERS");
                        sb.push(2);
                        sb.extend(players.as_bytes());
                        sb.extend([IAC, SE]);
                        let _ = s.write_all(&sb).await;
                        // Wait for the probe to hang up.
                        let _ =
                            tokio::time::timeout(Duration::from_millis(500), s.read(&mut b)).await;
                        break;
                    }
                }
                let mut g = seen.lock().unwrap();
                g.active -= 1;
                if is_meta {
                    g.meta.push(started)
                } else {
                    g.liveness.push(started)
                }
            }
        })
        .await;
        (port, seen)
    }

    fn min_gap(times: &[Instant]) -> Duration {
        let mut t = times.to_vec();
        t.sort();
        t.windows(2)
            .map(|w| w[1] - w[0])
            .min()
            .unwrap_or(Duration::MAX)
    }

    /// Politeness (M4 acceptance): liveness and MSSP never overlap on one host:port, and
    /// neither runs more often than its interval allows (± 10 % jitter).
    #[tokio::test]
    async fn one_connection_per_endpoint_and_intervals_respected() {
        let pool = db::open_memory().await.unwrap();
        db::migrate(&pool).await.unwrap();
        let (port, seen) = counting_mud("17").await;
        let id = insert(&pool, "countville", "telnet", port, "live").await;
        let interval = Duration::from_millis(500);
        let meta_interval = Duration::from_millis(900);
        let (task, _) = start(
            &pool,
            Settings {
                interval,
                meta_interval,
                timeouts: Timeouts {
                    overall: Duration::from_secs(2),
                    quiet: Duration::from_millis(100),
                },
                ..settings()
            },
        );
        tokio::time::sleep(Duration::from_millis(4500)).await;
        task.abort();
        tokio::time::sleep(Duration::from_millis(100)).await;

        {
            let g = seen.lock().unwrap();
            assert_eq!(
                g.max_active, 1,
                "never two connections to one host:port at once"
            );
            assert!(
                g.liveness.len() >= 4,
                "liveness ran {} times",
                g.liveness.len()
            );
            assert!(g.meta.len() >= 2, "MSSP ran {} times", g.meta.len());
            // ±10 % jitter, minus a tick of scheduling slack.
            assert!(
                min_gap(&g.liveness) >= interval.mul_f64(0.85),
                "liveness gap {:?}",
                min_gap(&g.liveness)
            );
            assert!(
                min_gap(&g.meta) >= meta_interval.mul_f64(0.85),
                "MSSP gap {:?}",
                min_gap(&g.meta)
            );
        }

        let players: Option<i64> =
            sqlx::query_scalar("SELECT players FROM app_meta WHERE app_id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(players, Some(17));
        let samples: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM player_samples WHERE app_id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(samples >= 2, "{samples} samples");
    }

    /// §8: one MSSP probe during verification, so app_meta is there when the app goes live.
    #[tokio::test]
    async fn verification_runs_one_mssp_probe() {
        let pool = db::open_memory().await.unwrap();
        db::migrate(&pool).await.unwrap();
        let (port, seen) = counting_mud("5").await;
        let id = insert(&pool, "newmud", "telnet", port, "verifying").await;
        let (task, _) = start(
            &pool,
            Settings {
                verify_gap: Duration::from_millis(600),
                timeouts: Timeouts {
                    overall: Duration::from_secs(2),
                    quiet: Duration::from_millis(100),
                },
                ..settings()
            },
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while state_of(&pool, id).await.0 == "verifying" && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // Keep running a while after going live: the verification-time probe must not be
        // followed by an immediate second one (the next is a full meta interval later).
        tokio::time::sleep(Duration::from_millis(1000)).await;
        task.abort();
        assert_eq!(state_of(&pool, id).await.0, "live");
        let players: Option<i64> =
            sqlx::query_scalar("SELECT players FROM app_meta WHERE app_id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(players, Some(5));
        assert_eq!(
            seen.lock().unwrap().meta.len(),
            1,
            "exactly one MSSP probe during verification"
        );
    }

    /// Flag 2: PLAYERS outside 0–100,000 is not stored (and is logged).
    #[tokio::test]
    async fn out_of_range_players_are_ignored() {
        let pool = db::open_memory().await.unwrap();
        db::migrate(&pool).await.unwrap();
        let (port, _seen) = counting_mud("999999").await;
        let id = insert(&pool, "liar", "telnet", port, "live").await;
        let (task, _) = start(
            &pool,
            Settings {
                timeouts: Timeouts {
                    overall: Duration::from_secs(2),
                    quiet: Duration::from_millis(100),
                },
                ..settings()
            },
        );
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM app_meta WHERE app_id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
            if n > 0 || Instant::now() > deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        task.abort();
        let players: Option<i64> =
            sqlx::query_scalar("SELECT players FROM app_meta WHERE app_id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(players, None);
        let samples: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM player_samples")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(samples, 0);
    }
}
