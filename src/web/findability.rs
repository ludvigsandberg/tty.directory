//! Findability for search engines and AI tools (D35): `/sitemap.xml`, `/robots.txt`,
//! `/llms.txt`, `/listings.json`, and JSON-LD for app pages and the directory.
//!
//! Everything is built from the public listing rows (`db::listing`, which applies the state
//! and D20 ban rules), so nothing here can reveal a listing the list doesn't show. No user
//! logins are exported (M9 point 3): only whether a listing has a verified owner.
//!
//! [`json_ld`] is the only place raw text goes into HTML (D35's exception to "no inline
//! scripts"): a `<script type="application/ld+json">` data block, never executable.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::db::export::Extra;
use crate::domain::connect;
use crate::domain::listing::ListingRow;
use crate::domain::text::rfc3339;
use crate::web::pages::feed::xml_escape;

/// The listing data licence (D35).
pub const LICENSE_NAME: &str = "CC BY 4.0";
pub const LICENSE_URL: &str = "https://creativecommons.org/licenses/by/4.0/";
/// Credit for the 0.3.2 seed (mu*index's data is CC BY 4.0 and asks for this attribution;
/// LociTerm's creator gave permission). Shown on /about and in the export and llms.txt.
pub const SEED_CREDIT: &str = "Seed data from mu*index (https://mu-index.com/, CC BY 4.0, \
    attribution: MUIndex https://github.com/SharpMUSH/MUIndex) and LociTerm \
    (https://lociterm.com/), used with permission.";

/// The consent line on the submit and edit forms (D35).
pub const CONSENT: &str =
    "By submitting, you agree that the listing text is published under CC BY 4.0.";

/// Static pages in the sitemap.
const STATIC_PAGES: &[&str] = &[
    "/",
    "/about",
    "/about/connect",
    "/about/crawler",
    "/about/private-connect",
    "/privacy",
    // D40 / M9.7
    "/muds",
    "/bbs",
    "/apps",
    "/pubnix",
    "/stats",
    "/guides",
];

/// Paths crawlers have no reason to visit (private or per-user pages). Not per-bot: every
/// crawler, AI ones included, gets the same rules (D35).
const DISALLOW: &[&str] = &[
    "/admin",
    "/me",
    "/submit",
    "/submissions/",
    "/login",
    "/logout",
    "/auth/",
    "/a/*/edit",
    "/a/*/claim",
    "/a/*/owner",
    "/a/*/like",
    "/a/*/fragment",
];

/// Serializes `value` for a `<script type="application/ld+json">` block. HTML escaping
/// doesn't apply inside a script element, so `<`, `>` and `&` become JSON `\u` escapes:
/// no value can close the element (`</script>`) or open a comment (`<!--`).
pub fn json_ld(value: &Value) -> String {
    let s = serde_json::to_string(value).unwrap_or_else(|_| "{}".into());
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            // Line/paragraph separators are valid JSON but not valid in old JS parsers.
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c => out.push(c),
        }
    }
    out
}

fn connect_command(r: &ListingRow) -> String {
    connect::command(
        r.protocol,
        &r.host,
        r.port,
        r.ssh_user.as_deref(),
        r.uses_key_identity,
    )
    .copy
}

fn opt_time(t: Option<i64>) -> Value {
    t.map(|t| Value::String(rfc3339(t))).unwrap_or(Value::Null)
}

