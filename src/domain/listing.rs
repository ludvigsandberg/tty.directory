//! Directory listing: filter, sort and aggregates (SPEC §10, §12.4, §12.8). Pure.
//!
//! The server renders ALL rows (live + dormant) in the order of the requested sort and
//! marks non-matching rows `hidden`. Each row carries its search haystack and its rank under
//! every sort as data attributes, so the client filters and reorders the same rows with
//! the same rules (see `static/app.js` and `tests/client_parity.rs`).

use std::cmp::Ordering;

use super::{Access, Kind, Protocol, State, Status};
use crate::sanitize::{clean_line, truncate_chars};

/// Player data older than this is not "fresh" and is ignored everywhere (SPEC §10).
pub const PLAYERS_FRESH_SECS: i64 = 3600;
pub const MAX_QUERY_CHARS: usize = 100;
/// The tooltip on a static player count (D52).
pub const STATIC_HINT: &str = "This count hasn't changed in 48 hours and may not be live";
/// The tooltip on "–" in the Online column: no fresh MSSP count (D10, D55).
pub const NO_PLAYERS_HINT: &str = "This server doesn't report a player count (MSSP)";
/// The tooltip on "new" in the Uptime column (D54).
pub const UPTIME_NEW_HINT: &str = "Checked for less than a day";

/// The uptime period in words (D54): "30 days", "3 days", "1 day".
pub fn uptime_period(days: i64) -> String {
    if days == 1 {
        "1 day".into()
    } else {
        format!("{days} days")
    }
}

#[derive(Debug, Clone)]
pub struct ListingRow {
    pub slug: String,
    pub name: String,
    pub tagline: Option<String>,
    pub kind: Kind,
    pub protocol: Protocol,
    pub access: Access,
    pub host: String,
    pub port: u16,
    pub ssh_user: Option<String>,
    pub uses_key_identity: bool,
    /// `Live` or `Dormant`; other states never reach the listing.
    pub state: State,
    pub status: Status,
    /// When the current status began ("up for 12 days", D28).
    pub status_since: Option<i64>,
    pub last_checked_at: Option<i64>,
    /// Fresh MSSP player count only (see [`fresh_players`]). Always `None` for SSH apps.
    pub players: Option<i64>,
    pub likes: i64,
    /// Uptime in percent over the last 30 days, or the part of them with checks (D54).
    /// `None` = new: less than 24 hours of checks (or none), shown as "new".
    pub uptime30: Option<f64>,
    /// How many calendar days `uptime30` covers, today included (1–30).
    pub uptime_days: i64,
    pub live_at: Option<i64>,
    pub tags: Vec<String>,
    /// Added by the seed importer (never in New this week or the feed, D11).
    pub imported: bool,
    /// Non-null = in "Start here", ordered ascending (§10).
    pub featured_rank: Option<i64>,
    /// The curator's note shown in "Start here" (D31), sanitized, ≤ 48 chars.
    pub featured_note: Option<String>,
    /// MSSP-reported genre, if any (D18: display-time only).
    pub genre: Option<String>,
    /// Shared live with other users (D32).
    pub multi_user: bool,
    /// MSSP LANGUAGE, normalized (D57): "English", "Chinese".
    pub languages: Vec<String>,
    /// An English name for a non-English one (D58), shown after the name and searchable.
    pub name_en: Option<String>,
    /// 0.3.5: the count hasn't changed in 48 hours (D52: 90+ samples over 47+ hours, above 0) and may
    /// not be live. Still shown (dimmed), but left out of totals, the players sort and
    /// directory-wide figures ([`ListingRow::live_players`]). Clears as soon as it changes.
    pub players_static: bool,
}

/// What "Start here" says about an app (D31): the curator's note, else the MSSP genre,
/// else the kind.
pub fn start_here_note(r: &ListingRow) -> String {
    r.featured_note
        .clone()
        .or_else(|| r.genre.clone())
        .unwrap_or_else(|| r.kind.label().to_string())
}

