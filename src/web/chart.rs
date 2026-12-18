//! Server-rendered history charts in a stock-chart style (SPEC §12.7, D44, D45). No
//! libraries, no canvas.
//!
//! * The data line and its flat area fill are one SVG scaled to the plot (`viewBox` 1000×1000,
//!   `preserveAspectRatio="none"`, `vector-effect="non-scaling-stroke"`): straight segments
//!   between real points, miter joins.
//! * Gridlines, axis labels, the last-value marker and tags are positioned in percent, so the
//!   plot can be any width and height (CSS decides: 200 px, 160 px on phones, 72 px in the
//!   expanded row) while text stays 11 px and lines stay crisp (`shape-rendering:
//!   crispEdges`). The script draws the crosshair the same way.
//! * Colours come from CSS classes, so the theme switches automatically.
//! * Every chart has `role="img"` with a summary and a visually hidden table of the values.
//! * Snapshot-tested with `insta` (`src/web/snapshots/`).

use maud::{Markup, html};

use super::stockchart::{change, nice_ticks, pct, time_ticks, x_frac, y_domain, y_frac};
use crate::domain::history::{
    APP_DEFAULT, AppHistory, Bar, DAY, DirectoryHistory, Grain, Point, Range, STATS_DEFAULT,
    Source, down_overlap, history_note, thin,
};
use crate::domain::text::{percent, short_date, thousands, utc_stamp, ymd};

/// Most points drawn in one line (2 per pixel at the widest plot).
const MAX_POINTS: usize = 2000;
/// Rows in a line chart's hidden table (lowest and highest value per period).
const TABLE_ROWS: usize = 60;

/// One uptime bucket's state, the same rule at every range (D45 ribbon), from the app's
/// down periods (2+ consecutive failed checks, `status_transitions`), not the raw check
/// percentage: no checks → no data; no down time → up (neutral); down for less than half
/// of the bucket → degraded; half or more → down. A single failed check never colours it.
/// The header's percentage stays the raw one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpState {
    Up,
    Degraded,
    Down,
    NoData,
}

impl UpState {
    /// `[a, z)` is the part of the bucket shown (clamped to the axis, ending at now).
    fn of(b: &Bar, down: &[(i64, i64)], a: i64, z: i64) -> UpState {
        if b.total == 0 {
            return UpState::NoData;
        }
        let d = down_overlap(down, a, z);
        if d == 0 {
            UpState::Up
        } else if d * 2 < (z - a).max(1) {
            UpState::Degraded
        } else {
            UpState::Down
        }
    }

    fn class(self) -> &'static str {
        match self {
            UpState::Up => "r-up",
            UpState::Degraded => "r-deg",
            UpState::Down => "r-down",
            UpState::NoData => "r-none",
        }
    }

    /// For the script's crosshair (`data-up`).
    fn code(self) -> char {
        match self {
            UpState::Up => 'u',
            UpState::Degraded => 'g',
            UpState::Down => 'd',
            UpState::NoData => 'n',
        }
    }
}

/// Each bucket's part of the x axis `[start, now]` (as fractions; the last bucket ends at
/// now), with its state. Buckets entirely outside are left out.
fn bucket_spans(h: &AppHistory, start: i64) -> Vec<(f64, f64, &Bar, UpState)> {
    h.bars
        .iter()
        .filter_map(|b| {
            let (ta, tz) = (b.start.max(start), b.end.min(h.now));
            let a = x_frac(ta, start, h.now);
            let z = x_frac(tz, start, h.now);
            (z > a).then(|| (a, z, b, UpState::of(b, &h.down, ta, tz)))
        })
        .collect()
}

/// Neighbouring buckets in the same state merged into one run: a continuous ribbon with no
/// seams between equal colours.
fn runs(spans: &[(f64, f64, &Bar, UpState)]) -> Vec<(f64, f64, UpState)> {
    let mut out: Vec<(f64, f64, UpState)> = Vec::new();
    for &(a, z, _, s) in spans {
        match out.last_mut() {
            Some(last) if last.2 == s && (a - last.1).abs() < 1e-9 => last.1 = z,
            _ => out.push((a, z, s)),
        }
    }
    out
}

