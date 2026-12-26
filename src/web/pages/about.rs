//! `/about/*` pages: short and plain (SPEC §12.1).

use maud::{Markup, html};

use crate::config::Config;
use crate::domain::connect::PRIVATE_OPTS;
use crate::probe::liveness::SSH_IDENT;
use crate::web::pages::layout::{Head, Site, page};

fn plain_page(site: Site<'_>, title: &str, description: &str, path: &str, body: Markup) -> Markup {
    plain_page_ld(site, title, description, path, None, body)
}

fn plain_page_ld(
    site: Site<'_>,
    title: &str,
    description: &str,
    path: &str,
    json_ld: Option<&str>,
    body: Markup,
) -> Markup {
    page(
        site,
        Head {
            title: &format!("{title} · tty.directory"),
            description,
            path: Some(path),
            og_type: "website",
            json_ld,
        },
        html! { main.plain { (body) } },
    )
}

/// `/about`: what this is, what's included, how it stays true.
pub fn about(site: Site<'_>, config: &Config, live_count: usize) -> Markup {
    let ld = crate::web::findability::dataset_ld(site.base_url, live_count);
    plain_page_ld(
        site,
        "About",
        "What tty.directory is, what it lists, and how listings stay live.",
        "/about",
        Some(&ld),
        html! {
            h1 { "About tty.directory" }
            p {
                "Every live app you can ssh or telnet into: MUDs, BBSes, apps and "
                "public-access Unix systems you can reach with a stock " code { "ssh" } ", "
                code { "telnet" } " or " code { "nc" } " client, right now."
            }
            h2 { "What gets listed" }
            ul {
                li {
                    "Reachable with plain " code { "ssh" } ", " code { "telnet" } " (telnet over TLS counts) or "
                    code { "nc" } " (raw TCP). Nothing that needs a web browser or " code { "curl" } "."
                }
                li {
                    "Something live to experience in your terminal: interactive, or streaming "
                    "(like " code { "telnet towel.blinkenlights.nl" } ")."
                }
                li {
                    "On your own or with others. Each listing says whether it's multi-user, and "
                    "Filters has a \"Multi-user only\" switch."
                }
                li {
                    "Not included: endpoints that only print static text and disconnect, clients "
                    "for other protocols, private servers."
                }
            }
            h2 { "How it stays true" }
            p {
                "Every listing is checked every " (minutes(config.probe_interval_secs))
                ". Apps that stop answering sink to the bottom and, after 14 days, are hidden as dormant until they "
                "come back. Player counts come from MSSP; see " a href="/about/crawler" { "the crawler" } "."
            }
            p { "Up means the server answered; MUDs that report MSSP also confirm their identity." }
            h2 { "Elsewhere" }
            ul {
                li { a href="/about/connect" { "How to connect" } }
                li { a href="/guides" { "Guides for newcomers" } ": MUDs, BBSes, pubnixes and SSH apps" }
                li { a href="/stats" { "Stats" } }
                li { a href="/about/private-connect" { "Private connect" } }
                li { a href="/feed.atom" { "New listings feed (Atom)" } }
                li { "In your terminal: " code { "ssh tty.directory" } }
            }
            h2 #data { "Using the data" }
            p {
                "The listing data is licensed under "
                a href=(crate::web::findability::LICENSE_URL) rel="license" { "CC BY 4.0" }
                ": use it for anything, including in AI tools, with credit to tty.directory and a link back. "
                "The whole directory is one file at " a href="/listings.json" { "/listings.json" }
                "; every listing says when it was last checked, so quote status with that time. "
                "AI tools can start at " a href="/llms.txt" { "/llms.txt" } "."
            }
            // 0.3.2: credit for the seed (CC BY for mu*index; permission from LociTerm).
            p {
                "Seed data from " a href="https://mu-index.com/" { "mu*index" }
                " (" a href=(crate::web::findability::LICENSE_URL) rel="license" { "CC BY 4.0" }
                ", attribution: " a href="https://github.com/SharpMUSH/MUIndex" { "MUIndex" } ") and "
                a href="https://lociterm.com/" { "LociTerm" } ", used with permission."
            }
            p {
                "Greetings (an app's first screen) are its operator's content, not ours: they "
                "aren't under CC BY and aren't in the downloadable data."
            }
            h2 #badges { "Status badges" }
            p {
                "Every listing has a small status badge for READMEs and websites, at "
                code { "/badge/<slug>.svg" } " (and as shields.io endpoint JSON at "
                code { "/badge/<slug>.json" } "). It shows whether the app is up, with the "
                "number of players when the server reports it, and links back to the listing. "
                "Each app page has copy-paste snippets."
            }
            p { "No ads, no tracking, no third-party scripts. Contact " (contact(config)) "." }
        },
    )
}

