//! Server-rendered inline SVG charts (SPEC §12.7). No libraries, no canvas.
//!
//! * Colours come from CSS classes (`u-hi`, `u-mid`, …, `spark`), so the theme switches
//!   automatically.
//! * Each chart has `role="img"` plus an `aria-label` summary, and a visually hidden
//!   `<table>` of the values.
//! * Snapshot-tested with `insta` (`src/web/snapshots/`).

use maud::{Markup, html};

use crate::db::detail::Day;
use crate::domain::text::{percent, thousands, utc_stamp};

const BAR_W: u32 = 6;
const GAP: u32 = 2;
const STRIP_H: u32 = 20;

/// Colour class for one day (§12.6): ≥ 99.5 % up, ≥ 95 % lighter up, > 0 % degraded,
/// 0 % down, no data.
fn day_class(d: &Day) -> &'static str {
    if d.total == 0 {
        return "u-none";
    }
    let p = d.ok as f64 * 100.0 / d.total as f64;
    if p >= 99.5 {
        "u-hi"
    } else if p >= 95.0 {
        "u-mid"
    } else if p > 0.0 {
        "u-low"
    } else {
        "u-zero"
    }
}

fn day_text(d: &Day) -> String {
    if d.total == 0 {
        return format!("{}: no data", d.day);
    }
    let failed = d.total - d.ok;
    let p = percent(d.ok as f64 * 100.0 / d.total as f64);
    match failed {
        0 => format!("{}: {p}% uptime", d.day),
        1 => format!("{}: {p}% uptime, 1 failed check", d.day),
        n => format!("{}: {p}% uptime, {n} failed checks", d.day),
    }
}

/// 30-day uptime percent over days with data, if any.
pub fn uptime_percent(days: &[Day]) -> Option<f64> {
    let (t, ok) = days
        .iter()
        .fold((0, 0), |(t, ok), d| (t + d.total, ok + d.ok));
    (t > 0).then(|| ok as f64 * 100.0 / t as f64)
}

/// The 30-day uptime strip: 30 equal-height bars with 2 px gaps, a label above, a
/// per-bar `<title>` tooltip and a hidden table. `collecting`: the app has less than 24
/// hours of checks, so no percentage is shown yet (design tweak; same rule as the list).
pub fn uptime_strip(days: &[Day], collecting: bool) -> Markup {
    let width = days.len() as u32 * (BAR_W + GAP) - GAP;
    // "Collecting data" only when some checks exist; none at all is "No uptime data yet".
    let collecting = collecting && days.iter().any(|d| d.total > 0);
    let pct = if collecting {
        None
    } else {
        uptime_percent(days)
    };
    let label = match pct {
        Some(p) => format!("{}% uptime · 30 days", percent(p)),
        None if collecting => "Collecting data · 30 days".to_string(),
        None => "No uptime data yet · 30 days".to_string(),
    };
    let bad_days = days
        .iter()
        .filter(|d| d.total > 0 && d.ok < d.total)
        .count();
    let summary = match pct {
        Some(p) => format!(
            "{}% uptime over 30 days; {} with failed checks",
            percent(p),
            if bad_days == 1 {
                "1 day".to_string()
            } else {
                format!("{bad_days} days")
            }
        ),
        None if collecting => "Collecting data".to_string(),
        None => "No uptime data yet".to_string(),
    };
    html! {
        figure.chart.uptime {
            figcaption.chart-label aria-hidden="true" { (label) }
            svg width=(width) height=(STRIP_H) viewBox={ "0 0 " (width) " " (STRIP_H) } role="img" aria-label=(summary) {
                @for (i, d) in days.iter().enumerate() {
                    rect class=(day_class(d)) x=(i as u32 * (BAR_W + GAP)) y="0" width=(BAR_W) height=(STRIP_H) {
                        title { (day_text(d)) }
                    }
                }
            }
            table.sr {
                caption { "Uptime per day, last 30 days" }
                thead { tr { th scope="col" { "Day" } th scope="col" { "Uptime" } th scope="col" { "Failed checks" } } }
                tbody {
                    @for d in days {
                        tr {
                            td { (d.day) }
                            td { @if d.total > 0 { (percent(d.ok as f64 * 100.0 / d.total as f64)) "%" } @else { "no data" } }
                            td { @if d.total > 0 { (d.total - d.ok) } @else { "–" } }
                        }
                    }
                }
            }
        }
    }
}

const SPARK_W: f64 = 160.0;
const SPARK_H: f64 = 24.0;

