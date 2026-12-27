//! Listing details from the probe and MSSP (0.3.6, D56): charset, protocols, colour,
//! language, the year online and the SSH host key. Pure. What our probe observed beats
//! what the server reports about itself; a line the server only reports carries "reported
//! by the server". Unknown means omitted. Low-level telnet options (NAWS, TTYPE, EOR, SGA)
//! and world statistics are never shown.

use std::collections::BTreeMap;

use super::Protocol;
use crate::preview::{Charset, Observed};

/// The tooltip on a line, or a protocol, known only from the server's MSSP.
pub const REPORTED: &str = "reported by the server";

/// One shown value and where it comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    pub text: String,
    /// Only the server's MSSP says so; our probe didn't observe it.
    pub reported: bool,
}

impl Claim {
    fn seen(text: impl Into<String>) -> Claim {
        Claim {
            text: text.into(),
            reported: false,
        }
    }
    fn reported(text: impl Into<String>) -> Claim {
        Claim {
            text: text.into(),
            reported: true,
        }
    }
}

/// An SSH host key as `ssh` shows it: "ED25519" and "SHA256:…".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKey {
    pub kind: String,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    pub charset: Option<Claim>,
    /// In a fixed order: GMCP, MSDP, MCCP, MXP, MSP, MCP, Pueblo, TLS.
    pub protocols: Vec<Claim>,
    pub colour: Option<Claim>,
    /// Normalized MSSP LANGUAGE ([`languages`]).
    pub languages: Vec<String>,
    /// The year from MSSP CREATED, when plausible.
    pub online_since: Option<i32>,
    pub host_key: Option<HostKey>,
}

/// Colour depth, lowest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Colour {
    Ansi16,
    Xterm256,
    True,
}

impl Colour {
    pub fn label(self) -> &'static str {
        match self {
            Colour::Ansi16 => "16 colours",
            Colour::Xterm256 => "256 colours",
            Colour::True => "True colour",
        }
    }
}

/// What a details list is worked out from.
#[derive(Debug, Clone, Default)]
pub struct Inputs<'a> {
    pub protocol: Option<Protocol>,
    /// The latest MSSP variables (already sanitized when stored).
    pub mssp: Option<&'a BTreeMap<String, Vec<String>>>,
    /// The telnet options the server offered in our latest session (`telnet_options`:
    /// names, comma-separated).
    pub offered: Option<&'a str>,
    /// The latest greeting's plain text.
    pub greeting: Option<&'a str>,
    /// The colours the latest greeting uses.
    pub greeting_colour: Option<Colour>,
    /// What the latest greeting's bytes were read as.
    pub observed_charset: Option<Observed>,
    /// The `ssh_host_key` value: "<algorithm> SHA256:<base64>".
    pub host_key: Option<&'a str>,
    /// The current year, for CREATED.
    pub year: i32,
}

fn var<'a>(m: Option<&'a BTreeMap<String, Vec<String>>>, name: &str) -> Option<&'a str> {
    m?.get(name)?
        .iter()
        .map(|v| v.trim())
        .find(|v| !v.is_empty())
}

/// An MSSP flag set to on ("1", "yes", "true").
fn flag(m: Option<&BTreeMap<String, Vec<String>>>, name: &str) -> bool {
    var(m, name).is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "yes" | "true"))
}

pub fn facts(i: &Inputs) -> Facts {
    Facts {
        charset: charset(i),
        protocols: protocols(i),
        colour: colour(i),
        languages: var(i.mssp, "LANGUAGE").map(languages).unwrap_or_default(),
        online_since: var(i.mssp, "CREATED").and_then(|v| created_year(v, i.year)),
        host_key: i.host_key.and_then(host_key),
    }
}

fn charset(i: &Inputs) -> Option<Claim> {
    if let Some(o) = i.observed_charset {
        return Some(Claim::seen(o.label()));
    }
    let v = var(i.mssp, "CHARSET")?;
    let norm: String = v
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    let text = match norm.as_str() {
        "utf8" => "UTF-8",
        "ascii" | "usascii" => "ASCII",
        _ => Charset::parse(v)?.label(),
    };
    Some(Claim::reported(text))
}