/// A bar's period, for its tooltip and the hidden table.
fn bar_label(b: &Bar, grain: Grain) -> String {
    let last_day = b.end - DAY;
    match grain {
        Grain::Hour => utc_stamp(b.start),
        Grain::SixHours => format!("{} to {}", utc_stamp(b.start), &utc_stamp(b.end)[11..]),
        Grain::Day => ymd(b.start),
        Grain::Week => format!("{} to {}", ymd(b.start), ymd(last_day)),
        Grain::Month => ymd(b.start)[..7].to_string(),
        Grain::Quarter => format!("{} to {}", &ymd(b.start)[..7], &ymd(last_day)[..7]),
    }
}

fn bar_text(b: &Bar, grain: Grain) -> String {
    let when = bar_label(b, grain);
    match b.percent() {
        None => format!("{when}: no data"),
        Some(p) => match b.total - b.ok {
            0 => format!("{when}: {}% uptime", percent(p)),
            1 => format!("{when}: {}% uptime, 1 failed check", percent(p)),
            n => format!(
                "{when}: {}% uptime, {} failed checks",
                percent(p),
                thousands(n)
            ),
        },
    }
}

/// "24h", "7d", "30d", "1y", "all time": the range in a chart header.
fn range_short(r: Range) -> &'static str {
    match r {
        Range::All => "all time",
        r => r.as_str(),
    }
}

/// How big a chart is drawn: the app page and `/stats`, or the expanded row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Full,
    Compact,
}

impl Size {
    fn y_ticks(self) -> usize {
        match self {
            Size::Full => 5,
            Size::Compact => 3,
        }
    }

    fn x_ticks(self) -> usize {
        match self {
            Size::Full => 6,
            Size::Compact => 3,
        }
    }

    fn class(self) -> &'static str {
        match self {
            Size::Full => "",
            Size::Compact => " compact",
        }
    }
}

/// What a line's values are called, in the header, the readout and the hidden table.
struct Unit {
    /// "player" / "players", "person online" / "people online", "live app" / "live apps".
    one: &'static str,
    many: &'static str,
    /// The readout's suffix for a point's second number: "apps reporting", "up".
    n_label: Option<&'static str>,
    column: &'static str,
    /// The hidden table's column for the second number.
    n_column: &'static str,
}

const PLAYERS: Unit = Unit {
    one: "player",
    many: "players",
    n_label: None,
    column: "Players",
    n_column: "",
};
const ONLINE: Unit = Unit {
    one: "person online",
    many: "people online",
    n_label: Some("apps reporting"),
    column: "People online",
    n_column: "Apps reporting",
};
const LIVE: Unit = Unit {
    one: "live app",
    many: "live apps",
    n_label: Some("up"),
    column: "Live apps",
    n_column: "Up",
};

/// A point's time in the hidden table: the exact time for raw points, the day for daily ones.
fn point_when(p: &Point, source: Source) -> String {
    match source {
        Source::Raw => utc_stamp(p.t),
        Source::Daily => ymd(p.t),
    }
}

/// One line to draw.
struct Series<'a> {
    /// `players`, `online` or `live`.
    class: &'static str,
    unit: &'a Unit,
    range: Range,
    source: Source,
    /// The data in `[start, end]`, oldest first, ending with the current value when there is
    /// one (see [`with_current`]).
    points: Vec<Point>,
    start: i64,
    end: i64,
    peak: i64,
    low: i64,
    avg: i64,
    /// "48 samples", "30 days".
    count: String,
    summary: String,
    caption: Option<Markup>,
    /// The range bar, in this chart's header (the first chart of a section).
    ranges: Option<Markup>,
    /// Down and degraded periods, drawn as faint full-height bands behind the line (app
    /// charts only: x fractions and state).
    bands: Vec<(f64, f64, UpState)>,
    /// Each uptime bucket as `start,end,state` (unix seconds; u/g/d/n), for the crosshair.
    up_attr: Option<String>,
}

/// The line ends at the current value: appended at `end` when the last point is older than
/// half an hour (daily averages, or a sample from earlier), so the last-value marker, the
/// header and the change all show "now".
fn with_current(mut points: Vec<Point>, current: Option<i64>, end: i64) -> Vec<Point> {
    if let Some(c) = current {
        let n = points.last().map(|p| p.n).unwrap_or(0);
        match points.last() {
            Some(p) if p.t >= end - 1800 => {}
            _ => points.push(Point { t: end, v: c, n }),
        }
    }
    points
}

