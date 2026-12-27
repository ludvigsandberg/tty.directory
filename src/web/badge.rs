//! Status badges (M9.8, D42): `/badge/<slug>.svg`, a small flat SVG for READMEs, and
//! `/badge/<slug>.json` in the shields.io endpoint format.
//!
//! "tty.directory" on the left; the status on the right: `up · 42 online` (fresh MSSP
//! players only), `up`, `degraded`, `down`, `dormant`, `not checked yet`, or `not listed`
//! for unknown and non-public slugs (the same answer for both, so hidden listings can't
//! be discovered). The app's name is never drawn, only used in the SVG's title (escaped).
//!
//! An `<img>` SVG can't load web fonts, so text is laid out from widths measured for the
//! fallback fonts (`badge_widths.rs`) and pinned with `textLength`. No scripts, no styles,
//! no external references; fixed height 20.

use maud::{Markup, html};

use super::badge_widths::{GEIST_MONO_11, VERDANA_11_ASCII, VERDANA_11_MIDDOT};
use super::pages::feed::xml_escape;
use crate::domain::listing::ListingRow;
use crate::domain::text::thousands;
use crate::domain::{State, Status};
use crate::sanitize::{clean_line, truncate_chars};

pub const LABEL: &str = "tty.directory";

/// Badge colors (hex without `#`, as shields.io wants). The status hues of the site, made
/// darker where needed so white 11px text has at least 4.5:1 contrast (tested).
/// A neutral gray light enough to stand out on dark pages (GitHub dark `#0d1117`), dark
/// enough for white text and to stay distinct from every status color (all tested).
pub const LABEL_BG: &str = "3a3b40";
pub const UP: &str = "2f7d4f";
/// `--degraded` (#a8761c) is only 4.0:1 under white text; this is the same hue, darker.
pub const DEGRADED: &str = "8a5f12";
pub const DOWN: &str = "b23b31";
pub const GRAY: &str = "62666e";
pub const TEXT: &str = "ffffff";

/// Seconds a badge may be cached (matches the probe interval).
pub const MAX_AGE: u32 = 300;
/// The "try later" badge (rate-limited or a server hiccup) is cached briefly.
pub const TRY_LATER_MAX_AGE: u32 = 60;

const HEIGHT: u32 = 20;
const PAD: f64 = 6.0;
const FONT_SIZE: u32 = 11;
const MONO_FONTS: &str = "'Geist Mono',ui-monospace,Menlo,Consolas,'DejaVu Sans Mono',monospace";
const SANS_FONTS: &str = "'IBM Plex Sans',Verdana,'DejaVu Sans',sans-serif";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Badge {
    pub message: String,
    /// Hex without `#`.
    pub color: &'static str,
    /// Accessible title, e.g. "tty.directory: Aardwolf is up". Plain text (escaped on output).
    pub title: String,
}

/// The badge for a listing row (`None`: unknown, or not public).
pub fn for_row(row: Option<&ListingRow>) -> Badge {
    let Some(r) = row else {
        return not_listed();
    };
    let (message, color) = if r.state == State::Dormant {
        ("dormant".to_string(), GRAY)
    } else {
        match r.status {
            // The fresh MSSP count only (None when stale, and for SSH apps); a static count
            // (0.3.5) may not be live, so the badge doesn't claim it.
            Status::Up => match r.live_players() {
                Some(n) if n > 0 => (format!("up · {} online", thousands(n)), UP),
                _ => ("up".to_string(), UP),
            },
            Status::Degraded => ("degraded".to_string(), DEGRADED),
            Status::Down => ("down".to_string(), DOWN),
            Status::Unknown => ("not checked yet".to_string(), GRAY),
        }
    };
    let name = clean_line(&r.name);
    let name = truncate_chars(&name, 80);
    Badge {
        title: format!("{LABEL}: {name} is {message}"),
        message,
        color,
    }
}

pub fn not_listed() -> Badge {
    Badge {
        message: "not listed".into(),
        color: GRAY,
        title: format!("{LABEL}: not listed"),
    }
}

pub fn try_later() -> Badge {
    Badge {
        message: "try later".into(),
        color: GRAY,
        title: format!("{LABEL}: status unavailable, try later"),
    }
}

/// Width in px of `s` in Verdana 11px (characters outside the table count as "W").
pub fn message_width(s: &str) -> f64 {
    s.chars()
        .map(|c| match c {
            ' '..='~' => VERDANA_11_ASCII[c as usize - 32],
            '·' => VERDANA_11_MIDDOT,
            _ => VERDANA_11_ASCII['W' as usize - 32],
        })
        .sum()
}

fn label_width() -> f64 {
    LABEL.chars().count() as f64 * GEIST_MONO_11
}

/// Total badge width in whole px.
pub fn width(b: &Badge) -> u32 {
    let lw = (label_width() + 2.0 * PAD).ceil();
    let mw = (message_width(&b.message) + 2.0 * PAD).ceil();
    (lw + mw) as u32
}

