//! Long-term history (D44): the ranges, which data each one is drawn from, the uptime bars
//! per range, line thinning and the directory's online total. Pure: no database, no HTML.
//!
//! | Range | Uptime bars              | Player line | /stats lines |
//! |-------|--------------------------|-------------|--------------|
//! | 24h   | 24 hourly (raw checks)   | raw         | raw          |
//! | 7d    | 28 × 6 h (raw checks)    | raw         | raw          |
//! | 30d   | 30 daily                 | raw         | daily        |
//! | 1y    | 52 weekly                | daily       | daily        |
//! | All   | by span (see [`bars`])   | by span     | by span      |
//!
//! Raw checks are kept 90 days, so 24h and 7d always have them. Player samples are kept
//! forever; the daily tables exist so long ranges stay cheap to draw.

use crate::domain::text::{add_months, month_start, ymd};

pub const HOUR: i64 = 3600;
pub const DAY: i64 = 86400;
/// How long individual checks are kept (D44).
pub const CHECKS_KEEP_DAYS: i64 = 90;
/// The directory's online total is computed every half hour (the MSSP interval).
pub const SLOT: i64 = 1800;
/// At most this many points per pixel of line width (D44: "line thinning").
pub const POINTS_PER_PX: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Range {
    Day,
    Week,
    Month,
    Year,
    All,
}

/// App pages open on 24 hours, `/stats` on 30 days (D44).
pub const APP_DEFAULT: Range = Range::Day;
pub const STATS_DEFAULT: Range = Range::Month;

impl Range {
    pub const ALL: [Range; 5] = [
        Range::Day,
        Range::Week,
        Range::Month,
        Range::Year,
        Range::All,
    ];

    /// The `?range=` value.
    pub fn as_str(self) -> &'static str {
        match self {
            Range::Day => "24h",
            Range::Week => "7d",
            Range::Month => "30d",
            Range::Year => "1y",
            Range::All => "all",
        }
    }

    /// The range bar's label.
    pub fn label(self) -> &'static str {
        match self {
            Range::All => "All",
            r => r.as_str(),
        }
    }

    /// In a sentence: "over the last 7 days", "over all time".
    pub fn words(self) -> &'static str {
        match self {
            Range::Day => "the last 24 hours",
            Range::Week => "the last 7 days",
            Range::Month => "the last 30 days",
            Range::Year => "the last year",
            Range::All => "all time",
        }
    }

    pub fn parse(s: &str) -> Option<Range> {
        Range::ALL.into_iter().find(|r| r.as_str() == s)
    }

    /// From a raw query string: the last `range=` wins; unknown or missing → `default`.
    pub fn from_query(raw: Option<&str>, default: Range) -> Range {
        url::form_urlencoded::parse(raw.unwrap_or("").as_bytes())
            .filter(|(k, _)| k == "range")
            .last()
            .and_then(|(_, v)| Range::parse(&v))
            .unwrap_or(default)
    }

    pub fn secs(self) -> Option<i64> {
        match self {
            Range::Day => Some(DAY),
            Range::Week => Some(7 * DAY),
            Range::Month => Some(30 * DAY),
            Range::Year => Some(365 * DAY),
            Range::All => None,
        }
    }
}

pub fn day_floor(t: i64) -> i64 {
    t.div_euclid(DAY) * DAY
}

/// Where a range starts: fixed ranges go back their length from `now`; All starts on the day
/// of the first data (`since`), or today when there is none yet.
pub fn window_start(range: Range, now: i64, since: Option<i64>) -> i64 {
    match range.secs() {
        Some(s) => now - s,
        None => since.map(day_floor).unwrap_or(day_floor(now)).min(now),
    }
}

/// The date for "History since …": the first data, when the range reaches further back
/// than that (never for All, which starts there anyway). Rounded down to the day.
pub fn history_note(range: Range, now: i64, since: Option<i64>) -> Option<i64> {
    let since = since?;
    let secs = range.secs()?;
    (since > now - secs).then(|| day_floor(since))
}

/// Where a line comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Individual samples (players) or hourly snapshots (live apps).
    Raw,
    /// The daily tables.
    Daily,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Raw => "raw",
            Source::Daily => "daily",
        }
    }
}

