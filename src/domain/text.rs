//! Small display formatters shared by web and terminal output. Pure.

/// `1284` → `"1,284"`.
pub fn thousands(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if n < 0 {
        out.push('-');
    }
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Relative time for `then` seen at `now`: "just now", "4 min ago", "3 h ago", "2 days ago".
pub fn ago(then: i64, now: i64) -> String {
    let d = (now - then).max(0);
    match d {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", d / 60),
        3600..86400 => format!("{} h ago", d / 3600),
        _ => {
            let days = d / 86400;
            if days == 1 {
                "1 day ago".into()
            } else {
                format!("{days} days ago")
            }
        }
    }
}

/// A span for "up for …" / "down for …" (D28): "1 min" (minimum), "42 min", "2 h 10 min",
/// "3 h", "1 day", "12 days".
pub fn span(secs: i64) -> String {
    let s = secs.max(60);
    if s < 3600 {
        format!("{} min", s / 60)
    } else if s < 86400 {
        let (h, m) = (s / 3600, (s % 3600) / 60);
        if m == 0 {
            format!("{h} h")
        } else {
            format!("{h} h {m} min")
        }
    } else {
        let d = s / 86400;
        if d == 1 {
            "1 day".into()
        } else {
            format!("{d} days")
        }
    }
}

/// `(year, month, day, hour, minute, second)` in UTC for unix seconds.
fn civil(unix: i64) -> (i64, i64, i64, i64, i64, i64) {
    let days = unix.div_euclid(86400);
    let secs = unix.rem_euclid(86400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d, secs / 3600, (secs % 3600) / 60, secs % 60)
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Parses an RFC 3339 UTC timestamp as GitHub sends it (`2011-01-25T18:44:36Z`) into unix
/// seconds. Only the `Z` form; anything else is `None`.
pub fn parse_rfc3339_utc(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'Z'
    {
        return None;
    }
    let n = |r: std::ops::Range<usize>| -> Option<i64> {
        let t = &s[r];
        t.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| t.parse().ok())?
    };
    let (y, mo, d, h, mi, sec) = (
        n(0..4)?,
        n(5..7)?,
        n(8..10)?,
        n(11..13)?,
        n(14..16)?,
        n(17..19)?,
    );
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    Some(days_from_civil(y, mo, d) * 86400 + h * 3600 + mi * 60 + sec)
}

/// RFC 3339 UTC, for `datetime` attributes and Atom: `2026-11-22T14:05:00Z`.
pub fn rfc3339(unix: i64) -> String {
    let (y, mo, d, h, mi, s) = civil(unix);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

/// Exact human UTC timestamp for `title` attributes: `2026-11-22 14:05 UTC`.
pub fn utc_stamp(unix: i64) -> String {
    let (y, mo, d, h, mi, _) = civil(unix);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02} UTC")
}

/// UTC calendar date `YYYY-MM-DD` for unix seconds (civil-from-days, Howard Hinnant).
pub fn ymd(unix: i64) -> String {
    let days = unix.div_euclid(86400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Unix seconds at the start of a `YYYY-MM-DD` UTC day; `None` if it isn't one.
pub fn parse_ymd(s: &str) -> Option<i64> {
    parse_rfc3339_utc(&format!("{s}T00:00:00Z")).filter(|t| ymd(*t) == s)
}

/// Start (unix seconds) of the UTC month containing `unix`.
pub fn month_start(unix: i64) -> i64 {
    let (y, m, ..) = civil(unix);
    days_from_civil(y, m, 1) * 86400
}

/// Start of the UTC month `n` months after the one starting at or containing `unix`.
pub fn add_months(unix: i64, n: i64) -> i64 {
    let (y, m, ..) = civil(unix);
    let k = y * 12 + (m - 1) + n;
    days_from_civil(k.div_euclid(12), k.rem_euclid(12) + 1, 1) * 86400
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// A short UTC date for chart notes: `13 Dec 2026`.
pub fn short_date(unix: i64) -> String {
    let (y, m, d, ..) = civil(unix);
    format!("{d} {} {y}", MONTHS[(m - 1) as usize])
}

/// A UTC month for chart labels: `Dec 2026`.
pub fn month_year(unix: i64) -> String {
    let (y, m, ..) = civil(unix);
    format!("{} {y}", MONTHS[(m - 1) as usize])
}

/// One decimal, e.g. `99.4`. Values that would round to 100.0 but aren't 100 show `99.9`,
/// so "100%" always means no failed checks.
pub fn percent(p: f64) -> String {
    let p = p.clamp(0.0, 100.0);
    if (99.95..100.0).contains(&p) {
        "99.9".into()
    } else {
        format!("{p:.1}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans() {
        assert_eq!(span(0), "1 min");
        assert_eq!(span(59), "1 min");
        assert_eq!(span(42 * 60 + 5), "42 min");
        assert_eq!(span(3 * 3600), "3 h");
        assert_eq!(span(2 * 3600 + 10 * 60 + 30), "2 h 10 min");
        assert_eq!(span(86400 + 5), "1 day");
        assert_eq!(span(12 * 86400 + 7 * 3600), "12 days");
    }

    #[test]
    fn timestamps() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(
            rfc3339(1_795_305_600 + 14 * 3600 + 5 * 60 + 9),
            "2026-11-22T14:05:09Z"
        );
        assert_eq!(
            utc_stamp(1_795_305_600 + 14 * 3600 + 5 * 60 + 9),
            "2026-11-22 14:05 UTC"
        );
        assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
        // Round trip, and GitHub's format.
        for t in [0, 951_782_400, 1_295_981_076, 1_795_305_600 + 50_709] {
            assert_eq!(parse_rfc3339_utc(&rfc3339(t)), Some(t));
        }
        assert_eq!(
            parse_rfc3339_utc("2011-01-25T18:44:36Z"),
            Some(1_295_981_076)
        );
        for bad in [
            "2011-01-25 18:44:36Z",
            "2011-13-25T18:44:36Z",
            "2011-01-25T18:44:36+01:00",
            "",
            "x",
        ] {
            assert_eq!(parse_rfc3339_utc(bad), None, "{bad}");
        }
    }

    #[test]
    fn thousands_sep() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1284), "1,284");
        assert_eq!(thousands(1_000_000), "1,000,000");
        assert_eq!(thousands(-1234), "-1,234");
    }

    #[test]
    fn ago_buckets() {
        assert_eq!(ago(100, 100), "just now");
        assert_eq!(ago(0, 125), "2 min ago");
        assert_eq!(ago(0, 3 * 3600 + 5), "3 h ago");
        assert_eq!(ago(0, 86400 + 1), "1 day ago");
        assert_eq!(ago(0, 9 * 86400), "9 days ago");
        assert_eq!(ago(10, 0), "just now");
    }

    #[test]
    fn dates() {
        assert_eq!(ymd(0), "1970-01-01");
        assert_eq!(ymd(951_782_400), "2000-02-29");
        assert_eq!(ymd(1_795_305_600), "2026-11-22");
        assert_eq!(ymd(-86400), "1969-12-31");
    }

    #[test]
    fn calendar_helpers() {
        // 2026-11-22 14:05:09 UTC
        let t = 1_795_305_600 + 50_709;
        assert_eq!(parse_ymd("2026-11-22"), Some(1_795_305_600));
        assert_eq!(parse_ymd("2026-02-30"), None, "not a real day");
        assert_eq!(parse_ymd("2026-11-22x"), None);
        assert_eq!(ymd(month_start(t)), "2026-11-01");
        assert_eq!(ymd(add_months(t, 1)), "2026-12-01");
        assert_eq!(ymd(add_months(t, 2)), "2027-01-01");
        assert_eq!(ymd(add_months(t, -11)), "2025-12-01");
        assert_eq!(ymd(add_months(t, -23)), "2024-12-01");
        assert_eq!(short_date(t), "22 Nov 2026");
        assert_eq!(month_year(t), "Nov 2026");
    }

    #[test]
    fn percents() {
        assert_eq!(percent(99.44), "99.4");
        assert_eq!(percent(99.97), "99.9");
        assert_eq!(percent(100.0), "100.0");
        assert_eq!(percent(0.0), "0.0");
    }
}
