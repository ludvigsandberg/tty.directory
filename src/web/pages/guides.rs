//! `/guides` (M9.7): four short newcomer guides, approved by you on 2026-12-06. Plain and
//! practical; our own text, licensed CC BY 4.0. Each ends with "Try one now": live apps
//! of its kind whose status is up right now, Start here picks first (honest by
//! construction: nothing down, dormant or unchecked is ever suggested).

use maud::{Markup, html};

use super::layout::{Head, Site, page};
use crate::domain::listing::{self, ListingRow, Sort, category_path};
use crate::domain::{Kind, Protocol, State, Status, connect};
use crate::web::findability::{LICENSE_URL, json_ld};
use crate::web::pages::directory::copyable;

/// When the guide texts last changed (JSON-LD `dateModified`).
pub const UPDATED: &str = "2026-12-06";

pub struct Guide {
    pub slug: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    kind: Kind,
    /// Only apps over this protocol in "Try one now" (the SSH apps guide).
    protocol: Option<Protocol>,
    body: fn() -> Markup,
}

pub const GUIDES: &[Guide] = &[
    Guide {
        slug: "first-mud",
        title: "Your first MUD",
        summary: "text worlds you share with other players.",
        kind: Kind::Mud,
        protocol: None,
        body: first_mud,
    },
    Guide {
        slug: "pubnix",
        title: "What is a pubnix?",
        summary: "a shared Unix computer where you can have an account.",
        kind: Kind::Pubnix,
        protocol: None,
        body: pubnix,
    },
    Guide {
        slug: "bbs",
        title: "Visiting a BBS today",
        summary: "bulletin boards, still running, now over the internet.",
        kind: Kind::Bbs,
        protocol: None,
        body: bbs,
    },
    Guide {
        slug: "ssh-apps",
        title: "SSH apps: what they are and how to try one",
        summary: "programs you use in your terminal with one command.",
        kind: Kind::App,
        protocol: Some(Protocol::Ssh),
        body: ssh_apps,
    },
];

pub fn by_slug(slug: &str) -> Option<&'static Guide> {
    GUIDES.iter().find(|g| g.slug == slug)
}

/// Up to `n` live apps of the guide's kind (and protocol) that are up right now: Start
/// here picks first (by rank), then the directory's default order.
pub fn try_now<'a>(g: &Guide, rows: &'a [ListingRow], n: usize) -> Vec<&'a ListingRow> {
    let ok = |r: &ListingRow| {
        r.kind == g.kind
            && r.state == State::Live
            && r.status == Status::Up
            && g.protocol.is_none_or(|p| r.protocol == p)
    };
    let mut out: Vec<&ListingRow> = listing::start_here(rows)
        .into_iter()
        .filter(|r| ok(r))
        .collect();
    for i in listing::order(rows, Sort::Popular) {
        let r = &rows[i];
        if out.len() >= n {
            break;
        }
        if ok(r) && !out.iter().any(|o| o.slug == r.slug) {
            out.push(r);
        }
    }
    out.truncate(n);
    out
}

fn try_now_section(g: &Guide, rows: &[ListingRow]) -> Markup {
    let apps = try_now(g, rows, 4);
    let all = category_path(g.kind).unwrap_or("/");
    let label = match g.kind {
        Kind::Mud => "All MUDs",
        Kind::Bbs => "All BBSes",
        Kind::Pubnix => "All pubnixes",
        _ => "All apps",
    };
    html! {
        section.trynow {
            h2 { "Try one now" }
            @if apps.is_empty() {
                p { "None of them is up at this moment. " a href=(all) { (label) } " shows the rest." }
            } @else {
                ul.mylist {
                    @for r in apps {
                        @let c = connect::command(r.protocol, &r.host, r.port, r.ssh_user.as_deref(), r.uses_key_identity);
                        li {
                            a href={ "/a/" (r.slug) } { (r.name) } " "
                            (copyable(&c.display, &c.copy, c.private.as_deref()))
                        }
                    }
                }
                p.help { "Up when this page was made; each listing shows when it was last checked." }
            }
            p { a href=(all) { (label) " →" } }
        }
    }
}

