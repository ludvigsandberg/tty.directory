//! Field validation shared by the importer and (from M7) the submission form (SPEC §8).
//! All text passes through `sanitize` here, before anything is stored.

use super::host::{self, Host};
use super::{Access, Kind, MAX_TAGS, Protocol, TAGS, caps};
use crate::sanitize::{char_len, clean_line, clean_multiline};

/// Raw, untrusted input. Empty strings are treated as absent.
#[derive(Debug, Clone, Default)]
pub struct AppInput {
    pub name: String,
    pub kind: String,
    pub protocol: String,
    pub host: String,
    pub port: String,
    pub access: String,
    pub ssh_user: String,
    pub tagline: String,
    pub description: String,
    pub homepage_url: String,
    pub source_url: String,
    pub terminal_notes: String,
    pub tags: Vec<String>,
    /// "yes" / "no"; empty means the kind's default (D32).
    pub multi_user: String,
    /// SSH apps that use the visitor's key as their identity (§11). SSH only.
    pub uses_key_identity: bool,
}

/// Validated, sanitized, normalized fields, ready to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidApp {
    pub name: String,
    pub kind: Kind,
    pub protocol: Protocol,
    pub host: Host,
    pub port: u16,
    pub access: Access,
    pub ssh_user: Option<String>,
    pub tagline: Option<String>,
    pub description: Option<String>,
    pub homepage_url: Option<String>,
    pub source_url: Option<String>,
    pub terminal_notes: Option<String>,
    pub tags: Vec<String>,
    pub multi_user: bool,
    pub uses_key_identity: bool,
}

/// D32: mud, bbs and pubnix are multi-user unless said otherwise; app and other need an
/// explicit answer (except over raw TCP, which defaults to single-user, D38).
pub fn default_multi_user(kind: Kind) -> Option<bool> {
    match kind {
        Kind::Mud | Kind::Bbs | Kind::Pubnix => Some(true),
        Kind::App | Kind::Other => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldError {
    pub field: &'static str,
    pub message: String,
}

impl std::fmt::Display for FieldError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.field, self.message)
    }
}

struct Errors(Vec<FieldError>);

impl Errors {
    fn push(&mut self, field: &'static str, message: impl Into<String>) {
        self.0.push(FieldError {
            field,
            message: message.into(),
        });
    }
}

fn optional(s: String) -> Option<String> {
    if s.is_empty() { None } else { Some(s) }
}

fn capped(errs: &mut Errors, field: &'static str, value: String, max: usize) -> Option<String> {
    if char_len(&value) > max {
        errs.push(field, format!("must be at most {max} characters"));
        None
    } else {
        optional(value)
    }
}

fn parse_enum<T: std::str::FromStr>(
    errs: &mut Errors,
    field: &'static str,
    raw: &str,
    allowed: &[&str],
) -> Option<T> {
    let v = clean_line(raw).to_ascii_lowercase();
    if v.is_empty() {
        errs.push(field, "is required");
        return None;
    }
    match v.parse() {
        Ok(t) => Some(t),
        Err(_) => {
            errs.push(field, format!("must be one of: {}", allowed.join(", ")));
            None
        }
    }
}

fn parse_url(errs: &mut Errors, field: &'static str, raw: &str) -> Option<String> {
    let v = clean_line(raw);
    if v.is_empty() {
        return None;
    }
    if char_len(&v) > caps::URL {
        errs.push(field, format!("must be at most {} characters", caps::URL));
        return None;
    }
    match url::Url::parse(&v) {
        Ok(u)
            if matches!(u.scheme(), "http" | "https")
                && u.host_str().is_some_and(|h| !h.is_empty()) =>
        {
            Some(u.to_string())
        }
        _ => {
            errs.push(field, "must be an http:// or https:// link");
            None
        }
    }
}

