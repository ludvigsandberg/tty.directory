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
use crate::domain::listing::{
    self, Headline, KIND_TABS, ListingRow, NO_PLAYERS_HINT, Query, SORT_HEADERS, STATIC_HINT, Sort,
    UPTIME_NEW_HINT,
};
use crate::domain::text::{ago, percent, thousands};
use crate::domain::{Access, Protocol, State, Status};
use crate::web::pages::category;
use crate::web::pages::layout::{Head, Site, page};

pub const ONLINE_TITLE: &str = "A lower bound: only apps that report players via MSSP are counted.";
pub const TERMINAL_COMMANDS: [&str; 2] = ["ssh tty.directory", "telnet tty.directory"];

fn status_label(s: Status) -> &'static str {
    s.label()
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
    value: impl Fn(T) -> &'static str,
    text: impl Fn(T) -> &'static str,
) -> Markup {
    html! {
        label.sel {
            span.lbl { (label) }
            select name=(name) {
                option value="" selected[current.is_none()] { (all_label) }
                @for v in values {
                    // The value stays the lowercase URL form; the text is capitalized (D53).
                    option value=(value(*v)) selected[current == Some(*v)] { (text(*v)) }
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

/// The languages live listings report (D57), most listings first, then by name. Ones that
/// only a single listing reports still count: the filter is how people find them.
pub fn languages(rows: &[ListingRow]) -> Vec<String> {
    let mut n: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    for r in rows.iter().filter(|r| r.state == State::Live) {
        for l in &r.languages {
            *n.entry(l.as_str()).or_default() += 1;
        }
    }
    let mut v: Vec<(&str, usize)> = n.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    v.into_iter().map(|(l, _)| l.to_string()).collect()
}

/// The Language filter (D57): `?language=english`, values from [`languages`].
fn language_select(q: &Query, langs: &[String]) -> Markup {
    let current = q.language.as_deref();
    html! {
        label.sel {
            span.lbl { "Language" }
            select name="language" {
                option value="" selected[current.is_none()] { "Any" }
                @for l in langs {
                    @let key = listing::language_key(l);
                    option value=(key) selected[current == Some(key.as_str())] { (l) }
                }
            }
        }
    }
}

fn controls(q: &Query, placeholder: &str, langs: &[String]) -> Markup {
    let active = q.hidden_filter_count();
    html! {
        form #controls.controls method="get" action="/" role="search" {
            label.sr for="q" { "Search apps" }
            input #q type="search" name="q" value=(q.q) maxlength="100" autocomplete="off" spellcheck="false"
                placeholder=(placeholder);
            input type="hidden" name="kind" value=(q.kind.map(|k| k.as_str()).unwrap_or(""));
            input type="hidden" name="sort" value=(q.sort.as_str());
            nav.tabs aria-label="Kind" {
                @for (i, (kind, label)) in KIND_TABS.iter().enumerate() {
                    @if i > 0 { span.sep aria-hidden="true" { "·" } }
                    a.tab href=(q.with_kind(*kind).href()) data-kind=(kind.map(|k| k.as_str()).unwrap_or(""))
                        aria-current=[(q.kind == *kind).then_some("true")] { (label) }
                }
            }
            // Disclosure as checkbox + label: works without JS, and the toggle never moves.
            input #ft.ft-toggle type="checkbox" aria-controls="filters";
            label.ft-label for="ft" {
                "Filters"
                span #fcount.fcount { @if active > 0 { " · " (active) } }
            }
            div #filters.fbody {
                // Phones have no column headers: the same sort links live here (< 720px only).
                nav.msort aria-label="Sort" {
                    span.lbl { "Sort" }
                    @for (sort, label) in SORT_HEADERS {
                        a.sort href=(q.with_sort(*sort).href()) data-sort=(sort.as_str())
                            aria-current=[(q.sort == *sort).then_some("true")] {
                            (label) span.ind aria-hidden="true" { @if q.sort == *sort { "↓" } }
                        }
                    }
                }
                (select("protocol", "Protocol", "Any", Protocol::ALL, q.protocol, Protocol::as_str, Protocol::label))
                (select("access", "Access", "Any", Access::ALL, q.access, Access::as_str, Access::label))
                (select("status", "Status", "Any", Status::ALL, q.status, Status::as_str, Status::label))
                @if !langs.is_empty() { (language_select(q, langs)) }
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
            // Private connect (§11): needs JS + localStorage, so app.js reveals it.
            div #pc.pc hidden {
                label.check {
                    input #pc-on type="checkbox";
                    " Private connect"
                }
                a.why href="/about/private-connect" { "Why?" }
            }
        }
    }
}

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

/// The Online cell. A count; a static count (D52) dimmed with a tooltip; no count at all
/// (D55) a dimmed "–" with a tooltip. app.js `setPlayers` builds the same cells.
fn players_cell(r: &ListingRow) -> Markup {
    html! {
        @match r.players {
            Some(p) if r.players_static => span.pl.ps title=(STATIC_HINT) {
                (thousands(p)) span.sr { " online. " (STATIC_HINT) }
            },
            Some(p) => span.pl { (thousands(p)) span.sr { " online" } },
            None => span.pl.pn title=(NO_PLAYERS_HINT) {
                span aria-hidden="true" { "–" } span.sr { "No player count. " (NO_PLAYERS_HINT) }
            },
        }
    }
}

/// The Uptime cell (D54): the figure over the last 30 days, or the part of them with checks
/// (then the title says how long); "new", dimmed, under 24 hours of checks. app.js
/// `setUptime` builds the same cells.
fn uptime_cell(r: &ListingRow) -> Markup {
    let period = listing::uptime_period(r.uptime_days);
    html! {
        @match r.uptime30 {
            Some(u) => span.ut title=[(r.uptime_days < 30).then(|| format!("Over the last {period}"))] {
                (percent(u)) "%" span.sr { " uptime, " (period) }
            },
            None => span.ut.un title=(UPTIME_NEW_HINT) {
                "new" span.sr { " uptime. " (UPTIME_NEW_HINT) }
            },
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
            data-lang=(r.languages.iter().map(|l| listing::language_key(l)).collect::<Vec<_>>().join(" "))
            data-o=(o)
        {
            span.c-st { span.st.{"st-" (r.status.as_str())} role="img" aria-label=(status) title=(title) {} }
            span.nm {
                a href={ "/a/" (r.slug) } {
                    (r.name)
                    @if r.state == State::Dormant { " " span.dm { "dormant" } }
                }
                // D58: an English name takes the tagline's place in the row (the tagline
                // stays on the app page), so rows don't get too long.
                @if let Some(en) = &r.name_en {
                    " " span.tg.en lang="en" { (en) }
                } @else if let Some(t) = &r.tagline {
                    " " span.tg { (t) }
                }
            }
            span.kd { (r.kind.label()) }
            (players_cell(r))
            (uptime_cell(r))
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

/// "Start here" (§10): one compact row of featured apps; hidden when empty.
/// The home page's `<title>`.
const HOME_TITLE: &str = "tty.directory: every live app you can ssh or telnet into";

fn start_here(rows: &[ListingRow], kind: Option<crate::domain::Kind>) -> Markup {
    let picks = listing::start_here(rows);
    // On a category page only that kind's picks show (D40). Every pick is rendered, so the
    // tabs can switch in place; `data-extra` marks picks past the 4th shown, which phones hide.
    let mut shown = 0usize;
    let items: Vec<(&ListingRow, bool, bool)> = picks
        .iter()
        .map(|r| {
            let visible = kind.is_none_or(|k| r.kind == k);
            let extra = visible && shown >= 4;
            shown += usize::from(visible);
            (*r, visible, extra)
        })
        .collect();
    html! {
        @if !picks.is_empty() {
            // A grid of borderless cards: name, then the note (design tweak). CSS shows
            // 4 / 3 / 2 columns and, on phones, only the first 4 picks.
            section.start aria-label="Start here" hidden[shown == 0] {
                span.lbl { "Start here" }
                ul.picks {
                    @for (r, visible, extra) in items {
                        li data-kind=(r.kind.as_str()) hidden[!visible] data-extra=[extra.then_some("1")] {
                            a.jump href={ "/a/" (r.slug) } data-slug=(r.slug) { (r.name) }
                            span.pk { (listing::start_here_note(r)) }
                        }
                    }
                }
            }
        }
    }
}

/// "New this week" (§10): a single line of links; hidden when empty, and on category pages.
fn new_this_week(rows: &[ListingRow], now: i64, on_category: bool) -> Markup {
    let picks = listing::new_this_week(rows, now, 6);
    html! {
        @if !picks.is_empty() {
            p.newline hidden[on_category] {
                span.lbl { "New" }
                @for (i, r) in picks.iter().enumerate() {
                    @if i > 0 { span.sep aria-hidden="true" { " · " } }
                    a.jump href={ "/a/" (r.slug) } data-slug=(r.slug) { (r.name) }
                }
            }
        }
    }
}

pub fn render(site: Site<'_>, rows: &[ListingRow], q: &Query, now: i64) -> Markup {
    // D57: a language no listing reports is ignored, as app.js does (its values come from
    // the filter's options).
    let langs = languages(rows);
    let known = Query {
        language: q
            .language
            .clone()
            .filter(|l| langs.iter().any(|x| listing::language_key(x) == *l)),
        ..q.clone()
    };
    let q = &known;
    let totals = listing::totals(rows);
    let ranks_by_sort = listing::ranks(rows);
    let tokens = q.tokens();
    let order = listing::order(rows, q.sort);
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
        // tabs can switch in place. The home heading is the lede.
        @for c in category::CATEGORIES {
            (category::heading(c, rows, active.is_some_and(|a| a.kind == c.kind)))
        }
        // D27: the online total only when it means something; otherwise live/up counts.
        div.cat data-kind="" data-path="/" data-title=(HOME_TITLE)
            data-search=(search_placeholder(rows, None)) hidden[active.is_some()] {
        p.lede {
            "Every live app you can ssh or telnet into. "
            @match listing::headline(&totals) {
                Headline::Online { total, live } => {
                    strong #online {
                        span #online-n { (thousands(total)) }
                        span title=(ONLINE_TITLE) { "+" }
                        " people online right now"
                    }
                    " across "
                    span #live-n { (thousands(live as i64)) } " live apps."
                }
                Headline::Counts { live, up } => {
                    span #live-n { (thousands(live as i64)) } " live apps · "
                    span #up-n { (thousands(up as i64)) } " up right now."
                }
            }
        }
        }
        // < 720px: one line, ssh only (telnet is covered on /about/connect).
        div.term {
            span.term-label { "Also in your terminal:" }
            span.term-cmds {
                @for (i, cmd) in TERMINAL_COMMANDS.iter().enumerate() {
                    span.term-cmd.term-secondary[i > 0] { (copyable(cmd, cmd, None)) }
                }
            }
            a.howto href="/about/connect" { span.howto-pre { "New here? " } "How to connect" }
        }
        (controls(q, &search_placeholder(rows, active), &langs))
        (start_here(rows, q.kind.filter(|_| active.is_some())))
        (new_this_week(rows, now, active.is_some()))
        main.dir aria-label="Apps" {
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
