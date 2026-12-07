//! Status machine and verification decisions (SPEC §5). Pure.

use super::Status;

/// Status and consecutive-failure count after one check (SPEC §5):
/// any success → up; 1 consecutive failure → degraded; 2+ → down.
pub fn next_status(consecutive_failures: i64, ok: bool) -> (Status, i64) {
    if ok {
        (Status::Up, 0)
    } else {
        let n = consecutive_failures.max(0) + 1;
        (
            if n == 1 {
                Status::Degraded
            } else {
                Status::Down
            },
            n,
        )
    }
}

/// Number of liveness checks in a verification round, and how many must pass (D16).
pub const VERIFY_CHECKS: usize = 3;
pub const VERIFY_NEEDED: usize = 2;
/// Spacing between verification checks (~2 minutes, §5).
pub const VERIFY_GAP_SECS: u64 = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Pending,
    Pass,
    Fail,
}

/// Decides a verification round from its check results in order (only the first
/// [`VERIFY_CHECKS`] count). Decides as soon as the result is certain.
pub fn verdict(results: &[bool]) -> Verdict {
    let r = &results[..results.len().min(VERIFY_CHECKS)];
    let ok = r.iter().filter(|x| **x).count();
    let failed = r.len() - ok;
    if ok >= VERIFY_NEEDED {
        Verdict::Pass
    } else if failed > VERIFY_CHECKS - VERIFY_NEEDED {
        Verdict::Fail
    } else {
        Verdict::Pending
    }
}

/// Live apps that have been down continuously this long become dormant (§5).
pub const DORMANT_AFTER_SECS: i64 = 14 * 86400;
/// Dormant apps are checked this often instead of the normal interval (§6.1).
pub const DORMANT_INTERVAL_SECS: u64 = 6 * 3600;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_machine() {
        assert_eq!(next_status(0, true), (Status::Up, 0));
        assert_eq!(next_status(5, true), (Status::Up, 0));
        assert_eq!(next_status(0, false), (Status::Degraded, 1));
        assert_eq!(next_status(1, false), (Status::Down, 2));
        assert_eq!(next_status(7, false), (Status::Down, 8));
    }

    #[test]
    fn verdicts() {
        use Verdict::*;
        assert_eq!(verdict(&[]), Pending);
        assert_eq!(verdict(&[true]), Pending);
        assert_eq!(verdict(&[false]), Pending);
        assert_eq!(verdict(&[true, true]), Pass); // decided early
        assert_eq!(verdict(&[false, false]), Fail); // decided early
        assert_eq!(verdict(&[true, false]), Pending);
        assert_eq!(verdict(&[true, false, true]), Pass);
        assert_eq!(verdict(&[false, true, false]), Fail);
        assert_eq!(verdict(&[false, true, true]), Pass);
        // Extra results beyond the round don't change the outcome.
        assert_eq!(verdict(&[false, true, false, true, true]), Fail);
    }
}
