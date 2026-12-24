//! The expanded listing's history chart (0.3.0): ranges, which of them to offer, and the
//! buckets plotted for each. Pure: the loader (`db::chart`) supplies the rows.
//!
//! * 24h: every player sample, uptime per hour (from the raw checks).
//! * 7d: players and uptime per hour (raw rows, bucketed).
//! * 30d, 1y: per UTC day (the daily tables).
//! * All: per day, or per 7-day week when that would be more than [`MAX_POINTS`] days.
//!
//! Averages are always sum / samples over the whole bucket, never an average of averages.

use crate::domain::text::ymd;

const HOUR: i64 = 3600;
const DAY: i64 = 86400;

/// More daily points than this, and "All" is bucketed by week.
pub const MAX_POINTS: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Range {
    #[default]
    Day,
    Week,
    Month,
    Year,
    All,
}

impl Range {
    pub const ALL: [Range; 5] = [
        Range::Day,
        Range::Week,
        Range::Month,
        Range::Year,
        Range::All,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Range::Day => "24h",
            Range::Week => "7d",
            Range::Month => "30d",
            Range::Year => "1y",
            Range::All => "all",
        }
    }

    /// Unknown values are `None`: the caller falls back to the default (24h).
    pub fn parse(s: &str) -> Option<Range> {
        Range::ALL.into_iter().find(|r| r.as_str() == s)
    }

    /// The link text in the range picker.
    pub fn link(self) -> &'static str {
        match self {
            Range::Day => "24h",
            Range::Week => "7d",
            Range::Month => "30d",
            Range::Year => "1y",
            Range::All => "All",
        }
    }

    /// The span in the chart's label ("Players · 7 days").
    pub fn label(self) -> &'static str {
        match self {
            Range::Day => "24 h",
            Range::Week => "7 days",
            Range::Month => "30 days",
            Range::Year => "1 year",
            Range::All => "all time",
        }
    }

    /// How far back the range reaches, in seconds (`None` for All).
    fn span(self) -> Option<i64> {
        match self {
            Range::Day => Some(DAY),
            Range::Week => Some(7 * DAY),
            Range::Month => Some(30 * DAY),
            Range::Year => Some(365 * DAY),
            Range::All => None,
        }
    }

    /// Raw rows (24h, 7d) or daily rows (the rest).
    pub fn is_raw(self) -> bool {
        matches!(self, Range::Day | Range::Week)
    }

    /// The first instant the range covers at `now`; for daily ranges, the start of the
    /// first UTC day (30d = today and the 29 days before it).
    pub fn from(self, now: i64, oldest: Option<i64>) -> i64 {
        let today = day_floor(now);
        match self {
            Range::Day => now - DAY,
            Range::Week => hour_floor(now) - (7 * 24 - 1) * HOUR,
            Range::Month => today - 29 * DAY,
            Range::Year => today - 364 * DAY,
            Range::All => oldest.map(day_floor).unwrap_or(today).min(today),
        }
    }
}

pub fn day_floor(t: i64) -> i64 {
    t.div_euclid(DAY) * DAY
}

fn hour_floor(t: i64) -> i64 {
    t.div_euclid(HOUR) * HOUR
}

/// The ranges to offer, given the oldest data point (`None`: no data at all). A longer range
/// is offered only when the data reaches past the next shorter one; otherwise it would show
/// the same as that one. 24h is offered whenever there is any data.
pub fn available(oldest: Option<i64>, now: i64) -> Vec<Range> {
    let Some(oldest) = oldest else {
        return Vec::new();
    };
    let age = now - oldest;
    let mut out = vec![Range::Day];
    for (r, shorter) in [
        (Range::Week, Range::Day),
        (Range::Month, Range::Week),
        (Range::Year, Range::Month),
        (Range::All, Range::Year),
    ] {
        if age > shorter.span().unwrap_or(i64::MAX) {
            out.push(r);
        }
    }
    out
}

/// The range shown for a requested one: itself if offered, else the longest offered range
/// shorter than it (so an old link never shows an empty chart), else 24h.
pub fn effective(requested: Range, offered: &[Range]) -> Range {
    Range::ALL
        .into_iter()
        .take_while(|r| *r != requested)
        .chain([requested])
        .filter(|r| offered.contains(r))
        .last()
        .unwrap_or(Range::Day)
}

