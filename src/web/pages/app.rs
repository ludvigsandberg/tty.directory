//! `/a/<slug>` and `/a/<slug>/fragment` (SPEC §12.6): the expanded row content, either
//! inline in the list (fragment) or as a page of its own.

use maud::{Markup, html};

use crate::db::detail::Detail;
use crate::domain::connect::{self, KEY_IDENTITY_NOTE, TLS_HINT};
use crate::domain::facts::{Claim, Facts, REPORTED};
use crate::domain::labels::{access_label, safe_url, short_url, tls_note_label, users_label};
use crate::domain::listing::STATIC_HINT;
use crate::domain::text::{ago, rfc3339, span, thousands, utc_stamp, ymd};
use crate::domain::{Kind, Protocol, State, Status};
use crate::web::pages::directory::copyable;
use crate::web::pages::layout::{Head, Site, page};

/// A relative time with the exact UTC time in `title` (D28).
fn time(at: i64, text: String) -> Markup {
    html! { time datetime=(rfc3339(at)) title=(utc_stamp(at)) { (text) } }
}

fn ext_link(u: &str) -> Markup {
    html! { a href=(u) rel="nofollow ugc noopener" { (short_url(u)) } }
}

/// "Up · 212 online · checked 2 min ago · up for 12 days" and friends (§12.6, D28).
fn status_line(d: &Detail, now: i64) -> Markup {
    let r = &d.row;
    let checked = r
        .last_checked_at
        .map(|t| time(t, format!("checked {}", ago(t, now))));
    html! {
        p.sl {
            @match r.status {
                Status::Up => {
                    span.st-word { "Up" }
                    @if let Some(p) = r.players {
                        " · "
                        @if r.players_static {
                            span.ps title=(STATIC_HINT) { (thousands(p)) " online" }
                            span.sr { ". " (STATIC_HINT) }
                        } @else {
                            (thousands(p)) " online"
                        }
                    }
                    @if let Some(c) = &checked { " · " (c) }
                    @if let Some(since) = d.status_since { " · up for " (time(since, span(now - since))) }
                }
                Status::Degraded => {
                    span.st-word { "Degraded" }
                    " · the last check failed"
                    @if let Some(c) = &checked { " · " (c) }
                }
                Status::Down => {
                    span.st-word { "Down" }
                    @if let Some(since) = d.status_since { " for " (time(since, span(now - since))) }
                    @match d.last_ok_at {
                        Some(t) => { " · last up " (time(t, ago(t, now))) }
                        None => { " · never answered a check" }
                    }
                }
                Status::Unknown => { span.st-word { "Not checked yet" } }
            }
        }
    }
}

