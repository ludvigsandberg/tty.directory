//! Plain-ASCII rendering for the terminal interface (SPEC §13, D30). Pure: data, width,
//! height and time in; lines out. No colours, no box drawing, no escape sequences.
//!
//! Every line is printable ASCII and at most `width - 1` characters (some telnet clients
//! wrap at exactly the width and would add a blank line). The one exception is a connect
//! command, which is never cut: a cut command wouldn't work. Untrusted text goes through
//! [`for_terminal`] here, before it's measured or cut.

use crate::db::detail::Detail;
use crate::domain::connect::{self, KEY_IDENTITY_NOTE, TLS_HINT};
use crate::domain::labels::{access_label, safe_url, short_url, tls_note_label, users_label};
use crate::domain::listing::{self, Headline, ListingRow};
use crate::domain::rightnow::{self, BackUpEvent, Section, SectionKind, Signal};
use crate::domain::text::{ago, percent, span, thousands};
use crate::domain::{Protocol, State, Status};
use crate::sanitize::for_terminal;

pub const MIN_WIDTH: usize = 60;
pub const MAX_WIDTH: usize = 120;
pub const DEFAULT_WIDTH: usize = 80;
pub const DEFAULT_HEIGHT: usize = 24;
pub const MIN_HEIGHT: usize = 12;
pub const MAX_HEIGHT: usize = 200;

/// The tagline (§1.3, D32) as the welcome title: 57 characters, so it fits 60 columns.
pub const TITLE: &str = "tty.directory - every live app you can ssh or telnet into";
pub const PROMPT: &str = "[r]andom  [l]ist  [h]elp  [q]uit > ";

/// From 100 columns the welcome screen adds a tagline column.
const TAGLINE_FROM_WIDTH: usize = 100;
const NAME_MAX: usize = 30;
const KIND_W: usize = 7;
const SIGNAL_W: usize = 19;
/// Label column in the details view.
const LABEL_W: usize = 10;

/// PTY / NAWS width → the width we render for (§13: clamp 60–120, default 80).
pub fn clamp_width(w: u32) -> usize {
    if w == 0 {
        DEFAULT_WIDTH
    } else {
        (w as usize).clamp(MIN_WIDTH, MAX_WIDTH)
    }
}

pub fn clamp_height(h: u32) -> usize {
    if h == 0 {
        DEFAULT_HEIGHT
    } else {
        (h as usize).clamp(MIN_HEIGHT, MAX_HEIGHT)
    }
}

/// A rendered view. `numbered` is set when the view numbers apps: number `n` opens
/// `numbered[n - 1]`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    pub lines: Vec<String>,
    pub numbered: Option<Vec<String>>,
}

impl View {
    /// The view as text: lines joined with `\n`, ending with a newline.
    pub fn text(&self) -> String {
        let mut s = self.lines.join("\n");
        s.push('\n');
        s
    }
}

