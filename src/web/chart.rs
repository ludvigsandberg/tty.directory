//! Server-rendered inline SVG charts (SPEC §12.7). No libraries, no canvas.
//!
//! * Colours come from CSS classes (`u-hi`, `u-mid`, …, `spark`), so the theme switches
//!   automatically.
//! * Each chart has `role="img"` plus an `aria-label` summary, and a visually hidden
//!   `<table>` of the values.
//! * Snapshot-tested with `insta` (`src/web/snapshots/`).
//!
//! 0.3.0: the expanded listing's history chart with a range picker replaces the 30-day strip
//! and the 24-hour sparkline. It is drawn with their exact elements and classes: the strip's
//! bars (6 px, 2 px apart while they fit; shaded `u-*`), the sparkline's `.spark` line and
//! `.spark-nums`, in the strip's width, so nothing new appears on the page.

use maud::{Markup, html};

use crate::domain::listing::UPTIME_NEW_HINT;
use crate::domain::range::{Bucket, Range, Series, Shade, period};
use crate::domain::text::{percent, thousands};

const BAR_W: u32 = 6;
const GAP: u32 = 2;
const STRIP_H: u32 = 20;

/// The range chart's width: the 30-day strip's (30 bars of 6 px, 2 px apart), so the chart
/// takes the same place in the expanded row as the strip it replaces.
pub const RANGE_W: u32 = 30 * (BAR_W + GAP) - GAP;
/// More buckets than this and the bars touch (7d, 1y, All): a 2 px gap wouldn't fit.
const GAP_UNTIL: usize = 60;

fn shade_class(s: Shade) -> &'static str {
    match s {
        Shade::None => "u-hi",
        Shade::Mid => "u-mid",
        Shade::Low => "u-low",
        Shade::Zero => "u-zero",
        Shade::NoData => "u-none",
    }
}

/// One bucket's text: the hover readout, the bar's `<title>` and the hidden table row.
fn bucket_text(s: &Series, b: &Bucket) -> String {
    let mut t = period(b, s.step);
    // Every bucket's players figure is an average over it (sum / samples).
    if let Some(p) = b.players {
        t.push_str(&format!(" · avg {} players", thousands(p.round() as i64)));
    }
    match b.uptime() {
        Some(u) => t.push_str(&format!(" · {}% uptime", percent(u))),
        None => t.push_str(" · no checks"),
    }
    t
}

/// The players line as polylines in a 1000 × 24 box: every sample for 24h, otherwise each
/// bucket's average at its middle; a bucket without players breaks the line.
fn player_runs(s: &Series) -> Vec<String> {
    let span = (s.to - s.from).max(1) as f64;
    let pts: Vec<Option<(f64, f64)>> = if s.points.is_empty() {
        s.buckets
            .iter()
            .map(|b| {
                b.players
                    .map(|p| (((b.start + b.end) / 2 - s.from) as f64 / span, p))
            })
            .collect()
    } else {
        s.points
            .iter()
            .map(|(t, p)| Some(((t - s.from) as f64 / span, *p as f64)))
            .collect()
    };
    let top = pts
        .iter()
        .flatten()
        .fold(0.0f64, |m, p| m.max(p.1))
        .max(1.0);
    let mut runs = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    for p in pts.iter().chain([&None]) {
        match p {
            Some((x, y)) => {
                // Inset by half the stroke so the line isn't clipped, as the sparkline was.
                let yy = 1.0 + 22.0 - (y / top) * 22.0;
                cur.push(format!("{:.1},{:.1}", x.clamp(0.0, 1.0) * 1000.0, yy));
            }
            None => {
                if cur.len() > 1 {
                    runs.push(cur.join(" "));
                }
                cur.clear();
            }
        }
    }
    runs
}