/// What the Like control shows for this viewer (D33: expanded row and app page only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Like {
    LoggedOut,
    /// Logged in but can't like (banned, or the GitHub account is too new): the reason.
    NotAllowed(String),
    Can {
        liked: bool,
        csrf: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LikeBox {
    /// Eligible likes (§10).
    pub count: i64,
    pub like: Like,
    /// Where a no-JS like returns to (`/a/<slug>` or `/#<slug>`).
    pub back: String,
}

impl LikeBox {
    /// Count only, no control: fake-data previews and tests.
    pub fn count_only(count: i64) -> LikeBox {
        LikeBox {
            count,
            like: Like::NotAllowed(String::new()),
            back: "/".into(),
        }
    }
}

fn likes_text(n: i64) -> String {
    if n == 0 {
        "No likes yet".into()
    } else if n == 1 {
        "1 like".into()
    } else {
        format!("{} likes", thousands(n))
    }
}

fn like_box(slug: &str, lb: &LikeBox) -> Markup {
    html! {
        div.likes {
            @match &lb.like {
                Like::Can { liked, csrf } => {
                    form.like method="post" action={ "/a/" (slug) "/like" } {
                        input type="hidden" name="_csrf" value=(csrf);
                        input type="hidden" name="back" value=(lb.back);
                        button.likebtn type="submit" aria-pressed=(if *liked { "true" } else { "false" }) {
                            @if *liked { "Liked" } @else { "Like" }
                        }
                    }
                    " " span.lkn { (likes_text(lb.count)) }
                }
                Like::LoggedOut => {
                    span.lkn { (likes_text(lb.count)) }
                    " · "
                    a href=(crate::web::pages::layout::login_href(Some(&format!("/a/{slug}")))) { "Log in to like" }
                }
                Like::NotAllowed(why) => {
                    span.lkn title=[(!why.is_empty()).then_some(why)] { (likes_text(lb.count)) }
                }
            }
        }
    }
}

/// The expanded content: shared by the inline fragment and the app page. `chart`: the
/// history chart with its range picker (0.3.0, `chart::range_chart`).
pub fn expanded(d: &Detail, now: i64, like: &LikeBox, chart: &Markup) -> Markup {
    let r = &d.row;
    let website = d.homepage_url.clone().or_else(|| {
        d.meta
            .as_ref()
            .and_then(|m| m.website.as_deref())
            .and_then(safe_url)
    });
    let codebase = d.meta.as_ref().and_then(|m| m.codebase.clone());
    let genre = d.meta.as_ref().and_then(|m| m.genre.clone());
    let added = r.live_at.unwrap_or(d.created_at);
    html! {
        div.xp {
            @if r.state == State::Dormant {
                p.notice {
                    "Dormant: this app has been down for more than 14 days. It is still checked "
                    "every 6 hours and comes back to the list as soon as it answers."
                }
            }
            (status_line(d, now))
            (like_box(&r.slug, like))
            div.charts { (chart) }
            // D46: the greeting preview, when there is one.
            @if let Some(p) = &d.preview { (crate::web::preview::block(p, now)) }
            @if let Some(desc) = &d.description {
                div.desc {
                    @for para in desc.split("\n\n") { p { (para) } }
                }
            }
            dl.meta {
                dt { "Kind" } dd { (r.kind.label()) " · " (r.protocol.label()) }
                dt { "Users" } dd { (users_label(r.multi_user)) }
                dt { "Access" } dd { (access_label(r.access)) }
                @if r.protocol == Protocol::TelnetTls {
                    dt { "TLS" }
                    dd {
                        (TLS_HINT) "."
                        @if let Some(n) = d.tls_note { " Note: " (tls_note_label(n)) "." }
                    }
                }
                @if r.uses_key_identity && r.protocol == Protocol::Ssh {
                    dt { "Identity" } dd { (KEY_IDENTITY_NOTE) "." }
                }
                // D56: the key as `ssh` shows it; D48: "changed" for 30 days after a change.
                @if d.facts.host_key.is_some() || d.host_key_changed.is_some() {
                    dt { "Host key" }
                    dd {
                        @if let Some(k) = &d.facts.host_key {
                            (k.kind) " " code.fp { (k.fingerprint) }
                        }
                        @if let Some(at) = d.host_key_changed {
                            @if d.facts.host_key.is_some() { " · changed " } @else { "Changed " }
                            (time(at, ymd(at)))
                        }
                    }
                }
                @if let Some(w) = &website { dt { "Website" } dd { (ext_link(w)) } }
                @if let Some(s) = &d.source_url { dt { "Source" } dd { (ext_link(s)) } }
                @if let Some(t) = &d.terminal_notes { dt { "Terminal" } dd { (t) } }
                @if let Some(c) = &codebase { dt { "Codebase" } dd { (c) } }
                @if let Some(g) = &genre { dt { "Genre" } dd { (g) } }
                (facts_rows(&d.facts))
                @if !r.tags.is_empty() { dt { "Tags" } dd { (r.tags.join(", ")) } }
                dt { "Added" } dd { (time(added, ago(added, now))) }
                // No avatars (D33).
                @if let Some(by) = &d.submitted_by { dt { "Submitted by" } dd { "@" (by) } }
                @if d.owner_verified {
                    dt { "Owner" }
                    dd { "Verified owner" @if let Some(o) = &d.owner { " @" (o) } }
                }
            }
            p.quiet {
                a href={ "/a/" (r.slug) } { "Permalink" }
                " · "
                a href={ "/a/" (r.slug) "/claim" } { "Claim this listing" }
            }
        }
    }
}

/// One value; when only the server's MSSP says so, with "reported by the server" (D56).
fn claim(c: &Claim) -> Markup {
    html! {
        @if c.reported {
            span.rp title=(REPORTED) { (c.text) } span.sr { " (" (REPORTED) ")" }
        } @else {
            (c.text)
        }
    }
}

/// Language, Charset, Colour, Protocols and Online since (D56), each only when known.
fn facts_rows(f: &Facts) -> Markup {
    html! {
        @if !f.languages.is_empty() { dt { "Language" } dd { (f.languages.join(", ")) } }
        @if let Some(c) = &f.charset { dt { "Charset" } dd { (claim(c)) } }
        @if let Some(c) = &f.colour { dt { "Colour" } dd { (claim(c)) } }
        @if !f.protocols.is_empty() {
            dt { "Protocols" }
            dd {
                @for (i, p) in f.protocols.iter().enumerate() {
                    @if i > 0 { " · " }
                    (claim(p))
                }
            }
        }
        @if let Some(y) = f.online_since { dt { "Online since" } dd { (y) } }
    }
}

/// "a MUD", "a terminal app"… for the generated first sentence (D40).
pub fn kind_phrase(k: Kind) -> &'static str {
    match k {
        Kind::Mud => "a MUD",
        Kind::Bbs => "a BBS",
        Kind::App => "a terminal app",
        Kind::Pubnix => "a pubnix (a public-access Unix system)",
        Kind::Other => "a live terminal experience",
    }
}