fn protocols(i: &Inputs) -> Vec<Claim> {
    let offered: Vec<&str> = i
        .offered
        .map(|o| o.split(',').map(str::trim).collect())
        .unwrap_or_default();
    let has = |names: &[&str]| names.iter().any(|n| offered.contains(n));
    let greeting = i.greeting.map(str::to_lowercase).unwrap_or_default();
    let ssl_port = var(i.mssp, "SSL")
        .and_then(|v| v.parse::<i64>().ok())
        .is_some_and(|p| p > 0);
    let rows: [(&str, bool, bool); 8] = [
        ("GMCP", has(&["GMCP"]), flag(i.mssp, "GMCP")),
        ("MSDP", has(&["MSDP"]), flag(i.mssp, "MSDP")),
        (
            "MCCP",
            has(&["MCCP1", "MCCP2", "MCCP3"]),
            flag(i.mssp, "MCCP"),
        ),
        ("MXP", has(&["MXP"]), flag(i.mssp, "MXP")),
        ("MSP", has(&["MSP"]), flag(i.mssp, "MSP")),
        // MCP and Pueblo aren't telnet options: their handshakes are text on the screen.
        ("MCP", greeting.contains("#$#mcp"), flag(i.mssp, "MCP")),
        (
            "Pueblo",
            greeting.contains("pueblo 1.") || greeting.contains("pueblo enhanced"),
            flag(i.mssp, "PUEBLO"),
        ),
        ("TLS", i.protocol == Some(Protocol::TelnetTls), ssl_port),
    ];
    rows.into_iter()
        .filter_map(|(name, seen, reported)| match (seen, reported) {
            (true, _) => Some(Claim::seen(name)),
            (false, true) => Some(Claim::reported(name)),
            (false, false) => None,
        })
        .collect()
}

fn colour(i: &Inputs) -> Option<Claim> {
    let reported = if flag(i.mssp, "XTERM TRUE COLORS") {
        Some(Colour::True)
    } else if flag(i.mssp, "XTERM 256 COLORS") {
        Some(Colour::Xterm256)
    } else if flag(i.mssp, "ANSI") {
        Some(Colour::Ansi16)
    } else {
        None
    };
    match (i.greeting_colour, reported) {
        (Some(seen), Some(r)) if r > seen => Some(Claim::reported(r.label())),
        (Some(seen), _) => Some(Claim::seen(seen.label())),
        (None, Some(r)) => Some(Claim::reported(r.label())),
        (None, None) => None,
    }
}

/// MSSP LANGUAGE as names (D57): "english" and "en" are English, "中文" and "Chinese
/// (Traditional)" are Chinese; several, split on commas, slashes and "and". Unknown names
/// are kept, capitalized, when they look like a word; anything else is dropped.
pub fn languages(raw: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let raw = raw.replace(" and ", ",").replace('&', ",");
    for part in raw.split([',', '/', ';', '|', '+']) {
        let p = part.trim();
        // "Chinese (Traditional)", "English (US)": the language is the first word.
        let p = p.split(['(', '[']).next().unwrap_or("").trim();
        if p.is_empty() {
            continue;
        }
        let key = p.to_lowercase();
        let name = match key.as_str() {
            "en" | "eng" | "english" | "en-us" | "en-gb" | "en_us" | "en_gb" | "american"
            | "british" => "English",
            "zh"
            | "zh-cn"
            | "zh-tw"
            | "zh_cn"
            | "zh_tw"
            | "chinese"
            | "mandarin"
            | "中文"
            | "汉语"
            | "漢語"
            | "简体中文"
            | "繁體中文"
            | "繁体中文"
            | "simplified chinese"
            | "traditional chinese"
            | "big5"
            | "gb" => "Chinese",
            "de" | "ger" | "german" | "deutsch" => "German",
            "fr" | "fre" | "french" | "français" | "francais" => "French",
            "es" | "spa" | "spanish" | "español" | "espanol" | "castellano" => "Spanish",
            "pt" | "pt-br" | "portuguese" | "português" | "portugues" | "brazilian" => {
                "Portuguese"
            }
            "it" | "ita" | "italian" | "italiano" => "Italian",
            "nl" | "dutch" | "nederlands" => "Dutch",
            "ru" | "rus" | "russian" | "русский" => "Russian",
            "pl" | "pol" | "polish" | "polski" => "Polish",
            "sv" | "swe" | "swedish" | "svenska" => "Swedish",
            "fi" | "fin" | "finnish" | "suomi" => "Finnish",
            "no" | "nor" | "norwegian" | "norsk" => "Norwegian",
            "da" | "dan" | "danish" | "dansk" => "Danish",
            "cs" | "cze" | "czech" | "čeština" | "cestina" => "Czech",
            "hu" | "hun" | "hungarian" | "magyar" => "Hungarian",
            "el" | "greek" | "ελληνικά" => "Greek",
            "tr" | "tur" | "turkish" | "türkçe" | "turkce" => "Turkish",
            "ko" | "kor" | "korean" | "한국어" => "Korean",
            "ja" | "jpn" | "japanese" | "日本語" => "Japanese",
            "ro" | "romanian" | "română" | "romana" => "Romanian",
            "hr" | "croatian" | "hrvatski" => "Croatian",
            "sr" | "serbian" => "Serbian",
            "bg" | "bulgarian" => "Bulgarian",
            "uk" | "ukrainian" => "Ukrainian",
            "et" | "estonian" | "eesti" => "Estonian",
            "lt" | "lithuanian" => "Lithuanian",
            "lv" | "latvian" => "Latvian",
            "sl" | "slovenian" => "Slovenian",
            "sk" | "slovak" => "Slovak",
            "is" | "icelandic" => "Icelandic",
            "ca" | "catalan" | "català" => "Catalan",
            "eo" | "esperanto" => "Esperanto",
            "la" | "latin" => "Latin",
            "he" | "hebrew" => "Hebrew",
            "ar" | "arabic" => "Arabic",
            "id" | "indonesian" => "Indonesian",
            "vi" | "vietnamese" => "Vietnamese",
            "th" | "thai" => "Thai",
            _ => {
                // A plain word, 3 to 20 letters: keep it, capitalized.
                let letters = p.chars().count();
                if (3..=20).contains(&letters) && p.chars().all(|c| c.is_alphabetic()) {
                    let mut c = p.chars();
                    let first: String = c
                        .next()
                        .map(|f| f.to_uppercase().collect())
                        .unwrap_or_default();
                    let name = first + &c.as_str().to_lowercase();
                    if !out.contains(&name) {
                        out.push(name);
                    }
                }
                continue;
            }
        };
        if !out.iter().any(|o| o == name) {
            out.push(name.to_string());
        }
    }
    out
}