/// An app's player line: samples up to 30 days, daily figures beyond. All uses samples while
/// the history is at most 30 days long.
pub fn players_source(range: Range, now: i64, since: Option<i64>) -> Source {
    match range {
        Range::Day | Range::Week | Range::Month => Source::Raw,
        Range::Year => Source::Daily,
        Range::All => {
            if now - window_start(range, now, since) <= 30 * DAY {
                Source::Raw
            } else {
                Source::Daily
            }
        }
    }
}

/// The `/stats` lines: summing every app's samples per half hour is done for up to 7 days;
/// longer ranges use `directory_daily`.
pub fn directory_source(range: Range, now: i64, since: Option<i64>) -> Source {
    match range {
        Range::Day | Range::Week => Source::Raw,
        Range::Month | Range::Year => Source::Daily,
        Range::All => {
            if now - window_start(range, now, since) <= 7 * DAY {
                Source::Raw
            } else {
                Source::Daily
            }
        }
    }
}

/// How wide one uptime bar is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grain {
    Hour,
    SixHours,
    Day,
    Week,
    Month,
    Quarter,
}

impl Grain {
    pub fn as_str(self) -> &'static str {
        match self {
            Grain::Hour => "hour",
            Grain::SixHours => "6h",
            Grain::Day => "day",
            Grain::Week => "week",
            Grain::Month => "month",
            Grain::Quarter => "quarter",
        }
    }

    /// Hourly and 6-hourly bars come from raw checks; the rest from `daily_uptime`.
    pub fn from_raw_checks(self) -> bool {
        matches!(self, Grain::Hour | Grain::SixHours)
    }
}

/// The uptime bars for a range: their grain and `[start, end)` spans, oldest first; the last
/// one contains `now`.
///
/// * 24h: 24 hourly; 7d: 28 × 6 h; 30d: 30 daily; 1y: 52 weekly (7-day spans ending today).
/// * All, by how long the history is: up to 30 days daily, up to 52 weeks weekly, up to 52
///   months monthly (calendar months), beyond that quarterly.
pub fn bars(range: Range, now: i64, since: Option<i64>) -> (Grain, Vec<(i64, i64)>) {
    let today = day_floor(now);
    let fixed = |step: i64, n: i64| -> Vec<(i64, i64)> {
        let last = now.div_euclid(step) * step;
        (0..n)
            .map(|i| {
                let s = last - (n - 1 - i) * step;
                (s, s + step)
            })
            .collect()
    };
    let weeks = |n: i64| -> Vec<(i64, i64)> {
        let end = today + DAY;
        (0..n)
            .map(|i| {
                let e = end - (n - 1 - i) * 7 * DAY;
                (e - 7 * DAY, e)
            })
            .collect()
    };
    match range {
        Range::Day => (Grain::Hour, fixed(HOUR, 24)),
        Range::Week => (Grain::SixHours, fixed(6 * HOUR, 28)),
        Range::Month => (Grain::Day, fixed(DAY, 30)),
        Range::Year => (Grain::Week, weeks(52)),
        Range::All => {
            let start = window_start(range, now, since);
            let days = (today - start) / DAY + 1;
            if days <= 30 {
                (Grain::Day, fixed(DAY, days))
            } else if days <= 52 * 7 {
                (Grain::Week, weeks((days + 6) / 7))
            } else {
                let mut months = Vec::new();
                let mut m = month_start(start);
                while m <= now {
                    let next = add_months(m, 1);
                    months.push((m, next));
                    m = next;
                }
                if months.len() <= 52 {
                    (Grain::Month, months)
                } else {
                    let mut quarters = Vec::new();
                    let first = month_start(start);
                    // Back to January, April, July or October.
                    let month: i64 = ymd(first)[5..7].parse().unwrap_or(1);
                    let mut q = add_months(first, -((month - 1) % 3));
                    while q <= now {
                        let next = add_months(q, 3);
                        quarters.push((q, next));
                        q = next;
                    }
                    (Grain::Quarter, quarters)
                }
            }
        }
    }
}

/// One uptime bar: how many checks fell in it and how many passed. `total == 0`: no data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    pub start: i64,
    pub end: i64,
    pub total: i64,
    pub ok: i64,
}

impl Bar {
    pub fn percent(&self) -> Option<f64> {
        (self.total > 0).then(|| self.ok as f64 * 100.0 / self.total as f64)
    }
}