/// The parts of the generated first sentence (D40), from structured data only.
struct Sentence {
    /// "Aardwolf is a MUD you can connect to with"
    lead: String,
    /// The command (or `host:port` for TLS).
    command: String,
    tls: bool,
    /// `Some((checked_at, "up, with 212 players online"))`, or `None` if never checked.
    status: Option<(i64, String)>,
}

fn sentence(d: &Detail) -> Sentence {
    let r = &d.row;
    let c = connect::command(
        r.protocol,
        &r.host,
        r.port,
        r.ssh_user.as_deref(),
        r.uses_key_identity,
    );
    let players = |p: Option<i64>| match p {
        Some(1) => ", with 1 player online".to_string(),
        Some(n) => format!(", with {} players online", thousands(n)),
        None => String::new(),
    };
    let status = r
        .last_checked_at
        .filter(|_| r.status != Status::Unknown)
        .map(|t| {
            let s = if r.state == State::Dormant {
                "down for over 14 days".to_string()
            } else {
                match r.status {
                    // Static counts (D52) aren't claimed as live in prose.
                    Status::Up => format!("up{}", players(r.live_players())),
                    Status::Degraded => {
                        format!(
                            "up, though its last check failed{}",
                            players(r.live_players())
                        )
                    }
                    Status::Down => "down".to_string(),
                    Status::Unknown => unreachable!("filtered above"),
                }
            };
            (t, s)
        });
    Sentence {
        lead: format!("{} is {} you can connect to", r.name, kind_phrase(r.kind)),
        command: c.display,
        tls: c.tls,
        status,
    }
}

/// The generated first sentence as plain text (meta and JSON-LD descriptions).
pub fn first_sentence_text(d: &Detail) -> String {
    let s = sentence(d);
    let how = if s.tls {
        format!("over TLS at {} with a MUD client", s.command)
    } else {
        format!("with {}", s.command)
    };
    let when = match &s.status {
        Some((t, st)) => format!(" As of {} it was {st}.", utc_stamp(*t)),
        None => " It hasn't been checked yet.".to_string(),
    };
    format!("{} {how}.{when}", s.lead)
}