/// "Start here": featured live apps by rank, at most 8 (§10).
pub fn start_here(rows: &[ListingRow]) -> Vec<&ListingRow> {
    let mut v: Vec<&ListingRow> = rows
        .iter()
        .filter(|r| r.state == State::Live && r.featured_rank.is_some())
        .collect();
    v.sort_by(|a, b| {
        a.featured_rank
            .cmp(&b.featured_rank)
            .then_with(|| by_name(a, b))
    });
    v.truncate(8);
    v
}

/// "New this week": non-imported live apps that went live in the last 7 days, newest
/// first, at most `max` (6 on the web, 3 in the terminal; §10).
pub fn new_this_week(rows: &[ListingRow], now: i64, max: usize) -> Vec<&ListingRow> {
    let mut v: Vec<&ListingRow> = rows
        .iter()
        .filter(|r| {
            r.state == State::Live && !r.imported && r.live_at.is_some_and(|t| now - t <= 7 * 86400)
        })
        .collect();
    v.sort_by(|a, b| b.live_at.cmp(&a.live_at).then_with(|| by_name(a, b)));
    v.truncate(max);
    v
}

/// The Atom feed's entries: newest non-imported live apps by `live_at`, at most 50 (§10).
pub fn feed_entries(rows: &[ListingRow]) -> Vec<&ListingRow> {
    let mut v: Vec<&ListingRow> = rows
        .iter()
        .filter(|r| r.state == State::Live && !r.imported && r.live_at.is_some())
        .collect();
    v.sort_by(|a, b| b.live_at.cmp(&a.live_at).then_with(|| by_name(a, b)));
    v.truncate(50);
    v
}

/// `players` if the sample is fresh at `now`, else `None`.
pub fn fresh_players(players: Option<i64>, sampled_at: Option<i64>, now: i64) -> Option<i64> {
    match (players, sampled_at) {
        (Some(p), Some(t)) if now - t <= PLAYERS_FRESH_SECS && p >= 0 => Some(p),
        _ => None,
    }
}

impl ListingRow {
    /// The player count that counts (0.3.5): fresh and not static. What totals, the players
    /// sort, Busiest now and badges use; `players` is what the row shows.
    pub fn live_players(&self) -> Option<i64> {
        self.players.filter(|_| !self.players_static)
    }

    /// Lowercased search text: name, tagline, host, tags and kind (SPEC §12.8).
    pub fn haystack(&self) -> String {
        let mut s = String::new();
        for part in [
            self.name.as_str(),
            self.name_en.as_deref().unwrap_or(""),
            self.tagline.as_deref().unwrap_or(""),
            self.host.as_str(),
        ] {
            if !part.is_empty() {
                s.push_str(part);
                s.push(' ');
            }
        }
        for t in &self.tags {
            s.push_str(t);
            s.push(' ');
        }
        s.push_str(self.kind.as_str());
        s.to_lowercase()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    /// Likes desc, ties interleaved by kind (D25; the default until 0.3.4).
    Popular,
    /// The default since 0.3.4 (D50): players online desc, then likes. Few listings have
    /// likes yet, while ~1,000 MUDs report players.
    #[default]
    Players,
    Newest,
    Uptime,
}

impl Sort {
    /// The default sort comes first: app.js treats `data-sorts`' first entry as the default.
    pub const ALL: [Sort; 4] = [Sort::Players, Sort::Popular, Sort::Newest, Sort::Uptime];

    pub fn as_str(self) -> &'static str {
        match self {
            Sort::Players => "players",
            Sort::Popular => "popular",
            Sort::Newest => "newest",
            Sort::Uptime => "uptime",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Sort::Players => "Players online",
            Sort::Popular => "Popular",
            Sort::Newest => "Newest",
            Sort::Uptime => "Uptime",
        }
    }

    fn parse(s: &str) -> Option<Sort> {
        Sort::ALL.into_iter().find(|v| v.as_str() == s)
    }
}

/// Parsed directory query. Unknown or malformed values are ignored (treated as "all").
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Query {
    /// Sanitized, as typed (for echoing back into the search box).
    pub q: String,
    pub kind: Option<Kind>,
    pub protocol: Option<Protocol>,
    pub access: Option<Access>,
    pub status: Option<Status>,
    /// MSSP language (D57), lowercase ("english"): `?language=english`.
    pub language: Option<String>,
    /// "Multi-user only" (D32): `?multi=1`.
    pub multi: bool,
    pub dormant: bool,
    pub sort: Sort,
}