/// Puts `(time, total, ok)` items into the bars whose span contains their time. Items
/// outside every span are ignored. A day from `daily_uptime` counts by its start.
pub fn fill(spans: &[(i64, i64)], items: impl IntoIterator<Item = (i64, i64, i64)>) -> Vec<Bar> {
    let mut out: Vec<Bar> = spans
        .iter()
        .map(|&(start, end)| Bar {
            start,
            end,
            total: 0,
            ok: 0,
        })
        .collect();
    for (t, total, ok) in items {
        let i = spans.partition_point(|s| s.1 <= t);
        if let Some(b) = out.get_mut(i)
            && b.start <= t
        {
            b.total += total;
            b.ok += ok;
        }
    }
    out
}

/// Uptime over all bars, if any check happened.
pub fn uptime_percent(bars: &[Bar]) -> Option<f64> {
    let (t, ok) = bars
        .iter()
        .fold((0, 0), |(t, ok), b| (t + b.total, ok + b.ok));
    (t > 0).then(|| ok as f64 * 100.0 / t as f64)
}

/// A point on a line. `n` is a second number for the tooltip (reporting apps for people
/// online, up apps for live apps; 0 for an app's players).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point {
    pub t: i64,
    pub v: i64,
    pub n: i64,
}

impl Point {
    pub fn new(t: i64, v: i64) -> Point {
        Point { t, v, n: 0 }
    }
}

/// At most `max` points: beyond that, the span `[start, end]` is cut into `max / 2` equal
/// bins and each keeps its lowest and highest point, in time order, so spikes and dips stay
/// visible. Peak and average are always computed from the full data, never from this.
pub fn thin(points: &[Point], start: i64, end: i64, max: usize) -> Vec<Point> {
    if points.len() <= max || max < 2 {
        return points.to_vec();
    }
    let bins = max / 2;
    let width = (end - start).max(1) as i128;
    let mut lo: Vec<Option<usize>> = vec![None; bins];
    let mut hi: Vec<Option<usize>> = vec![None; bins];
    for (i, p) in points.iter().enumerate() {
        let b =
            (((p.t - start).max(0) as i128 * bins as i128) / width).min(bins as i128 - 1) as usize;
        if lo[b].is_none_or(|j| p.v < points[j].v) {
            lo[b] = Some(i);
        }
        if hi[b].is_none_or(|j| p.v > points[j].v) {
            hi[b] = Some(i);
        }
    }
    let mut keep: Vec<usize> = lo.into_iter().chain(hi).flatten().collect();
    keep.sort_unstable();
    keep.dedup();
    keep.into_iter().map(|i| points[i]).collect()
}

/// One app's player figures for a day (`players_daily`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DailyPlayers {
    /// Start of the UTC day.
    pub day: i64,
    pub avg: i64,
    pub peak: i64,
    pub min: i64,
    pub samples: i64,
}

/// `(peak, average)` of raw values, if any.
pub fn raw_peak_avg(points: &[Point]) -> Option<(i64, i64)> {
    let peak = points.iter().map(|p| p.v).max()?;
    let sum: i64 = points.iter().map(|p| p.v).sum();
    Some((peak, (sum as f64 / points.len() as f64).round() as i64))
}

/// `(peak, average)` of daily figures, the average weighted by each day's samples.
pub fn daily_peak_avg(days: &[DailyPlayers]) -> Option<(i64, i64)> {
    let peak = days.iter().map(|d| d.peak).max()?;
    let n: i64 = days.iter().map(|d| d.samples).sum();
    let avg = if n > 0 {
        let s: i64 = days.iter().map(|d| d.avg * d.samples).sum();
        (s as f64 / n as f64).round() as i64
    } else {
        let s: i64 = days.iter().map(|d| d.avg).sum();
        (s as f64 / days.len() as f64).round() as i64
    };
    Some((peak, avg))
}

/// A daily figure's place on a line: the middle of its day.
pub fn midday(day: i64) -> i64 {
    day + DAY / 2
}

/// Half-hour slot times in `[start, end]`, aligned to :00 and :30 UTC.
pub fn slots(start: i64, end: i64) -> Vec<i64> {
    let first = start.div_euclid(SLOT) * SLOT + if start.rem_euclid(SLOT) == 0 { 0 } else { SLOT };
    (0..)
        .map(|i| first + i * SLOT)
        .take_while(|t| *t <= end)
        .collect()
}