fn first_mud() -> Markup {
    html! {
        p {
            "A MUD is a game world made of text. You read descriptions of rooms, type commands to "
            "move and act, and share the world with everyone else who's connected. Many have been "
            "running for decades."
        }
        h2 { "Connect" }
        p {
            "For a quick look, copy the listing's command, for example " code { "telnet aardmud.org" }
            ", into a terminal. Windows 10 and 11: turn on Telnet Client first ("
            a href="/about/connect" { "how" } "). macOS: install it with " code { "brew install telnet" }
            " (with Homebrew)."
        }
        p {
            "To keep playing, use a MUD client: it keeps scrollback, lets you type while text "
            "arrives, and handles colour properly. " strong { "Mudlet" } " (Windows, macOS, Linux) is "
            "the usual first choice; " strong { "TinTin++" } " runs in a terminal. Listings marked "
            strong { "TLS" } " need a client that supports it; in Mudlet, tick \"Secure\" when you add the server."
        }
        h2 { "Your first five minutes" }
        ol {
            li {
                strong { "Create a character." } " Pick a name that fits the world. Choose a password "
                "you use nowhere else: telnet isn't encrypted."
            }
            li { strong { "Read the welcome text." } " Many MUDs start you in a tutorial area; follow it, it's short." }
            li {
                strong { "Learn the basics." } " " code { "look" } " shows where you are, " code { "help" }
                " shows the help index, " code { "who" } " lists who's online, and " code { "score" }
                " shows your character. Directions are usually " code { "north" } ", " code { "south" }
                ", " code { "east" } " and " code { "west" } ", often shortened to " code { "n" } ", "
                code { "s" } ", " code { "e" } " and " code { "w" } "."
            }
            li {
                strong { "Find the newbie channel." } " Most MUDs have one, often reached with "
                code { "newbie <message>" } " or listed in " code { "help channels" }
                ". Asking there is normal and welcome."
            }
        }
        h2 { "Good to know" }
        ul {
            li { "Commands differ between MUDs. When something doesn't work, " code { "help <word>" } " usually explains it." }
            li {
                "Read the rules (" code { "help rules" } "). Running more than one character at once, or "
                "playing through scripts, is often not allowed."
            }
            li { "Players run many MUDs as volunteers. Patience goes a long way." }
        }
    }
}

fn pubnix() -> Markup {
    html! {
        p {
            "A pubnix (public-access Unix system) is a shared computer where members get a shell "
            "account. You can log in, write and run programs, keep a small web page in your home "
            "directory, and talk with the other members. Tilde servers are pubnixes named after the "
            code { "~" } " in " code { "~username" } " web addresses."
        }
        h2 { "Joining" }
        p {
            "Most pubnixes have a sign-up page on their website; some take sign-ups over SSH (SDF: "
            code { "ssh new@sdf.org" } "). It's usually free; some ask for a small donation for "
            "extras. Approval is often done by a person, so it can take a day or two."
        }
        p {
            "Many ask for an SSH key. Make one with " code { "ssh-keygen -t ed25519" }
            ": press Enter to accept the default file, and choose a passphrase. Send the contents "
            "of the " code { ".pub" } " file (the public half), never the other file."
        }
        p {
            "Once you're approved: " code { "ssh yourname@server" } ". Windows 10 and 11, macOS and "
            "Linux all have " code { "ssh" } " built in."
        }
        h2 { "Your first five minutes" }
        ol {
            li { strong { "Read the welcome message" } " and the rules or code of conduct. Every pubnix has its own." }
            li {
                strong { "See who's around." } " " code { "who" } " lists who's logged in. Many servers "
                "have a chat command or IRC; the welcome text says which."
            }
            li {
                strong { "Make a web page." } " Put an " code { "index.html" } " in " code { "~/public_html" }
                " (the exact folder name varies; the welcome text says). It appears at the server's "
                "address under " code { "~yourname" } "."
            }
            li {
                strong { "Ask for help." } " " code { "man <command>" } " explains any command, and the "
                "other members usually help happily."
            }
        }
        h2 { "Good to know" }
        ul {
            li { "It's a shared machine. Keep programs light, and never run crypto miners or anything that attacks other systems." }
            li { "Accounts can be removed for breaking the rules, and you usually can't undo that." }
        }
    }
}