/// One listing as exported (`/listings.json`) and in JSON-LD properties. Every listing has
/// `status` and `last_checked_at` so answers can say "as of" (D35).
fn listing_json(r: &ListingRow, x: Option<&Extra>, base: &str) -> Value {
    json!({
        "slug": r.slug,
        "name": r.name,
        // D58: an English name for a non-English one.
        "name_en": r.name_en,
        "languages": r.languages,
        "url": format!("{base}/a/{}", r.slug),
        "kind": r.kind.as_str(),
        "protocol": r.protocol.as_str(),
        "host": r.host,
        "port": r.port,
        "ssh_user": r.ssh_user,
        "connect": connect_command(r),
        "access": r.access.as_str(),
        "multi_user": r.multi_user,
        "tagline": r.tagline,
        "description": x.and_then(|x| x.description.clone()),
        "homepage_url": x.and_then(|x| x.homepage_url.clone()),
        "source_url": x.and_then(|x| x.source_url.clone()),
        "terminal_notes": x.and_then(|x| x.terminal_notes.clone()),
        "tags": r.tags,
        "state": r.state.as_str(),
        "status": r.status.as_str(),
        "status_since": opt_time(r.status_since),
        "last_checked_at": opt_time(r.last_checked_at),
        "uptime_30d_percent": r.uptime30.map(|u| (u * 10.0).round() / 10.0),
        "players": r.players,
        "players_source": r.players.map(|_| "MSSP"),
        // D52: unchanged for 48 hours, may not be live.
        "players_static": r.players.map(|_| r.players_static),
        "verified_owner": x.is_some_and(|x| x.verified_owner),
        "added": opt_time(r.live_at.or(x.map(|x| x.created_at))),
        "updated": opt_time(x.map(|x| x.updated_at)),
    })
}

/// `/listings.json`: every public listing, under CC BY 4.0.
pub fn export(
    rows: &[ListingRow],
    extras: &HashMap<String, Extra>,
    base: &str,
    now: i64,
) -> String {
    let mut sorted: Vec<&ListingRow> = rows.iter().collect();
    sorted.sort_by(|a, b| a.slug.cmp(&b.slug));
    let listings: Vec<Value> = sorted
        .iter()
        .map(|r| listing_json(r, extras.get(&r.slug), base))
        .collect();
    let doc = json!({
        "generated_at": rfc3339(now),
        "source": format!("{base}/"),
        "license": { "name": LICENSE_NAME, "url": LICENSE_URL },
        "attribution": format!("tty.directory ({base}/)"),
        "credits": SEED_CREDIT,
        "notes": "Status comes from liveness checks every few minutes; quote it with last_checked_at. \
                  Player counts come only from MSSP and are present only when fresh (under 1 hour old).",
        "count": listings.len(),
        "listings": listings,
    });
    serde_json::to_string_pretty(&doc).unwrap_or_else(|_| "{}".into())
}

/// `/sitemap.xml`: the static pages and every public listing (live and dormant). `lastmod`
/// is the listing's `updated_at` (content or state changes), not its status, which changes
/// every few minutes.
pub fn sitemap(rows: &[ListingRow], extras: &HashMap<String, Extra>, base: &str) -> String {
    let e = xml_escape;
    let mut x = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );
    for (loc, lastmod) in sitemap_entries(rows, extras, base) {
        match lastmod {
            Some(t) => x.push_str(&format!(
                "  <url><loc>{}</loc><lastmod>{}</lastmod></url>\n",
                e(&loc),
                rfc3339(t)
            )),
            None => x.push_str(&format!("  <url><loc>{}</loc></url>\n", e(&loc))),
        }
    }
    x.push_str("</urlset>\n");
    x
}

/// Every URL in the sitemap with its `lastmod`, in sitemap order. IndexNow (D40) diffs
/// these between runs, so the two never disagree about what a page is or when it changed.
pub fn sitemap_entries(
    rows: &[ListingRow],
    extras: &HashMap<String, Extra>,
    base: &str,
) -> Vec<(String, Option<i64>)> {
    let mut out: Vec<(String, Option<i64>)> = STATIC_PAGES
        .iter()
        .map(|p| (format!("{base}{p}"), None))
        .collect();
    out.extend(
        crate::web::pages::guides::GUIDES
            .iter()
            .map(|g| (format!("{base}/guides/{}", g.slug), None)),
    );
    let mut sorted: Vec<&ListingRow> = rows.iter().collect();
    sorted.sort_by(|a, b| a.slug.cmp(&b.slug));
    out.extend(sorted.into_iter().map(|r| {
        (
            format!("{base}/a/{}", r.slug),
            extras.get(&r.slug).map(|x| x.updated_at),
        )
    }));
    out
}