/// People online at each slot time `t`: over all apps, the sum of each app's latest sample
/// within the hour before `t` (the same "fresh" rule as the live headline, D27), and how
/// many apps that is (`n`). `by_app`: each app's samples `(time, players)`, oldest first.
pub fn online_at(by_app: &[Vec<(i64, i64)>], slots: &[i64], fresh_secs: i64) -> Vec<Point> {
    slots
        .iter()
        .map(|&t| {
            let (mut v, mut n) = (0, 0);
            for samples in by_app {
                let i = samples.partition_point(|s| s.0 <= t);
                if i > 0 && samples[i - 1].0 > t - fresh_secs {
                    v += samples[i - 1].1;
                    n += 1;
                }
            }
            Point { t, v, n }
        })
        .collect()
}

/// A day of the directory's online total, from its half-hour slots: `(average, peak,
/// average reporting apps)`. `None` when no slot had a reporting app.
pub fn online_day(points: &[Point]) -> Option<(i64, i64, i64)> {
    if points.iter().all(|p| p.n == 0) {
        return None;
    }
    let len = points.len() as f64;
    let avg = points.iter().map(|p| p.v).sum::<i64>() as f64 / len;
    let reporting = points.iter().map(|p| p.n).sum::<i64>() as f64 / len;
    let peak = points.iter().map(|p| p.v).max().unwrap_or(0);
    Some((avg.round() as i64, peak, reporting.round() as i64))
}

/// An app's history for one range, ready to draw or serve as JSON.
#[derive(Debug, Clone, PartialEq)]
pub struct AppHistory {
    pub range: Range,
    pub now: i64,
    /// Where the range starts.
    pub start: i64,
    /// The first data this app has (first daily uptime figure or player sample).
    pub since: Option<i64>,
    pub grain: Grain,
    pub bars: Vec<Bar>,
    /// Less than 24 hours of checks: no uptime percentage yet (same rule as the list).
    pub collecting: bool,
    /// Only for apps that have player data in this range (MSSP; never SSH apps).
    pub players: Option<Players>,
    /// When the app was down (2+ consecutive failed checks), from status transitions:
    /// `[from, to)` intervals, oldest first; an ongoing one ends at `now`. These colour the
    /// uptime ribbon and the bands (D45); single failed checks never do.
    pub down: Vec<(i64, i64)>,
}

/// Down periods from an app's status transitions (`(to_status, at)`, oldest first): from
/// each move into `down` until the next move out of it, the last one until `now` if the
/// app is still down.
pub fn down_periods(transitions: &[(String, i64)], now: i64) -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    let mut since: Option<i64> = None;
    for (to, at) in transitions {
        if to == "down" {
            since.get_or_insert(*at);
        } else if let Some(s) = since.take()
            && *at > s
        {
            out.push((s, *at));
        }
    }
    if let Some(s) = since.filter(|s| *s < now) {
        out.push((s, now));
    }
    out
}

/// How much of `[a, z)` falls in the down periods (seconds).
pub fn down_overlap(down: &[(i64, i64)], a: i64, z: i64) -> i64 {
    down.iter()
        .map(|&(s, e)| (e.min(z) - s.max(a)).max(0))
        .sum()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Players {
    pub source: Source,
    /// Samples, or daily averages at midday (not thinned).
    pub points: Vec<Point>,
    /// The daily rows behind `points` (daily source only).
    pub daily: Vec<DailyPlayers>,
    /// The fresh value right now, if there is one.
    pub current: Option<i64>,
    pub peak: i64,
    pub avg: i64,
}

impl Players {
    /// From samples (raw source). `None` without any.
    pub fn from_raw(samples: Vec<Point>, current: Option<i64>) -> Option<Players> {
        let (peak, avg) = raw_peak_avg(&samples)?;
        Some(Players {
            source: Source::Raw,
            points: samples,
            daily: Vec::new(),
            current,
            // The peak is never below what's shown as "now".
            peak: peak.max(current.unwrap_or(0)),
            avg,
        })
    }

    /// From daily figures. `None` without any.
    pub fn from_daily(daily: Vec<DailyPlayers>, current: Option<i64>) -> Option<Players> {
        let (peak, avg) = daily_peak_avg(&daily)?;
        let peak = peak.max(current.unwrap_or(0));
        Some(Players {
            source: Source::Daily,
            points: daily
                .iter()
                .map(|d| Point::new(midday(d.day), d.avg))
                .collect(),
            daily,
            current,
            peak,
            avg,
        })
    }
}

impl AppHistory {
    pub fn uptime(&self) -> Option<f64> {
        if self.collecting {
            None
        } else {
            uptime_percent(&self.bars)
        }
    }

    pub fn note(&self) -> Option<i64> {
        history_note(self.range, self.now, self.since)
    }
}

/// One `/stats` line: people online, or live apps.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub source: Source,
    /// `n`: reporting apps (online) or up apps (live). Daily points sit at midday.
    pub points: Vec<Point>,
    /// The first data for this line.
    pub since: Option<i64>,
    pub current: i64,
    pub peak: i64,
    pub avg: i64,
    /// The average of `n` over the points (reporting apps, for the caption).
    pub n_avg: i64,
}