/// A stock-chart line: the header (value, change, label, range bar), the stats line, the
/// plot with its right-hand y axis and last-value tag, the x axis, and the hidden table.
/// The script reads `data-pts` (`time,value[,second]` per drawn point, `;`-separated),
/// `data-start`/`data-end` and `data-lo`/`data-hi` for the crosshair.
fn stock(s: &Series, size: Size) -> Markup {
    let last = s.points.last().copied();
    let (vmin, vmax) = (
        s.points.iter().map(|p| p.v).min().unwrap_or(0),
        s.points.iter().map(|p| p.v).max().unwrap_or(0),
    );
    let (lo, hi) = y_domain(vmin, vmax);
    let yticks = nice_ticks(lo, hi, size.y_ticks());
    let xticks = time_ticks(s.start, s.end, s.range, size.x_ticks());
    let drawn = thin(&s.points, s.start, s.end, MAX_POINTS);
    let xy = |p: &Point| {
        (
            x_frac(p.t, s.start, s.end) * 1000.0,
            y_frac(p.v, lo, hi) * 1000.0,
        )
    };
    let line = drawn
        .iter()
        .map(|p| {
            let (x, y) = xy(p);
            format!("{x:.1},{y:.1}")
        })
        .collect::<Vec<_>>()
        .join(" ");
    let area = match (drawn.first(), drawn.last()) {
        (Some(f), Some(l)) if drawn.len() >= 2 => {
            format!("{line} {:.1},1000 {:.1},1000", xy(l).0, xy(f).0)
        }
        _ => String::new(),
    };
    let pts_attr = drawn
        .iter()
        .map(|p| match s.unit.n_label {
            Some(_) => format!("{},{},{}", p.t, p.v, p.n),
            None => format!("{},{}", p.t, p.v),
        })
        .collect::<Vec<_>>()
        .join(";");
    let chg = match (s.points.first(), last) {
        (Some(f), Some(l)) => Some(change(f.v, l.v)),
        _ => None,
    };
    let table = thin(&s.points, s.start, s.end, TABLE_ROWS);
    let label = format!("{} · {}", s.unit.many, range_short(s.range));
    html! {
        figure class={ "sc " (s.class) (size.class()) } data-tip="stock" data-pts=(pts_attr)
            data-start=(s.start) data-end=(s.end) data-lo=(format!("{lo:.3}")) data-hi=(format!("{hi:.3}"))
            data-res=(s.source.as_str()) data-one=(s.unit.one) data-many=(s.unit.many) data-n=[s.unit.n_label]
            data-up=[s.up_attr.as_deref()] {
            div.sc-head {
                span.sc-val { @match last { Some(p) => (thousands(p.v)), None => "–" } }
                @if let Some((text, dir)) = &chg { " " span class={ "sc-chg " (dir) } { (text) } }
                " " span.sc-lbl { (label) }
                @if let Some(r) = &s.ranges { (r) }
            }
            p.sc-stats {
                "peak " (thousands(s.peak)) " · low " (thousands(s.low)) " · avg " (thousands(s.avg)) " · " (s.count)
            }
            div.sc-grid {
                svg.sc-plot width="100%" role="img" aria-label=(s.summary) {
                    // Down and degraded periods behind everything else.
                    @for (a, z, st) in &s.bands {
                        rect class={ "sc-band " (st.class()) } x=(pct(*a)) y="0" width=(pct(z - a)) height="100%" {}
                    }
                    @for t in &yticks {
                        line.sc-gl x1="0" x2="100%" y1=(pct(y_frac(*t, lo, hi))) y2=(pct(y_frac(*t, lo, hi))) {}
                    }
                    @if !area.is_empty() {
                        svg.sc-data viewBox="0 0 1000 1000" preserveAspectRatio="none" width="100%" height="100%" {
                            polygon.sc-area points=(area) {}
                            polyline.sc-line points=(line) vector-effect="non-scaling-stroke" {}
                        }
                    }
                    @if let Some(p) = last {
                        @let (x, y) = (pct(x_frac(p.t, s.start, s.end)), pct(y_frac(p.v, lo, hi)));
                        line.sc-last x1=(x) x2="100%" y1=(y) y2=(y) {}
                        circle.sc-dot cx=(x) cy=(y) r="2.5" {}
                    } @else {
                        text.sc-empty x="50%" y="50%" text-anchor="middle" { "No data yet" }
                    }
                }
                svg.sc-y aria-hidden="true" {
                    @for t in &yticks {
                        svg y=(pct(y_frac(*t, lo, hi))) overflow="visible" {
                            line.sc-gl x1="0" x2="4" y1="0" y2="0" {}
                            text x="8" y="4" { (thousands(*t)) }
                        }
                    }
                    @if let Some(p) = last {
                        svg.sc-tag y=(pct(y_frac(p.v, lo, hi))) overflow="visible" {
                            rect x="1" y="-8" width="55" height="16" {}
                            text x="6" y="4" { (thousands(p.v)) }
                        }
                    }
                }
                svg.sc-x aria-hidden="true" {
                    title { "Times in UTC" }
                    @for (i, (t, l)) in xticks.iter().enumerate() {
                        @let f = x_frac(*t, s.start, s.end);
                        @let anchor = if f < 0.06 { "start" } else if f > 0.94 { "end" } else { "middle" };
                        text class=[(i % 2 == 1).then_some("xo")] x=(pct(f)) y="12" text-anchor=(anchor) { (l) }
                    }
                }
                span.sc-utc { "UTC" }
            }
            @if let Some(c) = &s.caption { (c) }
            table.sr {
                caption {
                    (s.unit.column) ", " (s.range.words()) " (times in UTC)"
                    @if table.len() < s.points.len() { "; lowest and highest value in each period" }
                }
                thead { tr {
                    th scope="col" { "Time" } th scope="col" { (s.unit.column) }
                    @if s.unit.n_label.is_some() { th scope="col" { (s.unit.n_column) } }
                } }
                tbody {
                    @for p in &table {
                        tr {
                            td { (point_when(p, s.source)) } td { (thousands(p.v)) }
                            @if s.unit.n_label.is_some() { td { (thousands(p.n)) } }
                        }
                    }
                }
            }
        }
    }
}

