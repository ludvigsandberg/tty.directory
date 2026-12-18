//! Per-IP rate limits (SPEC §8, §14.3, §15). In-memory token buckets keyed by
//! `HMAC(daily salt, ip)`: raw IPs are never stored. The salt is derived from the session
//! key and the UTC day, so it rotates at midnight; buckets reset with it (D33).
//!
//! The client IP is the TCP peer, unless the peer is a trusted proxy, in which case it's the
//! right-most `X-Forwarded-For` entry that isn't itself a trusted proxy (D19).

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;

use axum::extract::ConnectInfo;
use axum::http::{Extensions, HeaderMap};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use crate::config::Limits;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    Submit,
    Like,
    Login,
    /// Claim verify attempts, keyed by claim (§9.1: 10 per claim per hour).
    Verify,
    /// `/listings.json` downloads per IP (D35).
    Export,
    /// Status badges per IP (D42). Their own, much larger bucket: GitHub's image proxy and
    /// shields.io fetch badges for every visitor of every README from a few addresses.
    Badge,
    /// History JSON and chart partials per IP (D44): one request per range click, or one
    /// per app for someone collecting every app's history.
    History,
    /// Text preview fragments per IP (D46): one per row the mouse enters, once per page.
    Preview,
}

/// §9.1: verify attempts per claim per hour.
pub const VERIFY_PER_HOUR: u32 = 10;
/// D35: `/listings.json` downloads per IP per hour. The file changes at most every minute.
pub const EXPORT_PER_HOUR: u32 = 60;
/// D42: badge requests per IP per hour (rendered from memory, so this only stops abuse).
pub const BADGE_PER_HOUR: u32 = 3600;
/// D44: history JSON and chart partials per IP per hour. Enough to fetch every app's
/// history in an hour at 500 apps; each answer is cached for a minute.
pub const HISTORY_PER_HOUR: u32 = 600;
/// D46: text preview fragments per IP per hour. The fetch starts when the mouse enters a
/// row (no dwell), so sweeping the whole list (~500 rows) a few times, or a few people
/// behind one address, must fit; each answer is cached by the browser for 5 minutes and by
/// the page for its lifetime, and rendered from one small row, so this only stops abuse.
/// The bucket holds an hour's worth, so a burst never hits it.
pub const PREVIEW_PER_HOUR: u32 = 3600;