/// The expanded listing's history chart (0.3.0) over a range picked with plain links
/// (`?range=`), which app.js swaps in place from `/a/<slug>/chart`. MSSP apps get the players
/// line above the uptime bars; others get the uptime bars alone. Bars are shaded with the
/// strip's colours: hourly as the strip always did, daily and weekly only below 99 %. Hover
/// shows the bucket under the pointer in the label (app.js); without JS each bar has a
/// `<title>` and the hidden table has every value. `collecting`: under 24 hours of checks,
/// so no percentage yet: "new" (the list's rule, D54).
pub fn range_chart(slug: &str, s: &Series, offered: &[Range], collecting: bool) -> Markup {
    let n = s.buckets.len().max(1);
    let gap = if n <= GAP_UNTIL { GAP } else { 0 };
    let unit = BAR_W + GAP;
    let vb_w = n as u32 * unit - gap;
    let players = s.has_players();
    // Under 24 hours of checks, or none at all: "new", as in the list (D54).
    let pct = if collecting { None } else { s.uptime() };
    let title = format!(
        "{} · {}",
        if players { "Players" } else { "Uptime" },
        s.range.label()
    );
    let summary = match pct {
        Some(p) => format!("{}% uptime", percent(p)),
        None => format!("New · {}", UPTIME_NEW_HINT.to_lowercase()),
    };
    let tips: Vec<String> = s.buckets.iter().map(|b| bucket_text(s, b)).collect();
    let runs = player_runs(s);
    let peak = s
        .buckets
        .iter()
        .filter_map(|b| b.players_max)
        .chain(s.points.iter().map(|p| p.1))
        .max()
        .unwrap_or(0);
    let latest = s.points.last().map(|p| p.1).or_else(|| {
        s.buckets
            .iter()
            .rev()
            .find_map(|b| b.players)
            .map(|p| p.round() as i64)
    });
    let now_word = if s.points.is_empty() { "avg" } else { "now" };
    let line_summary = format!(
        "Players, {}: {} {}, peak {}",
        s.range.label(),
        now_word,
        thousands(latest.unwrap_or(0)),
        thousands(peak)
    );
    html! {
        figure.chart.range data-range-chart=(slug) data-tips=(tips.join("\n")) {
            figcaption.chart-label {
                span.range-title { (title) } " · "
                span.range-read data-default=(summary) { (summary) }
            }
            @if offered.len() > 1 {
                nav.tabs.ranges aria-label="Range" {
                    @for (i, r) in offered.iter().enumerate() {
                        @if i > 0 { span.sep aria-hidden="true" { "·" } }
                        a.tab href={ "/a/" (slug) "?range=" (r.as_str()) } data-range=(r.as_str())
                            aria-current=[(*r == s.range).then_some("true")] { (r.link()) }
                    }
                }
            }
            @if players && !runs.is_empty() {
                div.spark-row {
                    svg.range-plot width=(RANGE_W) height="24" viewBox="0 0 1000 24" preserveAspectRatio="none"
                        role="img" aria-label=(line_summary) {
                        @for r in &runs {
                            polyline.spark points=(r) vector-effect="non-scaling-stroke" {}
                        }
                    }
                    span.spark-nums aria-hidden="true" {
                        span.num { (thousands(latest.unwrap_or(0))) } " " (now_word) " · "
                        span.num { (thousands(peak)) } " peak"
                    }
                }
            }
            svg.range-plot width=(RANGE_W) height=(STRIP_H) viewBox={ "0 0 " (vb_w) " " (STRIP_H) }
                preserveAspectRatio="none" role="img" aria-label={ (title) ": " (summary) } {
                @for (i, b) in s.buckets.iter().enumerate() {
                    rect class=(shade_class(b.shade(s.is_daily()))) x=(i as u32 * unit) y="0"
                        width=(unit - gap) height=(STRIP_H) {
                        title { (tips[i]) }
                    }
                }
            }
            // A table can't shrink below its content, so a block wrapper does the clipping.
            div.sr {
                table {
                    caption { (title) }
                    thead { tr { th scope="col" { "Period" } th scope="col" { "Value" } } }
                    tbody {
                        @for (b, t) in s.buckets.iter().zip(&tips) {
                            tr { td { (period(b, s.step)) } td { (t.split_once(" · ").map(|x| x.1).unwrap_or("")) } }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::range::{Rows, available, build, day_floor};

    const DAY: i64 = 86400;
    const NOW: i64 = 1_795_305_600 + 12 * 3600; // 2026-11-22 12:00 UTC

    fn mssp_rows() -> Rows {
        Rows {
            samples: (0..48)
                .map(|i| (NOW - DAY + i * 1800, 40 + (i % 12) * 5))
                .collect(),
            hourly_checks: (0..25)
                .map(|h| {
                    let t = (NOW - DAY) / 3600 * 3600 + h * 3600;
                    (t, 12, if h == 7 { 6 } else { 12 })
                })
                .collect(),
            oldest: Some(NOW - 40 * DAY),
            ..Rows::default()
        }
    }

    #[test]
    fn snapshot_24h_with_players() {
        let rows = mssp_rows();
        let s = build(Range::Day, &rows, NOW);
        insta::assert_snapshot!(
            "range_24h_players",
            range_chart("aardwolf", &s, &available(rows.oldest, NOW), false).into_string()
        );
    }

    #[test]
    fn snapshot_30d_uptime_only() {
        let today = day_floor(NOW);
        let rows = Rows {
            uptime_daily: (0..30)
                // 98.96 % (shaded: under 99), 99.3 % (not shaded on a daily range, though
                // the hourly rule's 99.5 would shade it).
                .map(|i| {
                    let ok = match i {
                        3 => 285,
                        5 => 286,
                        _ => 288,
                    };
                    (today - i * DAY, 288, ok)
                })
                .collect(),
            oldest: Some(today - 40 * DAY),
            ..Rows::default()
        };
        let s = build(Range::Month, &rows, NOW);
        let html = range_chart("pixelwar", &s, &available(rows.oldest, NOW), false).into_string();
        assert!(
            !html.contains("polyline"),
            "no players line without player counts"
        );
        assert!(html.contains("Uptime · 30 days"));
        assert_eq!(
            html.matches("class=\"u-mid\"").count(),
            1,
            "only the day under 99 %"
        );
        insta::assert_snapshot!("range_30d_uptime", html);
    }

    #[test]
    fn range_links_are_plain_links_for_the_offered_ranges_only() {
        let rows = mssp_rows();
        let offered = available(rows.oldest, NOW);
        let s = build(Range::Month, &Rows::default(), NOW);
        let html = range_chart("aardwolf", &s, &offered, false).into_string();
        assert!(html.contains("<a class=\"tab\" href=\"/a/aardwolf?range=30d\" data-range=\"30d\" aria-current=\"true\">30d</a>"));
        assert!(html.contains("href=\"/a/aardwolf?range=24h\""));
        assert!(html.contains("href=\"/a/aardwolf?range=1y\""));
        assert!(
            !html.contains("range=all"),
            "40 days of data: All isn't offered"
        );
        // One range only: no picker at all.
        let one = range_chart("x", &s, &[Range::Day], false).into_string();
        assert!(!one.contains("class=\"tabs ranges\""));
    }

    #[test]
    fn under_a_day_is_new() {
        let rows = Rows {
            hourly_checks: vec![(NOW / 3600 * 3600 - 3600, 12, 12)],
            oldest: Some(NOW - 3600),
            ..Rows::default()
        };
        let s = build(Range::Day, &rows, NOW);
        let html = range_chart("x", &s, &available(rows.oldest, NOW), true).into_string();
        assert!(
            html.contains(
                "data-default=\"New · checked for less than a day\">New · checked for less than a day<"
            ),
            "{html}"
        );
        // No checks at all reads the same (D54: never a blank, never a second wording).
        let none = build(Range::Day, &Rows::default(), NOW);
        let html = range_chart("x", &none, &[Range::Day], true).into_string();
        assert!(
            html.contains(">New · checked for less than a day<"),
            "{html}"
        );
    }
}
