//! Slug generation: lowercase ASCII, `-` separators, unique via `-2`, `-3`, … suffixes.

use super::caps;
use crate::sanitize::to_ascii_lossy;

/// Base slug for a name, falling back to the host when the name has no usable characters.
pub fn base_slug(name: &str, host: &str) -> String {
    let s = slugify(name);
    if s.is_empty() {
        let h = slugify(host);
        if h.is_empty() { "app".to_string() } else { h }
    } else {
        s
    }
}

fn slugify(s: &str) -> String {
    let ascii = to_ascii_lossy(s).to_ascii_lowercase();
    let mut out = String::new();
    for c in ascii.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if c != '\'' && !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let trimmed = out.trim_end_matches('-');
    let mut s = trimmed[..trimmed.len().min(caps::SLUG)].to_string();
    while s.ends_with('-') {
        s.pop();
    }
    s
}

/// The `n`th candidate for a base slug: `base`, `base-2`, `base-3`, …
pub fn candidate(base: &str, n: u32) -> String {
    if n <= 1 {
        base.to_string()
    } else {
        format!("{base}-{n}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        assert_eq!(base_slug("Aardwolf", "x"), "aardwolf");
        assert_eq!(
            base_slug("SDF Public Access UNIX System", "x"),
            "sdf-public-access-unix-system"
        );
        assert_eq!(base_slug("  --Discworld!! MUD-- ", "x"), "discworld-mud");
        assert_eq!(base_slug("Ærthwold Café", "x"), "aerthwold-cafe");
        assert_eq!(base_slug("Rob's BBS", "x"), "robs-bbs");
        assert_eq!(base_slug("tilde.town", "x"), "tilde-town");
        assert_eq!(base_slug("世界", "mud.example.com"), "mud-example-com");
        assert_eq!(base_slug("!!!", ""), "app");
    }

    #[test]
    fn slug_length_cap() {
        let s = base_slug(&"a-".repeat(60), "x");
        assert!(s.len() <= caps::SLUG && !s.ends_with('-'));
    }

    #[test]
    fn candidates() {
        assert_eq!(candidate("x", 1), "x");
        assert_eq!(candidate("x", 3), "x-3");
    }
}