/// The SVG. Every value is either a constant, a number, or XML-escaped text.
pub fn svg(b: &Badge) -> String {
    let lw = (label_width() + 2.0 * PAD).ceil();
    let mw = (message_width(&b.message) + 2.0 * PAD).ceil();
    let total = lw + mw;
    let title = xml_escape(&b.title);
    let message = xml_escape(&b.message);
    format!(
        concat!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{total}\" height=\"{h}\" viewBox=\"0 0 {total} {h}\" role=\"img\" aria-label=\"{title}\">",
            "<title>{title}</title>",
            "<rect width=\"{lw}\" height=\"{h}\" fill=\"#{lbg}\"/>",
            "<rect x=\"{lw}\" width=\"{mw}\" height=\"{h}\" fill=\"#{color}\"/>",
            "<g fill=\"#{text}\" font-size=\"{fs}\" text-rendering=\"geometricPrecision\">",
            "<text x=\"{pad}\" y=\"14\" textLength=\"{ltl:.1}\" font-family=\"{mono}\">{label}</text>",
            "<text x=\"{mx}\" y=\"14\" textLength=\"{mtl:.1}\" font-family=\"{sans}\">{message}</text>",
            "</g></svg>"
        ),
        total = total,
        h = HEIGHT,
        title = title,
        lw = lw,
        mw = mw,
        lbg = LABEL_BG,
        color = b.color,
        text = TEXT,
        fs = FONT_SIZE,
        pad = PAD,
        ltl = label_width(),
        mono = MONO_FONTS,
        label = LABEL,
        mx = lw + PAD,
        mtl = message_width(&b.message),
        sans = SANS_FONTS,
        message = message,
    )
}

/// shields.io endpoint JSON (https://shields.io/badges/endpoint-badge).
pub fn shields_json(b: &Badge) -> String {
    serde_json::json!({
        "schemaVersion": 1,
        "label": LABEL,
        "message": b.message,
        "color": b.color,
        "cacheSeconds": MAX_AGE,
    })
    .to_string()
}