/// A language as the filter and `?language=` write it (D57): lowercase.
pub fn language_key(name: &str) -> String {
    name.to_lowercase()
}

impl Query {
    /// From raw query-string pairs. Last value wins for repeated keys.
    pub fn from_pairs<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Query {
        let mut q = Query::default();
        for (k, v) in pairs {
            match k {
                "q" => q.q = truncate_chars(&clean_line(v), MAX_QUERY_CHARS).to_string(),
                // `?kind=ssh-app` (before M9.6) keeps working (D38).
                "kind" => q.kind = Kind::from_input(v).ok(),
                "protocol" => q.protocol = v.parse().ok(),
                "access" => q.access = v.parse().ok(),
                "status" => q.status = v.parse().ok(),
                // A word of letters; anything else is ignored.
                "language" => {
                    let v = v.trim();
                    q.language = (!v.is_empty()
                        && v.chars().count() <= 20
                        && v.chars().all(char::is_alphabetic))
                    .then(|| language_key(v))
                }
                "multi" => q.multi = v == "1",
                "dormant" => q.dormant = v == "1",
                "sort" => q.sort = Sort::parse(v).unwrap_or_default(),
                _ => {}
            }
        }
        q
    }

    pub fn tokens(&self) -> Vec<String> {
        self.q
            .to_lowercase()
            .split_whitespace()
            .map(str::to_string)
            .collect()
    }

    /// The same matching rule as `matches()` in `static/app.js`.
    pub fn matches(&self, row: &ListingRow, haystack: &str, tokens: &[String]) -> bool {
        (row.state == State::Live || self.dormant)
            && self.kind.is_none_or(|k| row.kind == k)
            && self.protocol.is_none_or(|p| row.protocol == p)
            && self.access.is_none_or(|a| row.access == a)
            && self.status.is_none_or(|s| row.status == s)
            && self
                .language
                .as_deref()
                .is_none_or(|l| row.languages.iter().any(|x| language_key(x) == l))
            && (!self.multi || row.multi_user)
            && tokens.iter().all(|t| haystack.contains(t.as_str()))
    }

    /// Query string for this query, omitting defaults (used in links and the URL).
    pub fn to_query_string(&self) -> String {
        let mut parts: Vec<(&str, String)> = Vec::new();
        if !self.q.is_empty() {
            parts.push(("q", self.q.clone()));
        }
        if let Some(k) = self.kind {
            parts.push(("kind", k.as_str().into()));
        }
        if let Some(p) = self.protocol {
            parts.push(("protocol", p.as_str().into()));
        }
        if let Some(a) = self.access {
            parts.push(("access", a.as_str().into()));
        }
        if let Some(s) = self.status {
            parts.push(("status", s.as_str().into()));
        }
        if let Some(l) = &self.language {
            parts.push(("language", l.clone()));
        }
        if self.multi {
            parts.push(("multi", "1".into()));
        }
        if self.dormant {
            parts.push(("dormant", "1".into()));
        }
        if self.sort != Sort::default() {
            parts.push(("sort", self.sort.as_str().into()));
        }
        url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(parts)
            .finish()
    }
}

fn by_name(a: &ListingRow, b: &ListingRow) -> Ordering {
    a.name
        .to_lowercase()
        .cmp(&b.name.to_lowercase())
        .then_with(|| a.slug.cmp(&b.slug))
}

