//! The terminal welcome screen's "right now" sections (SPEC §10, §13; D22, D30). Pure.
//!
//! Sections, in order: Busiest now, Back up, New this week, Start here. An app appears at
//! most once, in the first section it qualifies for. Busiest now, New this week and Start
//! here show only apps whose status is up or degraded; Back up is up by definition.

use super::listing::{self, ListingRow};
use super::{State, Status};

/// Back up: down for at least this long before coming back (§10).
pub const BACK_UP_MIN_DOWN_SECS: i64 = 6 * 3600;
/// Back up: came back within this window (§10).
pub const BACK_UP_WINDOW_SECS: i64 = 86400;
pub const MAX_BUSIEST: usize = 5;
/// Busiest now is omitted with fewer qualifying apps than this (§10).
pub const MIN_BUSIEST: usize = 2;
pub const MAX_BACK_UP: usize = 3;
pub const MAX_NEW: usize = 3;

/// A `down` → `up` transition, as read from `status_transitions` (§4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackUpEvent {
    pub slug: String,
    /// When the app came back up.
    pub back_at: i64,
    /// When the down period began (the transition into `down`).
    pub down_since: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionKind {
    Busiest,
    BackUp,
    New,
    StartHere,
}

impl SectionKind {
    pub fn heading(self) -> &'static str {
        match self {
            SectionKind::Busiest => "BUSIEST NOW",
            SectionKind::BackUp => "BACK UP",
            SectionKind::New => "NEW THIS WEEK",
            SectionKind::StartHere => "START HERE",
        }
    }
}

/// What the entry's "what's happening" column says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// "212 online"
    Online(i64),
    /// "back after 3 days": seconds it was down.
    BackAfter(i64),
    /// "added 2 days ago": when it went live.
    Added(i64),
    /// Start here: the curator's note, else the MSSP genre, else the kind (D31).
    Note,
}

#[derive(Debug, Clone)]
pub struct Entry<'a> {
    pub row: &'a ListingRow,
    pub signal: Signal,
}

#[derive(Debug, Clone)]
pub struct Section<'a> {
    pub kind: SectionKind,
    pub entries: Vec<Entry<'a>>,
}

fn answering(r: &ListingRow) -> bool {
    r.state == State::Live && matches!(r.status, Status::Up | Status::Degraded)
}