/// Where an app's charts start: the range's start, or later when its first uptime bar
/// starts later, so the line and the bars share one x axis.
fn app_start(h: &AppHistory) -> i64 {
    h.bars
        .first()
        .map(|b| b.start.max(h.start))
        .unwrap_or(h.start)
        .min(h.now)
}

/// An app's players over a range, if it has samples in it.
fn players_series(h: &AppHistory, start: i64, ranges: Option<Markup>) -> Option<Series<'static>> {
    let p = h.players.as_ref()?;
    let in_range: Vec<Point> = p.points.iter().copied().filter(|x| x.t >= start).collect();
    let (low, count) = match p.source {
        Source::Raw => (
            in_range.iter().map(|x| x.v).min(),
            format!("{} samples", thousands(in_range.len() as i64)),
        ),
        Source::Daily => {
            let days: Vec<_> = p.daily.iter().filter(|d| d.day + DAY > start).collect();
            (
                days.iter().map(|d| d.min).min(),
                format!("{} days", thousands(days.len() as i64)),
            )
        }
    };
    let points = with_current(in_range, p.current, h.now);
    let low = low
        .into_iter()
        .chain(p.current)
        .chain(points.iter().map(|x| x.v))
        .min()?;
    let mut summary = format!("Players over {}: ", h.range.words());
    if let Some(c) = p.current {
        summary.push_str(&format!("now {}, ", thousands(c)));
    }
    summary.push_str(&format!(
        "peak {}, low {}, average {}",
        thousands(p.peak),
        thousands(low),
        thousands(p.avg)
    ));
    let spans = bucket_spans(h, start);
    let bands = runs(&spans)
        .into_iter()
        .filter(|r| matches!(r.2, UpState::Down | UpState::Degraded))
        .collect();
    let up_attr = spans
        .iter()
        .map(|(_, _, b, s)| format!("{},{},{}", b.start.max(start), b.end.min(h.now), s.code()))
        .collect::<Vec<_>>()
        .join(";");
    Some(Series {
        class: "players",
        unit: &PLAYERS,
        range: h.range,
        source: p.source,
        points,
        start,
        end: h.now,
        peak: p.peak,
        low,
        avg: p.avg,
        count,
        summary,
        caption: None,
        ranges,
        bands,
        up_attr: Some(up_attr),
    })
}

