//! `/`: the directory (SPEC §12.4, §12.5, §12.9, D24).
//!
//! Every row (live + dormant) is rendered in the order of the requested sort; rows that
//! don't match the query get `hidden`. Data attributes carry what `static/app.js` needs to
//! filter and reorder the same rows client-side:
//!   data-q   lowercased haystack (name, tagline, host, tags, kind)
//!   data-m   1 = multi-user (D32), for "Multi-user only"
//!   data-o   rank under each sort, in the order given by the list's data-sorts
//! Kind tabs and sort headers are plain links (work without JS); app.js intercepts them.
//! The list carries ARIA table roles so the sort headers can expose `aria-sort`.

use maud::{Markup, html};

use crate::domain::connect::{self, KEY_IDENTITY_NOTE, TLS_HINT};
use crate::domain::listing::{self, Headline, KIND_TABS, ListingRow, Query, SORT_HEADERS, Sort};
use crate::domain::text::{ago, percent, thousands};
use crate::domain::{Access, Protocol, State, Status};
use crate::web::pages::category;
use crate::web::pages::layout::{Head, Site, page};

pub const ONLINE_TITLE: &str = "A lower bound: only apps that report players via MSSP are counted.";

fn status_label(s: Status) -> &'static str {
    match s {
        Status::Up => "Up",
        Status::Degraded => "Degraded",
        Status::Down => "Down",
        Status::Unknown => "Unknown",
    }
}

/// Accessible label and hover title for a row's status dot ("Up · checked 2 min ago").
/// Shared by the page and `/api/status.json`.
pub fn status_text(r: &ListingRow, now: i64) -> (&'static str, String) {
    let label = status_label(r.status);
    let title = match r.last_checked_at {
        Some(t) => format!("{label} · checked {}", ago(t, now)),
        None => format!("{label} · not checked yet"),
    };
    (label, title)
}

/// Click-to-copy command (SPEC §12.5). Plain selectable text without JS; app.js turns it
/// into a button whose accessible name is its own visible text, "<command> Copy" (WCAG
/// 2.5.3: the name contains what's on screen, in the same order). No `aria-label`; the
/// space keeps the two words apart in the name. Before JS the label is `hidden`, so it's
/// neither shown nor announced.
/// `private`: the private-connect form (§11), shown and copied while the toggle is on.
pub fn copyable(display: &str, copy: &str, private: Option<&str>) -> Markup {
    html! {
        span.cmd data-copy=(copy) data-private=[private] title=(display) {
            code { (display) } " "
            span.cp hidden { "Copy" }
        }
    }
}

fn select<T: Copy + PartialEq>(
    name: &str,
    label: &str,
    all_label: &str,
    values: &[T],
    current: Option<T>,
    text: impl Fn(T) -> &'static str,
) -> Markup {
    html! {
        label.sel {
            span.lbl { (label) }
            select name=(name) {
                option value="" selected[current.is_none()] { (all_label) }
                @for v in values {
                    option value=(text(*v)) selected[current == Some(*v)] { (text(*v)) }
                }
            }
        }
    }
}

/// The search box's placeholder for the home page or a category ("Search 46 live MUDs").
pub fn search_placeholder(rows: &[ListingRow], c: Option<&category::Category>) -> String {
    match c {
        None => format!(
            "Search {} live apps",
            thousands(listing::totals(rows).live_count as i64)
        ),
        Some(c) => {
            let n = rows
                .iter()
                .filter(|r| r.kind == c.kind && r.state == State::Live)
                .count();
            format!(
                "Search {} live {}",
                thousands(n as i64),
                if n == 1 { c.one } else { c.many }
            )
        }
    }
}

/// The stat strip's numbers for some rows (D47): live, up, new this week, and the online
/// total when the headline rule (D27) allows it.
struct Strip {
    online: Option<i64>,
    live: usize,
    up: usize,
    new_week: usize,
}

