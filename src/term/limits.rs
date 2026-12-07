//! Session limits shared by the SSH and telnet interfaces (SPEC §13): at most 10 concurrent
//! sessions per IP and 500 in total. A [`Permit`] holds one slot until dropped.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const PER_IP: usize = 10;
pub const TOTAL: usize = 500;
pub const IDLE: Duration = Duration::from_secs(10 * 60);
pub const MAX_SESSION: Duration = Duration::from_secs(2 * 3600);
/// Longest input line, in bytes (§13).
pub const MAX_LINE: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    PerIp,
    Total,
}

impl Refused {
    /// One line for the client, then the connection closes.
    pub fn message(self) -> &'static str {
        match self {
            Refused::PerIp => {
                "Too many connections from your address right now. Close one and try again."
            }
            Refused::Total => "tty.directory is at capacity right now. Try again in a minute.",
        }
    }
}

#[derive(Debug, Default)]
struct Counts {
    total: usize,
    per_ip: HashMap<IpAddr, usize>,
}

#[derive(Debug, Clone)]
pub struct Limiter {
    per_ip: usize,
    total: usize,
    counts: Arc<Mutex<Counts>>,
}

impl Default for Limiter {
    fn default() -> Self {
        Limiter::new(PER_IP, TOTAL)
    }
}

impl Limiter {
    pub fn new(per_ip: usize, total: usize) -> Limiter {
        Limiter {
            per_ip,
            total,
            counts: Arc::new(Mutex::new(Counts::default())),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Counts> {
        self.counts.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn try_acquire(&self, ip: IpAddr) -> Result<Permit, Refused> {
        let mut c = self.lock();
        if c.total >= self.total {
            return Err(Refused::Total);
        }
        let n = c.per_ip.entry(ip).or_insert(0);
        if *n >= self.per_ip {
            return Err(Refused::PerIp);
        }
        *n += 1;
        c.total += 1;
        Ok(Permit {
            ip,
            limiter: self.clone(),
        })
    }

    pub fn active(&self) -> usize {
        self.lock().total
    }
}

/// One session slot; released when dropped.
#[derive(Debug)]
pub struct Permit {
    ip: IpAddr,
    limiter: Limiter,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut c = self.limiter.lock();
        c.total = c.total.saturating_sub(1);
        if let Some(n) = c.per_ip.get_mut(&self.ip) {
            *n -= 1;
            if *n == 0 {
                c.per_ip.remove(&self.ip);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_ip_and_total() {
        let l = Limiter::new(2, 3);
        let a: IpAddr = "192.0.2.1".parse().unwrap();
        let b: IpAddr = "192.0.2.2".parse().unwrap();
        let p1 = l.try_acquire(a).unwrap();
        let _p2 = l.try_acquire(a).unwrap();
        assert_eq!(l.try_acquire(a).unwrap_err(), Refused::PerIp);
        let _p3 = l.try_acquire(b).unwrap();
        assert_eq!(l.try_acquire(b).unwrap_err(), Refused::Total);
        drop(p1);
        assert_eq!(l.active(), 2);
        assert!(l.try_acquire(a).is_ok(), "a slot frees on drop");
    }
}