fn bbs() -> Markup {
    html! {
        p {
            "A BBS (bulletin board system) is a system you connect to in order to read and post "
            "messages, play door games and swap files. In the 1980s and 90s that meant a modem and "
            "a phone line. Today hundreds still run, reachable over telnet or SSH, many with the "
            "same software and art as back then."
        }
        h2 { "Connect" }
        p {
            "For a quick look, copy the listing's command, for example " code { "telnet vert.synchro.net" }
            ", into a terminal."
        }
        p {
            "Better: use " strong { "SyncTERM" } " (free, for Windows, macOS and Linux). BBSes draw "
            "screens in ANSI art for an 80×25 terminal with the old IBM PC character set (CP437). "
            "In an ordinary modern terminal, borders and pictures can come out as garbled "
            "characters; SyncTERM shows them as intended."
        }
        h2 { "Your first five minutes" }
        ol {
            li {
                strong { "Sign up as a new user." } " You'll be asked for a handle (a nickname) and a "
                "password. Use a password you use nowhere else: telnet isn't encrypted, and anyone "
                "running a board can see what you send. Give only the details you're comfortable "
                "sharing; a handle is normal."
            }
            li {
                strong { "Find your way around." } " Menus are usually single keys: press the letter "
                "shown next to an option. " code { "?" } " or " code { "H" } " often shows help, and "
                code { "G" } " (goodbye) logs you off."
            }
            li {
                strong { "Read the message bases." } " Many are shared between boards through networks "
                "such as FidoNet or DoveNet, so a post can reach people on many BBSes."
            }
            li {
                strong { "Play a door game." } " Classic ones like " em { "Legend of the Red Dragon" }
                " or " em { "TradeWars 2002" } " still run, often with daily turns."
            }
        }
        h2 { "Good to know" }
        ul {
            li {
                "Log off properly with the goodbye option rather than just closing the window. Some "
                "boards limit how many people can be online at once."
            }
            li { "The sysop (the board's operator) usually runs it as a hobby. A message saying hello is often appreciated." }
        }
    }
}

fn ssh_apps() -> Markup {
    html! {
        p {
            "An SSH app is a program that runs on someone else's server and appears in your "
            "terminal. You type one command and you're in: a chat room, a game, a shop, a drawing "
            "board. Nothing to install, and nothing left behind when you leave."
        }
        h2 { "Try one" }
        ol {
            li {
                strong { "Copy the command" } " from a listing, for example " code { "ssh chat.shazow.net" }
                ", into a terminal. Windows 10 and 11, macOS and Linux all have " code { "ssh" } " built in."
            }
            li {
                strong { "The first time" } " you connect to a server, " code { "ssh" } " asks whether you "
                "trust its key (\"The authenticity of host … can't be established\"). Type "
                code { "yes" } ". It only asks once per server."
            }
            li {
                strong { "Inside, follow the app's instructions." } " Most show their keys at the bottom "
                "or answer " code { "?" } ". To leave, use the app's own quit key. If nothing works, "
                "press Enter, then type " code { "~." } " (tilde, then a period) to disconnect."
            }
        }
        h2 { "Usernames and passwords" }
        p {
            "Some apps need a particular username, which is part of the command ("
            code { "ssh nethack@nethack.alt.org" } "). If an app asks for a password, the listing "
            "says so; a few use a published guest password, which is in the listing's notes. If it "
            "asks for a password and the listing doesn't give one, it isn't open to the public."
        }
        h2 { "Your keys and privacy" }
        p {
            "By default, " code { "ssh" } " offers your public keys to every server you connect to, "
            "and a server can sometimes use them to work out who you are (for example, by matching "
            "them against public GitHub keys). If that bothers you, turn on " strong { "Private connect" }
            " above the list: SSH commands then include options that offer no keys and forward "
            "nothing. " a href="/about/private-connect" { "More about Private connect" } "."
        }
        p {
            "Apps marked \"uses your SSH key\" rely on your key to recognise you; for those, the "
            "normal command is the one that works."
        }
        h2 { "Apps over nc" }
        p {
            "Some apps speak plain text over TCP instead of SSH. Their command is "
            code { "nc host port" } ". macOS and Linux have " code { "nc" } "; on Windows, use Nmap's "
            code { "ncat" } ", or " code { "telnet host port" } "."
        }
    }
}

fn article_ld(base: &str, g: &Guide) -> String {
    json_ld(&serde_json::json!({
        "@context": "https://schema.org",
        "@type": "Article",
        "headline": g.title,
        "url": format!("{base}/guides/{}", g.slug),
        "dateModified": UPDATED,
        "license": LICENSE_URL,
        "author": { "@type": "Organization", "name": "tty.directory", "url": format!("{base}/") },
        "isPartOf": { "@type": "WebSite", "name": "tty.directory", "url": format!("{base}/") },
    }))
}

