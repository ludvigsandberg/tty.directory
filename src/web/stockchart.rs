//! Geometry for the stock-chart style history charts (D45): the y range, round tick values,
//! UTC time ticks and the change over a range. Pure: no HTML. Rendering is in `chart.rs`.

use crate::domain::history::{DAY, HOUR, Range};
use crate::domain::text::{
    add_months, month_start, month_year, short_date, thousands, utc_stamp, ymd,
};

/// Padding above and below the data, as a share of its span.
pub const PAD: f64 = 0.08;

/// The y range for values `min..=max`: padded by [`PAD`], and from zero when the data is
/// near zero (its low is under 5 % of its high, or the padding would go below zero). A flat
/// line gets a span of 10 % of its value (at least 1).
pub fn y_domain(min: i64, max: i64) -> (f64, f64) {
    let (min, max) = (min as f64, max.max(min) as f64);
    let span = if max > min {
        max - min
    } else {
        (max.abs() * 0.1).max(1.0)
    };
    let mut lo = min - span * PAD;
    let hi = max + span * PAD;
    if lo <= 0.0 || min <= max * 0.05 {
        lo = 0.0;
    }
    (lo, hi.max(lo + 1.0))
}

/// Round tick values inside `[lo, hi]`: the smallest step of 1, 2, 2.5 or 5 × 10ⁿ (whole
/// numbers only) that gives at most `max` ticks.
pub fn nice_ticks(lo: f64, hi: f64, max: usize) -> Vec<i64> {
    let max = max.max(2);
    let span = (hi - lo).max(1.0);
    let mut exp = (span / max as f64).log10().floor() as i32 - 1;
    loop {
        for m in [1.0, 2.0, 2.5, 5.0] {
            let step = m * 10f64.powi(exp);
            if step < 1.0 || step.fract() != 0.0 {
                continue;
            }
            let first = (lo / step).ceil() * step;
            let n = ((hi - first) / step).floor() as i64 + 1;
            if n >= 1 && n as usize <= max {
                return (0..n).map(|i| (first + i as f64 * step) as i64).collect();
            }
        }
        exp += 1;
    }
}

/// A time tick interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Every {
    Secs(i64),
    Months(i64),
}

const INTERVALS: [Every; 16] = [
    Every::Secs(HOUR),
    Every::Secs(2 * HOUR),
    Every::Secs(3 * HOUR),
    Every::Secs(4 * HOUR),
    Every::Secs(6 * HOUR),
    Every::Secs(12 * HOUR),
    Every::Secs(DAY),
    Every::Secs(2 * DAY),
    Every::Secs(4 * DAY),
    Every::Secs(7 * DAY),
    Every::Secs(14 * DAY),
    Every::Months(1),
    Every::Months(2),
    Every::Months(3),
    Every::Months(6),
    Every::Months(12),
];

fn month_of(t: i64) -> i64 {
    ymd(t)[5..7].parse().unwrap_or(1)
}

fn ticks_for(e: Every, start: i64, end: i64) -> Vec<i64> {
    match e {
        Every::Secs(s) => {
            let first = start.div_euclid(s) * s + if start.rem_euclid(s) == 0 { 0 } else { s };
            (0..)
                .map(|i| first + i * s)
                .take_while(|t| *t <= end)
                .collect()
        }
        Every::Months(n) => {
            let mut m = month_start(start);
            if m < start {
                m = add_months(m, 1);
            }
            while (month_of(m) - 1) % n != 0 {
                m = add_months(m, 1);
            }
            let mut out = Vec::new();
            while m <= end {
                out.push(m);
                m = add_months(m, n);
            }
            out
        }
    }
}