fn strip_numbers(rows: &[ListingRow], now: i64) -> Strip {
    let t = listing::totals(rows);
    Strip {
        online: match listing::headline(&t) {
            Headline::Online { total, .. } => Some(total),
            Headline::Counts { .. } => None,
        },
        live: t.live_count,
        up: t.up_count,
        new_week: listing::new_this_week(rows, now, usize::MAX).len(),
    }
}

/// The stat strip (D47): numbers first, small uppercase labels. `ids`: the home page's
/// strip, whose numbers the status refresh updates in place.
pub fn stat_strip(rows: &[ListingRow], now: i64, ids: bool) -> Markup {
    let s = strip_numbers(rows, now);
    html! {
        p.strip {
            @if let Some(n) = s.online {
                span.stat {
                    span.n id=[ids.then_some("online-n")] { (thousands(n)) }
                    span.plus title=(ONLINE_TITLE) { "+" }
                    " " span.l { "online" }
                }
            }
            span.stat { span.n id=[ids.then_some("live-n")] { (thousands(s.live as i64)) } " " span.l { "live" } }
            span.stat { span.n id=[ids.then_some("up-n")] { (thousands(s.up as i64)) } " " span.l { "up" } }
            @if s.new_week > 0 {
                span.stat { span.n { (thousands(s.new_week as i64)) } " " span.l { "new" span.lw { " this week" } } }
            }
        }
    }
}

fn controls(q: &Query, placeholder: &str, has_picks: bool) -> Markup {
    let active = q.hidden_filter_count();
    html! {
        form #controls.controls method="get" action="/" role="search" {
            div.srch {
                label.sr for="q" { "Search apps" }
                input #q type="search" name="q" value=(q.q) maxlength="100" autocomplete="off" spellcheck="false"
                    placeholder=(placeholder);
                // The "/" shortcut (§12.8) needs JS, which reveals the hint.
                kbd.slash aria-hidden="true" hidden { "/" }
            }
            input type="hidden" name="kind" value=(q.kind.map(|k| k.as_str()).unwrap_or(""));
            input type="hidden" name="sort" value=(q.sort.as_str());
            input type="hidden" name="picks" value=(if q.picks { "1" } else { "" });
            nav.tabs aria-label="Kind" {
                @for (kind, label) in KIND_TABS {
                    a.tab href=(q.with_kind(*kind).href()) data-kind=(kind.map(|k| k.as_str()).unwrap_or(""))
                        aria-current=[(!q.picks && q.kind == *kind).then_some("true")] { (label) }
                }
                // D47: featured apps in rank order; no tab when there are none.
                @if has_picks {
                    a.tab.tab-picks href=(q.with_picks().href()) data-picks="1"
                        aria-current=[q.picks.then_some("true")] { "Picks" }
                }
            }
            // Disclosure as checkbox + label: works without JS, and the toggle never moves.
            input #ft.ft-toggle type="checkbox" aria-controls="filters";
            label.ft-label for="ft" {
                "Filters"
                span #fcount.fcount { @if active > 0 { " " (active) } }
            }
            div #filters.fbody {
                // Every sort, Added included (D47); the column headers cover three of them.
                nav.msort aria-label="Sort" {
                    span.lbl { "Sort" }
                    @for (sort, label) in SORT_LINKS {
                        a.sort href=(q.with_sort(*sort).href()) data-sort=(sort.as_str())
                            aria-current=[(q.sort == *sort).then_some("true")] {
                            (label) span.ind aria-hidden="true" { @if q.sort == *sort { "↓" } }
                        }
                    }
                }
                (select("protocol", "Protocol", "Any", Protocol::ALL, q.protocol, Protocol::as_str))
                (select("access", "Access", "Any", Access::ALL, q.access, Access::as_str))
                (select("status", "Status", "Any", Status::ALL, q.status, Status::as_str))
                label.check {
                    input type="checkbox" name="multi" value="1" checked[q.multi];
                    " Multi-user only"
                }
                label.check {
                    input type="checkbox" name="dormant" value="1" checked[q.dormant];
                    " Include dormant"
                }
                noscript { button.apply type="submit" { "Apply" } }
            }
            // Private connect (§11): needs JS + localStorage, so app.js reveals it. A real
            // checkbox, drawn as a small square in a mono chip (D47).
            div #pc.pc hidden {
                label.tgl {
                    input #pc-on type="checkbox";
                    " Private connect"
                }
                a.why href="/about/private-connect" { "Why?" }
            }
        }
    }
}