fn desc_opt<T: PartialOrd>(a: Option<T>, b: Option<T>) -> Ordering {
    match (a, b) {
        (Some(x), Some(y)) => y.partial_cmp(&x).unwrap_or(Ordering::Equal),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// Kind order for interleaving ties in the popular sort (D25).
pub const INTERLEAVE_KINDS: [Kind; 5] =
    [Kind::Mud, Kind::App, Kind::Bbs, Kind::Pubnix, Kind::Other];

fn kind_slot(k: Kind) -> usize {
    INTERLEAVE_KINDS
        .iter()
        .position(|x| *x == k)
        .unwrap_or(INTERLEAVE_KINDS.len())
}

/// Each kind's own signal (D25): apps with MSSP players first by players desc, then the
/// rest by 30-day uptime desc, then name.
fn by_kind_signal(a: &ListingRow, b: &ListingRow) -> Ordering {
    desc_opt(a.live_players(), b.live_players())
        .then_with(|| desc_opt(a.uptime30, b.uptime30))
        .then_with(|| by_name(a, b))
}

fn is_down(r: &ListingRow) -> bool {
    r.status == Status::Down
}

/// Pairwise order for `sort` (SPEC §10). Down apps sort below all others within every
/// sort. For `Popular` this groups ties by kind; [`order`] then interleaves them.
pub fn compare(sort: Sort, a: &ListingRow, b: &ListingRow) -> Ordering {
    is_down(a).cmp(&is_down(b)).then_with(|| match sort {
        Sort::Popular => b
            .likes
            .cmp(&a.likes)
            .then_with(|| kind_slot(a.kind).cmp(&kind_slot(b.kind)))
            .then_with(|| by_kind_signal(a, b)),
        // Known players first by players desc; then everything by likes desc (D23). A
        // static count (0.3.5) sorts as no count.
        Sort::Players => desc_opt(a.live_players(), b.live_players())
            .then_with(|| b.likes.cmp(&a.likes))
            .then_with(|| by_name(a, b)),
        Sort::Newest => desc_opt(a.live_at, b.live_at).then_with(|| by_name(a, b)),
        Sort::Uptime => desc_opt(a.uptime30, b.uptime30).then_with(|| by_name(a, b)),
    })
}

/// Row indices in `sort` order.
pub fn order(rows: &[ListingRow], sort: Sort) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..rows.len()).collect();
    idx.sort_by(|&i, &j| compare(sort, &rows[i], &rows[j]));
    if sort == Sort::Popular {
        interleave_ties(rows, &mut idx);
    }
    idx
}

/// D25: within each run of equal (down, likes), take one app per kind in
/// [`INTERLEAVE_KINDS`] order, round-robin. `idx` arrives grouped by kind (see `compare`).
fn interleave_ties(rows: &[ListingRow], idx: &mut [usize]) {
    let key = |i: usize| (is_down(&rows[i]), rows[i].likes);
    let mut start = 0;
    while start < idx.len() {
        let mut end = start + 1;
        while end < idx.len() && key(idx[end]) == key(idx[start]) {
            end += 1;
        }
        if end - start > 1 {
            let mut queues: Vec<std::collections::VecDeque<usize>> =
                vec![Default::default(); INTERLEAVE_KINDS.len() + 1];
            for &i in &idx[start..end] {
                queues[kind_slot(rows[i].kind)].push_back(i);
            }
            let mut out = Vec::with_capacity(end - start);
            while out.len() < end - start {
                for q in queues.iter_mut() {
                    if let Some(i) = q.pop_front() {
                        out.push(i);
                    }
                }
            }
            idx[start..end].copy_from_slice(&out);
        }
        start = end;
    }
}

/// `ranks[sort][row] = position of row under that sort` for all four sorts.
pub fn ranks(rows: &[ListingRow]) -> [Vec<usize>; 4] {
    Sort::ALL.map(|s| {
        let mut r = vec![0; rows.len()];
        for (pos, i) in order(rows, s).into_iter().enumerate() {
            r[i] = pos;
        }
        r
    })
}

/// Header aggregates (SPEC §10 "Right now").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Totals {
    /// Sum of fresh MSSP player counts across live apps (a lower bound, shown with "+").
    pub online_total: i64,
    /// Live apps with fresh MSSP player data.
    pub reporting: usize,
    /// Apps in state `live`, any status. The one "live apps" number used everywhere.
    pub live_count: usize,
    /// Live apps whose status is `up`.
    pub up_count: usize,
}

pub fn totals(rows: &[ListingRow]) -> Totals {
    let live = rows.iter().filter(|r| r.state == State::Live);
    Totals {
        // Static counts (0.3.5) don't count: they may not be live.
        online_total: live.clone().filter_map(|r| r.live_players()).sum(),
        reporting: live.clone().filter(|r| r.live_players().is_some()).count(),
        live_count: live.clone().count(),
        up_count: live.filter(|r| r.status == Status::Up).count(),
    }
}