/// What the loader returns for one app and range.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rows {
    /// Raw player samples (t, players): 24h and 7d.
    pub samples: Vec<(i64, i64)>,
    /// Checks per hour (hour start, total, ok): 24h and 7d.
    pub hourly_checks: Vec<(i64, i64, i64)>,
    /// Daily players (day start, samples, sum, min, max): 30d and longer.
    pub players_daily: Vec<(i64, i64, i64, i64, i64)>,
    /// Daily uptime (day start, total, ok): 30d and longer.
    pub uptime_daily: Vec<(i64, i64, i64)>,
    /// The app's oldest data point, for [`available`].
    pub oldest: Option<i64>,
}

/// How a bucket's uptime is shaded (the existing uptime-strip classes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shade {
    /// No shading.
    None,
    /// Some failed checks (lighter than full up).
    Mid,
    Low,
    Zero,
    /// No checks in the bucket.
    NoData,
}

/// One plotted bucket: `[start, end)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Bucket {
    pub start: i64,
    pub end: i64,
    /// Average players (sum / samples), when the app reported any in the bucket.
    pub players: Option<f64>,
    pub players_max: Option<i64>,
    /// Checks (total, ok).
    pub checks: (i64, i64),
}

impl Bucket {
    pub fn uptime(&self) -> Option<f64> {
        (self.checks.0 > 0).then(|| self.checks.1 as f64 * 100.0 / self.checks.0 as f64)
    }

    /// 24h/7d (hourly buckets): the uptime strip's own rule (≥ 99.5 % unshaded). Daily and
    /// weekly buckets: only below 99 % is shaded.
    pub fn shade(&self, daily: bool) -> Shade {
        let Some(p) = self.uptime() else {
            return Shade::NoData;
        };
        let clear = if daily { 99.0 } else { 99.5 };
        if p >= clear {
            Shade::None
        } else if p >= 95.0 {
            Shade::Mid
        } else if p > 0.0 {
            Shade::Low
        } else {
            Shade::Zero
        }
    }
}

/// The plotted series for a range.
#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    pub range: Range,
    pub from: i64,
    pub to: i64,
    /// Equal-width buckets covering `[from, to)` in order; the last one ends at `to` (now,
    /// or the end of today for daily buckets).
    pub buckets: Vec<Bucket>,
    /// 24h only: every player sample, plotted at its own time.
    pub points: Vec<(i64, i64)>,
    /// Bucket length in seconds (3600, 86400 or 7 · 86400).
    pub step: i64,
}

impl Series {
    /// Whether the app has player counts in this range (then the line is drawn).
    pub fn has_players(&self) -> bool {
        !self.points.is_empty() || self.buckets.iter().any(|b| b.players.is_some())
    }

    /// Uptime over the whole range, from the checks' sums.
    pub fn uptime(&self) -> Option<f64> {
        let (t, ok) = self
            .buckets
            .iter()
            .fold((0, 0), |(t, ok), b| (t + b.checks.0, ok + b.checks.1));
        (t > 0).then(|| ok as f64 * 100.0 / t as f64)
    }

    pub fn is_daily(&self) -> bool {
        self.step >= DAY
    }
}