/// `/robots.txt`: every crawler allowed (D35), private paths excluded, the sitemap listed.
pub fn robots(base: &str) -> String {
    let mut s = String::from(
        "# tty.directory welcomes crawlers, AI ones included. Listing data: CC BY 4.0.\n\
         # The whole directory in one file: /listings.json. A guide for AI tools: /llms.txt.\n\
         User-agent: *\nAllow: /\n",
    );
    for d in DISALLOW {
        s.push_str(&format!("Disallow: {d}\n"));
    }
    s.push_str(&format!("\nSitemap: {base}/sitemap.xml\n"));
    s
}

/// `/llms.txt` (llmstxt.org format): what the site is and where its data is.
pub fn llms(base: &str, live_count: usize, probe_interval_secs: u64) -> String {
    let minutes = (probe_interval_secs / 60).max(1);
    format!(
        "# tty.directory\n\
         \n\
         > Every live app you can ssh or telnet into: MUDs, BBSes, SSH apps and public-access Unix \
         systems (pubnixes), each with the exact command to connect and its current status. \
         {live_count} live listings right now.\n\
         \n\
         Every listing is checked every {minutes} minutes. Status changes; when you cite it, say when it \
         was checked (`last_checked_at` in the data). Player counts come only from servers that \
         publish them via MSSP and are omitted when older than an hour. Listings that have been \
         down for 14 days are marked dormant.\n\
         \n\
         The listing data is licensed under CC BY 4.0 ({LICENSE_URL}). Attribute \"tty.directory\" \
         with a link to {base}/. {SEED_CREDIT}\n\
         \n\
         ## Data\n\
         \n\
         - [All listings as JSON]({base}/listings.json): one file with every public listing: name, kind, protocol, host, port, connect command, access, status, last_checked_at, uptime and more\n\
         - [Sitemap]({base}/sitemap.xml): one page per listing at {base}/a/<slug>\n\
         - [New listings feed]({base}/feed.atom): Atom\n\
         - Status badges: {base}/badge/<slug>.svg (an SVG image: up, degraded, down, dormant, with players when reported) and {base}/badge/<slug>.json (shields.io endpoint format); both refresh every 5 minutes\n\
         \n\
         ## Pages\n\
         \n\
         - [The directory]({base}/): searchable list with filters\n\
         - [MUDs]({base}/muds), [BBSes]({base}/bbs), [Terminal apps]({base}/apps), [Pubnixes]({base}/pubnix): the directory by kind\n\
         - [Stats]({base}/stats): how many apps are live and up, and how many people are online\n\
         - [Guides]({base}/guides): short newcomer guides to MUDs, BBSes, pubnixes and SSH apps (CC BY 4.0)\n\
         - [How to connect]({base}/about/connect): ssh, telnet and MUD clients\n\
         - [About]({base}/about): what gets listed and how listings stay current\n\
         - [The crawler]({base}/about/crawler): what is checked, how often, how to opt out\n\
         \n\
         ## Optional\n\
         \n\
         - In a terminal: `ssh tty.directory` or `telnet tty.directory` shows the same directory\n\
         - [Privacy]({base}/privacy)\n"
    )
}

/// JSON-LD for the directory (`/` and `/about`): a schema.org `Dataset` with its licence and
/// the export as a download.
pub fn dataset_ld(base: &str, live_count: usize) -> String {
    json_ld(&json!({
        "@context": "https://schema.org",
        "@type": "Dataset",
        "name": "tty.directory",
        "description": format!(
            "Every live app you can ssh or telnet into: MUDs, BBSes, SSH apps and pubnixes, with connect commands and live status. {live_count} live listings."
        ),
        "url": format!("{base}/"),
        "license": LICENSE_URL,
        "creator": { "@type": "Organization", "name": "tty.directory", "url": format!("{base}/") },
        "isAccessibleForFree": true,
        "distribution": [{
            "@type": "DataDownload",
            "encodingFormat": "application/json",
            "contentUrl": format!("{base}/listings.json"),
        }],
    }))
}