impl Action {
    fn per_hour(self, l: &Limits) -> u32 {
        match self {
            Action::Submit => l.submit_per_hour,
            Action::Like => l.like_per_hour,
            Action::Login => l.login_per_hour,
            Action::Verify => VERIFY_PER_HOUR,
            Action::Export => EXPORT_PER_HOUR,
            Action::Badge => BADGE_PER_HOUR,
            Action::History => HISTORY_PER_HOUR,
            Action::Preview => PREVIEW_PER_HOUR,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens: f64,
    /// Unix seconds (fractional) of the last refill.
    at: f64,
}

struct Inner {
    day: i64,
    salt: [u8; 32],
    buckets: HashMap<(Action, [u8; 32]), Bucket>,
}

pub struct RateLimiter {
    key: Vec<u8>,
    limits: Limits,
    inner: Mutex<Inner>,
}

/// Over the limit: try again after this many seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryAfter(pub u64);

/// Buckets kept before idle ones are pruned.
const PRUNE_ABOVE: usize = 50_000;

impl RateLimiter {
    pub fn new(key: &[u8], limits: Limits) -> RateLimiter {
        RateLimiter {
            key: key.to_vec(),
            limits,
            inner: Mutex::new(Inner {
                day: i64::MIN,
                salt: [0; 32],
                buckets: HashMap::new(),
            }),
        }
    }

    fn hmac(key: &[u8], data: &[u8]) -> [u8; 32] {
        let mut m =
            <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("HMAC takes any key length");
        m.update(data);
        m.finalize().into_bytes().into()
    }

    /// Takes one token for `action` from `ip`'s bucket at time `now` (unix seconds).
    pub fn check(&self, action: Action, ip: IpAddr, now: f64) -> Result<(), RetryAfter> {
        self.check_key(action, &ip.to_string(), now)
    }

    /// Takes one token for `action` from the bucket of `key` (an IP, or `claim:<id>`).
    /// Keys are HMAC'd like IPs, so no raw key is kept.
    pub fn check_key(&self, action: Action, key: &str, now: f64) -> Result<(), RetryAfter> {
        let per_hour = f64::from(action.per_hour(&self.limits));
        let rate = per_hour / 3600.0;
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let day = (now as i64).div_euclid(86400);
        if day != g.day {
            g.day = day;
            g.salt = Self::hmac(&self.key, format!("rate-limit salt {day}").as_bytes());
            g.buckets.clear();
        }
        let id = Self::hmac(&g.salt, key.as_bytes());
        if g.buckets.len() > PRUNE_ABOVE {
            // Full buckets carry no information; drop them.
            g.buckets
                .retain(|_, b| b.tokens + (now - b.at) * rate < per_hour);
        }
        let b = g.buckets.entry((action, id)).or_insert(Bucket {
            tokens: per_hour,
            at: now,
        });
        b.tokens = (b.tokens + (now - b.at).max(0.0) * rate).min(per_hour);
        b.at = now;
        if b.tokens >= 1.0 {
            b.tokens -= 1.0;
            Ok(())
        } else {
            crate::metrics::rate_limited();
            Err(RetryAfter(((1.0 - b.tokens) / rate).ceil().max(1.0) as u64))
        }
    }
}

/// The client IP for a request (D19).
pub fn client_ip(extensions: &Extensions, headers: &HeaderMap, trusted: &[IpAddr]) -> IpAddr {
    let peer = extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip())
        .unwrap_or(IpAddr::from([0, 0, 0, 0]));
    if !trusted.contains(&peer) {
        return peer;
    }
    let forwarded: Vec<IpAddr> = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    forwarded
        .into_iter()
        .rev()
        .find(|ip| !trusted.contains(ip))
        .unwrap_or(peer)
}

/// "3 minutes", "1 hour" for a retry message.
pub fn retry_text(secs: u64) -> String {
    let m = secs.div_ceil(60);
    if m < 60 {
        if m == 1 {
            "1 minute".into()
        } else {
            format!("{m} minutes")
        }
    } else {
        let h = m.div_ceil(60);
        if h == 1 {
            "1 hour".into()
        } else {
            format!("{h} hours")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(n: u32) -> Limits {
        Limits {
            submit_per_hour: n,
            like_per_hour: n,
            login_per_hour: n,
            ..Limits::default()
        }
    }

    #[test]
    fn bucket_empties_and_refills() {
        let l = RateLimiter::new(b"k", limits(3));
        let ip: IpAddr = "203.0.113.9".parse().unwrap();
        let t = 1_000_000.0;
        for _ in 0..3 {
            assert!(l.check(Action::Submit, ip, t).is_ok());
        }
        let RetryAfter(wait) = l.check(Action::Submit, ip, t).unwrap_err();
        assert_eq!(wait, 1200, "3/h: one token every 20 minutes");
        // Other actions and other IPs have their own buckets.
        assert!(l.check(Action::Like, ip, t).is_ok());
        assert!(
            l.check(Action::Submit, "203.0.113.10".parse().unwrap(), t)
                .is_ok()
        );
        // 20 minutes later one more is allowed.
        assert!(l.check(Action::Submit, ip, t + 1200.0).is_ok());
        assert!(l.check(Action::Submit, ip, t + 1200.0).is_err());
    }

    #[test]
    fn buckets_reset_when_the_salt_rotates() {
        let l = RateLimiter::new(b"k", limits(1));
        let ip: IpAddr = "203.0.113.9".parse().unwrap();
        let before_midnight = 86400.0 * 20_000.0 - 1.0;
        assert!(l.check(Action::Login, ip, before_midnight).is_ok());
        assert!(l.check(Action::Login, ip, before_midnight).is_err());
        assert!(l.check(Action::Login, ip, before_midnight + 2.0).is_ok());
    }

    #[test]
    fn client_ip_honours_only_trusted_proxies() {
        let mut ext = Extensions::new();
        let proxy: IpAddr = "10.0.0.2".parse().unwrap();
        ext.insert(ConnectInfo(SocketAddr::new(proxy, 5000)));
        let mut h = HeaderMap::new();
        h.insert(
            "x-forwarded-for",
            "1.2.3.4, 198.51.100.7, 10.0.0.2".parse().unwrap(),
        );
        // Peer isn't trusted: XFF is ignored.
        assert_eq!(client_ip(&ext, &h, &[]), proxy);
        // Peer is trusted: right-most untrusted entry.
        assert_eq!(
            client_ip(&ext, &h, &[proxy]),
            "198.51.100.7".parse::<IpAddr>().unwrap()
        );
        // Garbage XFF falls back to the peer.
        h.insert("x-forwarded-for", "nonsense".parse().unwrap());
        assert_eq!(client_ip(&ext, &h, &[proxy]), proxy);
    }

    #[test]
    fn retry_texts() {
        assert_eq!(retry_text(30), "1 minute");
        assert_eq!(retry_text(1200), "20 minutes");
        assert_eq!(retry_text(3600), "1 hour");
        assert_eq!(retry_text(3601 + 3600), "3 hours");
    }
}