/// Uptime under the line (D45 ribbon): one continuous ribbon across exactly the plot's x
/// range, 6 px under a players chart and 8 px alone, no gaps, square ends. Up is a quiet
/// grey, degraded and down the status colours, no data an outline. An invisible rect per
/// bucket carries its `<title>` (hover; the script steps through them with the keys); the
/// hidden table lists every bucket. The header reads "Uptime · 24h 99.3%".
fn uptime(h: &AppHistory, start: i64, size: Size, ranges: Option<Markup>, solo: bool) -> Markup {
    let has_data = h.bars.iter().any(|b| b.total > 0);
    let pct_text = match h.uptime() {
        Some(p) => format!("{}%", percent(p)),
        None if has_data => "collecting data".to_string(),
        None => "no data yet".to_string(),
    };
    let summary = match h.uptime() {
        Some(p) => {
            let bad = h
                .bars
                .iter()
                .filter(|b| b.total > 0 && b.ok < b.total)
                .count();
            format!(
                "{}% uptime over {}; {} of {} periods with failed checks",
                percent(p),
                h.range.words(),
                bad,
                h.bars.len()
            )
        }
        None if has_data => "Uptime: collecting data".to_string(),
        None => "No uptime data yet".to_string(),
    };
    let spans = bucket_spans(h, start);
    html! {
        figure class={ "sc-up" (size.class()) @if solo { " solo" } } data-tip="bars" {
            div.sc-head {
                span.chart-label { "Uptime · " (range_short(h.range)) " " span.sc-pct { (pct_text) } }
                @if let Some(r) = &ranges { (r) }
            }
            div.sc-grid {
                svg.sc-ribbon width="100%" role="img" aria-label=(summary) {
                    // No-data outlines first: the runs beside them cover their outer half.
                    @for (a, z, st) in runs(&spans).into_iter().filter(|r| r.2 == UpState::NoData).chain(runs(&spans).into_iter().filter(|r| r.2 != UpState::NoData)) {
                        rect class=(st.class()) x=(pct(a)) y="0" width=(pct(z - a)) height="100%" {}
                    }
                    @for (a, z, b, _) in &spans {
                        rect.sc-hit x=(pct(*a)) y="0" width=(pct(z - a)) height="100%" {
                            title { (bar_text(b, h.grain)) }
                        }
                    }
                }
                span {}
            }
            table.sr {
                caption { "Uptime per " (h.grain.as_str()) ", " (h.range.words()) }
                thead { tr { th scope="col" { "Period" } th scope="col" { "Uptime" } th scope="col" { "Failed checks" } } }
                tbody {
                    @for b in &h.bars {
                        tr {
                            td { (bar_label(b, h.grain)) }
                            td { @match b.percent() { Some(p) => { (percent(p)) "%" } None => { "no data" } } }
                            td { @if b.total > 0 { (thousands(b.total - b.ok)) } @else { "–" } }
                        }
                    }
                }
            }
        }
    }
}

/// The range links: plain links that work without the script (`?range=…#history`); the
/// script loads the charts in place.
fn range_bar(base: &str, current: Range, default: Range) -> Markup {
    html! {
        nav.ranges aria-label="History range" {
            @for r in Range::ALL {
                @let href = if r == default { format!("{base}#history") } else { format!("{base}?range={}#history", r.as_str()) };
                a href=(href) data-range=(r.as_str()) aria-current=[(r == current).then_some("true")] { (r.label()) }
            }
        }
    }
}

/// "History since 13 Dec 2026." when the range reaches back before the first data; with a
/// prefix, "People online: history since …".
fn since_note(prefix: &str, note: Option<i64>) -> Markup {
    let words = if prefix.is_empty() {
        "History since "
    } else {
        "history since "
    };
    html! {
        @if let Some(d) = note { p.quiet.hnote { (prefix) (words) (short_date(d)) "." } }
    }
}