fn first_sentence(d: &Detail) -> Markup {
    let s = sentence(d);
    html! {
        p.first {
            (s.lead) " "
            @if s.tls { "over TLS at " code { (s.command) } " with a MUD client" }
            @else { "with " code { (s.command) } }
            "."
            @match &s.status {
                Some((t, st)) => {
                    " As of " time datetime=(rfc3339(*t)) { (utc_stamp(*t)) } " it was " (st) "."
                }
                None => { " It hasn't been checked yet." }
            }
        }
    }
}

/// Meta and JSON-LD description (D40): the human-written description (cut at a word near
/// 160 characters), else the tagline, else the generated first sentence.
pub fn description(d: &Detail) -> String {
    if let Some(desc) = d.description.as_deref().filter(|s| !s.trim().is_empty()) {
        let flat = desc.split_whitespace().collect::<Vec<_>>().join(" ");
        if flat.chars().count() <= 160 {
            return flat;
        }
        let cut: String = flat.chars().take(157).collect();
        let cut = cut.rsplit_once(' ').map(|(a, _)| a).unwrap_or(&cut);
        return format!("{cut}…");
    }
    match &d.row.tagline {
        Some(t) => t.clone(),
        None => first_sentence_text(d),
    }
}

/// `/a/<slug>`: the app's own page.
/// `chart`: the history chart (0.3.0, rendered by the caller, which loaded its data).
pub fn page_for(site: Site<'_>, d: &Detail, now: i64, like: &LikeBox, chart: &Markup) -> Markup {
    let r = &d.row;
    let c = connect::command(
        r.protocol,
        &r.host,
        r.port,
        r.ssh_user.as_deref(),
        r.uses_key_identity,
    );
    let title = format!("{} · tty.directory", r.name);
    let desc = description(d);
    let path = format!("/a/{}", r.slug);
    let extra = crate::db::export::Extra {
        slug: r.slug.clone(),
        description: d.description.clone(),
        homepage_url: d.homepage_url.clone(),
        source_url: d.source_url.clone(),
        terminal_notes: d.terminal_notes.clone(),
        created_at: d.created_at,
        updated_at: d.updated_at,
        verified_owner: d.owner_verified,
    };
    let ld = crate::web::findability::app_ld(r, Some(&extra), site.base_url, &desc);
    let body = html! {
        main.app {
            p.crumb { a href={ "/#" (r.slug) } { "← tty.directory" } }
            h1 { (r.name) }
            // D58: the English name under a non-English one.
            @if let Some(en) = &r.name_en { p.name-en lang="en" { (en) } }
            @if let Some(t) = &r.tagline { p.tagline { (t) } }
            // D40: a factual first sentence from structured data.
            (first_sentence(d))
            // data-slug: a copy here counts for this listing (D61); the badge copies don't.
            div.connect.cm data-slug=(r.slug) {
                @if c.tls { abbr.tls title=(TLS_HINT) { "TLS" } }
                (copyable(&c.display, &c.copy, c.private.as_deref()))
                @if r.uses_key_identity && r.protocol == Protocol::Ssh { span.kid title=(KEY_IDENTITY_NOTE) { "uses your SSH key" } }
            }
            (expanded(d, now, like, chart))
            // D42: the status badge, as served at /badge/<slug>.svg (this page is only
            // rendered for public listings, so the preview matches what others see).
            (crate::web::badge::section(site.base_url, &r.slug, Some(&crate::web::badge::for_row(Some(r)))))
        }
    };
    page(
        site,
        Head {
            title: &title,
            description: &desc,
            path: Some(&path),
            og_type: "website",
            json_ld: Some(&ld),
        },
        body,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dev_fixture;

    const NOW: i64 = 1_800_000_000;

    fn d(slug: &str) -> Detail {
        dev_fixture::detail(slug, NOW, 1).unwrap_or_else(|| panic!("no fixture {slug}"))
    }

    /// " As of 2027-01-15 08:00 UTC it was " → true when the stamp has that shape.
    fn has_stamp(s: &str) -> bool {
        let Some(i) = s.find(" As of ") else {
            return false;
        };
        let stamp = &s[i + 7..];
        let b = stamp.as_bytes();
        b.len() > 20
            && b[4] == b'-'
            && b[7] == b'-'
            && b[10] == b' '
            && b[13] == b':'
            && stamp[16..].starts_with(" UTC it was ")
    }

    #[test]
    fn kind_phrases() {
        assert_eq!(kind_phrase(Kind::Mud), "a MUD");
        assert_eq!(kind_phrase(Kind::Bbs), "a BBS");
        assert_eq!(kind_phrase(Kind::App), "a terminal app");
        assert_eq!(
            kind_phrase(Kind::Pubnix),
            "a pubnix (a public-access Unix system)"
        );
        assert_eq!(kind_phrase(Kind::Other), "a live terminal experience");
    }

    #[test]
    fn first_sentence_for_every_status() {
        // Up, with fresh players.
        let s = first_sentence_text(&d("aardwolf"));
        assert!(
            s.starts_with("Aardwolf is a MUD you can connect to with telnet aardmud.org. As of "),
            "{s}"
        );
        assert!(has_stamp(&s), "{s}");
        assert!(s.ends_with(" it was up, with 212 players online."), "{s}");
        // Degraded; SSH apps never have players.
        let s = first_sentence_text(&d("ssh-chat"));
        assert!(
            s.starts_with("ssh-chat is a terminal app you can connect to with ssh "),
            "{s}"
        );
        assert!(
            s.ends_with(" it was up, though its last check failed."),
            "{s}"
        );
        // Down (live).
        let s = first_sentence_text(&d("level-29"));
        assert!(
            s.starts_with("Level 29 is a BBS you can connect to with telnet bbs.fozztexx.com."),
            "{s}"
        );
        assert!(s.ends_with(" it was down."), "{s}");
        // Dormant.
        let s = first_sentence_text(&d("old-gods-mush"));
        assert!(s.ends_with(" it was down for over 14 days."), "{s}");
        // Never checked: no time at all.
        let s = first_sentence_text(&d("nullspace"));
        assert!(
            s.starts_with(
                "nullspace is a pubnix (a public-access Unix system) you can connect to with ssh "
            ),
            "{s}"
        );
        assert!(s.ends_with(". It hasn't been checked yet."), "{s}");
        assert!(!s.contains("As of"), "{s}");
        // Stale players are never mentioned.
        let s = first_sentence_text(&d("neon-undercity"));
        assert!(s.ends_with(" it was up."), "{s}");
        assert!(!s.contains("player"), "{s}");
        // TLS: the address, and a MUD client.
        let s = first_sentence_text(&d("red-dust"));
        assert!(
            s.starts_with("Red Dust is a MUD you can connect to over TLS at reddust.example:992 with a MUD client."),
            "{s}"
        );
    }

    #[test]
    fn the_first_sentence_has_a_time_element() {
        let html = first_sentence(&d("aardwolf")).into_string();
        assert!(html.starts_with("<p class=\"first\">"), "{html}");
        assert!(html.contains("<code>telnet aardmud.org</code>"), "{html}");
        assert!(html.contains("<time datetime=\""), "{html}");
        let html = first_sentence(&d("nullspace")).into_string();
        assert!(!html.contains("<time"), "{html}");
    }

    #[test]
    fn description_precedence() {
        // Human description first, then the tagline, then the generated sentence.
        let mut x = d("neon-undercity");
        x.description = Some("  A   long-running\ncyberpunk MUD.  ".into());
        assert_eq!(description(&x), "A long-running cyberpunk MUD.");
        x.description = Some("word ".repeat(60));
        let cut = description(&x);
        assert!(
            cut.ends_with("word…") && cut.chars().count() <= 160,
            "{cut}"
        );
        x.description = Some("   ".into());
        assert_eq!(description(&x), "Cyberpunk MUD with a player-run economy");
        x.row.tagline = None;
        assert_eq!(description(&x), first_sentence_text(&x));
        // Imported real apps have no tagline: the generated sentence.
        let a = d("aardwolf");
        if a.description.is_none() {
            assert_eq!(description(&a), first_sentence_text(&a));
        }
    }
}