/// Players over the last 24 h: a single 1.5 px polyline, 160×24, no axes or fill, with the
/// current value and 24 h peak beside it. `None` with fewer than 2 samples.
pub fn sparkline(samples: &[(i64, i64)], now: i64) -> Option<Markup> {
    if samples.len() < 2 {
        return None;
    }
    let start = now - 86400;
    let peak = samples.iter().map(|s| s.1).max().unwrap_or(0);
    let current = samples.last().map(|s| s.1).unwrap_or(0);
    let max = peak.max(1) as f64;
    // Inset by half the stroke so the line isn't clipped at the edges.
    let (inset, h) = (1.0, SPARK_H - 2.0);
    let points = samples
        .iter()
        .map(|(t, p)| {
            let x = ((t - start).clamp(0, 86400) as f64 / 86400.0) * SPARK_W;
            let y = inset + h - (*p as f64 / max) * h;
            format!("{x:.1},{y:.1}")
        })
        .collect::<Vec<_>>()
        .join(" ");
    let summary = format!(
        "Players over the last 24 hours: now {}, peak {}",
        thousands(current),
        thousands(peak)
    );
    Some(html! {
        figure.chart.players {
            figcaption.chart-label aria-hidden="true" { "Players · 24 h" }
            div.spark-row {
                svg width="160" height="24" viewBox="0 0 160 24" role="img" aria-label=(summary) {
                    polyline.spark points=(points) {}
                }
                span.spark-nums aria-hidden="true" {
                    span.num { (thousands(current)) } " now · " span.num { (thousands(peak)) } " peak"
                }
            }
            table.sr {
                caption { "Players, last 24 hours" }
                thead { tr { th scope="col" { "Time" } th scope="col" { "Players" } } }
                tbody {
                    @for (t, p) in samples {
                        tr { td { (utc_stamp(*t)) } td { (p) } }
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(i: usize, total: i64, ok: i64) -> Day {
        Day {
            day: format!("2026-11-{:02}", i + 1),
            total,
            ok,
        }
    }

    #[test]
    fn day_classes() {
        assert_eq!(day_class(&day(0, 0, 0)), "u-none");
        assert_eq!(day_class(&day(0, 288, 288)), "u-hi");
        assert_eq!(day_class(&day(0, 200, 199)), "u-hi"); // 99.5 %
        assert_eq!(day_class(&day(0, 100, 96)), "u-mid");
        assert_eq!(day_class(&day(0, 100, 50)), "u-low");
        assert_eq!(day_class(&day(0, 100, 0)), "u-zero");
    }

    #[test]
    fn snapshot_uptime_strip_mixed() {
        // Every colour class, plus no-data days.
        let days: Vec<Day> = (0..30)
            .map(|i| match i {
                0..=4 => day(i, 0, 0),
                10 => day(i, 288, 280),
                15 => day(i, 288, 100),
                20 => day(i, 288, 0),
                _ => day(i, 288, 288),
            })
            .collect();
        insta::assert_snapshot!(
            "uptime_strip_mixed",
            uptime_strip(&days, false).into_string()
        );
    }

    #[test]
    fn snapshot_uptime_strip_no_data() {
        let days: Vec<Day> = (0..30).map(|i| day(i, 0, 0)).collect();
        insta::assert_snapshot!(
            "uptime_strip_no_data",
            uptime_strip(&days, false).into_string()
        );
    }

    #[test]
    fn collecting_shows_no_percentage() {
        // Less than 24 hours of checks: bars for what exists, but no percentage yet.
        let days: Vec<Day> = (0..30)
            .map(|i| {
                if i == 29 {
                    day(i, 12, 12)
                } else {
                    day(i, 0, 0)
                }
            })
            .collect();
        let html = uptime_strip(&days, true).into_string();
        assert!(html.contains(">Collecting data · 30 days<"), "{html}");
        assert!(html.contains("aria-label=\"Collecting data\""));
        assert!(!html.contains("% uptime · 30 days"));
    }

    #[test]
    fn snapshot_sparkline() {
        let now = 1_795_305_600;
        let samples: Vec<(i64, i64)> = (0..48)
            .map(|i| (now - 86400 + i * 1800, 40 + (i % 12) * 5))
            .collect();
        insta::assert_snapshot!(
            "sparkline_day",
            sparkline(&samples, now).unwrap().into_string()
        );
    }

    #[test]
    fn snapshot_sparkline_flat_zero() {
        let now = 1_795_305_600;
        let samples = vec![(now - 7200, 0), (now - 3600, 0), (now, 0)];
        insta::assert_snapshot!(
            "sparkline_flat_zero",
            sparkline(&samples, now).unwrap().into_string()
        );
    }

    #[test]
    fn sparkline_needs_two_samples() {
        assert!(sparkline(&[], 0).is_none());
        assert!(sparkline(&[(0, 5)], 0).is_none());
    }
}