/// Buckets the loader's rows for `range` at `now`.
pub fn build(range: Range, rows: &Rows, now: i64) -> Series {
    let from = range.from(now, rows.oldest);
    if range.is_raw() {
        let start = hour_floor(from.max(now - 7 * DAY));
        let n = ((now - start) + HOUR - 1) / HOUR;
        let mut buckets: Vec<Bucket> = (0..n.max(1))
            .map(|i| Bucket {
                start: start + i * HOUR,
                end: start + (i + 1) * HOUR,
                players: None,
                players_max: None,
                checks: (0, 0),
            })
            .collect();
        let idx = |t: i64| ((t - start) / HOUR) as usize;
        let mut sums = vec![(0i64, 0i64, None::<i64>); buckets.len()];
        for &(t, p) in rows
            .samples
            .iter()
            .filter(|s| s.0 >= start && s.0 < now + 1)
        {
            if let Some(s) = sums.get_mut(idx(t)) {
                s.0 += p;
                s.1 += 1;
                s.2 = Some(s.2.map_or(p, |m: i64| m.max(p)));
            }
        }
        for &(h, total, ok) in &rows.hourly_checks {
            if h >= start
                && let Some(b) = buckets.get_mut(idx(h))
            {
                b.checks = (b.checks.0 + total, b.checks.1 + ok);
            }
        }
        for (b, s) in buckets.iter_mut().zip(&sums) {
            if s.1 > 0 {
                b.players = Some(s.0 as f64 / s.1 as f64);
                b.players_max = s.2;
            }
        }
        let points = if range == Range::Day {
            rows.samples
                .iter()
                .copied()
                .filter(|s| s.0 >= from && s.0 <= now)
                .collect()
        } else {
            Vec::new()
        };
        return Series {
            range,
            from: if range == Range::Day { from } else { start },
            to: now,
            buckets,
            points,
            step: HOUR,
        };
    }

    let today = day_floor(now);
    let days = ((today - from) / DAY + 1).max(1) as usize;
    let step = if range == Range::All && days > MAX_POINTS {
        7 * DAY
    } else {
        DAY
    };
    // Weekly buckets are 7-day spans ending with today, so the last one is current.
    let end = today + DAY;
    let n = ((end - from) + step - 1) / step;
    let start = end - n * step;
    let mut buckets: Vec<Bucket> = (0..n)
        .map(|i| Bucket {
            start: start + i * step,
            end: start + (i + 1) * step,
            players: None,
            players_max: None,
            checks: (0, 0),
        })
        .collect();
    let idx = |t: i64| ((t - start) / step) as usize;
    let mut sums = vec![(0i64, 0i64, None::<i64>); buckets.len()];
    for &(d, samples, sum, _min, max) in &rows.players_daily {
        if d >= start
            && let Some(s) = sums.get_mut(idx(d))
        {
            s.0 += sum;
            s.1 += samples;
            s.2 = Some(s.2.map_or(max, |m: i64| m.max(max)));
        }
    }
    for &(d, total, ok) in &rows.uptime_daily {
        if d >= start
            && let Some(b) = buckets.get_mut(idx(d))
        {
            b.checks = (b.checks.0 + total, b.checks.1 + ok);
        }
    }
    for (b, s) in buckets.iter_mut().zip(&sums) {
        if s.1 > 0 {
            b.players = Some(s.0 as f64 / s.1 as f64);
            b.players_max = s.2;
        }
    }
    Series {
        range,
        from: start,
        to: end,
        buckets,
        points: Vec::new(),
        step,
    }
}