/// How a tick's time is written: `HH:MM` within a day, `D MMM` for days, `MMM YYYY` for
/// months. All UTC.
fn tick_label(t: i64, e: Every, range: Range) -> String {
    match e {
        Every::Secs(s) if s < DAY => utc_stamp(t)[11..16].to_string(),
        Every::Months(_) if range == Range::All => month_year(t),
        _ => {
            let d = short_date(t);
            d.rsplit_once(' ')
                .map(|(dm, _)| dm.to_string())
                .unwrap_or(d)
        }
    }
}

/// Up to `max` time ticks in `[start, end]` at a round UTC interval (hours, days, weeks or
/// calendar months), each with its label. The smallest interval that gives at most one
/// tick too many wins, and then the earliest tick goes: 6 of 7 half-years reads better than
/// 3 years.
pub fn time_ticks(start: i64, end: i64, range: Range, max: usize) -> Vec<(i64, String)> {
    let max = max.max(2);
    let pick = INTERVALS
        .iter()
        .copied()
        .find(|e| ticks_for(*e, start, end).len() <= max + 1)
        .unwrap_or(Every::Months(12));
    let mut t = ticks_for(pick, start, end);
    if t.len() > max {
        t.drain(..t.len() - max);
    }
    t.into_iter()
        .map(|t| (t, tick_label(t, pick, range)))
        .collect()
}

/// The change from the first value in a range to the latest: `("+212 (+19.8%)", "up")`,
/// `("−35 (−3.2%)", "down")` or `("±0", "flat")`. No percentage from a first value of 0.
pub fn change(first: i64, last: i64) -> (String, &'static str) {
    let d = last - first;
    if d == 0 {
        return ("±0".into(), "flat");
    }
    let sign = if d > 0 { "+" } else { "\u{2212}" };
    let pct = if first != 0 {
        format!(
            " ({sign}{:.1}%)",
            d.unsigned_abs() as f64 * 100.0 / first.unsigned_abs() as f64
        )
    } else {
        String::new()
    };
    (
        format!("{sign}{}{pct}", thousands(d.abs())),
        if d > 0 { "up" } else { "down" },
    )
}

/// `t` as a share of `[start, end]`, clamped to 0..=1.
pub fn x_frac(t: i64, start: i64, end: i64) -> f64 {
    ((t - start) as f64 / (end - start).max(1) as f64).clamp(0.0, 1.0)
}

/// `v` as a share of the plot height from the top, for the y range `(lo, hi)`.
pub fn y_frac(v: i64, lo: f64, hi: f64) -> f64 {
    ((hi - v as f64) / (hi - lo).max(1e-9)).clamp(0.0, 1.0)
}