/// Untrusted text as one line of printable ASCII.
pub fn one_line(s: &str) -> String {
    for_terminal(s)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Cuts `s` to at most `n` characters at a word boundary, ending with `...`.
/// `s` must already be ASCII (see [`one_line`]).
pub fn cut(s: &str, n: usize) -> String {
    if s.len() <= n {
        return s.to_string();
    }
    if n <= 3 {
        return ".".repeat(n);
    }
    let room = n - 3;
    let head = &s[..room];
    let at = match head.rfind(' ') {
        // Cut at the last space if that keeps a reasonable part of the text.
        Some(i) if i >= room / 2 => i,
        _ => room,
    };
    let kept = s[..at].trim_end_matches([' ', ',', '.', ';', ':', '-']);
    format!("{kept}...")
}

fn pad(s: &str, n: usize) -> String {
    format!("{s:<n$}")
}

/// Words wrapped to `n` columns. Words longer than `n` are split.
pub fn wrap(s: &str, n: usize) -> Vec<String> {
    let n = n.max(1);
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in s.split_whitespace() {
        let mut word = word;
        while word.len() > n {
            if !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
            }
            lines.push(word[..n].to_string());
            word = &word[n..];
        }
        if word.is_empty() {
            continue;
        }
        if cur.is_empty() {
            cur.push_str(word);
        } else if cur.len() + 1 + word.len() <= n {
            cur.push(' ');
            cur.push_str(word);
        } else {
            lines.push(std::mem::replace(&mut cur, word.to_string()));
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

/// A view title underlined with `=` to its full length (D30).
fn title(text: &str, w: usize) -> [String; 2] {
    let t = cut(&one_line(text), w - 1);
    let u = "=".repeat(t.len());
    [t, u]
}

/// `Label     value`, the value wrapped with a hanging indent.
fn kv(label: &str, value: &str, w: usize) -> Vec<String> {
    let body = wrap(value, w - 1 - LABEL_W);
    body.into_iter()
        .enumerate()
        .map(|(i, l)| {
            if i == 0 {
                format!("{}{l}", pad(label, LABEL_W))
            } else {
                format!("{}{l}", " ".repeat(LABEL_W))
            }
        })
        .collect()
}

/// Like [`kv`] for a link: a link is never broken across lines (it couldn't be copied),
/// so a long one runs past the width as one line, like a connect command. Text with
/// spaces isn't a link and wraps as usual.
fn kv_link(label: &str, value: &str, w: usize) -> Vec<String> {
    if value.contains(' ') {
        return kv(label, value, w);
    }
    vec![format!("{}{value}", pad(label, LABEL_W))]
}

fn headline_text(rows: &[ListingRow]) -> String {
    match listing::headline(&listing::totals(rows)) {
        Headline::Online { total, live } => format!(
            "{}+ people online right now across {} live apps",
            thousands(total),
            thousands(live as i64)
        ),
        Headline::Counts { live, up } => format!(
            "{} live apps . {} up right now",
            thousands(live as i64),
            thousands(up as i64)
        ),
    }
}

/// Lines a welcome screen with these sections takes, including the prompt line.
fn welcome_height(sections: &[Section]) -> usize {
    // title, underline, headline; per section a blank line and a heading; a blank line
    // and the prompt at the end.
    3 + sections.iter().map(|s| 2 + s.entries.len()).sum::<usize>() + 2
}

/// Shrinks the sections to fit `h` lines: Start here first, then Busiest now, neither below
/// 3 (D30). If it still doesn't fit, the screen scrolls.
fn fit(sections: &mut [Section], h: usize) {
    for kind in [SectionKind::StartHere, SectionKind::Busiest] {
        while welcome_height(sections) > h {
            match sections.iter_mut().find(|s| s.kind == kind) {
                Some(s) if s.entries.len() > 3 => {
                    s.entries.pop();
                }
                _ => break,
            }
        }
    }
}

/// The welcome screen: the "right now" view (§13, D22, D30).
pub fn welcome(rows: &[ListingRow], events: &[BackUpEvent], w: usize, h: usize, now: i64) -> View {
    let mut sections = rightnow::sections(rows, events, now);
    fit(&mut sections, h);

    let name_w = NAME_MAX.min(w - 1 - (4 + 2 + 2 + KIND_W + 2 + SIGNAL_W));
    let fixed = 4 + 2 + name_w + 2 + KIND_W + 2 + SIGNAL_W + 2;
    let tagline_w = if w >= TAGLINE_FROM_WIDTH {
        w - 1 - fixed
    } else {
        0
    };

    let [t, u] = title(TITLE, w);
    let mut lines = vec![t, u, cut(&headline_text(rows), w - 1)];
    let mut numbered = Vec::new();
    for s in &sections {
        lines.push(String::new());
        lines.push(s.kind.heading().to_string());
        // Player counts are right-aligned within their section.
        let num_w = s
            .entries
            .iter()
            .filter_map(|e| match e.signal {
                Signal::Online(p) => Some(thousands(p).len()),
                _ => None,
            })
            .max()
            .unwrap_or(0);
        for e in &s.entries {
            numbered.push(e.row.slug.clone());
            let mut line = format!(
                "{:>4}  {}  {}  ",
                numbered.len(),
                pad(&cut(&one_line(&e.row.name), name_w), name_w),
                pad(e.row.kind.label(), KIND_W),
            );
            let signal = match e.signal {
                Signal::Online(p) => format!("{:>num_w$} online", thousands(p)),
                Signal::BackAfter(secs) => rightnow::back_label(secs),
                Signal::Added(t) => format!("added {}", ago(t, now)),
                // The note takes the rest of the line, in place of signal and tagline.
                // Terminal only: no note and no genre leaves it empty rather than repeating
                // the kind column (D31; the web falls back to the kind).
                Signal::Note => {
                    let room = (w - 1).saturating_sub(line.len());
                    let note = e.row.featured_note.as_ref().or(e.row.genre.as_ref());
                    if let Some(n) = note {
                        line.push_str(&cut(&one_line(n), room));
                    }
                    lines.push(line.trim_end().to_string());
                    continue;
                }
            };
            let tagline = e.row.tagline.as_deref().map(one_line).unwrap_or_default();
            if tagline_w > 0 && !tagline.is_empty() {
                line.push_str(&pad(&signal, SIGNAL_W));
                line.push_str("  ");
                line.push_str(&cut(&tagline, tagline_w));
            } else {
                line.push_str(&signal);
            }
            lines.push(cut(line.trim_end(), w - 1));
        }
    }
    if sections.is_empty() {
        lines.push(String::new());
        lines.push(cut(
            "Nothing to show right now. [l]ist shows every listed app.",
            w - 1,
        ));
    }
    lines.push(String::new());
    View {
        lines,
        numbered: Some(numbered),
    }
}

/// Entries per page of a list at height `h`.
pub fn per_page(h: usize) -> usize {
    // blank, title, underline, 2 header lines, 2 lines per entry, blank, prompt.
    (h.saturating_sub(7) / 2).max(3)
}

/// The command as shown in the terminal: the plain form (§13). telnet+tls is not a shell
/// command, so it says so.
pub fn command_text(r: &ListingRow) -> String {
    let c = connect::command(
        r.protocol,
        &r.host,
        r.port,
        r.ssh_user.as_deref(),
        r.uses_key_identity,
    );
    let shown = if c.tls {
        format!("{}  (TLS: use a MUD client)", c.display)
    } else {
        c.display
    };
    one_line(&shown)
}

/// One page of a list (`l`, search, kind, new). Two lines per app: the row, then its
/// connect command in full. Numbers run across pages, so any shown number works.
pub fn list(heading: &str, rows: &[&ListingRow], page: usize, w: usize, h: usize) -> View {
    let per = per_page(h);
    let pages = rows.len().div_ceil(per).max(1);
    let page = page.min(pages - 1);
    let text = if pages > 1 {
        format!("{heading} - page {} of {pages}", page + 1)
    } else {
        heading.to_string()
    };
    let [t, u] = title(&text, w);
    let mut lines = vec![String::new(), t, u];
    let name_w = NAME_MAX.min(w - 1 - 45).max(8);
    lines.push(format!(
        "{:>4}  {}  {}  {}  {}  {:>6}",
        "#",
        pad("NAME", name_w),
        pad("KIND", KIND_W),
        pad("PROTO", 10),
        pad("STATUS", 8),
        "ONLINE"
    ));
    lines.push("      CONNECT".to_string());
    if rows.is_empty() {
        lines.push(String::new());
        lines.push("No apps match.".to_string());
    }
    for (i, r) in rows.iter().enumerate().skip(page * per).take(per) {
        // No dimming in a plain terminal, so static counts (D52) stay out of the column;
        // the app view shows them with a note.
        let online = r.live_players().map(thousands).unwrap_or_default();
        let row = format!(
            "{:>4}  {}  {}  {}  {}  {:>6}",
            i + 1,
            pad(&cut(&one_line(&r.name), name_w), name_w),
            pad(r.kind.label(), KIND_W),
            pad(r.protocol.as_str(), 10),
            pad(r.status.as_str(), 8),
            online
        );
        lines.push(cut(row.trim_end(), w - 1));
        lines.push(format!("      {}", command_text(r)));
    }
    lines.push(String::new());
    View {
        lines,
        numbered: Some(rows.iter().map(|r| r.slug.clone()).collect()),
    }
}

/// The paginated views' prompt (D30): only the moves that exist.
pub fn pager_prompt(page: usize, pages: usize) -> String {
    let mut p = String::new();
    if page + 1 < pages {
        p.push_str("[n]ext  ");
    }
    if page > 0 {
        p.push_str("[p]rev  ");
    }
    p.push_str(PROMPT);
    p
}

/// `#` ≥ 99.5 % of checks ok, `+` partly down, `.` down all day, space = no data (§13).
pub fn uptime_strip(d: &Detail) -> String {
    d.days
        .iter()
        .map(|day| {
            if day.total <= 0 {
                ' '
            } else if day.ok * 1000 >= day.total * 995 {
                '#'
            } else if day.ok == 0 {
                '.'
            } else {
                '+'
            }
        })
        .collect()
}

fn status_line(d: &Detail, now: i64) -> String {
    let r = &d.row;
    let checked = r
        .last_checked_at
        .map(|t| format!("checked {}", ago(t, now)));
    let mut parts: Vec<String> = Vec::new();
    match r.status {
        Status::Up => {
            parts.push("Up".into());
            if let Some(p) = r.players {
                if r.players_static {
                    parts.push(format!(
                        "{} online (unchanged for 48 hours, may not be live)",
                        thousands(p)
                    ));
                } else {
                    parts.push(format!("{} online", thousands(p)));
                }
            }
            parts.extend(checked);
            if let Some(s) = d.status_since {
                parts.push(format!("up for {}", span(now - s)));
            }
        }
        Status::Degraded => {
            parts.push("Degraded".into());
            parts.push("the last check failed".into());
            parts.extend(checked);
        }
        Status::Down => {
            parts.push(match d.status_since {
                Some(s) => format!("Down for {}", span(now - s)),
                None => "Down".into(),
            });
            parts.push(match d.last_ok_at {
                Some(t) => format!("last up {}", ago(t, now)),
                None => "never answered a check".into(),
            });
        }
        Status::Unknown => parts.push("Not checked yet".into()),
    }
    parts.join(", ")
}

/// The details view (§13, D30): name, the connect command directly under it, then status,
/// uptime strip, description and the rest.
pub fn details(d: &Detail, w: usize, now: i64, base_url: &str) -> View {
    let r = &d.row;
    let [t, u] = title(&r.name, w);
    let mut lines = vec![String::new(), t, u, command_text(r), String::new()];
    lines.extend(kv("Status", &status_line(d, now), w));
    if r.state == State::Dormant {
        lines.extend(kv(
            "Dormant",
            "down for more than 14 days; still checked every 6 hours",
            w,
        ));
    }
    // The listing's rule (D54): a percentage over the days there are, after 24 hours of
    // checks; before that "new". At most 59 characters with the label and strip, so it
    // fits 60 columns.
    let pct = match d.row.uptime30 {
        Some(p) => format!(
            " {}% ({})",
            percent(p),
            crate::domain::listing::uptime_period(d.row.uptime_days)
        ),
        None => " new (<1 day)".into(),
    };
    lines.push(format!(
        "{}[{}]{pct}",
        pad("Uptime", LABEL_W),
        uptime_strip(d)
    ));
    lines.push(format!(
        "{}#=up  +=partly down  .=down  blank=no data",
        " ".repeat(LABEL_W)
    ));

    if let Some(desc) = &d.description {
        for para in for_terminal(desc).split("\n\n") {
            let body = wrap(para, w - 1);
            if !body.is_empty() {
                lines.push(String::new());
                lines.extend(body);
            }
        }
    }

    lines.push(String::new());
    // D58: the English name of a non-English one.
    if let Some(en) = &r.name_en {
        lines.extend(kv("English", &one_line(en), w));
    }
    if let Some(tl) = &r.tagline {
        lines.extend(kv("Tagline", &one_line(tl), w));
    }
    lines.extend(kv("Kind", r.kind.label(), w));
    lines.extend(kv("Protocol", r.protocol.as_str(), w));
    lines.extend(kv("Users", users_label(r.multi_user), w));
    lines.extend(kv("Access", access_label(r.access), w));
    if r.protocol == Protocol::TelnetTls {
        let mut v = format!("{TLS_HINT}.");
        if let Some(n) = d.tls_note {
            v.push_str(&format!(" Note: {}.", tls_note_label(n)));
        }
        lines.extend(kv("TLS", &v, w));
    }
    if r.uses_key_identity && r.protocol == Protocol::Ssh {
        lines.extend(kv("Identity", &format!("{KEY_IDENTITY_NOTE}."), w));
    }
    let website = d.homepage_url.clone().or_else(|| {
        d.meta
            .as_ref()
            .and_then(|m| m.website.as_deref())
            .and_then(safe_url)
    });
    if let Some(site) = website {
        lines.extend(kv_link("Website", &one_line(&short_url(&site)), w));
    }
    if let Some(src) = &d.source_url {
        lines.extend(kv_link("Source", &one_line(&short_url(src)), w));
    }
    if let Some(t) = &d.terminal_notes {
        lines.extend(kv("Terminal", &one_line(t), w));
    }
    if let Some(m) = &d.meta {
        if let Some(c) = &m.codebase {
            lines.extend(kv("Codebase", &one_line(c), w));
        }
        if let Some(g) = &m.genre {
            lines.extend(kv("Genre", &one_line(g), w));
        }
    }
    // D56: the same facts as the web details, each only when known.
    let f = &d.facts;
    let claim = |c: &crate::domain::facts::Claim| {
        if c.reported {
            format!("{} ({})", c.text, crate::domain::facts::REPORTED)
        } else {
            c.text.clone()
        }
    };
    if !f.languages.is_empty() {
        lines.extend(kv("Language", &one_line(&f.languages.join(", ")), w));
    }
    if let Some(c) = &f.charset {
        lines.extend(kv("Charset", &claim(c), w));
    }
    if let Some(c) = &f.colour {
        lines.extend(kv("Colour", &claim(c), w));
    }
    if !f.protocols.is_empty() {
        let v: Vec<String> = f.protocols.iter().map(claim).collect();
        lines.extend(kv("Protocols", &v.join(", "), w));
    }
    if let Some(y) = f.online_since {
        // The label column is 10 wide: "Online since" doesn't fit as a label.
        lines.extend(kv("Online", &format!("since {y}"), w));
    }
    if let Some(k) = &f.host_key {
        // A fingerprint is copied and compared: never broken across lines.
        lines.extend(kv_link("Host key", &one_line(&k.fingerprint), w));
        lines.extend(kv("Key type", &one_line(&k.kind), w));
    }
    if !r.tags.is_empty() {
        lines.extend(kv("Tags", &one_line(&r.tags.join(", ")), w));
    }
    let added = r.live_at.unwrap_or(d.created_at);
    lines.extend(kv("Added", &ago(added, now), w));
    if d.owner_verified {
        lines.extend(kv("Owner", "Verified owner", w));
    }
    lines.extend(kv_link(
        "Web",
        &one_line(&format!("{base_url}/a/{}", r.slug)),
        w,
    ));
    lines.push(String::new());
    View {
        lines,
        numbered: None,
    }
}

/// The help view (§13): every command, in the hotkey style (D30).
pub fn help(w: usize, base_url: &str) -> View {
    let [t, u] = title("Help", w);
    let mut lines = vec![String::new(), t, u];
    for (k, v) in [
        ("<number>", "details for that app"),
        ("[r]andom", "a random app that's up right now"),
        ("[l]ist", "every live app, most popular first"),
        ("[n]ext / [p]rev", "next / previous page of a list"),
        ("[s]earch <words>", "names, taglines, hosts and tags"),
        ("[k]ind <kind>", "mud, bbs, app, pubnix or other"),
        ("[m]ulti-user", "on/off: lists and r skip single-user"),
        ("new", "new this week"),
        ("[h]elp", "this help"),
        ("[q]uit", "leave"),
    ] {
        lines.push(cut(&format!("{}{v}", pad(k, 18)), w - 1));
    }
    lines.push(String::new());
    lines.extend(wrap(
        &one_line(&format!(
            "Connect commands are plain text: copy one into a new terminal. \
             Times are relative. Listing and details on the web: {base_url}"
        )),
        w - 1,
    ));
    lines.push(String::new());
    View {
        lines,
        numbered: None,
    }
}

/// A short message (not a view): a blank line, the message, a blank line.
pub fn message(text: &str, w: usize) -> View {
    let mut lines = vec![String::new()];
    lines.extend(wrap(&one_line(text), w - 1));
    lines.push(String::new());
    View {
        lines,
        numbered: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cutting() {
        assert_eq!(cut("short", 10), "short");
        assert_eq!(cut("Legends of the Jedi", 18), "Legends of the...");
        assert_eq!(
            cut("Northern Lights Message Exchange", 30),
            "Northern Lights Message..."
        );
        assert_eq!(cut("abcdefghijklmnop", 10), "abcdefg...");
        assert!(cut("Ankh-Morpork and the rest of the Disc", 25).len() <= 25);
    }

    #[test]
    fn wrapping() {
        assert_eq!(wrap("a bb ccc dddd", 6), ["a bb", "ccc", "dddd"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert!(wrap("", 10).is_empty());
    }

    #[test]
    fn widths_clamp() {
        assert_eq!(clamp_width(0), 80);
        assert_eq!(clamp_width(40), 60);
        assert_eq!(clamp_width(300), 120);
        assert_eq!(clamp_height(0), 24);
        assert_eq!(clamp_height(5), MIN_HEIGHT);
    }

    #[test]
    fn pager_prompts() {
        assert_eq!(pager_prompt(0, 1), PROMPT);
        assert_eq!(pager_prompt(0, 3), format!("[n]ext  {PROMPT}"));
        assert_eq!(pager_prompt(1, 3), format!("[n]ext  [p]rev  {PROMPT}"));
        assert_eq!(pager_prompt(2, 3), format!("[p]rev  {PROMPT}"));
    }
}