/// The "Start here" curator's note (D31): sanitized to one line; empty means no note.
pub fn featured_note(raw: &str) -> Result<Option<String>, String> {
    let note = clean_line(raw);
    if note.is_empty() {
        return Ok(None);
    }
    let n = char_len(&note);
    if n > caps::FEATURED_NOTE {
        return Err(format!(
            "the note is {n} characters; at most {} are allowed",
            caps::FEATURED_NOTE
        ));
    }
    Ok(Some(note))
}

pub fn validate(input: &AppInput) -> Result<ValidApp, Vec<FieldError>> {
    let mut errs = Errors(Vec::new());

    let name = clean_line(&input.name);
    if name.is_empty() {
        errs.push("name", "is required");
    } else if char_len(&name) > caps::NAME {
        errs.push("name", format!("must be at most {} characters", caps::NAME));
    }

    let kinds: Vec<_> = Kind::ALL.iter().map(|v| v.as_str()).collect();
    let protocols: Vec<_> = Protocol::ALL.iter().map(|v| v.as_str()).collect();
    let accesses: Vec<_> = Access::ALL.iter().map(|v| v.as_str()).collect();
    // The pre-M9.6 kind name still works in forms and CSV files (D38).
    let kind_input = if input.kind.trim() == "ssh-app" {
        "app".to_string()
    } else {
        input.kind.clone()
    };
    let kind: Option<Kind> = parse_enum(&mut errs, "kind", &kind_input, &kinds);
    let protocol: Option<Protocol> = parse_enum(&mut errs, "protocol", &input.protocol, &protocols);
    let access: Option<Access> = parse_enum(&mut errs, "access", &input.access, &accesses);

    let host = match host::normalize(&clean_line(&input.host)) {
        Ok(h) => Some(h),
        Err(e) => {
            errs.push("host", e.to_string());
            None
        }
    };

    let port_raw = clean_line(&input.port);
    let port = if port_raw.is_empty() {
        match protocol.map(Protocol::default_port) {
            Some(Some(p)) => Some(p),
            // Raw TCP has no usual port (D38).
            Some(None) => {
                errs.push("port", "is required for raw TCP apps");
                None
            }
            None => None, // protocol already has an error
        }
    } else {
        match port_raw.parse::<u16>() {
            Ok(p) if p >= 1 => Some(p),
            _ => {
                errs.push("port", "must be a number from 1 to 65535");
                None
            }
        }
    };

    let ssh_user = optional(clean_line(&input.ssh_user));
    if let Some(u) = &ssh_user {
        if protocol.is_some_and(|p| p != Protocol::Ssh) {
            errs.push("ssh_user", "only applies to ssh apps");
        } else if char_len(u) > caps::SSH_USER
            || !u
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            errs.push(
                "ssh_user",
                "may only contain letters, digits, '.', '_' and '-' (max 32)",
            );
        }
    }

    let tagline = capped(
        &mut errs,
        "tagline",
        clean_line(&input.tagline),
        caps::TAGLINE,
    );
    let description = capped(
        &mut errs,
        "description",
        clean_multiline(&input.description),
        caps::DESCRIPTION,
    );
    let terminal_notes = capped(
        &mut errs,
        "terminal_notes",
        clean_line(&input.terminal_notes),
        caps::TERMINAL_NOTES,
    );
    let homepage_url = parse_url(&mut errs, "homepage_url", &input.homepage_url);
    let source_url = parse_url(&mut errs, "source_url", &input.source_url);

    let mut tags: Vec<String> = Vec::new();
    for raw in &input.tags {
        let t = clean_line(raw).to_ascii_lowercase();
        if t.is_empty() || tags.contains(&t) {
            continue;
        }
        if !TAGS.contains(&t.as_str()) {
            errs.push("tags", format!("unknown tag \"{t}\""));
            continue;
        }
        tags.push(t);
    }
    if tags.len() > MAX_TAGS {
        errs.push("tags", format!("at most {MAX_TAGS} tags"));
    }

    if input.uses_key_identity && protocol.is_some_and(|p| p != Protocol::Ssh) {
        errs.push("uses_key_identity", "only applies to ssh apps");
    }

    let multi_user = match clean_line(&input.multi_user).to_ascii_lowercase().as_str() {
        "yes" | "y" | "true" | "1" => Some(true),
        "no" | "n" | "false" | "0" => Some(false),
        // Raw TCP apps default to single-user (D38).
        "" if protocol == Some(Protocol::Tcp) => Some(false),
        "" => match kind {
            Some(k) => {
                let d = default_multi_user(k);
                if d.is_none() {
                    errs.push(
                        "multi_user",
                        format!("is required for {} apps: yes or no", k.as_str()),
                    );
                }
                d
            }
            None => None, // kind already has an error
        },
        _ => {
            errs.push("multi_user", "must be yes or no");
            None
        }
    };

    if !errs.0.is_empty() {
        return Err(errs.0);
    }
    // All Options below are Some: every None path above pushed an error.
    match (kind, protocol, access, host, port, multi_user) {
        (Some(kind), Some(protocol), Some(access), Some(host), Some(port), Some(multi_user)) => {
            Ok(ValidApp {
                name,
                kind,
                protocol,
                host,
                port,
                access,
                ssh_user,
                tagline,
                description,
                homepage_url,
                source_url,
                terminal_notes,
                tags,
                multi_user,
                uses_key_identity: input.uses_key_identity,
            })
        }
        _ => Err(vec![FieldError {
            field: "input",
            message: "is incomplete".into(),
        }]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn featured_notes() {
        assert_eq!(
            featured_note("  Good   first MUD \u{1b}[31m")
                .unwrap()
                .as_deref(),
            Some("Good first MUD")
        );
        assert_eq!(featured_note("   ").unwrap(), None);
        assert_eq!(featured_note(&"x".repeat(32)).unwrap().unwrap().len(), 32);
        assert!(featured_note(&"x".repeat(33)).is_err());
        // Characters, not bytes.
        assert!(featured_note(&"å".repeat(32)).unwrap().is_some());
    }

    fn base() -> AppInput {
        AppInput {
            name: "Aardwolf".into(),
            kind: "mud".into(),
            protocol: "telnet".into(),
            host: "AardMUD.org".into(),
            access: "open".into(),
            ..Default::default()
        }
    }

    fn fields(r: Result<ValidApp, Vec<FieldError>>) -> Vec<&'static str> {
        r.unwrap_err().into_iter().map(|e| e.field).collect()
    }

    #[test]
    fn valid_minimal() {
        let v = validate(&base()).unwrap();
        assert_eq!(v.port, 23);
        assert_eq!(v.host, Host::Name("aardmud.org".into()));
        assert_eq!(v.tagline, None);
        assert!(v.multi_user, "a MUD is multi-user by default (D32)");
    }

    #[test]
    fn multi_user_defaults_and_required_choice() {
        let with = |kind: &str, protocol: &str, mu: &str| AppInput {
            kind: kind.into(),
            protocol: protocol.into(),
            multi_user: mu.into(),
            ..base()
        };
        for kind in ["mud", "bbs", "pubnix"] {
            assert!(validate(&with(kind, "telnet", "")).unwrap().multi_user);
            assert!(!validate(&with(kind, "telnet", "no")).unwrap().multi_user);
        }
        // `ssh-app` is the pre-M9.6 name of `app` and still accepted (D38).
        for kind in ["app", "ssh-app", "other"] {
            assert_eq!(fields(validate(&with(kind, "ssh", ""))), ["multi_user"]);
            assert!(validate(&with(kind, "ssh", "YES")).unwrap().multi_user);
            assert!(!validate(&with(kind, "ssh", " no ")).unwrap().multi_user);
        }
        assert_eq!(
            validate(&with("ssh-app", "ssh", "yes")).unwrap().kind,
            Kind::App
        );
        assert_eq!(
            fields(validate(&with("mud", "telnet", "maybe"))),
            ["multi_user"]
        );
    }

    #[test]
    fn tcp_needs_a_port_and_defaults_to_single_user() {
        // D38: raw TCP has no usual port, and is single-user unless said otherwise.
        let tcp = |port: &str, mu: &str| AppInput {
            kind: "app".into(),
            protocol: "tcp".into(),
            port: port.into(),
            multi_user: mu.into(),
            ..base()
        };
        assert_eq!(fields(validate(&tcp("", ""))), ["port"]);
        let ok = validate(&tcp("7000", "")).unwrap();
        assert_eq!(
            (ok.protocol, ok.port, ok.multi_user),
            (Protocol::Tcp, 7000, false)
        );
        assert!(validate(&tcp("7000", "yes")).unwrap().multi_user);
        // No ssh-only fields on a tcp app.
        let with_user = AppInput {
            ssh_user: "guest".into(),
            ..tcp("7000", "")
        };
        assert_eq!(fields(validate(&with_user)), ["ssh_user"]);
    }

    #[test]
    fn required_fields() {
        let f = fields(validate(&AppInput::default()));
        for field in ["name", "kind", "protocol", "access", "host"] {
            assert!(f.contains(&field), "{field} missing from {f:?}");
        }
    }

    #[test]
    fn enums_case_insensitive_but_strict() {
        let mut i = base();
        i.kind = " MUD ".into();
        assert!(validate(&i).is_ok());
        i.kind = "moo".into();
        assert_eq!(fields(validate(&i)), ["kind"]);
    }

    #[test]
    fn ports() {
        let mut i = base();
        for bad in ["0", "65536", "-1", "22a"] {
            i.port = bad.into();
            assert_eq!(fields(validate(&i)), ["port"], "{bad}");
        }
        i.port = "4000".into();
        assert_eq!(validate(&i).unwrap().port, 4000);
    }

    #[test]
    fn ssh_user_rules() {
        let mut i = base();
        i.ssh_user = "guest".into();
        assert_eq!(fields(validate(&i)), ["ssh_user"]);
        i.protocol = "ssh".into();
        assert_eq!(validate(&i).unwrap().ssh_user.as_deref(), Some("guest"));
        i.ssh_user = "a b;rm".into();
        assert_eq!(fields(validate(&i)), ["ssh_user"]);
    }

    #[test]
    fn urls() {
        let mut i = base();
        i.homepage_url = "https://www.aardwolf.com".into();
        assert_eq!(
            validate(&i).unwrap().homepage_url.as_deref(),
            Some("https://www.aardwolf.com/")
        );
        for bad in [
            "javascript:alert(1)",
            "ftp://x.com",
            "not a url",
            "https://",
        ] {
            i.homepage_url = bad.into();
            assert_eq!(fields(validate(&i)), ["homepage_url"], "{bad}");
        }
    }

    #[test]
    fn tags() {
        let mut i = base();
        i.tags = vec!["Game".into(), "game".into(), "fantasy".into(), "".into()];
        assert_eq!(validate(&i).unwrap().tags, ["game", "fantasy"]);
        i.tags = vec!["crypto".into()];
        assert_eq!(fields(validate(&i)), ["tags"]);
        i.tags = ["chat", "game", "art", "social", "retro"]
            .map(String::from)
            .to_vec();
        assert_eq!(fields(validate(&i)), ["tags"]);
    }

    #[test]
    fn length_caps_count_chars() {
        let mut i = base();
        i.name = "é".repeat(caps::NAME);
        assert!(validate(&i).is_ok());
        i.name = "é".repeat(caps::NAME + 1);
        assert_eq!(fields(validate(&i)), ["name"]);
        i.name = "ok".into();
        i.tagline = "x".repeat(81);
        assert_eq!(fields(validate(&i)), ["tagline"]);
    }

    #[test]
    fn sanitizes_text() {
        let mut i = base();
        i.name = "Aard\u{1B}[31mwolf\u{202E}".into();
        assert_eq!(validate(&i).unwrap().name, "Aardwolf");
    }
}
