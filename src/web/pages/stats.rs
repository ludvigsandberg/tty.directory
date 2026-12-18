//! `/stats` (D40): a few plain numbers about the directory, from the same public listing as
//! everything else. "Submitted in the last 30 days" leaves out imported rows (D11), like
//! New this week and the feed.

use maud::{Markup, html};

use super::layout::{Head, Site, page};
use crate::domain::history::DirectoryHistory;
use crate::domain::listing::{self, Headline, ListingRow};
use crate::domain::text::{ago, rfc3339, thousands, utc_stamp};
use crate::domain::{Kind, State, Status};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stats {
    /// (kind, live, up), every kind.
    pub per_kind: Vec<(Kind, usize, usize)>,
    pub live: usize,
    pub up: usize,
    pub headline: Headline,
    pub submitted_30d: usize,
    pub last_checked: Option<i64>,
}

pub fn compute(rows: &[ListingRow], now: i64) -> Stats {
    let totals = listing::totals(rows);
    let per_kind = Kind::ALL
        .iter()
        .map(|k| {
            let live = rows
                .iter()
                .filter(|r| r.kind == *k && r.state == State::Live)
                .count();
            let up = rows
                .iter()
                .filter(|r| r.kind == *k && r.state == State::Live && r.status == Status::Up)
                .count();
            (*k, live, up)
        })
        .collect();
    Stats {
        per_kind,
        live: totals.live_count,
        up: totals.up_count,
        headline: listing::headline(&totals),
        submitted_30d: rows
            .iter()
            .filter(|r| !r.imported && r.live_at.is_some_and(|t| t >= now - 30 * 86400))
            .count(),
        last_checked: rows.iter().filter_map(|r| r.last_checked_at).max(),
    }
}

fn kind_label(k: Kind) -> &'static str {
    match k {
        Kind::Mud => "MUDs",
        Kind::Bbs => "BBSes",
        Kind::App => "Apps",
        Kind::Pubnix => "Pubnixes",
        Kind::Other => "Other",
    }
}

pub fn page_for(site: Site<'_>, s: &Stats, now: i64, history: &DirectoryHistory) -> Markup {
    page(
        site,
        Head {
            title: "Stats · tty.directory",
            description: "How many terminal apps are live and up right now, how many people are online, and how many were added recently.",
            path: Some("/stats"),
            og_type: "website",
            json_ld: None,
        },
        html! {
            main.plain.wide {
                h1 { "Stats" }
                dl.meta.stats {
                    dt { "Live apps" } dd { (thousands(s.live as i64)) }
                    dt { "Up right now" } dd { (thousands(s.up as i64)) }
                    @match s.headline {
                        Headline::Online { total, .. } => {
                            dt { "People online" }
                            dd { (thousands(total)) "+ " span.quiet { "(counted from MUDs that report players via MSSP)" } }
                        }
                        Headline::Counts { .. } => {}
                    }
                    dt { "Submitted in the last 30 days" } dd { (thousands(s.submitted_30d as i64)) }
                    dt { "Last checked" }
                    dd {
                        @match s.last_checked {
                            Some(t) => { time datetime=(rfc3339(t)) title=(utc_stamp(t)) { (ago(t, now)) } }
                            None => { "not yet" }
                        }
                    }
                }
                h2 { "Over time" }
                (crate::web::chart::directory_history(history))
                h2 { "By kind" }
                dl.meta.stats {
                    @for (k, live, up) in &s.per_kind {
                        dt {
                            @match listing::category_path(*k) {
                                Some(p) => { a href=(p) { (kind_label(*k)) } }
                                None => { (kind_label(*k)) }
                            }
                        }
                        dd { (thousands(*live as i64)) " live · " (thousands(*up as i64)) " up" }
                    }
                }
                p.quiet {
                    "The same numbers as the directory, checked every few minutes. The whole list is at "
                    a href="/listings.json" { "/listings.json" } "; these charts as data at "
                    a href="/stats/history.json" { "/stats/history.json" } "."
                }
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::listing::tests::row;

    const NOW: i64 = 1_800_000_000;

    #[test]
    fn submitted_in_30_days_leaves_out_imports_and_old_ones() {
        let mut fresh = row("fresh");
        fresh.live_at = Some(NOW - 2 * 86400);
        let mut imported = row("imported");
        imported.live_at = Some(NOW - 86400);
        imported.imported = true;
        let mut old = row("old");
        old.live_at = Some(NOW - 31 * 86400);
        let mut edge = row("edge");
        edge.live_at = Some(NOW - 30 * 86400);
        let s = compute(&[fresh, imported, old, edge], NOW);
        assert_eq!(s.submitted_30d, 2, "fresh and edge only (D11)");
    }

    #[test]
    fn counts_per_kind_and_the_headline_rule() {
        let mut rows = vec![row("m1"), row("m2"), row("b1")];
        rows[1].status = Status::Down;
        rows[2].kind = Kind::Bbs;
        let mut dormant = row("d");
        dormant.state = State::Dormant;
        dormant.status = Status::Down;
        rows.push(dormant);
        rows[0].last_checked_at = Some(NOW - 60);
        let s = compute(&rows, NOW);
        assert_eq!(s.live, 3);
        assert_eq!(s.up, 2);
        assert_eq!(s.per_kind[0], (Kind::Mud, 2, 1));
        assert_eq!(s.per_kind[1], (Kind::Bbs, 1, 1));
        assert_eq!(s.last_checked, Some(NOW - 60));
        // Same rule as the home page (D27): no players reported, so no people-online line.
        assert_eq!(s.headline, listing::headline(&listing::totals(&rows)));
        assert!(matches!(s.headline, Headline::Counts { .. }));
    }
}
