//! Page shell. No inline scripts or styles (CSP): everything comes from /static.

use maud::{DOCTYPE, Markup, html};

use crate::db::users::SessionUser;
use crate::web::assets::Assets;

/// What every page needs to know: assets, the public base URL (for canonical URLs and Open
/// Graph, which must be absolute), and who is looking (for the header; D33).
#[derive(Clone, Copy)]
pub struct Site<'a> {
    pub assets: &'a Assets,
    pub base_url: &'a str,
    pub viewer: Option<&'a SessionUser>,
}

/// The hidden CSRF field for a POST form (§14.2).
pub fn csrf_field(user: &SessionUser) -> Markup {
    html! { input type="hidden" name="_csrf" value=(user.csrf); }
}

impl Site<'_> {
    pub fn abs(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }
}

pub struct Head<'a> {
    pub title: &'a str,
    pub description: &'a str,
    /// Canonical path ("/a/aardwolf"); `None` for pages that shouldn't be indexed (404).
    pub path: Option<&'a str>,
    /// `og:type`: "website" for most pages.
    pub og_type: &'a str,
    /// A JSON-LD data block, already escaped by `findability::json_ld` (D35).
    pub json_ld: Option<&'a str>,
}

/// `/login`, coming back to `path` afterwards.
pub fn login_href(path: Option<&str>) -> String {
    match path {
        Some(p) if p != "/" => format!(
            "/login?return_to={}",
            url::form_urlencoded::byte_serialize(p.as_bytes()).collect::<String>()
        ),
        _ => "/login".to_string(),
    }
}

pub fn page(site: Site<'_>, head: Head<'_>, body: Markup) -> Markup {
    let assets = site.assets;
    // One static, site-wide share image (D29).
    let og_image = site.abs(&assets.url("og.png"));
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="color-scheme" content="light dark";
                title { (head.title) }
                meta name="description" content=(head.description);
                @if let Some(p) = head.path {
                    link rel="canonical" href=(site.abs(p));
                    meta property="og:url" content=(site.abs(p));
                } @else {
                    meta name="robots" content="noindex";
                }
                meta property="og:site_name" content="tty.directory";
                meta property="og:type" content=(head.og_type);
                meta property="og:title" content=(head.title);
                meta property="og:description" content=(head.description);
                meta property="og:image" content=(og_image);
                meta property="og:image:width" content="1200";
                meta property="og:image:height" content="630";
                meta property="og:image:alt" content="tty.directory: every live app you can ssh or telnet into. MUD, BBS, apps, pubnix. ssh tty.directory";
                meta name="twitter:card" content="summary_large_image";
                meta name="twitter:title" content=(head.title);
                meta name="twitter:description" content=(head.description);
                meta name="twitter:image" content=(og_image);
                link rel="alternate" type="application/atom+xml" title="tty.directory: new listings" href="/feed.atom";
                link rel="preload" href=(assets.url("fonts/IBMPlexSans.woff2")) as="font" type="font/woff2" crossorigin;
                link rel="preload" href=(assets.url("fonts/GeistMono.woff2")) as="font" type="font/woff2" crossorigin;
                link rel="stylesheet" href=(assets.url("app.css"));
                link rel="icon" href=(assets.url("favicon.svg")) type="image/svg+xml";
                script src=(assets.url("app.js")) defer {}
                // D35: the one exception to "no inline scripts": a JSON-LD data block,
                // escaped by `findability::json_ld` (no `<`, `>` or `&` can appear in it).
                @if let Some(ld) = head.json_ld {
                    script type="application/ld+json" { (maud::PreEscaped(ld)) }
                }
            }
            body {
                div.page {
                    header.top {
                        a.wordmark href="/" { "tty.directory" }
                        // D47: the terminal way in, as a copyable chip (telnet is explained
                        // on /about/connect).
                        span.chip {
                            span.prompt aria-hidden="true" { "$" }
                            (crate::web::pages::directory::copyable("ssh tty.directory", "ssh tty.directory", None))
                        }
                        nav.nav aria-label="Main" {
                            a href="/random" { "Random" }
                            a href="/submit" { "Submit" }
                            @match site.viewer {
                                // No avatars (D33): the login as text.
                                Some(u) => {
                                    a.me href="/me" title={ "@" (u.login) } { "@" (u.login) }
                                    // On phones Log out lives on /me (no room in the header).
                                    form.inline.out method="post" action="/logout" {
                                        (csrf_field(u))
                                        button.linkbtn type="submit" { "Log out" }
                                    }
                                }
                                None => {
                                    a href=(login_href(head.path)) { "Log in" }
                                }
                            }
                        }
                    }
                    (body)
                    footer.foot {
                        nav aria-label="Site" {
                            a href="/about" { "About" }
                            // ssh and telnet, explained (D47: the header has the ssh chip only).
                            a href="/about/connect" { "Connect" }
                            a href="/about/crawler" { "Crawler" }
                            a href="/privacy" { "Privacy" }
                            a href="/feed.atom" { "Feed" }
                            a href="/listings.json" { "Data" }
                            code { "ssh tty.directory" }
                        }
                        p.lic {
                            "Listing data: "
                            a href=(crate::web::findability::LICENSE_URL) rel="license" { "CC BY 4.0" }
                        }
                        // Revealed by app.js: shortcuts need JS.
                        span.keyhint hidden { "Press " kbd { "?" } " for shortcuts" }
                    }
                }
            }
        }
    }
}

pub fn not_found(site: Site<'_>) -> Markup {
    page(
        site,
        Head {
            title: "Not found · tty.directory",
            description: "Page not found.",
            path: None,
            og_type: "website",
            json_ld: None,
        },
        html! {
            main.plain {
                h1 { "Not found" }
                p { "There's nothing at this address. " a href="/" { "Back to the directory" } "." }
            }
        },
    )
}
