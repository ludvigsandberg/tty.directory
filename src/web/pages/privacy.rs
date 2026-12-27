//! `/privacy` (SPEC §15): what is stored, why, for how long, and how to delete it. Short and
//! plain. The retention numbers here must match the code (§4 retention, `db::probe::retention`)
//! and the backup windows (README: Litestream 7 days, nightly snapshots 14 days, off-site
//! copies at most 30 days).

use maud::{Markup, html};

use super::about::contact;
use super::layout::{Head, Site, page};
use crate::config::Config;
use crate::web::findability::LICENSE_URL;

/// Longest any backup copy is kept (README backup section, D36).
pub const BACKUP_MAX_DAYS: u32 = 30;

pub fn privacy(site: Site<'_>, config: &Config) -> Markup {
    page(
        site,
        Head {
            title: "Privacy · tty.directory",
            description: "What tty.directory stores, why, for how long, and how to delete it.",
            path: Some("/privacy"),
            og_type: "website",
            json_ld: None,
        },
        html! {
            main.plain {
                h1 { "Privacy" }
                p {
                    "tty.directory is run from Sweden and stores as little as it can. No ads, no "
                    "cookies for visitors, no third-party scripts, fonts or images, so nobody else learns that you visited."
                }

                h2 { "If you just browse" }
                p {
                    "Nothing is stored about you. Your IP address is never written down: rate limits "
                    "use a keyed hash of it that changes every day and lives only in memory. There are "
                    "no access logs with addresses. The same goes for "
                    code { "ssh tty.directory" } " and " code { "telnet tty.directory" }
                    ": any user name, password or key you send is ignored and never logged."
                }

                h2 { "What we count" }
                p {
                    "Totals only, to see whether the directory is useful. None of it can be traced back to you."
                }
                ul {
                    li {
                        "Page views, with our own copy of "
                        a href="https://www.goatcounter.com" rel="noopener" { "GoatCounter" }
                        ", running on our server: when your browser opens a public page, our server (not "
                        "a script in the page) passes the page's path, the other site you came from (if "
                        "any, without its query), your browser's user agent and your IP address to it. "
                        "GoatCounter keeps only totals per hour and per day: pages, referring sites, "
                        "browsers and operating systems, and countries (looked up from the IP). It never "
                        "writes your IP address, user agent or individual page views to disk. To count "
                        "unique visitors it keeps a short-lived session identifier in memory only, for up "
                        "to 8 hours, never written to disk. No cookies. The data never leaves our server; "
                        "the totals are public at "
                        a href="https://stats.tty.directory" { "stats.tty.directory" } "."
                    }
                    li {
                        "Sessions to " code { "ssh tty.directory" } " and " code { "telnet tty.directory" }
                        ": how many per day, and how many different clients, counted through a hash of the "
                        "IP address with a random salt that is deleted, with the day's hashes, as soon as "
                        "the day is over. The address itself is never stored."
                    }
                    li {
                        "Connect commands copied on the site: how many times per listing per day. Nothing "
                        "about who copied."
                    }
                }
                p {
                    "\"Private connect\" is remembered in your own browser (local storage), only "
                    "if you turn it on."
                }

                h2 { "If you log in with GitHub" }
                ul {
                    li { "Your GitHub id, login and account creation date (to tell accounts apart and keep out brand-new spam accounts). Not your email, name or avatar; we ask GitHub for no permissions and don't keep its access token." }
                    li { "Your likes, the listings you submit, and your ownership claims." }
                    li { "A login session: a random token in a cookie; we keep only its hash. Sessions last 30 days, or until you log out." }
                }
                p {
                    "Cookies: " code { "ttyd_session" } " (your login) and " code { "ttyd_oauth" }
                    " (10 minutes, during login only). Both are strictly necessary, so there's no cookie banner."
                }

                h2 { "What listings contain" }
                p {
                    "Listing text you write is published under "
                    a href=(LICENSE_URL) rel="license" { "CC BY 4.0" }
                    ". Listings show who submitted them and who verified ownership, by GitHub login; "
                    "the downloadable data contains no logins. Status checks and player counts come "
                    "from the servers themselves; see " a href="/about/crawler" { "the crawler" } "."
                }

                h2 { "How long things are kept" }
                ul {
                    li { "Your account, likes, submissions and claims: until you delete your account." }
                    li { "Login sessions: 30 days." }
                    // The numbers come from db::probe::retention (RAW_DAYS), never retyped.
                    li {
                        "Individual checks and player counts: " (crate::db::probe::RAW_DAYS) " days. "
                        "Daily uptime and daily player figures (samples, total, lowest, highest): "
                        "kept as long as the listing exists, deleted with it."
                    }
                    li {
                        "A listing's greetings (its first screen, captured at most once a day, as text; every distinct "
                        "one, up to " (crate::db::greeting::MAX_VERSIONS) ", with when it was first and last seen): as long "
                        "as the listing exists. A greeting can show names, such as who is online; owners can turn capture "
                        "off, which deletes them all, and we hide a greeting on request ("
                        a href="/about/crawler" { "the crawler" } ")."
                    }
                    li {
                        "What a listing's server publishes or shows to anyone who connects (its MSSP values and boot "
                        "times, SSH version and host key fingerprint, telnet options): every distinct value, as long as "
                        "the listing exists. No personal data; see " a href="/about/crawler" { "the crawler" } "."
                    }
                    li {
                        "Edits to a listing's name, host, port, kind and description, with the GitHub login of who made "
                        "them: as long as the listing exists, seen only by admins. If you delete your account, the "
                        "entries stay without your login."
                    }
                    li { "Admin and ownership records: 1 year. They name the login involved, so they stay readable." }
                    li {
                        "The counts above (page view, session and copy totals): kept indefinitely. They are "
                        "totals, with nothing about any one visitor in them."
                    }
                    li { "Backups: at most " (BACKUP_MAX_DAYS) " days." }
                }

                h2 { "Deleting your account" }
                p {
                    "On " a href="/me" { "your account page" } ", Delete account removes your account, "
                    "likes, claims and sessions at once. Listings you submitted stay, without your name; "
                    "listings you own lose their verified owner. Copies in backups disappear as the "
                    "backups age out, within " (BACKUP_MAX_DAYS) " days."
                }

                h2 { "Why we may store this" }
                p {
                    "Running the directory you asked to use (your account, likes and listings), and our "
                    "legitimate interest in keeping it free of abuse (rate limits, the account-age rule, "
                    "the admin records) and in knowing, in totals, how much it is used (the counts above). You can ask what we have about you, or have it corrected or "
                    "deleted: contact " (contact(config)) ". You can also complain to the Swedish "
                    "data protection authority (IMY)."
                }
            }
        },
    )
}