/// The "Badge" section for the app page and the owner's edit page: a preview and Markdown
/// and HTML snippets, both linking to the app page. `badge`: when known, the preview gets
/// its exact width (no layout shift); otherwise its box is still a fixed 20 px tall.
pub fn section(base_url: &str, slug: &str, badge: Option<&Badge>) -> Markup {
    let img = format!("{base_url}/badge/{slug}.svg");
    let page = format!("{base_url}/a/{slug}");
    let md = format!("[![tty.directory status]({img})]({page})");
    let html_snippet = format!(
        "<a href=\"{page}\"><img src=\"{img}\" alt=\"tty.directory status\" height=\"20\"></a>"
    );
    let copy = crate::web::pages::directory::copyable;
    html! {
        section.badge aria-labelledby="badge-h" {
            h2 #badge-h { "Badge" }
            p.quiet {
                "Show this listing's live status in a README or on a website. It links here and "
                "updates every few minutes. Also as "
                a href={ "/badge/" (slug) ".json" } { "shields.io endpoint JSON" } "."
            }
            p.badge-preview {
                @match badge {
                    Some(b) => img src={ "/badge/" (slug) ".svg" } alt=(b.title) width=(width(b)) height="20";
                    None => img src={ "/badge/" (slug) ".svg" } alt="tty.directory status" height="20";
                }
            }
            dl.snips {
                dt { "Markdown" } dd { (copy(&md, &md, None)) }
                dt { "HTML" } dd { (copy(&html_snippet, &html_snippet, None)) }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::Kind;
    use crate::domain::listing::tests::row;

    /// WCAG relative luminance of a hex color without `#`.
    fn luminance(hex: &str) -> f64 {
        let ch = |i: usize| {
            let v = u8::from_str_radix(&hex[i..i + 2], 16).unwrap() as f64 / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * ch(0) + 0.7152 * ch(2) + 0.0722 * ch(4)
    }

    /// WCAG contrast ratio between two hex colors.
    fn contrast(a: &str, b: &str) -> f64 {
        let (la, lb) = (luminance(a), luminance(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    const PAGE_LIGHT: &str = "ffffff";
    /// GitHub's dark theme background, where most badges will be seen on dark pages.
    const PAGE_GITHUB_DARK: &str = "0d1117";

    #[test]
    fn white_text_has_at_least_4_5_to_1_on_every_badge_color() {
        for c in [LABEL_BG, UP, DEGRADED, DOWN, GRAY] {
            let r = contrast(TEXT, c);
            assert!(r >= 4.5, "#{c}: {r:.2}:1");
        }
        // The site's own amber would not pass; that's why the badge has its own shade.
        assert!(contrast(TEXT, "a8761c") < 4.5);
    }

    #[test]
    fn the_label_stands_out_on_light_and_dark_pages_and_from_the_status() {
        // On a white page the dark label is obvious; on GitHub dark it must not melt into
        // the page. The previous #2b2d31 was 1.37:1 there; #3a3b40 is 1.69:1.
        assert!(contrast(LABEL_BG, PAGE_LIGHT) >= 4.5);
        let dark = contrast(LABEL_BG, PAGE_GITHUB_DARK);
        assert!(dark >= 1.6, "label vs #0d1117: {dark:.2}:1");
        assert!(
            dark > contrast("2b2d31", PAGE_GITHUB_DARK),
            "lighter than before"
        );
        // The two halves stay visibly separate for every status, the gray ones included.
        for c in [UP, DEGRADED, DOWN, GRAY] {
            let r = contrast(LABEL_BG, c);
            assert!(r >= 1.5, "label vs #{c}: {r:.2}:1");
        }
    }

    #[test]
    fn every_status() {
        let mut r = row("a");
        r.name = "Aardwolf".into();
        let b = |r: &ListingRow| {
            let b = for_row(Some(r));
            (b.message, b.color)
        };
        assert_eq!(b(&r), ("up".into(), UP));
        r.players = Some(1284);
        assert_eq!(b(&r), ("up · 1,284 online".into(), UP));
        r.players = Some(0);
        assert_eq!(b(&r), ("up".into(), UP), "no '0 online'");
        r.players = None; // stale counts are None in the listing row
        r.status = Status::Degraded;
        assert_eq!(b(&r), ("degraded".into(), DEGRADED));
        r.players = Some(9);
        assert_eq!(b(&r), ("degraded".into(), DEGRADED), "players only with up");
        r.status = Status::Down;
        assert_eq!(b(&r), ("down".into(), DOWN));
        r.status = Status::Unknown;
        assert_eq!(b(&r), ("not checked yet".into(), GRAY));
        r.state = State::Dormant;
        r.status = Status::Down;
        assert_eq!(b(&r), ("dormant".into(), GRAY));
        assert_eq!(for_row(None).message, "not listed");
        r.state = State::Live;
        r.status = Status::Up;
        r.players = None;
        assert_eq!(for_row(Some(&r)).title, "tty.directory: Aardwolf is up");
    }

    #[test]
    fn ssh_apps_never_show_players() {
        let mut r = row("s");
        r.kind = Kind::App;
        r.protocol = crate::domain::Protocol::Ssh;
        r.players = None; // the listing never has players for SSH (D23)
        assert_eq!(for_row(Some(&r)).message, "up");
    }

    #[test]
    fn hostile_names_are_inert() {
        let mut r = row("h");
        // The event-handler attribute is assembled at run time: tests/template_lint.rs
        // rejects the literal token anywhere under src/web.
        r.name = format!(
            "</title><script>alert(1)</script>\u{1b}[31m\"'&<x on{}=y>",
            "load"
        );
        let s = svg(&for_row(Some(&r)));
        assert!(!s.contains("<script"), "{s}");
        assert!(!s.contains("<x "), "{s}");
        assert!(!s.contains('\u{1b}'), "{s}");
        assert_eq!(s.matches("<title>").count(), 1);
        assert_eq!(s.matches("</title>").count(), 1);
        assert!(s.contains("&lt;/title&gt;&lt;script&gt;"), "{s}");
        // A very long name is cut in the title.
        r.name = "x".repeat(500);
        assert!(svg(&for_row(Some(&r))).len() < 2000);
    }

    #[test]
    fn svg_shape() {
        let b = for_row(None);
        let s = svg(&b);
        assert!(s.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\""));
        assert!(s.contains("height=\"20\""));
        assert!(s.contains("role=\"img\""));
        for banned in [
            "<script",
            "<style",
            "href",
            "<image",
            "<foreignObject",
            "url(",
            "@import",
        ] {
            assert!(!s.contains(banned), "{banned} in {s}");
        }
        // No event-handler attributes (" on" + letters + "="), also with a message that
        // contains "online".
        let mut up = row("u");
        up.players = Some(5);
        for s in [s.clone(), svg(&for_row(Some(&up)))] {
            for (i, _) in s.match_indices(" on") {
                let rest = &s[i + 3..];
                let word: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphabetic())
                    .collect();
                assert!(!rest[word.len()..].starts_with('='), "event handler in {s}");
            }
        }
        assert_eq!(width(&b), {
            let lw = (13.0 * GEIST_MONO_11 + 12.0).ceil();
            let mw = (message_width("not listed") + 12.0).ceil();
            (lw + mw) as u32
        });
        // Every message we can produce uses only measured characters.
        for m in [
            "up · 1,234,567 online",
            "up",
            "degraded",
            "down",
            "dormant",
            "not checked yet",
            "not listed",
            "try later",
        ] {
            assert!(
                m.chars().all(|c| (' '..='~').contains(&c) || c == '·'),
                "{m}"
            );
        }
    }

    #[test]
    fn shields_endpoint_json() {
        let mut r = row("a");
        r.players = Some(42);
        let v: serde_json::Value = serde_json::from_str(&shields_json(&for_row(Some(&r)))).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "schemaVersion": 1,
                "label": "tty.directory",
                "message": "up · 42 online",
                "color": UP,
                "cacheSeconds": 300
            })
        );
        assert!(!UP.starts_with('#'), "shields wants hex without #");
    }
}
