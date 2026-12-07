//! Category pages (D40): `/muds`, `/bbs`, `/apps`, `/pubnix`. The directory list filtered
//! by kind, with an H1, a one-paragraph plain intro linking to the newcomer guide, and a
//! count line. Every directory page renders all of these headings (one shown), so the
//! kind tabs can switch in place with JS and still show the right heading.

use maud::{Markup, html};

use crate::domain::Kind;
use crate::domain::listing::{self, Headline, ListingRow, category_path};
use crate::domain::text::thousands;

pub struct Category {
    pub kind: Kind,
    pub h1: &'static str,
    /// `<title>` (before " · tty.directory").
    pub title: &'static str,
    pub description: &'static str,
    pub intro: &'static str,
    pub guide: (&'static str, &'static str),
    pub one: &'static str,
    pub many: &'static str,
}

pub const CATEGORIES: &[Category] = &[
    Category {
        kind: Kind::Mud,
        h1: "MUDs you can connect to right now",
        title: "MUDs you can connect to right now",
        description: "Live MUDs, MUSHes and MOOs you can telnet into, with player counts and uptime, checked every few minutes.",
        intro: "Text worlds you share with other players: you read, type commands and play together, often in worlds that have run for decades. Connect with telnet or, better, a MUD client.",
        guide: ("/guides/first-mud", "Your first MUD"),
        one: "MUD",
        many: "MUDs",
    },
    Category {
        kind: Kind::Bbs,
        h1: "BBSes you can connect to right now",
        title: "BBSes you can connect to right now",
        description: "Live bulletin board systems you can telnet or ssh into: message boards, door games and ANSI art, checked every few minutes.",
        intro: "Bulletin board systems, still running: message boards, door games and ANSI art, reached over telnet or SSH instead of a phone line. SyncTERM shows them best.",
        guide: ("/guides/bbs", "Visiting a BBS today"),
        one: "BBS",
        many: "BBSes",
    },
    Category {
        kind: Kind::App,
        h1: "Terminal apps you can try right now",
        title: "Terminal apps you can try right now",
        description: "Live apps you can use in your terminal with one command over ssh, telnet or nc: chat, games and tools, checked every few minutes.",
        intro: "Programs you use in your terminal with one command: chat rooms, games, tools and shops, over ssh, telnet or nc. Nothing to install.",
        guide: (
            "/guides/ssh-apps",
            "SSH apps: what they are and how to try one",
        ),
        one: "app",
        many: "apps",
    },
    Category {
        kind: Kind::Pubnix,
        h1: "Pubnixes you can join",
        title: "Pubnixes you can join",
        description: "Live public-access Unix systems and tilde servers where you can get a shell account, checked every few minutes.",
        intro: "Shared Unix computers where you can have a shell account: a home directory, a small web page, and people to talk to. Most ask you to sign up first.",
        guide: ("/guides/pubnix", "What is a pubnix?"),
        one: "pubnix",
        many: "pubnixes",
    },
];

pub fn for_kind(kind: Kind) -> Option<&'static Category> {
    CATEGORIES.iter().find(|c| c.kind == kind)
}

/// "46 live MUDs · 44 up right now", or with the people online when the headline rule
/// (D27) allows it for this kind.
fn count_line(c: &Category, rows: &[ListingRow]) -> Markup {
    let mine: Vec<ListingRow> = rows.iter().filter(|r| r.kind == c.kind).cloned().collect();
    let t = listing::totals(&mine);
    let noun = |n: usize| if n == 1 { c.one } else { c.many };
    html! {
        p.cat-count {
            (thousands(t.live_count as i64)) " live " (noun(t.live_count))
            " · " (thousands(t.up_count as i64)) " up right now"
            @if let Headline::Online { total, .. } = listing::headline(&t) {
                " · " (thousands(total)) "+ people online"
            }
        }
    }
}

/// The heading block of one category page; `hidden` unless it's the active kind.
pub fn heading(c: &Category, rows: &[ListingRow], active: bool) -> Markup {
    let path = category_path(c.kind).unwrap_or("/");
    html! {
        div.cat data-kind=(c.kind.as_str()) data-path=(path)
            data-title={ (c.title) " · tty.directory" }
            data-search=(crate::web::pages::directory::search_placeholder(rows, Some(c)))
            hidden[!active] {
            h1.cat-h1 { (c.h1) }
            // Phones show only the guide link (CSS), so 4 rows still fit above the fold.
            p.cat-intro {
                span.cat-about { (c.intro) " " } "New to them? " a href=(c.guide.0) { (c.guide.1) } "."
            }
            (count_line(c, rows))
        }
    }
}