/// The online total is shown only when it means something (D27).
pub const HEADLINE_MIN_REPORTING: usize = 3;
pub const HEADLINE_MIN_ONLINE: i64 = 100;

/// The header line's numbers (SPEC §10, §12.4, §13; D27).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Headline {
    /// "N+ people online right now across L live apps"
    Online { total: i64, live: usize },
    /// "L live apps · U up right now"
    Counts { live: usize, up: usize },
}

pub fn headline(t: &Totals) -> Headline {
    if t.reporting >= HEADLINE_MIN_REPORTING && t.online_total >= HEADLINE_MIN_ONLINE {
        Headline::Online {
            total: t.online_total,
            live: t.live_count,
        }
    } else {
        Headline::Counts {
            live: t.live_count,
            up: t.up_count,
        }
    }
}

/// Kinds shown as tabs, with their labels (D24). `other` is only reachable via "All".
/// Category pages (D40): kinds with a page of their own. `other` has none (too few apps
/// for a page; it stays under All).
pub const CATEGORY_PATHS: &[(Kind, &str)] = &[
    (Kind::Mud, "/muds"),
    (Kind::Bbs, "/bbs"),
    (Kind::App, "/apps"),
    (Kind::Pubnix, "/pubnix"),
];

pub fn category_path(kind: Kind) -> Option<&'static str> {
    CATEGORY_PATHS
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, p)| *p)
}

pub const KIND_TABS: &[(Option<Kind>, &str)] = &[
    (None, "All"),
    (Some(Kind::Mud), "MUD"),
    (Some(Kind::Bbs), "BBS"),
    (Some(Kind::App), "Apps"),
    (Some(Kind::Pubnix), "Pubnix"),
];

/// Sorts that have a column header, as (sort, header label) (D24).
pub const SORT_HEADERS: &[(Sort, &str)] = &[
    (Sort::Players, "Online"),
    (Sort::Uptime, "Uptime"),
    (Sort::Popular, "Likes"),
];

impl Query {
    pub fn with_kind(&self, kind: Option<Kind>) -> Query {
        Query {
            kind,
            ..self.clone()
        }
    }

    pub fn with_sort(&self, sort: Sort) -> Query {
        Query {
            sort,
            ..self.clone()
        }
    }

    /// The page plus the query string, for links that keep the rest of the state. A kind
    /// with a category page (D40) links to that page (`/muds?sort=players`); other kinds
    /// stay `/?kind=…`.
    pub fn href(&self) -> String {
        match self.kind.and_then(category_path) {
            Some(path) => {
                let qs = Query {
                    kind: None,
                    ..self.clone()
                }
                .to_query_string();
                if qs.is_empty() {
                    path.to_string()
                } else {
                    format!("{path}?{qs}")
                }
            }
            None => {
                let qs = self.to_query_string();
                if qs.is_empty() {
                    "/".into()
                } else {
                    format!("/?{qs}")
                }
            }
        }
    }

    /// True when the only thing set is a kind with a category page: `/?kind=mud` redirects
    /// to `/muds` (D40).
    pub fn is_bare_category(&self) -> bool {
        self.kind.and_then(category_path).is_some()
            && Query {
                kind: None,
                ..self.clone()
            }
            .to_query_string()
            .is_empty()
    }