impl Line {
    /// `peak`: the real peak when `points` are daily averages (their highest average is lower).
    pub fn new(
        source: Source,
        points: Vec<Point>,
        since: Option<i64>,
        current: i64,
        peak: Option<i64>,
    ) -> Line {
        let (point_peak, avg) = raw_peak_avg(&points).unwrap_or((current, current));
        let peak = peak.unwrap_or(point_peak).max(point_peak);
        let n_avg = if points.is_empty() {
            0
        } else {
            (points.iter().map(|p| p.n).sum::<i64>() as f64 / points.len() as f64).round() as i64
        };
        Line {
            source,
            points,
            since,
            current,
            peak: peak.max(current),
            avg,
            n_avg,
        }
    }
}

/// The directory's history for `/stats`.
#[derive(Debug, Clone, PartialEq)]
pub struct DirectoryHistory {
    pub range: Range,
    pub now: i64,
    pub start: i64,
    pub online: Line,
    pub live: Line,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::text::parse_ymd;

    /// 2026-12-17 14:20:00 UTC
    const NOW: i64 = 1_797_465_600 + 14 * HOUR + 20 * 60;

    fn d(s: &str) -> i64 {
        parse_ymd(s).unwrap()
    }

    #[test]
    fn now_is_what_the_tests_think() {
        assert_eq!(ymd(NOW), "2026-12-17");
        assert_eq!(NOW % DAY, 14 * HOUR + 20 * 60);
    }

    #[test]
    fn ranges_parse_and_default() {
        for r in Range::ALL {
            assert_eq!(Range::parse(r.as_str()), Some(r));
        }
        assert_eq!(Range::from_query(None, APP_DEFAULT), Range::Day);
        assert_eq!(
            Range::from_query(Some("range=7d"), APP_DEFAULT),
            Range::Week
        );
        assert_eq!(
            Range::from_query(Some("range=1y&range=all"), APP_DEFAULT),
            Range::All,
            "the last one wins"
        );
        assert_eq!(
            Range::from_query(Some("range=5y"), STATS_DEFAULT),
            Range::Month,
            "unknown → default"
        );
        assert_eq!(Range::from_query(Some("x=1"), STATS_DEFAULT), Range::Month);
    }

    #[test]
    fn bars_per_range() {
        // 24h: 24 hourly, the last containing now.
        let (g, b) = bars(Range::Day, NOW, None);
        assert_eq!((g, b.len()), (Grain::Hour, 24));
        assert!(b[23].0 <= NOW && NOW < b[23].1);
        assert_eq!(b[23].0 % HOUR, 0);
        assert!(b.windows(2).all(|w| w[0].1 == w[1].0), "contiguous");
        // 7d: 28 × 6 h, aligned to 00/06/12/18 UTC.
        let (g, b) = bars(Range::Week, NOW, None);
        assert_eq!((g, b.len()), (Grain::SixHours, 28));
        assert_eq!(
            b[27],
            (d("2026-12-17") + 12 * HOUR, d("2026-12-17") + 18 * HOUR)
        );
        // 30d: 30 UTC days ending today.
        let (g, b) = bars(Range::Month, NOW, None);
        assert_eq!((g, b.len()), (Grain::Day, 30));
        assert_eq!(b[29].0, d("2026-12-17"));
        assert_eq!(b[0].0, d("2026-11-18"));
        // 1y: 52 weeks, the last ending tonight.
        let (g, b) = bars(Range::Year, NOW, None);
        assert_eq!((g, b.len()), (Grain::Week, 52));
        assert_eq!(b[51], (d("2026-12-11"), d("2026-12-18")));
        assert!(b.windows(2).all(|w| w[0].1 == w[1].0));
    }

