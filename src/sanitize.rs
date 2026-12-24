//! The ONLY way to turn untrusted text into storable / displayable text (SPEC §14.1).
//!
//! Sources: form input, MSSP, GitHub profile data, CSV imports, text previews (D46).
//!
//! * [`screen_char`]: which characters a text preview's screen may hold (`preview.rs`
//!   interprets the escape sequences around them and stores only cells and colours).
//! * [`clean_line`] / [`clean_multiline`]: for storage and HTML. Strips controls, bidi and
//!   zero-width characters and NFC-normalizes. HTML escaping itself is done by templates.
//! * [`for_terminal`]: for the ASCII-only ssh/telnet interface and CLI output. The output
//!   contains only printable ASCII (0x20..=0x7E) and `\n`.
//!
//! Length caps are enforced by callers with [`char_len`] / [`truncate_chars`] at write time,
//! because user forms reject over-long input while probe data is truncated.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// Bidirectional formatting controls (Trojan-source style reordering).
fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}')
}

/// Zero-width and invisible characters, including Unicode tag characters
/// (U+E0000–U+E007F), which are invisible and used for spoofing.
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{E0000}'..='\u{E007F}')
}

/// C0 (except the ones mapped to whitespace by callers), DEL and C1.
fn is_control(c: char) -> bool {
    c < ' ' || c == '\u{7F}' || ('\u{80}'..='\u{9F}').contains(&c)
}

/// One character of a text preview's screen (D46): `None` for controls (C0, DEL, C1), bidi
/// controls, zero-width and tag characters, and combining marks (which would break the
/// 80-column grid); space-like characters become a plain space. `preview.rs` decides where
/// characters go; this decides which characters may be stored at all.
pub fn screen_char(c: char) -> Option<char> {
    if is_control(c) || is_bidi_control(c) || is_invisible(c) || is_combining_mark(c) {
        return None;
    }
    if is_space_like(c) {
        return Some(' ');
    }
    Some(c)
}

/// Whitespace that should become a plain space or line break.
fn is_space_like(c: char) -> bool {
    c == '\t'
        || c == '\u{A0}'
        || c == '\u{2028}'
        || c == '\u{2029}'
        || c.is_whitespace() && c != '\n' && c != '\r'
}

/// Removes ESC-initiated sequences (CSI, OSC/DCS/APC/PM/SOS strings, two-byte escapes).
/// Control characters left over are stripped by the callers' character filters.
fn strip_escape_sequences(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1B}' {
            out.push(c);
            continue;
        }
        match chars.next() {
            // CSI: parameters/intermediates, then one final byte 0x40..=0x7E.
            Some('[') => {
                for c in chars.by_ref() {
                    if ('\u{40}'..='\u{7E}').contains(&c) {
                        break;
                    }
                }
            }
            // String sequences: run until BEL or ST (ESC \).
            Some(']' | 'P' | '_' | '^' | 'X') => {
                while let Some(c) = chars.next() {
                    if c == '\u{07}' {
                        break;
                    }
                    if c == '\u{1B}' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            // Two-byte escape (or ESC at end of input): drop both.
            _ => {}
        }
    }
    out
}

/// Shared filter for the storage/HTML paths: drops escape sequences, controls (except
/// `\n` when `keep_newlines`), bidi and invisible characters; maps odd spaces to ' '.
fn filter_html(s: &str, keep_newlines: bool) -> String {
    let s = s.replace("\r\n", "\n").replace('\r', "\n");
    strip_escape_sequences(&s)
        .chars()
        .filter_map(|c| {
            if c == '\n' {
                Some(if keep_newlines { '\n' } else { ' ' })
            } else if is_space_like(c) {
                Some(' ')
            } else if is_control(c) || is_bidi_control(c) || is_invisible(c) {
                None
            } else {
                Some(c)
            }
        })
        .collect::<String>()
        .nfc()
        .collect()
}

/// Single-line field (name, tagline, host, URL, …): controls removed, all whitespace
/// collapsed to single spaces, trimmed, NFC-normalized.
pub fn clean_line(s: &str) -> String {
    filter_html(s, false)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Multi-line field (description): like [`clean_line`] per line, but `\n` is kept.
/// Paragraphs are separated by exactly one blank line; leading/trailing blank lines removed.
pub fn clean_multiline(s: &str) -> String {
    let filtered = filter_html(s, true);
    let mut out = String::with_capacity(filtered.len());
    let mut blank_run = false;
    for line in filtered.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            blank_run = !out.is_empty();
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank_run { "\n\n" } else { "\n" });
        }
        blank_run = false;
        out.push_str(&line);
    }
    out
}

/// Characters, not bytes. Use this for all length caps.
pub fn char_len(s: &str) -> usize {
    s.chars().count()
}

/// Truncates to at most `max` characters (on a char boundary). Used for probe data (MSSP),
/// where over-long values are cut rather than rejected.
pub fn truncate_chars(s: &str, max: usize) -> &str {
    match s.char_indices().nth(max) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// Trivial transliteration of a single non-ASCII character, or `None`.
fn transliterate(c: char) -> Option<&'static str> {
    Some(match c {
        'ß' => "ss",
        'æ' => "ae",
        'Æ' => "AE",
        'ø' => "o",
        'Ø' => "O",
        'œ' => "oe",
        'Œ' => "OE",
        'ł' => "l",
        'Ł' => "L",
        'đ' | 'ð' => "d",
        'Đ' | 'Ð' => "D",
        'þ' => "th",
        'Þ' => "Th",
        'ı' => "i",
        '‘' | '’' | '‚' | '′' => "'",
        '“' | '”' | '„' | '″' => "\"",
        '–' | '—' | '−' | '‐' | '‑' => "-",
        '…' => "...",
        '•' | '·' => "*",
        '×' => "x",
        _ => return None,
    })
}