/// Sort links in the Filters panel: the column headers' three plus Added (D47).
const SORT_LINKS: &[(Sort, &str)] = &[
    (Sort::Popular, "Likes"),
    (Sort::Players, "Online"),
    (Sort::Uptime, "Uptime"),
    (Sort::Newest, "Added"),
];

/// A sort link in the column header row. The list is a list (each cell reads on its own,
/// §12.11), not an ARIA table, so the active sort is `aria-current`, not `aria-sort` (which
/// ARIA allows only on column headers).
fn sort_header(q: &Query, sort: Sort, label: &str, class: &str) -> Markup {
    let active = q.sort == sort;
    html! {
        span class=(class) {
            a.sort href=(q.with_sort(sort).href()) data-sort=(sort.as_str()) aria-current=[active.then_some("true")] {
                span.sr { "Sort by " } (label) span.ind aria-hidden="true" { @if active { "↓" } }
            }
        }
    }
}

fn row(r: &ListingRow, ranks: &[usize; 4], visible: bool, now: i64) -> Markup {
    let c = connect::command(
        r.protocol,
        &r.host,
        r.port,
        r.ssh_user.as_deref(),
        r.uses_key_identity,
    );
    let (status, title) = status_text(r, now);
    let pick = r.featured_rank.filter(|_| r.state == State::Live);
    let o = ranks
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    html! {
        li.row id=(r.slug) tabindex="-1" hidden[!visible]
            data-slug=(r.slug) data-q=(r.haystack()) data-kind=(r.kind.as_str())
            data-protocol=(r.protocol.as_str()) data-access=(r.access.as_str())
            data-status=(r.status.as_str()) data-dormant=(if r.state == State::Dormant { "1" } else { "0" })
            data-m=(if r.multi_user { "1" } else { "0" })
            data-o=(o)
            // D47: rank in the Picks tab (live featured apps only).
            data-pick=[pick.map(|p| p.to_string())]
            // D46, D47: only its size ("62x14"); the hover popup fetches the preview itself.
            data-tp=[r.preview_size.map(|(c, rw)| format!("{c}x{rw}"))]
        {
            span.c-st { span.st.{"st-" (r.status.as_str())} role="img" aria-label=(status) title=(title) {} }
            span.nm {
                a href={ "/a/" (r.slug) } {
                    (r.name)
                    @if r.state == State::Dormant { " " span.dm { "dormant" } }
                }
                // No taglines in the list (D47); a pick's note shows in the Picks tab only.
                @if pick.is_some() { " " span.note { (listing::start_here_note(r)) } }
            }
            span.kd { (r.kind.as_str()) }
            span.pl {
                @if let Some(p) = r.players { (thousands(p)) span.sr { " online" } }
            }
            span.ut {
                @if let Some(u) = r.uptime30 { (percent(u)) "%" span.sr { " uptime, 30 days" } }
            }
            // Zero likes show nothing (design tweak); screen readers still hear "No likes".
            span.lk {
                span.lkc { @if r.likes > 0 { (r.likes) } }
                span.sr { @if r.likes > 0 { " likes" } @else { "No likes" } }
            }
            span.cm {
                @if c.tls { abbr.tls title=(TLS_HINT) { "TLS" } }
                (copyable(&c.display, &c.copy, c.private.as_deref()))
                // Shown only while private connect is on (CSS: html.private .kid).
                @if r.uses_key_identity && r.protocol == Protocol::Ssh {
                    span.kid title=(KEY_IDENTITY_NOTE) { "uses your SSH key" }
                }
            }
        }
    }
}

/// The home page's `<title>`.
const HOME_TITLE: &str = "tty.directory: every live app you can ssh or telnet into";