/// Busiest now: top live apps by fresh MSSP players; empty if fewer than [`MIN_BUSIEST`].
pub fn busiest(rows: &[ListingRow]) -> Vec<&ListingRow> {
    let mut v: Vec<&ListingRow> = rows
        .iter()
        .filter(|r| answering(r) && r.live_players().is_some())
        .collect();
    v.sort_by(|a, b| {
        b.live_players()
            .cmp(&a.live_players())
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    v.truncate(MAX_BUSIEST);
    if v.len() < MIN_BUSIEST {
        v.clear();
    }
    v
}

/// Back up: apps that came back from `down` within the last 24 h after at least 6 h down,
/// newest first, one entry per app, and only while they're still answering.
pub fn back_up<'a>(
    rows: &'a [ListingRow],
    events: &[BackUpEvent],
    now: i64,
) -> Vec<(&'a ListingRow, i64)> {
    let mut ev: Vec<&BackUpEvent> = events
        .iter()
        .filter(|e| {
            now - e.back_at <= BACK_UP_WINDOW_SECS
                && e.back_at <= now
                && e.back_at - e.down_since >= BACK_UP_MIN_DOWN_SECS
        })
        .collect();
    ev.sort_by(|a, b| b.back_at.cmp(&a.back_at).then_with(|| a.slug.cmp(&b.slug)));
    let mut out: Vec<(&ListingRow, i64)> = Vec::new();
    for e in ev {
        if out.iter().any(|(r, _)| r.slug == e.slug) {
            continue;
        }
        if let Some(r) = rows.iter().find(|r| r.slug == e.slug && answering(r)) {
            out.push((r, e.back_at - e.down_since));
        }
        if out.len() == MAX_BACK_UP {
            break;
        }
    }
    out
}

/// "back after 7 hours" under 48 h, "back after 3 days" from 48 h (§13).
pub fn back_label(down_secs: i64) -> String {
    let h = down_secs.max(0) / 3600;
    if down_secs < 48 * 3600 {
        if h == 1 {
            "back after 1 hour".into()
        } else {
            format!("back after {h} hours")
        }
    } else {
        format!("back after {} days", down_secs / 86400)
    }
}

/// All welcome sections in order, deduplicated, empty ones omitted. Not yet fitted to the
/// terminal height (that depends on the layout; see `term::render`).
pub fn sections<'a>(rows: &'a [ListingRow], events: &[BackUpEvent], now: i64) -> Vec<Section<'a>> {
    let mut seen: Vec<&str> = Vec::new();
    let mut out = Vec::new();
    let mut push = |kind: SectionKind, entries: Vec<Entry<'a>>, seen: &mut Vec<&'a str>| {
        let entries: Vec<Entry<'a>> = entries
            .into_iter()
            .filter(|e| !seen.contains(&e.row.slug.as_str()))
            .collect();
        for e in &entries {
            seen.push(e.row.slug.as_str());
        }
        if !entries.is_empty() {
            out.push(Section { kind, entries });
        }
    };

    let busy = busiest(rows)
        .into_iter()
        .map(|r| Entry {
            row: r,
            signal: Signal::Online(r.live_players().unwrap_or(0)),
        })
        .collect();
    push(SectionKind::Busiest, busy, &mut seen);

    let back = back_up(rows, events, now)
        .into_iter()
        .map(|(r, secs)| Entry {
            row: r,
            signal: Signal::BackAfter(secs),
        })
        .collect();
    push(SectionKind::BackUp, back, &mut seen);

    let new: Vec<Entry> = listing::new_this_week(rows, now, usize::MAX)
        .into_iter()
        .filter(|r| answering(r))
        .filter(|r| !seen.contains(&r.slug.as_str()))
        .take(MAX_NEW)
        .map(|r| Entry {
            row: r,
            signal: Signal::Added(r.live_at.unwrap_or(now)),
        })
        .collect();
    push(SectionKind::New, new, &mut seen);

    let start = listing::start_here(rows)
        .into_iter()
        .filter(|r| answering(r))
        .map(|r| Entry {
            row: r,
            signal: Signal::Note,
        })
        .collect();
    push(SectionKind::StartHere, start, &mut seen);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::listing::tests::row;

    const H: i64 = 3600;
    const NOW: i64 = 1_000_000;

    fn slugs(s: &Section) -> Vec<String> {
        s.entries.iter().map(|e| e.row.slug.clone()).collect()
    }

    #[test]
    fn busiest_needs_two_and_skips_down() {
        let mut rows = vec![row("a"), row("b"), row("c")];
        rows[0].players = Some(10);
        assert!(
            busiest(&rows).is_empty(),
            "one reporting app is not a section"
        );
        rows[1].players = Some(50);
        rows[2].players = Some(99);
        rows[2].status = Status::Down;
        let b: Vec<&str> = busiest(&rows).iter().map(|r| r.slug.as_str()).collect();
        assert_eq!(b, ["b", "a"]);
    }

    #[test]
    fn back_up_rules() {
        let mut rows = vec![row("a"), row("b"), row("c"), row("d"), row("e")];
        rows[3].status = Status::Down; // went down again since: not shown
        let ev = |slug: &str, back_ago: i64, down_for: i64| BackUpEvent {
            slug: slug.into(),
            back_at: NOW - back_ago,
            down_since: NOW - back_ago - down_for,
        };
        let events = vec![
            ev("a", H, 3 * 86400),      // shown: back after 3 days
            ev("b", 2 * H, 5 * H),      // down < 6 h: not shown
            ev("c", 25 * H, 10 * H),    // back > 24 h ago: not shown
            ev("d", H, 10 * H),         // down again now
            ev("e", 30 * 60, 7 * H),    // shown, newest
            ev("e", 20 * H, 9 * 86400), // older event for the same app: one entry only
            ev("zz", H, 10 * H),        // not a listed app
        ];
        let got: Vec<(&str, i64)> = back_up(&rows, &events, NOW)
            .into_iter()
            .map(|(r, s)| (r.slug.as_str(), s))
            .collect();
        assert_eq!(got, [("e", 7 * H), ("a", 3 * 86400)]);
    }

    #[test]
    fn back_labels() {
        assert_eq!(back_label(H), "back after 1 hour");
        assert_eq!(back_label(7 * H + 59 * 60), "back after 7 hours");
        assert_eq!(back_label(47 * H), "back after 47 hours");
        assert_eq!(back_label(48 * H), "back after 2 days");
        assert_eq!(back_label(3 * 86400 + 5 * H), "back after 3 days");
    }

    #[test]
    fn sections_dedupe_filter_and_omit_empty() {
        let mut rows: Vec<ListingRow> = ["m1", "m2", "new1", "feat", "featdown", "both"]
            .iter()
            .map(|s| row(s))
            .collect();
        rows[0].players = Some(40);
        rows[1].players = Some(30);
        rows[2].live_at = Some(NOW - 86400);
        rows[3].featured_rank = Some(2);
        rows[4].featured_rank = Some(1);
        rows[4].status = Status::Down; // featured but down: not on the welcome screen
        rows[5].featured_rank = Some(3);
        rows[5].live_at = Some(NOW - 3600); // new AND featured: shown once, under New
        let s = sections(&rows, &[], NOW);
        let kinds: Vec<SectionKind> = s.iter().map(|x| x.kind).collect();
        assert_eq!(
            kinds,
            [
                SectionKind::Busiest,
                SectionKind::New,
                SectionKind::StartHere
            ],
            "Back up is omitted when empty"
        );
        assert_eq!(slugs(&s[0]), ["m1", "m2"]);
        assert_eq!(slugs(&s[1]), ["both", "new1"]);
        assert_eq!(slugs(&s[2]), ["feat"]);
        assert!(sections(&[], &[], NOW).is_empty());
    }

    #[test]
    fn imported_and_degraded() {
        let mut rows = vec![row("imp"), row("deg")];
        rows[0].live_at = Some(NOW - 60);
        rows[0].imported = true; // never "new" (D11)
        rows[1].live_at = Some(NOW - 60);
        rows[1].status = Status::Degraded; // degraded still counts as answering
        let s = sections(&rows, &[], NOW);
        assert_eq!(s.len(), 1);
        assert_eq!(slugs(&s[0]), ["deg"]);
    }
}