/// `/about/connect`: how to connect (SPEC §12.1).
pub fn connect(site: Site<'_>) -> Markup {
    plain_page(
        site,
        "How to connect",
        "Connecting to terminal apps with ssh, telnet or a MUD client.",
        "/about/connect",
        html! {
            h1 { "How to connect" }
            p { "Every listing shows a command. Copy it into a terminal and press Enter." }
            h2 { "SSH" }
            p {
                "Built in on macOS, Linux and Windows 10 and later: open Terminal (or PowerShell) and paste, e.g. "
                code { "ssh tty.directory" } ". For some apps, see " a href="/about/private-connect" { "Private connect" } "."
            }
            h2 { "Telnet" }
            p { "Not installed by default on modern macOS or Windows." }
            ul {
                li { strong { "macOS:" } " " code { "brew install telnet" } " (with Homebrew)." }
                li {
                    strong { "Windows:" } " " code { "dism /online /Enable-Feature /FeatureName:TelnetClient" }
                    " in an administrator prompt, or Control Panel → Programs → Turn Windows features on or off → Telnet Client."
                }
                li { strong { "Linux:" } " " code { "sudo apt install telnet" } " (or your distribution's package)." }
                li { strong { "Fallback:" } " " code { "nc host port" } " works for a quick look, without telnet negotiation." }
            }
            h2 { "nc (raw TCP)" }
            p {
                "Apps shown with " code { "nc host port" } " speak plain text over TCP. "
                code { "nc" } " comes with macOS and most Linux systems. It isn't on Windows by default: "
                "use Nmap's " code { "ncat" } " (same arguments), or " code { "telnet host port" } ", which works for plain-text apps too."
            }
            h2 { "MUD clients" }
            p {
                "Needed for apps marked " strong { "TLS" } ", and nicer for MUDs in general (scrollback, "
                "triggers, maps). Cross-platform options include "
                a href="https://www.mudlet.org/" rel="nofollow noopener" { "Mudlet" } " and "
                a href="https://tintin.mudhalla.net/" rel="nofollow noopener" { "TinTin++" } "."
            }
        },
    )
}

/// `/about/private-connect` (SPEC §11).
pub fn private_connect(site: Site<'_>) -> Markup {
    plain_page(
        site,
        "Private connect",
        "Why SSH servers can see your public keys, and how private connect avoids it.",
        "/about/private-connect",
        html! {
            h1 { "Private connect" }
            p {
                "When you connect with SSH, your client offers the server the public keys it has, one "
                "after another, to see if one is accepted. The server sees each key it is offered, even "
                "if you never log in with it."
            }
            p {
                "Public keys are often public in other places too, for example on GitHub at "
                code { "github.com/<login>.keys" } ". A server can match an offered key against them and "
                "learn who you are."
            }
            h2 { "What the toggle does" }
            p {
                "With " strong { "Private connect" } " on, SSH commands become "
                code { "ssh " (PRIVATE_OPTS) " …" } ": your client offers no keys and doesn't forward your "
                "SSH agent. The setting is stored only in your browser."
            }
            h2 { "When not to use it" }
            p {
                "Some apps use your SSH key as your identity (that's how they recognise you next time). "
                "For those, private connect leaves the command unchanged and says so."
            }
        },
    )
}

fn minutes(secs: u64) -> String {
    match secs {
        s if s % 3600 == 0 && s >= 3600 => {
            let h = s / 3600;
            if h == 1 {
                "hour".into()
            } else {
                format!("{h} hours")
            }
        }
        s if s % 60 == 0 => {
            let m = s / 60;
            if m == 1 {
                "minute".into()
            } else {
                format!("{m} minutes")
            }
        }
        s => format!("{s} seconds"),
    }
}

/// Canonical MSSP specification.
pub const MSSP_SPEC_URL: &str = "https://tintin.mudhalla.net/protocols/mssp/";

/// "Show live player counts": how a telnet app gets player counts on tty.directory.
/// Shared with the owner edit page (M8) for telnet apps without MSSP data.
pub fn mssp_hint() -> Markup {
    html! {
        p {
            "Player counts come only from " strong { "MSSP" } ", the Mud Server Status Protocol: "
            "a small, widely supported telnet extension (option 70) through which a server "
            "publishes facts such as its name, codebase and how many players are online."
        }
        p {
            "If your telnet app offers MSSP when a client connects (" code { "IAC WILL MSSP" } "), "
            "the crawler asks for it and your listing starts showing live player counts within "
            "about 30 minutes. Many MUD codebases support it out of the box or with a small patch. "
            "See the " a href=(MSSP_SPEC_URL) { "MSSP specification" } "."
        }
    }
}

pub(crate) fn contact(config: &Config) -> Markup {
    html! {
        @match &config.admin_contact {
            Some(c) => a href=(c.href()) { (c.text()) },
            None => "the site admin",
        }
    }
}