pub fn render(site: Site<'_>, rows: &[ListingRow], q: &Query, now: i64) -> Markup {
    let ranks_by_sort = listing::ranks(rows);
    let tokens = q.tokens();
    let order = listing::order_for(rows, q);
    let has_picks = !listing::start_here(rows).is_empty();
    let mut shown = 0usize;
    let rendered: Vec<Markup> = order
        .iter()
        .map(|&i| {
            let r = &rows[i];
            let visible = q.matches(r, &r.haystack(), &tokens);
            shown += usize::from(visible);
            let ranks = [
                ranks_by_sort[0][i],
                ranks_by_sort[1][i],
                ranks_by_sort[2][i],
                ranks_by_sort[3][i],
            ];
            row(r, &ranks, visible, now)
        })
        .collect();
    let sorts = Sort::ALL.map(Sort::as_str).join(" ");

    let active = q.kind.and_then(category::for_kind);
    let body = html! {
        // Category headings (D40): every page carries them all, one shown, so the kind
        // tabs can switch in place. The home heading is the stat strip alone (D47), with the
        // sentence the old lede said kept for screen readers and crawlers.
        @for c in category::CATEGORIES {
            (category::heading(c, rows, now, active.is_some_and(|a| a.kind == c.kind)))
        }
        div.cat data-kind="" data-path="/" data-title=(HOME_TITLE)
            data-search=(search_placeholder(rows, None)) hidden[active.is_some()] {
            h1.sr { "Every live app you can ssh or telnet into." }
            (stat_strip(rows, now, true))
        }
        (controls(q, &search_placeholder(rows, active), has_picks))
        main.dir aria-label="Apps" data-picks=[q.picks.then_some("1")] {
            // Visual column headers. Each row's cells read on their own ("212 online"), so
            // only the sort links matter to assistive tech; the plain labels are hidden.
            div.head {
                span.c-st aria-hidden="true" {}
                span.c-nm aria-hidden="true" { "Name" }
                span.kd aria-hidden="true" { "Kind" }
                @for (sort, label) in SORT_HEADERS {
                    @let class = match sort { Sort::Players => "pl", Sort::Uptime => "ut", _ => "lk" };
                    (sort_header(q, *sort, label, class))
                }
                span.cm aria-hidden="true" { "Connect" }
            }
            ul #list.list data-sorts=(sorts) {
                @for r in &rendered { (r) }
            }
            p #empty.empty hidden[shown > 0] { "No apps match. " a href="/" { "Clear filters" } }
        }
        p #count.sr aria-live="polite" { (shown) " apps shown" }
        p #announce.sr aria-live="polite" {}
        div #keys.keys hidden role="dialog" aria-label="Keyboard shortcuts" {
            dl {
                dt { kbd { "/" } } dd { "Search" }
                dt { kbd { "j" } " " kbd { "k" } } dd { "Next / previous app" }
                dt { kbd { "Enter" } " " kbd { "o" } } dd { "Expand / collapse app" }
                dt { kbd { "c" } } dd { "Copy connect command" }
                dt { kbd { "Esc" } } dd { "Collapse / clear search" }
                dt { kbd { "?" } } dd { "Show / hide this list" }
            }
        }
    };
    let live = rows
        .iter()
        .filter(|r| r.state == crate::domain::State::Live)
        .count();
    match active {
        // A category page, or the home page filtered to a category kind: the category's
        // title, and the category page as canonical (D40).
        Some(c) => {
            let path = listing::category_path(c.kind).unwrap_or("/");
            let ld = crate::web::findability::category_ld(site.base_url, c.h1, path);
            let title = format!("{} · tty.directory", c.title);
            page(
                site,
                Head {
                    title: &title,
                    description: c.description,
                    path: Some(path),
                    og_type: "website",
                    json_ld: Some(&ld),
                },
                body,
            )
        }
        None => {
            let ld = crate::web::findability::dataset_ld(site.base_url, live);
            page(
                site,
                Head {
                    title: HOME_TITLE,
                    description: "A live directory of MUDs, BBSes, apps and pubnixes you can ssh, telnet or nc into, checked every five minutes.",
                    path: Some("/"),
                    og_type: "website",
                    json_ld: Some(&ld),
                },
                body,
            )
        }
    }
}