/// An app's charts: players (with MSSP data) over uptime, on one x axis. The range bar sits
/// in the first chart's header; the expanded row has none.
fn app_charts(h: &AppHistory, size: Size, ranges: Option<Markup>) -> Markup {
    let start = app_start(h);
    match players_series(h, start, ranges.clone()) {
        Some(p) => html! { (stock(&p, size)) (uptime(h, start, size, None, false)) },
        // No players chart: the range bar goes on the uptime header, the ribbon is 8 px.
        None => uptime(h, start, size, ranges, true),
    }
}

/// The history section of an app page: the range bar, players and uptime. Also served
/// alone at `/a/<slug>/charts?range=…` for switching ranges in place.
pub fn app_history(slug: &str, h: &AppHistory) -> Markup {
    let base = format!("/a/{slug}");
    let ranges = range_bar(&base, h.range, APP_DEFAULT);
    html! {
        section.history #history aria-label="History" data-charts={ (base) "/charts" } {
            (app_charts(h, Size::Full, Some(ranges)))
            (since_note("", h.note()))
        }
    }
}

/// The expanded row's charts (§12.6, D45): the same style, compact, 24 hours, no range bar,
/// and a quiet link to the app page's full history.
pub fn row_history(slug: &str, h: &AppHistory) -> Markup {
    html! {
        div.history.compact {
            (app_charts(h, Size::Compact, None))
        }
        p.quiet.fullh { a href={ "/a/" (slug) "#history" } { "Full history →" } }
    }
}