/// JSON-LD for a category page (D40): a `CollectionPage` that is part of the directory.
pub fn category_ld(base: &str, name: &str, path: &str) -> String {
    json_ld(&json!({
        "@context": "https://schema.org",
        "@type": "CollectionPage",
        "name": name,
        "url": format!("{base}{path}"),
        "isPartOf": { "@type": "Dataset", "name": "tty.directory", "url": format!("{base}/"), "license": LICENSE_URL },
    }))
}

/// JSON-LD for one app page: a schema.org `SoftwareApplication` with the connect details
/// and status as properties, plus `dateModified`.
/// `description` is the page's description (D40: the human-written description, else the
/// tagline, else the generated first sentence).
pub fn app_ld(r: &ListingRow, x: Option<&Extra>, base: &str, description: &str) -> String {
    let prop = |name: &str, value: Value| json!({ "@type": "PropertyValue", "name": name, "value": value });
    let mut props = vec![
        prop("protocol", json!(r.protocol.as_str())),
        prop("host", json!(r.host)),
        prop("port", json!(r.port)),
        prop("connect", json!(connect_command(r))),
        prop("status", json!(r.status.as_str())),
        prop("last_checked_at", opt_time(r.last_checked_at)),
        prop("multi_user", json!(r.multi_user)),
    ];
    if let Some(p) = r.live_players() {
        props.push(prop("players_online", json!(p)));
    }
    let mut v = json!({
        "@context": "https://schema.org",
        "@type": "SoftwareApplication",
        "name": r.name,
        "url": format!("{base}/a/{}", r.slug),
        "applicationCategory": match r.kind {
            crate::domain::Kind::Mud => "GameApplication",
            crate::domain::Kind::Bbs => "CommunicationApplication",
            _ => "Application",
        },
        "operatingSystem": "Any (ssh or telnet client)",
        "isAccessibleForFree": true,
        "additionalProperty": props,
        "isPartOf": { "@type": "Dataset", "name": "tty.directory", "url": format!("{base}/"), "license": LICENSE_URL },
    });
    if !description.is_empty() {
        v["description"] = json!(description);
    }
    if let Some(en) = &r.name_en {
        v["alternateName"] = json!(en);
    }
    if let Some(h) = x.and_then(|x| x.homepage_url.clone()) {
        v["sameAs"] = json!(h);
    }
    if let Some(x) = x {
        v["dateModified"] = json!(rfc3339(x.updated_at));
    }
    json_ld(&v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_ld_cannot_close_the_script_element() {
        let v = json!({ "name": "</script><script>alert(1)</script><!-- & \u{2028}" });
        let s = json_ld(&v);
        assert!(
            !s.contains('<') && !s.contains('>') && !s.contains('&'),
            "{s}"
        );
        assert!(s.contains("\\u003c/script\\u003e"));
        assert!(s.contains("\\u2028"));
        // Still the same JSON.
        let back: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(back, v);
    }

    #[test]
    fn robots_allows_everyone_and_lists_the_sitemap() {
        let r = robots("https://tty.directory");
        assert!(r.contains("User-agent: *\nAllow: /\n"));
        assert!(!r.to_lowercase().contains("gptbot"), "no per-bot rules");
        assert!(r.contains("Disallow: /admin\n"));
        assert!(r.ends_with("Sitemap: https://tty.directory/sitemap.xml\n"));
    }

    #[test]
    fn llms_txt_has_the_licence_and_the_export() {
        let t = llms("https://tty.directory", 12, 300);
        assert!(t.starts_with("# tty.directory\n\n> "));
        assert!(t.contains("CC BY 4.0"));
        assert!(t.contains("https://tty.directory/listings.json"));
        assert!(t.contains("every 5 minutes"));
        assert!(t.contains("last_checked_at"));
    }
}