    /// Filters inside the "Filters" disclosure that are not at their default.
    pub fn hidden_filter_count(&self) -> usize {
        usize::from(self.protocol.is_some())
            + usize::from(self.access.is_some())
            + usize::from(self.status.is_some())
            + usize::from(self.language.is_some())
            + usize::from(self.multi)
            + usize::from(self.dormant)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn row(slug: &str) -> ListingRow {
        ListingRow {
            slug: slug.into(),
            name: slug.into(),
            tagline: None,
            kind: Kind::Mud,
            protocol: Protocol::Telnet,
            access: Access::Open,
            host: format!("{slug}.example"),
            port: 23,
            ssh_user: None,
            uses_key_identity: false,
            state: State::Live,
            status: Status::Up,
            status_since: None,
            last_checked_at: None,
            players: None,
            likes: 0,
            uptime30: None,
            uptime_days: 30,
            live_at: None,
            tags: vec![],
            imported: false,
            featured_rank: None,
            featured_note: None,
            genre: None,
            multi_user: true,
            players_static: false,
            languages: vec![],
            name_en: None,
        }
    }

    #[test]
    fn start_here_note_falls_back() {
        let mut r = row("a");
        assert_eq!(start_here_note(&r), "MUD");
        r.genre = Some("Fantasy".into());
        assert_eq!(start_here_note(&r), "Fantasy");
        r.featured_note = Some("Good first MUD".into());
        assert_eq!(start_here_note(&r), "Good first MUD");
    }

    #[test]
    fn start_here_and_new_this_week() {
        let day = 86400;
        let now = 100 * day;
        let mut rows = vec![row("a"), row("b"), row("c"), row("d"), row("e")];
        rows[0].featured_rank = Some(2);
        rows[1].featured_rank = Some(1);
        rows[2].featured_rank = Some(3);
        rows[2].state = State::Dormant; // not shown
        let s: Vec<&str> = start_here(&rows).iter().map(|r| r.slug.as_str()).collect();
        assert_eq!(s, ["b", "a"]);

        rows[0].live_at = Some(now - day); // new
        rows[1].live_at = Some(now - 2 * day); // new
        rows[3].live_at = Some(now - 8 * day); // too old
        rows[4].live_at = Some(now - 3600);
        rows[4].imported = true; // imported: never "new" (D11)
        let n: Vec<&str> = new_this_week(&rows, now, 6)
            .iter()
            .map(|r| r.slug.as_str())
            .collect();
        assert_eq!(n, ["a", "b"]);
        assert_eq!(new_this_week(&rows, now, 1).len(), 1);
        let f: Vec<&str> = feed_entries(&rows)
            .iter()
            .map(|r| r.slug.as_str())
            .collect();
        assert_eq!(
            f,
            ["a", "b", "d"],
            "feed: non-imported live apps by live_at, any age"
        );
    }

    fn slugs(rows: &[ListingRow], sort: Sort) -> Vec<&str> {
        order(rows, sort)
            .into_iter()
            .map(|i| rows[i].slug.as_str())
            .collect()
    }

    #[test]
    fn freshness() {
        assert_eq!(fresh_players(Some(5), Some(1000), 1000 + 3600), Some(5));
        assert_eq!(fresh_players(Some(5), Some(1000), 1000 + 3601), None);
        assert_eq!(fresh_players(Some(5), None, 0), None);
        assert_eq!(fresh_players(Some(-1), Some(0), 0), None);
    }

    #[test]
    fn default_sort_players_then_likes_down_last() {
        let mut rows = vec![row("a"), row("b"), row("c"), row("d"), row("e"), row("f")];
        rows[0].players = Some(5);
        rows[1].players = Some(50);
        rows[2].likes = 100; // no players: after all known-player apps
        rows[3].players = Some(0);
        rows[4].players = Some(999);
        rows[4].status = Status::Down; // down: last despite most players
        rows[5].likes = 3;
        assert_eq!(slugs(&rows, Sort::Players), ["b", "a", "d", "c", "f", "e"]);
    }

    #[test]
    fn other_sorts() {
        let mut rows = vec![row("x"), row("y"), row("z")];
        rows[0].likes = 1;
        rows[1].likes = 9;
        rows[0].live_at = Some(10);
        rows[2].live_at = Some(20);
        rows[1].uptime30 = Some(99.0);
        rows[2].uptime30 = Some(99.5);
        assert_eq!(slugs(&rows, Sort::Popular), ["y", "x", "z"]);
        assert_eq!(slugs(&rows, Sort::Newest), ["z", "x", "y"]);
        assert_eq!(slugs(&rows, Sort::Uptime), ["z", "y", "x"]);
    }

    #[test]
    fn ties_break_by_name_case_insensitively() {
        let mut rows = vec![row("b"), row("a"), row("c")];
        rows[0].name = "beta".into();
        rows[1].name = "Alpha".into();
        rows[2].name = "alpha".into();
        assert_eq!(slugs(&rows, Sort::Popular), ["a", "c", "b"]);
    }

    #[test]
    fn query_parsing_ignores_junk() {
        let q = Query::from_pairs([
            ("kind", "moo"),
            ("protocol", "telnet+tls"),
            ("sort", "x"),
            ("dormant", "yes"),
        ]);
        assert_eq!(
            (q.kind, q.protocol, q.sort, q.dormant),
            (None, Some(Protocol::TelnetTls), Sort::Players, false) // junk sort → the default
        );
        let q = Query::from_pairs([("q", "  Dark\u{202E}  MUD \u{1B}[31m ")]);
        assert_eq!(q.q, "Dark MUD"); // the whole CSI sequence is stripped, not just ESC
        let long = "x".repeat(500);
        assert_eq!(
            Query::from_pairs([("q", long.as_str())]).q.len(),
            MAX_QUERY_CHARS
        );
    }

    #[test]
    fn matching() {
        let mut r = row("aard");
        r.name = "Aardwolf".into();
        r.tagline = Some("Fantasy hack and slash".into());
        r.tags = vec!["game".into(), "fantasy".into()];
        let h = r.haystack();
        let m = |pairs: &[(&str, &str)]| {
            let q = Query::from_pairs(pairs.iter().copied());
            q.matches(&r, &h, &q.tokens())
        };
        assert!(m(&[]));
        assert!(m(&[("q", "AARD slash")]));
        assert!(m(&[("q", "aard.example")]));
        assert!(m(&[("q", "mud")])); // kind is searchable
        assert!(!m(&[("q", "aard nope")]));
        assert!(m(&[("kind", "mud"), ("status", "up")]));
        assert!(!m(&[("protocol", "ssh")]));
        assert!(m(&[("multi", "1")]));
        r.multi_user = false;
        let h = r.haystack();
        let q = Query::from_pairs([("multi", "1")]);
        assert!(
            !q.matches(&r, &h, &q.tokens()),
            "single-user hidden by multi=1"
        );
        assert!(
            Query::default().matches(&r, &h, &[]),
            "shown by default (D32)"
        );
        assert_eq!(q.to_query_string(), "multi=1");
        assert_eq!(q.hidden_filter_count(), 1);
        r.multi_user = true;
        r.state = State::Dormant;
        let h = r.haystack();
        let q = Query::default();
        assert!(!q.matches(&r, &h, &[]));
        let q = Query::from_pairs([("dormant", "1")]);
        assert!(q.matches(&r, &h, &[]));
    }

    #[test]
    fn query_string_round_trip() {
        let q = Query::from_pairs([
            ("q", "a b&c"),
            ("protocol", "telnet+tls"),
            ("sort", "uptime"),
            ("dormant", "1"),
        ]);
        let s = q.to_query_string();
        assert_eq!(s, "q=a+b%26c&protocol=telnet%2Btls&dormant=1&sort=uptime");
        let back = Query::from_pairs(
            url::form_urlencoded::parse(s.as_bytes())
                .collect::<Vec<_>>()
                .iter()
                .map(|(k, v)| (k.as_ref(), v.as_ref())),
        );
        assert_eq!(back, q);
        assert_eq!(Query::default().to_query_string(), "");
    }

    #[test]
    fn totals_count_fresh_live_only() {
        let mut rows = vec![row("a"), row("b"), row("c"), row("d")];
        rows[0].players = Some(10);
        rows[1].players = Some(5);
        rows[1].status = Status::Down;
        rows[2].players = Some(100);
        rows[2].state = State::Dormant;
        rows[3].status = Status::Degraded;
        let t = totals(&rows);
        // live_count = every app in state live, whatever its status (one count everywhere).
        assert_eq!(
            t,
            Totals {
                online_total: 15,
                reporting: 2,
                live_count: 3,
                up_count: 1,
            }
        );
    }

    #[test]
    fn static_counts_are_shown_but_not_counted_or_sorted() {
        let mut rows = vec![row("frozen"), row("busy"), row("none")];
        rows[0].players = Some(500);
        rows[0].players_static = true;
        rows[1].players = Some(4);
        let t = totals(&rows);
        assert_eq!((t.online_total, t.reporting), (4, 1));
        assert_eq!(rows[0].live_players(), None);
        assert_eq!(rows[0].players, Some(500), "still shown");
        assert_eq!(Query::default().sort, Sort::Players);
        let o = order(&rows, Sort::Players);
        assert_eq!(rows[o[0]].slug, "busy", "{o:?}");
    }

    #[test]
    fn headline_rule() {
        let t = |reporting, online_total, live_count, up_count| Totals {
            online_total,
            reporting,
            live_count,
            up_count,
        };
        // Online only with >= 3 reporting apps AND a total >= 100.
        assert_eq!(
            headline(&t(3, 100, 40, 35)),
            Headline::Online {
                total: 100,
                live: 40
            }
        );
        assert_eq!(
            headline(&t(2, 5000, 40, 35)),
            Headline::Counts { live: 40, up: 35 }
        );
        assert_eq!(
            headline(&t(10, 99, 40, 35)),
            Headline::Counts { live: 40, up: 35 }
        );
        assert_eq!(
            headline(&t(0, 0, 0, 0)),
            Headline::Counts { live: 0, up: 0 }
        );
    }

    #[test]
    fn link_helpers() {
        let q = Query::from_pairs([("q", "dark"), ("kind", "mud"), ("dormant", "1")]);
        assert_eq!(q.with_kind(None).href(), "/?q=dark&dormant=1");
        // A kind with a category page goes in the path (D40).
        assert_eq!(
            q.with_sort(Sort::Uptime).href(),
            "/muds?q=dark&dormant=1&sort=uptime"
        );
        assert_eq!(Query::from_pairs([("kind", "bbs")]).href(), "/bbs");
        assert_eq!(Query::from_pairs([("kind", "ssh-app")]).href(), "/apps");
        // `other` has no page: it stays a query parameter.
        assert_eq!(
            Query::from_pairs([("kind", "other")]).href(),
            "/?kind=other"
        );
        assert_eq!(Query::default().href(), "/");
        assert_eq!(q.hidden_filter_count(), 1);
    }

    #[test]
    fn bare_category_queries() {
        assert!(Query::from_pairs([("kind", "mud")]).is_bare_category());
        assert!(!Query::from_pairs([("kind", "mud"), ("q", "x")]).is_bare_category());
        assert!(!Query::from_pairs([("kind", "mud"), ("sort", "uptime")]).is_bare_category());
        assert!(!Query::from_pairs([("kind", "other")]).is_bare_category());
        assert!(!Query::default().is_bare_category());
    }

    #[test]
    fn ranks_match_order() {
        let mut rows = vec![row("a"), row("b"), row("c")];
        rows[2].likes = 5;
        let r = ranks(&rows);
        assert_eq!(Sort::ALL[0], Sort::Players);
        // Players (the default, D50): nobody reports players, so likes decide: c, a, b.
        assert_eq!(r[0], vec![1, 2, 0]);
    }

    #[test]
    fn players_is_the_default() {
        // D50 (0.3.4): players online first; popular (likes) stays one click away.
        assert_eq!(Sort::default(), Sort::Players);
        assert_eq!(Query::default().with_sort(Sort::Players).href(), "/");
        assert_eq!(
            Query::default().with_sort(Sort::Popular).href(),
            "/?sort=popular"
        );
    }

    #[test]
    fn popular_ties_interleave_kinds_round_robin() {
        let mk = |slug: &str, kind: Kind, likes: i64| {
            let mut r = row(slug);
            r.kind = kind;
            r.likes = likes;
            r
        };
        let mut rows = vec![
            mk("m1", Kind::Mud, 0),
            mk("m2", Kind::Mud, 0),
            mk("m3", Kind::Mud, 0),
            mk("s1", Kind::App, 0),
            mk("s2", Kind::App, 0),
            mk("b1", Kind::Bbs, 0),
            mk("p1", Kind::Pubnix, 0),
            mk("o1", Kind::Other, 0),
            mk("top", Kind::Bbs, 9),
            mk("dn", Kind::Mud, 0),
        ];
        // Within a kind: MSSP players first (desc), then uptime desc, then name.
        rows[1].players = Some(50);
        rows[0].uptime30 = Some(99.0);
        rows[2].uptime30 = Some(99.9);
        rows[4].uptime30 = Some(100.0);
        rows[9].status = Status::Down;
        assert_eq!(
            slugs(&rows, Sort::Popular),
            ["top", "m2", "s2", "b1", "p1", "o1", "m3", "s1", "m1", "dn"]
        );
    }
}