/// A percentage for an SVG attribute, e.g. `37.512%`.
pub fn pct(f: f64) -> String {
    format!("{:.3}%", f * 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::text::parse_ymd;

    #[test]
    fn y_range_pads_and_only_starts_at_zero_near_zero() {
        // 1,048..1,312: 8 % of 264 either side.
        let (lo, hi) = y_domain(1048, 1312);
        assert!(
            (lo - 1026.88).abs() < 0.01 && (hi - 1333.12).abs() < 0.01,
            "{lo} {hi}"
        );
        // Near zero: from zero.
        assert_eq!(y_domain(2, 90).0, 0.0);
        assert_eq!(y_domain(0, 10).0, 0.0);
        // Flat: a span of 10 % around the value.
        let (lo, hi) = y_domain(500, 500);
        assert!(
            lo > 490.0 && lo < 500.0 && hi > 500.0 && hi < 510.0,
            "{lo} {hi}"
        );
        // All zero: 0..1, never an empty range.
        assert_eq!(y_domain(0, 0), (0.0, 1.0));
    }

    #[test]
    fn round_ticks() {
        let (lo, hi) = y_domain(1048, 1312);
        let t = nice_ticks(lo, hi, 5);
        assert!(t.len() >= 3 && t.len() <= 5, "{t:?}");
        assert!(
            t.windows(2).all(|w| w[1] - w[0] == t[1] - t[0]),
            "even steps {t:?}"
        );
        assert!(t.iter().all(|v| v % 50 == 0), "round values {t:?}");
        assert!(t.iter().all(|v| (*v as f64) >= lo && (*v as f64) <= hi));
        // Small counts: whole numbers only.
        assert_eq!(nice_ticks(0.0, 3.2, 5), [0, 1, 2, 3]);
        assert_eq!(nice_ticks(0.0, 1.0, 5), [0, 1]);
        // Compact: at most 3.
        assert!(nice_ticks(lo, hi, 3).len() <= 3);
        // Large values.
        let t = nice_ticks(0.0, 108_000.0, 5);
        assert_eq!(t, [0, 25_000, 50_000, 75_000, 100_000]);
    }

    #[test]
    fn time_ticks_per_range() {
        // 2026-12-17 14:20 UTC
        let now = parse_ymd("2026-12-17").unwrap() + 14 * HOUR + 20 * 60;
        let labels = |r: Range, start: i64, max: usize| {
            time_ticks(start, now, r, max)
                .into_iter()
                .map(|x| x.1)
                .collect::<Vec<_>>()
        };
        // 4-hour ticks on multiples of 4 UTC.
        assert_eq!(
            labels(Range::Day, now - DAY, 6),
            ["16:00", "20:00", "00:00", "04:00", "08:00", "12:00"]
        );
        // Compact: 6-hour ticks are 4, one too many; the earliest goes.
        assert_eq!(
            labels(Range::Day, now - DAY, 3),
            ["00:00", "06:00", "12:00"]
        );
        // Daily ticks are 7, one too many: the earliest goes.
        assert_eq!(
            labels(Range::Week, now - 7 * DAY, 6),
            ["12 Dec", "13 Dec", "14 Dec", "15 Dec", "16 Dec", "17 Dec"]
        );
        let m = labels(Range::Month, now - 30 * DAY, 6);
        assert!(
            m.len() >= 4
                && m.len() <= 6
                && m.iter().all(|l| l.ends_with("Nov") || l.ends_with("Dec")),
            "{m:?}"
        );
        let y = labels(Range::Year, now - 365 * DAY, 6);
        // Every 2 months, from January (multi-month ticks start on Jan, Mar, … / Apr, Jul, …).
        assert_eq!(y, ["1 Jan", "1 Mar", "1 May", "1 Jul", "1 Sep", "1 Nov"]);
        let all = labels(Range::All, parse_ymd("2023-05-03").unwrap(), 6);
        // Half-years are 7 from Jul 2023: the earliest goes.
        assert_eq!(
            all,
            [
                "Jan 2024", "Jul 2024", "Jan 2025", "Jul 2025", "Jan 2026", "Jul 2026"
            ]
        );
        // Every tick is inside the span and at most `max`.
        for r in Range::ALL {
            let t = time_ticks(now - 30 * DAY, now, r, 4);
            assert!(t.len() <= 4 && t.iter().all(|x| x.0 >= now - 30 * DAY && x.0 <= now));
        }
    }

    #[test]
    fn changes() {
        assert_eq!(change(1072, 1284), ("+212 (+19.8%)".into(), "up"));
        assert_eq!(
            change(1100, 1065),
            ("\u{2212}35 (\u{2212}3.2%)".into(), "down")
        );
        assert_eq!(change(40, 40), ("±0".into(), "flat"));
        assert_eq!(change(0, 12), ("+12".into(), "up"));
        assert_eq!(change(10_000, 12_500), ("+2,500 (+25.0%)".into(), "up"));
    }

    #[test]
    fn fractions() {
        assert_eq!(x_frac(5, 0, 10), 0.5);
        assert_eq!(x_frac(-5, 0, 10), 0.0);
        assert_eq!(y_frac(100, 0.0, 100.0), 0.0, "the top");
        assert_eq!(y_frac(0, 0.0, 100.0), 1.0, "the bottom");
        assert_eq!(pct(0.375), "37.500%");
    }
}
