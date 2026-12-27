//! Counters logged every 5 minutes (SPEC §18): probes run/ok/failed by error kind, active
//! SSH/telnet sessions, submissions, and 429s. Process-wide atomics; each report covers the
//! 5 minutes since the previous one (counters are reset when reported). No IPs, no logins.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::domain::ErrorKind;

static PROBES_OK: AtomicU64 = AtomicU64::new(0);
static PROBES_FAILED: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
static SUBMISSIONS: AtomicU64 = AtomicU64::new(0);
static RATE_LIMITED: AtomicU64 = AtomicU64::new(0);
static BADGES: AtomicU64 = AtomicU64::new(0);
static PAGEVIEWS_SENT: AtomicU64 = AtomicU64::new(0);
static PAGEVIEWS_DROPPED: AtomicU64 = AtomicU64::new(0);

/// How often the counters are logged.
pub const REPORT_EVERY: Duration = Duration::from_secs(300);

fn kind_index(k: ErrorKind) -> usize {
    ErrorKind::ALL.iter().position(|x| *x == k).unwrap_or(7)
}

/// One liveness check finished.
pub fn probe(ok: bool, error: Option<ErrorKind>) {
    if ok {
        PROBES_OK.fetch_add(1, Ordering::Relaxed);
    } else {
        PROBES_FAILED[kind_index(error.unwrap_or(ErrorKind::Other))]
            .fetch_add(1, Ordering::Relaxed);
    }
}

/// A submission was created.
pub fn submission() {
    SUBMISSIONS.fetch_add(1, Ordering::Relaxed);
}

/// A request was refused by a rate limit (429).
pub fn rate_limited() {
    RATE_LIMITED.fetch_add(1, Ordering::Relaxed);
}

/// A status badge (SVG or JSON) was served (D42). A count only: nothing per request.
pub fn badge_served() {
    BADGES.fetch_add(1, Ordering::Relaxed);
}

/// Page views handed to GoatCounter (D60), and ones dropped (queue full, GoatCounter down or
/// refusing). Counts only: nothing per event is logged.
pub fn pageviews_sent(n: u64) {
    PAGEVIEWS_SENT.fetch_add(n, Ordering::Relaxed);
}

pub fn pageviews_dropped(n: u64) {
    PAGEVIEWS_DROPPED.fetch_add(n, Ordering::Relaxed);
}

/// One report's numbers, reset after reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub probes_ok: u64,
    pub probes_failed: Vec<(ErrorKind, u64)>,
    pub submissions: u64,
    pub rate_limited: u64,
    pub badges: u64,
    pub pageviews_sent: u64,
    pub pageviews_dropped: u64,
}

impl Report {
    pub fn probes_run(&self) -> u64 {
        self.probes_ok + self.probes_failed.iter().map(|(_, n)| n).sum::<u64>()
    }
}

/// Reads and resets the counters.
pub fn take() -> Report {
    Report {
        probes_ok: PROBES_OK.swap(0, Ordering::Relaxed),
        probes_failed: ErrorKind::ALL
            .iter()
            .map(|k| (*k, PROBES_FAILED[kind_index(*k)].swap(0, Ordering::Relaxed)))
            .filter(|(_, n)| *n > 0)
            .collect(),
        submissions: SUBMISSIONS.swap(0, Ordering::Relaxed),
        rate_limited: RATE_LIMITED.swap(0, Ordering::Relaxed),
        badges: BADGES.swap(0, Ordering::Relaxed),
        pageviews_sent: PAGEVIEWS_SENT.swap(0, Ordering::Relaxed),
        pageviews_dropped: PAGEVIEWS_DROPPED.swap(0, Ordering::Relaxed),
    }
}

/// Logs the counters every [`REPORT_EVERY`]. `sessions` reports the active SSH + telnet
/// sessions right now.
pub fn spawn(sessions: impl Fn() -> usize + Send + Sync + 'static) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(REPORT_EVERY);
        tick.tick().await; // the first tick is immediate
        loop {
            tick.tick().await;
            let r = take();
            let failed: String = r
                .probes_failed
                .iter()
                .map(|(k, n)| format!("{k}={n}"))
                .collect::<Vec<_>>()
                .join(",");
            tracing::info!(
                probes_run = r.probes_run(),
                probes_ok = r.probes_ok,
                probes_failed = %failed,
                sessions = sessions(),
                submissions = r.submissions,
                rate_limited = r.rate_limited,
                badges = r.badges,
                pageviews_sent = r.pageviews_sent,
                pageviews_dropped = r.pageviews_dropped,
                "counters (last 5 min)"
            );
        }
    });
}