/// The bucket's period as shown on hover: "2026-12-20 14:00 UTC", "2026-12-20", or
/// "2026-12-14 – 2026-12-20" for a week.
pub fn period(b: &Bucket, step: i64) -> String {
    if step < DAY {
        crate::domain::text::utc_stamp(b.start)
    } else if step == DAY {
        ymd(b.start)
    } else {
        format!("{} – {}", ymd(b.start), ymd(b.end - DAY))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 20_000 * DAY + 12 * HOUR + 30 * 60; // 2024-10-04 12:30 UTC

    #[test]
    fn parse_and_labels() {
        for r in Range::ALL {
            assert_eq!(Range::parse(r.as_str()), Some(r));
        }
        assert_eq!(Range::parse("2w"), None);
        assert_eq!(Range::default(), Range::Day);
    }

    #[test]
    fn ranges_without_new_data_are_hidden() {
        assert!(available(None, NOW).is_empty(), "no data, no chart");
        assert_eq!(available(Some(NOW - 3600), NOW), [Range::Day]);
        assert_eq!(
            available(Some(NOW - 2 * DAY), NOW),
            [Range::Day, Range::Week]
        );
        assert_eq!(
            available(Some(NOW - 8 * DAY), NOW),
            [Range::Day, Range::Week, Range::Month]
        );
        assert_eq!(available(Some(NOW - 31 * DAY), NOW).len(), 4);
        assert_eq!(available(Some(NOW - 400 * DAY), NOW).len(), 5);
        // A requested range that isn't offered falls back to the longest shorter one.
        let offered = available(Some(NOW - 8 * DAY), NOW);
        assert_eq!(effective(Range::All, &offered), Range::Month);
        assert_eq!(effective(Range::Week, &offered), Range::Week);
        assert_eq!(effective(Range::Year, &[]), Range::Day);
    }

    #[test]
    fn hourly_buckets_for_7d_from_raw_rows() {
        let rows = Rows {
            // Both in the 10:00 hour.
            samples: vec![
                (hour_floor(NOW - 2 * HOUR) + 60, 10),
                (hour_floor(NOW - 2 * HOUR) + 1800, 20),
            ],
            hourly_checks: vec![(hour_floor(NOW - 2 * HOUR), 12, 11)],
            oldest: Some(NOW - 8 * DAY),
            ..Rows::default()
        };
        let s = build(Range::Week, &rows, NOW);
        assert_eq!(s.step, HOUR);
        assert_eq!(s.buckets.len(), 168);
        let b = s
            .buckets
            .iter()
            .find(|b| b.players.is_some())
            .expect("a bucket with players");
        assert_eq!(b.players, Some(15.0));
        assert_eq!(b.players_max, Some(20));
        assert_eq!(b.checks, (12, 11));
        assert_eq!(b.shade(false), Shade::Low, "91.7 % in an hour (under 95 %)");
        assert_eq!(s.buckets.last().unwrap().end, hour_floor(NOW) + HOUR);
        assert!(s.has_players());
        // 24h keeps every sample as its own point.
        let d = build(Range::Day, &rows, NOW);
        assert_eq!(d.points.len(), 2);
    }

    #[test]
    fn daily_ranges_use_daily_rows_and_shade_below_99() {
        let today = day_floor(NOW);
        let rows = Rows {
            uptime_daily: vec![(today - DAY, 288, 287), (today - 2 * DAY, 288, 280)],
            oldest: Some(today - 60 * DAY),
            ..Rows::default()
        };
        let s = build(Range::Month, &rows, NOW);
        assert_eq!((s.step, s.buckets.len()), (DAY, 30));
        let day = |d: i64| s.buckets.iter().find(|b| b.start == d).unwrap();
        assert_eq!(day(today - DAY).shade(true), Shade::None, "99.65 %: clear");
        assert_eq!(day(today - 2 * DAY).shade(true), Shade::Mid, "97.2 %");
        assert_eq!(day(today - 3 * DAY).shade(true), Shade::NoData);
        assert!(!s.has_players());
        assert_eq!(s.to, today + DAY);
    }

    #[test]
    fn all_goes_weekly_past_400_days_with_averages_from_sums() {
        let today = day_floor(NOW);
        // Two days in the same final week: 1 sample of 100, then 3 samples of 0.
        // Averaging the daily averages would give 50; the right answer is 100 / 4 = 25.
        let rows = Rows {
            players_daily: vec![(today - DAY, 1, 100, 100, 100), (today, 3, 0, 0, 0)],
            uptime_daily: vec![(today - DAY, 10, 10), (today, 30, 0)],
            oldest: Some(today - 500 * DAY),
            ..Rows::default()
        };
        let s = build(Range::All, &rows, NOW);
        assert_eq!(s.step, 7 * DAY);
        assert!(s.buckets.len() <= MAX_POINTS);
        let last = s.buckets.last().unwrap();
        assert_eq!(last.end, today + DAY, "weeks end with today");
        assert_eq!(last.players, Some(25.0));
        assert_eq!(last.players_max, Some(100));
        assert_eq!(last.checks, (40, 10));
        assert_eq!(last.uptime(), Some(25.0));
        // Under 400 days, All stays daily.
        let short = Rows {
            oldest: Some(today - 300 * DAY),
            ..rows
        };
        assert_eq!(build(Range::All, &short, NOW).step, DAY);
        assert_eq!(
            period(last, 7 * DAY),
            format!("{} – {}", ymd(today - 6 * DAY), ymd(today))
        );
    }
}