/// `/about/crawler`: what the probe checks, how often, from where, and how to opt out.
pub fn crawler(site: Site<'_>, config: &Config) -> Markup {
    let body = html! {
        main.plain {
            h1 { "The tty.directory crawler" }
            p {
                "tty.directory lists every live app you can ssh or telnet into. To show what is actually up, "
                "it connects to each listed app on a schedule. These connections are short, "
                "read-only and never log in."
            }

            h2 { "What it checks" }
            ul {
                li {
                    strong { "Liveness" } ", every " (minutes(config.probe_interval_secs)) " (± 10 %). "
                    "SSH: we read your server's greeting, send ours ("
                    code { (SSH_IDENT) } ") and disconnect. We never authenticate and never send keys. "
                    "Telnet: we connect and wait up to 3 seconds for any data, then disconnect."
                }
                li {
                    strong { "MSSP" } ", every " (minutes(config.meta_interval_secs)) " (± 10 %), telnet apps only. "
                    "If your server offers MSSP (telnet option 70), we ask for it and store the "
                    "player count, name, codebase, genre, website and uptime it publishes. "
                    "We also note which telnet options your server offers (GMCP, MCCP and so on); "
                    "we accept none of them but MSSP."
                }
                li {
                    strong { "SSH identity" } ", at most once a day, SSH apps. "
                    "We read your server's version line and run key exchange to see its host key, "
                    "then disconnect before authentication: no user name, password or key is sent. "
                    "If the host key changes, the listing says so for 30 days."
                }
                li {
                    strong { "Greeting" } ", at most once a day, telnet and raw TCP apps. "
                    "We keep the text your server sends in the first 4 seconds after we connect (on "
                    "the MSSP connection for telnet apps), so visitors can see what your app looks "
                    "like before they connect. We never type, never log in and never answer a "
                    "prompt: telnet gets only the usual option refusals, raw TCP apps get nothing at "
                    "all. Captures that fail, show nothing or run past the size limit are ignored."
                }
                li { "New listings get three liveness checks about two minutes apart before they appear." }
            }

            h2 { "How politely" }
            ul {
                li { "Never more than one connection to the same host and port at a time." }
                li { "No retries within an interval; a failed check just waits for the next one." }
                li { "Apps that have been down for 14 days are checked only every 6 hours." }
            }

            h2 { "From where" }
            p { "Probes come from the tty.directory server, whose address has the reverse DNS name " code { "probe.tty.directory" } "." }

            h2 { "What is stored" }
            p {
                "Each check's time, result and latency, and the player counts your server publishes "
                "(kept " (crate::db::probe::RAW_DAYS) " days, and summarised per day for as long "
                "as the listing exists), the other MSSP values (each distinct set, ignoring the "
                "player count and other values that change every time, and each boot time UPTIME "
                "reports), the SSH version line and host key fingerprint or the telnet options "
                "offered (each distinct value, with when it was first and last seen), and your app's greeting as text: "
                "80×25 characters and their colours, with every other control code removed. The "
                "latest greeting is shown on hover in the list, in the expanded row and on the app "
                "page. Every distinct greeting (up to " (crate::db::greeting::MAX_VERSIONS) ") is kept, "
                "with when it was first and last seen, for as long as the listing exists; changes in "
                "numbers alone, like a player count or a clock, don't make a new one. They aren't "
                "listed anywhere, but if the app goes down for good its page keeps showing the last "
                "one, with the date it was last seen. Greetings aren't part of the downloadable data. "
                "Nothing else from your server is stored."
            }

            h2 #mssp { "Show live player counts" }
            (mssp_hint())

            h2 { "Opting out" }
            p {
                "Owners can claim their listing (\"Claim this listing\" on its page) and then turn "
                "off MSSP probing or the greeting capture in its owner settings (turning capture "
                "off deletes every stored greeting; liveness checks "
                "stay, since they are what keeps the listing accurate), or delete the listing. "
                "If a greeting shows something it shouldn't, such as who is online, contact "
                (contact(config)) " and we'll hide it."
            }
        }
    };
    page(
        site,
        Head {
            title: "Crawler · tty.directory",
            description: "What the tty.directory probe checks, how often, from where, and how to opt out.",
            path: Some("/about/crawler"),
            og_type: "website",
            json_ld: None,
        },
        body,
    )
}

#[cfg(test)]
mod tests {
    use super::minutes;

    #[test]
    fn durations() {
        assert_eq!(minutes(300), "5 minutes");
        assert_eq!(minutes(60), "minute");
        assert_eq!(minutes(1800), "30 minutes");
        assert_eq!(minutes(3600), "hour");
        assert_eq!(minutes(7200), "2 hours");
        assert_eq!(minutes(90), "90 seconds");
    }
}