/// ASCII rendering of text: NFD-decomposes, drops combining marks (é → e), applies the
/// trivial table above, and replaces anything else with `?`. Does not touch ASCII controls.
pub fn to_ascii_lossy(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.nfd() {
        if c.is_ascii() {
            out.push(c);
        } else if is_combining_mark(c) {
            continue;
        } else if let Some(t) = transliterate(c) {
            out.push_str(t);
        } else if is_space_like(c) {
            out.push(' ');
        } else {
            out.push('?');
        }
    }
    out
}

/// Text for the ASCII terminal interface and CLI output. The result contains only
/// printable ASCII (0x20..=0x7E) and `\n` (transports convert `\n` to CRLF).
pub fn for_terminal(s: &str) -> String {
    let s = s.replace("\r\n", "\n").replace('\r', "\n");
    let stripped: String = strip_escape_sequences(&s)
        .chars()
        .filter_map(|c| {
            if c == '\n' {
                Some('\n')
            } else if c == '\t' {
                Some(' ')
            } else if is_control(c) || is_bidi_control(c) || is_invisible(c) {
                None
            } else {
                Some(c)
            }
        })
        .collect();
    to_ascii_lossy(&stripped)
        .chars()
        .filter(|&c| c == '\n' || (' '..='~').contains(&c))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn html_safe(s: &str, allow_newline: bool) -> bool {
        s.chars().all(|c| {
            (allow_newline && c == '\n')
                || !(is_control(c) || is_bidi_control(c) || is_invisible(c) || c == '\u{1B}')
        })
    }

    proptest! {
        #[test]
        fn terminal_output_is_printable_ascii(s in any::<String>()) {
            let out = for_terminal(&s);
            prop_assert!(out.bytes().all(|b| b == b'\n' || (0x20..=0x7E).contains(&b)), "{out:?}");
        }

        #[test]
        fn terminal_output_with_escapes(s in "(\u{1B}|\u{9B}|\u{7}|\\[|\\]|[a-z0-9;]|\r|\n|\u{202E})*") {
            let out = for_terminal(&s);
            prop_assert!(!out.contains('\x1B'), "contains ESC: {:?}", out);
            prop_assert!(out.bytes().all(|b| b == b'\n' || (0x20..=0x7E).contains(&b)));
        }

        #[test]
        fn clean_line_has_no_controls(s in any::<String>()) {
            let out = clean_line(&s);
            prop_assert!(html_safe(&out, false), "{out:?}");
            prop_assert!(!out.contains('\n'));
            prop_assert_eq!(out.trim(), out.as_str());
        }

        #[test]
        fn clean_multiline_only_newlines(s in any::<String>()) {
            let out = clean_multiline(&s);
            prop_assert!(html_safe(&out, true), "{out:?}");
            prop_assert!(!out.contains("\n\n\n"));
        }

        #[test]
        fn clean_line_is_idempotent(s in any::<String>()) {
            let once = clean_line(&s);
            prop_assert_eq!(clean_line(&once), once.clone());
        }

        #[test]
        fn truncate_respects_char_boundaries(s in any::<String>(), n in 0usize..50) {
            let t = truncate_chars(&s, n);
            prop_assert!(char_len(t) <= n);
            prop_assert!(s.starts_with(t));
        }
    }

    #[test]
    fn strips_ansi_and_osc() {
        assert_eq!(for_terminal("\u{1B}[31mred\u{1B}[0m"), "red");
        assert_eq!(for_terminal("a\u{1B}]0;title\u{7}b"), "ab");
        assert_eq!(
            for_terminal("a\u{1B}]8;;http://x\u{1B}\\link\u{1B}]8;;\u{1B}\\b"),
            "alinkb"
        );
        assert_eq!(clean_line("\u{1B}[2Jcleared"), "cleared");
    }

    #[test]
    fn strips_bidi_and_zero_width() {
        assert_eq!(clean_line("ad\u{202E}nimda"), "adnimda");
        assert_eq!(clean_line("zero\u{200B}width\u{FEFF}"), "zerowidth");
        assert_eq!(clean_line("tag\u{E0041}s"), "tags");
    }

    #[test]
    fn clean_line_collapses_whitespace() {
        assert_eq!(clean_line("  Aard\twolf \n MUD  "), "Aard wolf MUD");
        assert_eq!(clean_line("non\u{A0}breaking"), "non breaking");
    }

    #[test]
    fn nfc_normalizes() {
        assert_eq!(clean_line("e\u{301}"), "\u{E9}");
    }

    #[test]
    fn multiline_paragraphs() {
        assert_eq!(
            clean_multiline("\n\none\r\ntwo\n\n\n\nthree  \n\n"),
            "one\ntwo\n\nthree"
        );
    }

    #[test]
    fn transliteration() {
        assert_eq!(
            for_terminal("Ærthwold – café ß 世界"),
            "AErthwold - cafe ss ??"
        );
        assert_eq!(for_terminal("tab\there"), "tab here");
    }
}