    #[test]
    fn all_picks_its_bars_by_how_long_the_history_is() {
        // No history yet: one day.
        let (g, b) = bars(Range::All, NOW, None);
        assert_eq!((g, b.len()), (Grain::Day, 1));
        // 4 days: daily from the first day.
        let (g, b) = bars(Range::All, NOW, Some(d("2026-12-14") + 5 * HOUR));
        assert_eq!((g, b.len()), (Grain::Day, 4));
        assert_eq!(b[0].0, d("2026-12-14"));
        // 30 days exactly: still daily.
        assert_eq!(bars(Range::All, NOW, Some(d("2026-11-18"))).1.len(), 30);
        // 31 days: weekly, 5 bars.
        let (g, b) = bars(Range::All, NOW, Some(d("2026-11-17")));
        assert_eq!((g, b.len()), (Grain::Week, 5));
        // Two years: calendar months, from the first month to this one.
        let (g, b) = bars(Range::All, NOW, Some(d("2024-12-20")));
        assert_eq!((g, b.len()), (Grain::Month, 25));
        assert_eq!(b[0].0, d("2024-12-01"));
        assert_eq!(b[24], (d("2026-12-01"), d("2027-01-01")));
        // Six years: quarters, starting on a quarter.
        let (g, b) = bars(Range::All, NOW, Some(d("2020-05-03")));
        assert_eq!(g, Grain::Quarter);
        assert_eq!(b[0].0, d("2020-04-01"));
        assert_eq!(*b.last().unwrap(), (d("2026-10-01"), d("2027-01-01")));
        assert!(b.len() <= 52);
    }

    #[test]
    fn filling_bars() {
        let spans = [(0, 10), (10, 20), (20, 30)];
        let bars = fill(
            &spans,
            [(0, 1, 1), (9, 1, 0), (10, 288, 280), (35, 1, 1), (-1, 1, 1)],
        );
        assert_eq!(
            bars.iter().map(|b| (b.total, b.ok)).collect::<Vec<_>>(),
            [(2, 1), (288, 280), (0, 0)]
        );
        assert_eq!(uptime_percent(&bars), Some(281.0 * 100.0 / 290.0));
        assert_eq!(uptime_percent(&bars[2..]), None);
    }

    #[test]
    fn sources_per_range() {
        let young = Some(NOW - 10 * DAY);
        let old = Some(NOW - 400 * DAY);
        for r in [Range::Day, Range::Week, Range::Month] {
            assert_eq!(players_source(r, NOW, old), Source::Raw);
        }
        assert_eq!(players_source(Range::Year, NOW, young), Source::Daily);
        assert_eq!(players_source(Range::All, NOW, young), Source::Raw);
        assert_eq!(players_source(Range::All, NOW, old), Source::Daily);
        assert_eq!(directory_source(Range::Week, NOW, old), Source::Raw);
        assert_eq!(directory_source(Range::Month, NOW, young), Source::Daily);
        assert_eq!(
            directory_source(Range::All, NOW, Some(NOW - 3 * DAY)),
            Source::Raw
        );
        assert_eq!(directory_source(Range::All, NOW, young), Source::Daily);
        assert!(bars(Range::Week, NOW, None).0.from_raw_checks());
        assert!(!bars(Range::Month, NOW, None).0.from_raw_checks());
    }

    #[test]
    fn history_notes() {
        let since = d("2026-12-13") + 10 * HOUR;
        // Ranges reaching back before the first data get a note with its day.
        for r in [Range::Week, Range::Month, Range::Year] {
            assert_eq!(
                history_note(r, NOW, Some(since)),
                Some(d("2026-12-13")),
                "{r:?}"
            );
        }
        // 24 hours are all covered: no note.
        assert_eq!(history_note(Range::Day, NOW, Some(since)), None);
        // All starts at the first data anyway.
        assert_eq!(history_note(Range::All, NOW, Some(since)), None);
        // Nothing at all: nothing to say "since".
        assert_eq!(history_note(Range::Month, NOW, None), None);
        // Old enough: no note.
        assert_eq!(history_note(Range::Year, NOW, Some(NOW - 400 * DAY)), None);
    }