/// `/stats`: people online and live apps over a range, in the same style. People online is
/// always drawn (D44); the caption says what it counts. D27 applies to the headline only.
pub fn directory_history(h: &DirectoryHistory) -> Markup {
    let line = |class: &'static str,
                unit: &'static Unit,
                l: &crate::domain::history::Line,
                caption: Option<Markup>,
                ranges: Option<Markup>,
                what: &str| {
        let points = with_current(l.points.clone(), Some(l.current), h.now);
        let low = points.iter().map(|p| p.v).min().unwrap_or(l.current);
        let count = match l.source {
            Source::Raw => format!("{} samples", thousands(l.points.len() as i64)),
            Source::Daily => format!("{} days", thousands(l.points.len() as i64)),
        };
        let summary = format!(
            "{what} over {}: now {}, peak {}, low {}, average {}",
            h.range.words(),
            thousands(l.current),
            thousands(l.peak),
            thousands(low),
            thousands(l.avg)
        );
        Series {
            class,
            unit,
            range: h.range,
            source: l.source,
            points,
            start: h.start,
            end: h.now,
            peak: l.peak.max(low),
            low,
            avg: l.avg,
            count,
            summary,
            caption,
            ranges,
            // The directory has no single uptime to band.
            bands: Vec::new(),
            up_attr: None,
        }
    };
    let on = &h.online;
    let online_caption = html! {
        p.quiet.cap {
            "Counted from apps that report player numbers (avg "
            (thousands(on.n_avg)) @if on.n_avg == 1 { " app" } @else { " apps" } ")."
        }
    };
    let mut online = line(
        "online",
        &ONLINE,
        on,
        Some(online_caption),
        Some(range_bar("/stats", h.range, STATS_DEFAULT)),
        "People online",
    );
    online.summary.push_str(&format!(
        ", counted from an average of {} apps that report player numbers",
        thousands(on.n_avg)
    ));
    let live = line("live", &LIVE, &h.live, None, None, "Live apps");
    let on_note = history_note(h.range, h.now, on.since);
    let live_note = history_note(h.range, h.now, h.live.since);
    html! {
        section.history #history aria-label="History" data-charts="/stats/charts" {
            (stock(&online, Size::Full))
            (stock(&live, Size::Full))
            @if on_note.is_some() && on_note == live_note {
                (since_note("", on_note))
            } @else {
                (since_note("People online: ", on_note))
                (since_note("Live apps: ", live_note))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-17 14:20 UTC.
    const HNOW: i64 = 1_797_465_600 + 14 * 3600 + 20 * 60;

    #[test]
    fn ribbon_states_and_runs() {
        let b = |start, total, ok| Bar {
            start,
            end: start + 10,
            total,
            ok,
        };
        // One rule at every range, from down periods, not the check percentage.
        let of = |bar: Bar, down: &[(i64, i64)]| UpState::of(&bar, down, bar.start, bar.end);
        assert_eq!(of(b(0, 0, 0), &[]), UpState::NoData);
        assert_eq!(
            of(b(0, 0, 0), &[(0, 10)]),
            UpState::NoData,
            "no checks: no data"
        );
        assert_eq!(of(b(0, 288, 288), &[]), UpState::Up);
        // Isolated failed checks (no down period) never colour the ribbon.
        assert_eq!(of(b(0, 100, 96), &[]), UpState::Up);
        assert_eq!(of(b(0, 100, 0), &[]), UpState::Up);
        // Down for less than half of the bucket: degraded; half or more: down.
        assert_eq!(of(b(0, 100, 60), &[(0, 4)]), UpState::Degraded);
        assert_eq!(of(b(0, 100, 50), &[(0, 5)]), UpState::Down);
        assert_eq!(of(b(0, 100, 0), &[(-50, 50)]), UpState::Down);
        // Periods outside the bucket don't count.
        assert_eq!(of(b(0, 100, 99), &[(10, 20)]), UpState::Up);
        // Equal neighbours merge into one run; the spans cover [start, now] edge to edge,
        // the last bucket ending at now.
        let h = AppHistory {
            range: Range::Day,
            now: 45,
            start: 0,
            since: Some(0),
            grain: Grain::Hour,
            bars: vec![
                b(-5, 12, 12),
                b(5, 12, 12),
                b(15, 12, 0),
                b(25, 0, 0),
                b(35, 12, 12),
                b(45, 12, 12),
            ],
            collecting: false,
            players: None,
            down: vec![(15, 25)],
        };
        let spans = bucket_spans(&h, 0);
        assert_eq!(
            spans.first().unwrap().0,
            0.0,
            "the first bucket starts at the left edge"
        );
        assert_eq!(
            spans.last().unwrap().1,
            1.0,
            "the last bucket ends at now, the right edge"
        );
        assert_eq!(spans.len(), 5, "the bucket starting at now has no width");
        let r = runs(&spans);
        assert_eq!(
            r.iter().map(|x| x.2).collect::<Vec<_>>(),
            [UpState::Up, UpState::Down, UpState::NoData, UpState::Up]
        );
        assert!(
            r.windows(2).all(|w| (w[0].1 - w[1].0).abs() < 1e-9),
            "no gaps"
        );
    }

    #[test]
    fn snapshot_history_every_range() {
        // The app page's and /stats' history sections, one snapshot per range, from the
        // deterministic fixture.
        let rows = crate::dev_fixture::rows(HNOW, 0);
        let aard = rows.iter().find(|r| r.slug == "aardwolf").unwrap();
        for r in Range::ALL {
            let h = crate::dev_fixture::app_history(aard, r, HNOW);
            insta::assert_snapshot!(
                format!("app_history_{}", r.as_str()),
                app_history("aardwolf", &h).into_string()
            );
            let d = crate::dev_fixture::directory_history(&rows, r, HNOW);
            insta::assert_snapshot!(
                format!("stats_history_{}", r.as_str()),
                directory_history(&d).into_string()
            );
        }
        let h = crate::dev_fixture::app_history(aard, Range::Day, HNOW);
        insta::assert_snapshot!("row_history", row_history("aardwolf", &h).into_string());
    }

    fn attr<'a>(html: &'a str, name: &str) -> &'a str {
        html.split(&format!("{name}=\""))
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
    }

    #[test]
    fn history_charts_stay_small_and_accessible() {
        let rows = crate::dev_fixture::rows(HNOW, 0);
        let aard = rows.iter().find(|r| r.slug == "aardwolf").unwrap();
        for r in Range::ALL {
            let h = crate::dev_fixture::app_history(aard, r, HNOW);
            let html = app_history("aardwolf", &h).into_string();
            let pts = attr(&html, "data-pts");
            assert!(pts.split(';').count() <= MAX_POINTS, "{r:?}");
            // Ribbon buckets: at most 52, each with a tooltip; every chart has a hidden table.
            let bars = html.matches("<rect class=\"sc-hit\"").count();
            assert!((1..=52).contains(&bars), "{r:?}: {bars}");
            assert_eq!(
                html.matches("<title>").count(),
                bars + 1,
                "bars + the axis note"
            );
            assert_eq!(html.matches("role=\"img\"").count(), 2);
            assert_eq!(html.matches("<table class=\"sr\">").count(), 2);
            // Exactly one current range, and every range is a plain link.
            assert_eq!(html.matches("aria-current=\"true\"").count(), 1);
            assert_eq!(html.matches("#history\" data-range=").count(), 5);
            // Stock-chart parts: 3–5 y ticks, a last-value tag, x labels, UTC stated once.
            let gl = html
                .matches("<line class=\"sc-gl\" x1=\"0\" x2=\"100%\"")
                .count();
            assert!((2..=5).contains(&gl), "{r:?}: {gl} gridlines");
            assert_eq!(html.matches("class=\"sc-tag\"").count(), 1);
            assert!(html.contains("<title>Times in UTC</title>"));
            assert!(html.contains("vector-effect=\"non-scaling-stroke\""));
            assert!(html.contains("class=\"sc-chg "), "{r:?}: the change");
            assert!(html.contains("<p class=\"sc-stats\">peak "));
        }
    }

    #[test]
    fn the_line_ends_at_the_current_value() {
        let pts = vec![Point::new(0, 10), Point::new(DAY / 2, 12)];
        // Daily averages: the current value is appended at the end.
        let out = with_current(pts.clone(), Some(20), DAY);
        assert_eq!(out.last(), Some(&Point::new(DAY, 20)));
        // A fresh sample already is the current value.
        let out = with_current(pts.clone(), Some(12), DAY / 2 + 600);
        assert_eq!(out.len(), 2);
        assert_eq!(with_current(pts.clone(), None, DAY), pts);
    }

    #[test]
    fn ssh_apps_and_new_apps_have_no_broken_charts() {
        let rows = crate::dev_fixture::rows(HNOW, 0);
        let ssh = rows
            .iter()
            .find(|r| r.protocol == crate::domain::Protocol::Ssh)
            .unwrap();
        let h = crate::dev_fixture::app_history(ssh, Range::Month, HNOW);
        let html = app_history(&ssh.slug, &h).into_string();
        // Uptime alone: the 8 px ribbon (`solo`).
        assert!(html.contains("class=\"sc-up solo\"") && !html.contains("class=\"sc players"));
        // SSH apps: the range bar moves to the uptime header.
        assert_eq!(html.matches("data-range=").count(), 5);
        // No data at all yet: bars for the range, a plain label, no percentage, no note.
        let mut empty = h.clone();
        empty.since = None;
        empty.collecting = true;
        for b in &mut empty.bars {
            b.total = 0;
            b.ok = 0;
        }
        let html = app_history(&ssh.slug, &empty).into_string();
        assert!(
            html.contains("<span class=\"sc-pct\">no data yet</span>"),
            "{html}"
        );
        assert!(!html.contains("History since"));
    }

    #[test]
    fn stats_caption_counts_reporting_apps() {
        let rows = crate::dev_fixture::rows(HNOW, 0);
        let d = crate::dev_fixture::directory_history(&rows, Range::Month, HNOW);
        let html = directory_history(&d).into_string();
        assert!(
            html.contains(&format!(
                "Counted from apps that report player numbers (avg {} apps).",
                d.online.n_avg
            )),
            "{html}"
        );
        // The readout carries the reporting count per point.
        assert!(html.contains("data-n=\"apps reporting\""));
        assert!(html.contains("data-n=\"up\""));
        // One range bar, in the first chart's header.
        assert_eq!(html.matches("<nav class=\"ranges\"").count(), 1);
    }

    #[test]
    fn empty_lines_say_so() {
        let rows = crate::dev_fixture::rows(HNOW, 0);
        let mut d = crate::dev_fixture::directory_history(&rows, Range::Day, HNOW);
        d.online.points.clear();
        d.online.current = 0;
        let html = directory_history(&d).into_string();
        // The current value still makes one point: a tag and a dot, no broken polyline.
        assert!(html.contains("class=\"sc online\""));
        assert!(!html.contains("points=\"\""), "no empty polyline");
    }
}
