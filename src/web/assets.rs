//! Static assets (SPEC §12.10).
//!
//! * Release builds: files are embedded in the binary and served at fingerprinted paths
//!   (`/static/app.3f9a0c1d2e.css`) with `Cache-Control: public, max-age=31536000, immutable`.
//!   References to other assets inside CSS (`/static/fonts/…`) are rewritten to their
//!   fingerprinted paths before the CSS itself is hashed.
//! * Debug builds: files are read from `static/` on every request with `no-cache`, so CSS/JS
//!   edits show up on reload without rebuilding.
//!
//! Only files listed in [`MANIFEST`] are served, so there is no path traversal surface.

use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

/// (logical path under `static/`, content type, embedded bytes)
type Entry = (&'static str, &'static str, &'static [u8]);

macro_rules! embed {
    ($($path:literal => $ct:literal),+ $(,)?) => {
        &[$(($path, $ct, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/static/", $path)))),+]
    };
}

pub const MANIFEST: &[Entry] = embed! {
    "fonts/IBMPlexSans.woff2" => "font/woff2",
    "fonts/GeistMono.woff2" => "font/woff2",
    "favicon.svg" => "image/svg+xml",
    "og.png" => "image/png",
    "app.css" => "text/css; charset=utf-8",
    "app.js" => "text/javascript; charset=utf-8",
};

pub const IMMUTABLE: &str = "public, max-age=31536000, immutable";
pub const NO_CACHE: &str = "no-cache";

pub struct Served {
    pub bytes: Cow<'static, [u8]>,
    pub content_type: &'static str,
    pub cache_control: &'static str,
}

pub enum Assets {
    /// served path (e.g. `app.3f9a0c1d2e.css`) → bytes; logical path → served path.
    Embedded {
        files: HashMap<String, (Cow<'static, [u8]>, &'static str)>,
        urls: HashMap<&'static str, String>,
    },
    Disk(PathBuf),
}

fn fingerprint(bytes: &[u8]) -> String {
    // SipHash with fixed keys: stable for a given binary, which is all a cache-buster needs.
    let mut h = std::hash::DefaultHasher::new();
    bytes.hash(&mut h);
    format!("{:016x}", h.finish())[..10].to_string()
}

/// CSS without its `/* … */` comments (outside quoted strings), and without the blank lines
/// they leave. Everything else is kept byte for byte.
fn strip_css_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut chars = css.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                out.push(c);
                if c == '\\' {
                    if let Some(n) = chars.next() {
                        out.push(n);
                    }
                } else if c == q {
                    quote = None;
                }
            }
            None if c == '/' && chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = '\0';
                for n in chars.by_ref() {
                    if prev == '*' && n == '/' {
                        break;
                    }
                    prev = n;
                }
            }
            None => {
                if c == '"' || c == '\'' {
                    quote = Some(c);
                }
                out.push(c);
            }
        }
    }
    out.lines()
        .filter(|l| !l.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

/// JS without its whole-line `//` comments and blank lines. Only safe because app.js has no
/// multi-line strings (no template literals); a test keeps it that way.
fn strip_js_comment_lines(js: &str) -> String {
    js.lines()
        .filter(|l| {
            let t = l.trim_start();
            !t.is_empty() && !t.starts_with("//")
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

fn hashed_name(logical: &str, hash: &str) -> String {
    match logical.rsplit_once('.') {
        Some((stem, ext)) => format!("{stem}.{hash}.{ext}"),
        None => format!("{logical}.{hash}"),
    }
}

impl Assets {
    /// Embedded for release builds, disk for debug builds.
    pub fn for_build() -> Assets {
        if cfg!(debug_assertions) {
            Assets::Disk(PathBuf::from(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/static"
            )))
        } else {
            Assets::embedded()
        }
    }

    pub fn embedded() -> Assets {
        let mut files = HashMap::new();
        let mut urls: HashMap<&'static str, String> = HashMap::new();
        // Non-CSS first, so CSS can reference their fingerprinted URLs.
        let (css, other): (Vec<&Entry>, Vec<&Entry>) =
            MANIFEST.iter().partition(|(p, ..)| p.ends_with(".css"));
        for (logical, ct, bytes) in other {
            // The script's whole-line comments aren't served either (D47).
            let content: Cow<'static, [u8]> = if logical.ends_with(".js") {
                Cow::Owned(strip_js_comment_lines(&String::from_utf8_lossy(bytes)).into_bytes())
            } else {
                Cow::Borrowed(*bytes)
            };
            let served = hashed_name(logical, &fingerprint(&content));
            urls.insert(logical, format!("/static/{served}"));
            files.insert(served, (content, *ct));
        }
        for (logical, ct, bytes) in css {
            // The stylesheet is hand-written and commented; the comments aren't served (D47).
            let mut text = strip_css_comments(&String::from_utf8_lossy(bytes));
            for (other_logical, url) in &urls {
                text = text.replace(&format!("/static/{other_logical}"), url);
            }
            let served = hashed_name(logical, &fingerprint(text.as_bytes()));
            urls.insert(logical, format!("/static/{served}"));
            files.insert(served, (Cow::Owned(text.into_bytes()), *ct));
        }
        Assets::Embedded { files, urls }
    }

    /// URL for a logical asset path such as `app.css`.
    pub fn url(&self, logical: &str) -> String {
        match self {
            Assets::Embedded { urls, .. } => urls
                .get(logical)
                .cloned()
                .unwrap_or_else(|| format!("/static/{logical}")),
            Assets::Disk(_) => format!("/static/{logical}"),
        }
    }

    /// The file for a request path (without the `/static/` prefix), if it exists.
    pub fn get(&self, path: &str) -> Option<Served> {
        match self {
            Assets::Embedded { files, .. } => files.get(path).map(|(bytes, ct)| Served {
                bytes: bytes.clone(),
                content_type: ct,
                cache_control: IMMUTABLE,
            }),
            Assets::Disk(dir) => {
                let (logical, ct, _) = MANIFEST.iter().find(|(p, ..)| *p == path)?;
                let bytes = std::fs::read(dir.join(logical)).ok()?;
                Some(Served {
                    bytes: Cow::Owned(bytes),
                    content_type: ct,
                    cache_control: NO_CACHE,
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_paths_are_fingerprinted_and_css_is_rewritten() {
        let a = Assets::embedded();
        let css_url = a.url("app.css");
        assert!(
            css_url.starts_with("/static/app.")
                && css_url.ends_with(".css")
                && css_url.len() > "/static/app.css".len()
        );
        let css = a.get(css_url.trim_start_matches("/static/")).unwrap();
        assert_eq!(css.cache_control, IMMUTABLE);
        let text = String::from_utf8(css.bytes.into_owned()).unwrap();
        let font_url = a.url("fonts/IBMPlexSans.woff2");
        assert!(text.contains(&font_url), "CSS should reference {font_url}");
        assert!(!text.contains("/static/fonts/IBMPlexSans.woff2"));
        // Logical (unhashed) paths are not served in embedded mode.
        assert!(a.get("app.css").is_none());
    }

    #[test]
    fn disk_serves_manifest_only() {
        let a = Assets::Disk(PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/static"
        )));
        assert_eq!(a.url("app.js"), "/static/app.js");
        assert_eq!(a.get("app.js").unwrap().cache_control, NO_CACHE);
        assert!(a.get("../Cargo.toml").is_none());
        assert!(a.get("fonts/IBMPlex-OFL.txt").is_none());
    }

    #[test]
    fn css_comments_are_not_served() {
        let css =
            "/* head */\na { b: \"/* kept */\"; } /* tail */\n\n.c::after { content: '*/'; }\n";
        assert_eq!(
            strip_css_comments(css),
            "a { b: \"/* kept */\"; } \n.c::after { content: '*/'; }\n"
        );
        let a = Assets::embedded();
        let url = a.url("app.css");
        let served = a.get(url.trim_start_matches("/static/")).unwrap();
        let text = String::from_utf8(served.bytes.into_owned()).unwrap();
        assert!(!text.contains("/*") && text.contains(".tp .f0{--c:"));
    }

    #[test]
    fn js_comment_lines_are_not_served_and_stripping_stays_safe() {
        assert_eq!(
            strip_js_comment_lines("// a\nvar x = 1; // kept\n\n  // b\nvar s = '//';\n"),
            "var x = 1; // kept\nvar s = '//';\n"
        );
        // A backtick outside a comment line could start a multi-line template literal,
        // whose lines might look like comments: keep app.js free of them.
        let src = include_str!("../../static/app.js");
        for (n, l) in src.lines().enumerate() {
            assert!(
                l.trim_start().starts_with("//") || !l.contains('`'),
                "app.js:{}: template literal",
                n + 1
            );
        }
        let a = Assets::embedded();
        let url = a.url("app.js");
        let served = a.get(url.trim_start_matches("/static/")).unwrap();
        let text = String::from_utf8(served.bytes.into_owned()).unwrap();
        assert!(!text.lines().any(|l| l.trim_start().starts_with("//")));
    }

    #[test]
    fn hashed_names() {
        assert_eq!(hashed_name("fonts/a.woff2", "abc"), "fonts/a.abc.woff2");
        assert_eq!(hashed_name("noext", "abc"), "noext.abc");
    }
}