/// `app_meta.language` (D57): every LANGUAGE value, normalized, joined by ", " ("" when
/// none is reported).
pub fn language_column(raw: &BTreeMap<String, Vec<String>>) -> String {
    let all = raw.get("LANGUAGE").map(|v| v.join(",")).unwrap_or_default();
    languages(&all).join(", ")
}

/// The year in MSSP CREATED ("1995", "1995-03-01", "March 1995", or a unix time), when it's
/// between 1978 (the first MUD) and `year`.
pub fn created_year(raw: &str, year: i32) -> Option<i32> {
    let raw = raw.trim();
    let y = if raw.len() >= 9 && raw.chars().all(|c| c.is_ascii_digit()) {
        let secs: i64 = raw.parse().ok()?;
        super::text::ymd(secs).get(..4)?.parse().ok()?
    } else {
        // The first run of exactly four digits.
        let mut found = None;
        let b = raw.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i].is_ascii_digit() {
                let start = i;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
                if i - start == 4 {
                    found = raw[start..i].parse().ok();
                    break;
                }
            } else {
                i += 1;
            }
        }
        found?
    };
    (1978..=year).contains(&y).then_some(y)
}

/// "ssh-ed25519 SHA256:abc…" → ED25519 and the fingerprint.
pub fn host_key(value: &str) -> Option<HostKey> {
    let (alg, fp) = value.trim().split_once(' ')?;
    if !fp.starts_with("SHA256:") {
        return None;
    }
    let kind = match alg {
        "ssh-ed25519" => "ED25519".to_string(),
        "ssh-rsa" | "rsa-sha2-256" | "rsa-sha2-512" => "RSA".to_string(),
        a if a.starts_with("ecdsa-sha2-") => "ECDSA".to_string(),
        "sk-ssh-ed25519@openssh.com" => "ED25519-SK".to_string(),
        a if a.starts_with("sk-ecdsa-sha2-") => "ECDSA-SK".to_string(),
        "ssh-dss" => "DSA".to_string(),
        a => a.to_ascii_uppercase(),
    };
    Some(HostKey {
        kind,
        fingerprint: fp.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mssp(pairs: &[(&str, &str)]) -> BTreeMap<String, Vec<String>> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), vec![v.to_string()]))
            .collect()
    }

    #[test]
    fn observed_beats_what_the_server_reports() {
        let m = mssp(&[
            ("GMCP", "1"),
            ("MXP", "0"),
            ("MSDP", "1"),
            ("CHARSET", "ASCII"),
            ("ANSI", "1"),
        ]);
        let f = facts(&Inputs {
            protocol: Some(Protocol::Telnet),
            mssp: Some(&m),
            offered: Some("GMCP,MCCP2,MXP,NAWS,TTYPE"),
            greeting_colour: Some(Colour::Xterm256),
            observed_charset: Some(Observed::Utf8),
            year: 2026,
            ..Inputs::default()
        });
        assert_eq!(
            f.protocols,
            vec![
                Claim::seen("GMCP"),
                Claim::reported("MSDP"),
                Claim::seen("MCCP"),
                Claim::seen("MXP"),
            ],
            "observed ones unmarked, MSSP-only marked, MXP=0 overridden; no NAWS or TTYPE"
        );
        assert_eq!(
            f.charset,
            Some(Claim::seen("UTF-8")),
            "not the claimed ASCII"
        );
        assert_eq!(f.colour, Some(Claim::seen("256 colours")), "more than ANSI");
        // The server claims more than the greeting shows: the claim, marked.
        let m = mssp(&[("XTERM TRUE COLORS", "1"), ("CHARSET", "GBK")]);
        let f = facts(&Inputs {
            mssp: Some(&m),
            greeting_colour: Some(Colour::Ansi16),
            year: 2026,
            ..Inputs::default()
        });
        assert_eq!(f.colour, Some(Claim::reported("True colour")));
        assert_eq!(f.charset, Some(Claim::reported("GBK")));
    }

    #[test]
    fn missing_fields_are_omitted() {
        let f = facts(&Inputs {
            year: 2026,
            ..Inputs::default()
        });
        assert_eq!(f, Facts::default());
        let m = mssp(&[("PLAYERS", "12"), ("AREAS", "300"), ("CHARSET", "klingon")]);
        let f = facts(&Inputs {
            mssp: Some(&m),
            offered: Some("NAWS,TTYPE,EOR,SGA,MSSP"),
            year: 2026,
            ..Inputs::default()
        });
        assert_eq!(
            f,
            Facts::default(),
            "world statistics and low-level options aren't facts"
        );
    }

    #[test]
    fn mcp_pueblo_and_tls() {
        let m = mssp(&[("SSL", "4443")]);
        let f = facts(&Inputs {
            protocol: Some(Protocol::Telnet),
            mssp: Some(&m),
            greeting: Some("#$#mcp version: 2.1 to: 2.1\nThis world is Pueblo 1.10 Enhanced."),
            year: 2026,
            ..Inputs::default()
        });
        let names: Vec<_> = f
            .protocols
            .iter()
            .map(|c| (c.text.as_str(), c.reported))
            .collect();
        assert_eq!(names, [("MCP", false), ("Pueblo", false), ("TLS", true)]);
        let f = facts(&Inputs {
            protocol: Some(Protocol::TelnetTls),
            year: 2026,
            ..Inputs::default()
        });
        assert_eq!(f.protocols, vec![Claim::seen("TLS")]);
    }

    #[test]
    fn created_must_be_plausible() {
        assert_eq!(created_year("1995", 2026), Some(1995));
        assert_eq!(created_year("1998-03-01", 2026), Some(1998));
        assert_eq!(created_year("Opened in March 1991", 2026), Some(1991));
        assert_eq!(
            created_year("820454400", 2026),
            Some(1996),
            "a unix time: 1996-01-01"
        );
        assert_eq!(
            created_year("820454399", 2026),
            Some(1995),
            "a second earlier"
        );
        for bad in [
            "1970",
            "1977",
            "2027",
            "3000",
            "0",
            "yesterday",
            "95",
            "12345",
        ] {
            assert_eq!(created_year(bad, 2026), None, "{bad}");
        }
        let m = mssp(&[("CREATED", "1901")]);
        let f = facts(&Inputs {
            mssp: Some(&m),
            year: 2026,
            ..Inputs::default()
        });
        assert_eq!(f.online_since, None);
    }

    #[test]
    fn languages_are_normalized() {
        assert_eq!(languages("English"), ["English"]);
        assert_eq!(languages("en"), ["English"]);
        assert_eq!(languages("中文"), ["Chinese"]);
        assert_eq!(languages("Chinese (Traditional)"), ["Chinese"]);
        assert_eq!(languages("English, German"), ["English", "German"]);
        assert_eq!(
            languages("english/deutsch and English"),
            ["English", "German"]
        );
        assert_eq!(languages("Klingon"), ["Klingon"]);
        assert!(languages("1").is_empty());
        assert!(languages("").is_empty());
    }

    #[test]
    fn host_keys_as_ssh_shows_them() {
        assert_eq!(
            host_key("ssh-ed25519 SHA256:abcDEF123"),
            Some(HostKey {
                kind: "ED25519".into(),
                fingerprint: "SHA256:abcDEF123".into()
            })
        );
        assert_eq!(host_key("rsa-sha2-512 SHA256:x").unwrap().kind, "RSA");
        assert_eq!(
            host_key("ecdsa-sha2-nistp256 SHA256:x").unwrap().kind,
            "ECDSA"
        );
        assert_eq!(host_key("ssh-ed25519 MD5:aa:bb"), None);
    }
}