    #[test]
    fn thinning_keeps_the_extremes_and_the_count_bound() {
        let pts: Vec<Point> = (0..1440)
            .map(|i| {
                let v = if i == 700 {
                    999
                } else if i == 701 {
                    -5
                } else {
                    i % 50
                };
                Point::new(i * 1800, v)
            })
            .collect();
        let end = 1439 * 1800;
        let out = thin(&pts, 0, end, 320);
        assert!(out.len() <= 320, "{}", out.len());
        assert!(out.iter().any(|p| p.v == 999), "the spike stays");
        assert!(out.iter().any(|p| p.v == -5), "the dip stays");
        assert!(out.windows(2).all(|w| w[0].t < w[1].t), "time order");
        // Few points: unchanged.
        assert_eq!(thin(&pts[..10], 0, end, 320), pts[..10].to_vec());
    }

    #[test]
    fn peaks_and_averages() {
        let pts = [Point::new(0, 10), Point::new(1, 20), Point::new(2, 31)];
        assert_eq!(raw_peak_avg(&pts), Some((31, 20)));
        assert_eq!(raw_peak_avg(&[]), None);
        let days = [
            DailyPlayers {
                day: 0,
                avg: 10,
                peak: 40,
                min: 0,
                samples: 48,
            },
            DailyPlayers {
                day: DAY,
                avg: 40,
                peak: 90,
                min: 5,
                samples: 16,
            },
        ];
        // Weighted by samples: (10·48 + 40·16) / 64 = 17.5 → 18.
        assert_eq!(daily_peak_avg(&days), Some((90, 18)));
    }

    #[test]
    fn down_periods_from_transitions() {
        let t = |to: &str, at: i64| (to.to_string(), at);
        // up → degraded (one failed check) → up: never down.
        assert!(down_periods(&[t("up", 0), t("degraded", 10), t("up", 20)], 100).is_empty());
        // degraded → down (the second failure) → up; then down again, still down now.
        let d = down_periods(
            &[
                t("up", 0),
                t("degraded", 10),
                t("down", 20),
                t("up", 50),
                t("degraded", 60),
                t("down", 70),
            ],
            100,
        );
        assert_eq!(d, [(20, 50), (70, 100)]);
        // down → degraded isn't possible, but anything out of down ends the period.
        assert_eq!(
            down_periods(&[t("down", 5), t("unknown", 9)], 100),
            [(5, 9)]
        );
        assert_eq!(down_overlap(&d, 0, 30), 10);
        assert_eq!(down_overlap(&d, 40, 80), 20);
        assert_eq!(down_overlap(&d, 50, 70), 0);
    }

    #[test]
    fn slots_are_aligned_half_hours() {
        assert_eq!(slots(0, 3600), [0, 1800, 3600]);
        assert_eq!(slots(1, 3600), [1800, 3600]);
        assert_eq!(slots(1801, 1802), Vec::<i64>::new());
    }

    #[test]
    fn online_total_follows_the_fresh_rule() {
        let a = vec![(0, 10), (1800, 12), (3600, 14)];
        let b = vec![(100, 50)];
        let c = vec![(5000, 7)];
        let out = online_at(&[a, b, c], &[1800, 3600, 5400], 3600);
        // 1800: a=12 and b=50 (1700 s old). 3600: a=14, b is 3500 s old: still fresh.
        // 5400: a's 3600 sample is 1800 s old, b is gone, c=7.
        assert_eq!(
            out.iter().map(|p| (p.v, p.n)).collect::<Vec<_>>(),
            [(62, 2), (64, 2), (21, 2)]
        );
        // Exactly an hour old is no longer fresh.
        let out = online_at(&[vec![(0, 9)]], &[3600], 3600);
        assert_eq!((out[0].v, out[0].n), (0, 0));
        assert_eq!(online_day(&out), None);
        let day = [Point { t: 0, v: 10, n: 2 }, Point { t: 1, v: 31, n: 3 }];
        assert_eq!(online_day(&day), Some((21, 31, 3)));
    }

    #[test]
    fn lines_count_current_into_the_peak() {
        let pts = vec![Point { t: 0, v: 5, n: 3 }, Point { t: 1, v: 7, n: 4 }];
        let l = Line::new(Source::Raw, pts.clone(), None, 9, None);
        assert_eq!((l.current, l.peak, l.avg, l.n_avg), (9, 9, 6, 4));
        // Daily averages: the stored peak counts.
        let l = Line::new(Source::Daily, pts, None, 2, Some(40));
        assert_eq!((l.peak, l.avg), (40, 6));
        let empty = Line::new(Source::Daily, Vec::new(), None, 4, None);
        assert_eq!((empty.peak, empty.avg, empty.n_avg), (4, 4, 0));
    }
}
