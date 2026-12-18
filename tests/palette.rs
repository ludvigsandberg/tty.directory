//! D47: the text-preview palette is theme-aware. Every foreground colour (and the default
//! text colour) has at least 3:1 against the popup surface in both themes: `--surface-raised`
//! solid (expanded row, app page) and at 90 % over `--bg` (the hover popup). Read from
//! static/app.css itself, so the generator (scripts/make_tp_palette.mjs) and the tokens
//! can't drift apart unnoticed.

use std::collections::HashMap;

const CSS: &str = include_str!("../static/app.css");

fn rgb(hex: &str) -> [f64; 3] {
    let h = hex.trim_start_matches('#');
    assert_eq!(h.len(), 6, "colour {hex}");
    [0, 2, 4].map(|i| f64::from(u8::from_str_radix(&h[i..i + 2], 16).unwrap()))
}

fn lum(c: [f64; 3]) -> f64 {
    let ch = |v: f64| {
        let s = v / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(c[0]) + 0.7152 * ch(c[1]) + 0.0722 * ch(c[2])
}

fn contrast(a: [f64; 3], b: [f64; 3]) -> f64 {
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

fn mix(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    [0, 1, 2].map(|i| (a[i] + (b[i] - a[i]) * t).round())
}

/// `--name: #hex;` inside `block`.
fn token(block: &str, name: &str) -> String {
    let at = block
        .find(&format!("{name}:"))
        .unwrap_or_else(|| panic!("{name}"));
    let rest = block[at + name.len() + 1..].trim_start();
    rest[..rest.find(';').unwrap()].trim().to_string()
}

/// `.tp .f<n>{--<var>:#hex}` rules in `text`.
fn rules(text: &str, var: &str) -> HashMap<u32, String> {
    let mut out = HashMap::new();
    let pat = ".tp .f";
    let mut s = text;
    while let Some(i) = s.find(pat) {
        s = &s[i + pat.len()..];
        let n_end = s.find(|c: char| !c.is_ascii_digit()).unwrap();
        let Ok(n) = s[..n_end].parse::<u32>() else {
            continue;
        };
        let decl = &s[n_end..];
        let prefix = format!("{{--{var}:");
        if let Some(v) = decl.strip_prefix(&prefix) {
            out.insert(n, v[..v.find('}').unwrap()].to_string());
        }
    }
    out
}

fn media_block<'a>(css: &'a str, query: &str) -> &'a str {
    let head = format!("@media ({query}) {{");
    // The palette's own block is the last one with this query.
    let at = css.rfind(&head).unwrap_or_else(|| panic!("{query}"));
    let body = &css[at + head.len()..];
    &body[..body.find("\n}").unwrap()]
}

#[test]
fn every_preview_colour_reads_on_the_popup_surface_in_both_themes() {
    let light_root = &CSS[CSS.find(":root {").unwrap()..];
    let light_root = &light_root[..light_root.find("\n}").unwrap()];
    let dark_at = CSS
        .find("@media (prefers-color-scheme: dark) {\n  :root {")
        .unwrap();
    let dark_root = &CSS[dark_at..];
    let dark_root = &dark_root[..dark_root.find("\n  }").unwrap()];

    let base = rules(CSS, "c");
    assert_eq!(base.len(), 256, "all 256 colours have a base value");

    for (theme, root, query, default_fg) in [
        (
            "light",
            light_root,
            "prefers-color-scheme: light",
            token(light_root, "--fg"),
        ),
        (
            "dark",
            dark_root,
            "prefers-color-scheme: dark",
            token(dark_root, "--tp-fg"),
        ),
    ] {
        let raised = rgb(&token(root, "--surface-raised"));
        let bg = rgb(&token(root, "--bg"));
        let surfaces = [raised, mix(raised, bg, 0.1)];
        let over = rules(media_block(CSS, query), "k");
        for n in 0..256u32 {
            let c = over.get(&n).unwrap_or(&base[&n]);
            for s in surfaces {
                let r = contrast(rgb(c), s);
                assert!(
                    r >= 3.0,
                    "{theme}: f{n} {c} is {r:.2}:1 on the popup surface"
                );
            }
        }
        for s in surfaces {
            let r = contrast(rgb(&default_fg), s);
            assert!(r >= 4.5, "{theme}: default text {default_fg} is {r:.2}:1");
        }
    }
}

#[test]
fn surfaces_are_distinct_from_the_page_in_both_themes() {
    // D47: every surface clearly distinguishable from --bg and from each other.
    let light_root = &CSS[CSS.find(":root {").unwrap()..];
    let dark_at = CSS
        .find("@media (prefers-color-scheme: dark) {\n  :root {")
        .unwrap();
    for (theme, root) in [("light", light_root), ("dark", &CSS[dark_at..])] {
        let bg = rgb(&token(root, "--bg"));
        let s = rgb(&token(root, "--surface"));
        let r = rgb(&token(root, "--surface-raised"));
        for (a, b, what) in [
            (bg, s, "bg/surface"),
            (bg, r, "bg/raised"),
            (s, r, "surface/raised"),
        ] {
            let d: f64 = (0..3).map(|i| (a[i] - b[i]).abs()).sum();
            assert!(d >= 15.0, "{theme}: {what} too close ({d})");
        }
    }
}