fn licence_note() -> Markup {
    html! {
        p.quiet {
            "This guide is licensed under " a href=(LICENSE_URL) rel="license" { "CC BY 4.0" } ". "
            a href="/guides" { "All guides" }
        }
    }
}

pub fn guide_page(site: Site<'_>, g: &Guide, rows: &[ListingRow]) -> Markup {
    let path = format!("/guides/{}", g.slug);
    let title = format!("{} · tty.directory", g.title);
    let description = format!("{}: {}", g.title, g.summary);
    let ld = article_ld(site.base_url, g);
    page(
        site,
        Head {
            title: &title,
            description: &description,
            path: Some(&path),
            og_type: "article",
            json_ld: Some(&ld),
        },
        html! {
            main.plain.guide {
                p.crumb { a href="/guides" { "← Guides" } }
                h1 { (g.title) }
                ((g.body)())
                (try_now_section(g, rows))
                (licence_note())
            }
        },
    )
}

pub fn index_page(site: Site<'_>) -> Markup {
    page(
        site,
        Head {
            title: "Guides · tty.directory",
            description: "Short, practical introductions to MUDs, pubnixes, BBSes and SSH apps for people new to them.",
            path: Some("/guides"),
            og_type: "website",
            json_ld: None,
        },
        html! {
            main.plain {
                h1 { "Guides" }
                p {
                    "Short, practical introductions for people new to terminal apps. Each one says "
                    "what the thing is, how to connect from your computer, and what to do in your "
                    "first few minutes."
                }
                ul.mylist {
                    @for g in GUIDES {
                        li { a href={ "/guides/" (g.slug) } { (g.title) } ": " (g.summary) }
                    }
                }
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::listing::tests::row;

    fn mud(slug: &str, state: State, status: Status) -> ListingRow {
        let mut r = row(slug);
        r.state = state;
        r.status = status;
        r
    }

    #[test]
    fn try_now_is_live_and_up_only() {
        let mut rows = vec![
            mud("up", State::Live, Status::Up),
            mud("degraded", State::Live, Status::Degraded),
            mud("down", State::Live, Status::Down),
            mud("unchecked", State::Live, Status::Unknown),
            mud("dormant", State::Dormant, Status::Up),
            mud("pick", State::Live, Status::Up),
            mud("down-pick", State::Live, Status::Down),
        ];
        rows[5].featured_rank = Some(1);
        rows[6].featured_rank = Some(2);
        let mut bbs = row("a-bbs");
        bbs.kind = Kind::Bbs;
        rows.push(bbs);
        let g = by_slug("first-mud").unwrap();
        let got: Vec<&str> = try_now(g, &rows, 4)
            .iter()
            .map(|r| r.slug.as_str())
            .collect();
        // Start here picks first (only the up one), then the rest; never down, degraded,
        // unchecked, dormant or another kind.
        assert_eq!(got, ["pick", "up"]);
    }

    #[test]
    fn the_ssh_guide_suggests_ssh_apps_only_and_caps_at_n() {
        let mut rows = Vec::new();
        for (i, p) in [
            Protocol::Telnet,
            Protocol::Ssh,
            Protocol::Tcp,
            Protocol::Ssh,
            Protocol::Ssh,
        ]
        .into_iter()
        .enumerate()
        {
            let mut r = row(&format!("app{i}"));
            r.kind = Kind::App;
            r.protocol = p;
            rows.push(r);
        }
        let g = by_slug("ssh-apps").unwrap();
        let got = try_now(g, &rows, 2);
        assert_eq!(got.len(), 2);
        assert!(got.iter().all(|r| r.protocol == Protocol::Ssh));
    }

    #[test]
    fn nothing_up_links_to_the_category() {
        let rows = vec![mud("down", State::Live, Status::Down)];
        let html = try_now_section(by_slug("first-mud").unwrap(), &rows).into_string();
        assert!(
            html.contains("None of them is up at this moment."),
            "{html}"
        );
        assert!(html.contains("href=\"/muds\""), "{html}");
        assert!(!html.contains("down.example"), "{html}");
    }
}
