//! Core types and pure logic. No I/O here.

pub mod connect;
pub mod facts;
pub mod host;
pub mod labels;
pub mod listing;
pub mod liveness;
pub mod range;
pub mod rightnow;
pub mod slug;
pub mod text;
pub mod validate;

use std::fmt;
use std::str::FromStr;

/// Defines a text-backed enum stored as TEXT in SQLite, with `as_str` / `FromStr` / `ALL`.
/// The string values must match the CHECK constraints in `migrations/`.
macro_rules! text_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $s:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, sqlx::Type)]
        #[sqlx(type_name = "TEXT")]
        pub enum $name {
            $(#[sqlx(rename = $s)] $variant),+
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self { $($name::$variant => $s),+ }
            }
        }

        impl FromStr for $name {
            type Err = UnknownValue;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                match s { $($s => Ok($name::$variant),)+ _ => Err(UnknownValue(stringify!($name))) }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(self.as_str()) }
        }
    };
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown {0} value")]
pub struct UnknownValue(pub &'static str);

text_enum!(
    /// What an app is (SPEC §4). `app` was `ssh-app` before M9.6 (D38); [`Kind::from_input`]
    /// still accepts the old name.
    Kind { Mud => "mud", Bbs => "bbs", App => "app", Pubnix => "pubnix", Other => "other" }
);
text_enum!(Access { Open => "open", Guest => "guest", Registration => "registration" });
text_enum!(
    /// How people connect (SPEC §4, §11). `tcp` (M9.6, D38): a raw TCP app, `nc host port`.
    Protocol { Ssh => "ssh", Telnet => "telnet", TelnetTls => "telnet+tls", Tcp => "tcp" }
);

impl Kind {
    /// Parses a kind from user input (forms, CSV, URLs), accepting the pre-M9.6 name
    /// `ssh-app` for `app` so old files and links keep working.
    pub fn from_input(s: &str) -> Result<Kind, UnknownValue> {
        match s {
            "ssh-app" => Ok(Kind::App),
            other => other.parse(),
        }
    }

    /// How the kind is written for people (D53): `MUD`, `BBS`, `App`, `Pubnix`, `Other`.
    /// `as_str` stays the stored, URL and `data-kind` value.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Mud => "MUD",
            Kind::Bbs => "BBS",
            Kind::App => "App",
            Kind::Pubnix => "Pubnix",
            Kind::Other => "Other",
        }
    }
}

impl Protocol {
    /// How the protocol is written for people (D53), e.g. in the filter dropdown.
    pub fn label(self) -> &'static str {
        match self {
            Protocol::Ssh => "SSH",
            Protocol::Telnet => "Telnet",
            Protocol::TelnetTls => "Telnet + TLS",
            Protocol::Tcp => "TCP",
        }
    }
}

impl Access {
    /// The short form for the filter dropdown (D53); [`labels::access_label`] is the long one.
    pub fn label(self) -> &'static str {
        match self {
            Access::Open => "Open",
            Access::Guest => "Guest",
            Access::Registration => "Registration",
        }
    }
}

impl Status {
    /// Capitalized for people (D53).
    pub fn label(self) -> &'static str {
        match self {
            Status::Up => "Up",
            Status::Degraded => "Degraded",
            Status::Down => "Down",
            Status::Unknown => "Unknown",
        }
    }
}
text_enum!(
    /// Lifecycle state (SPEC §5).
    State { Verifying => "verifying", Live => "live", Rejected => "rejected", Dormant => "dormant", Hidden => "hidden" }
);
text_enum!(
    /// Health status of a live app (SPEC §5), separate from [`State`].
    Status { Up => "up", Degraded => "degraded", Down => "down", Unknown => "unknown" }
);

text_enum!(
    /// `checks.error_kind` (SPEC §4).
    ErrorKind {
        Timeout => "timeout",
        Refused => "refused",
        Dns => "dns",
        Unreachable => "unreachable",
        Tls => "tls",
        BadBanner => "bad_banner",
        BlockedAddress => "blocked_address",
        Other => "other",
    }
);
text_enum!(
    /// `app_status.tls_note`: certificate problems that don't fail liveness (§6.2).
    TlsNote { Untrusted => "untrusted", Expired => "expired", NameMismatch => "name-mismatch", Invalid => "invalid" }
);
text_enum!(
    /// Ownership claim methods (SPEC §9.2), in the order they're tried: the first match wins.
    ClaimMethod {
        Dns => "dns",
        Https => "https",
        Mssp => "mssp",
        SshBanner => "ssh-banner",
        SshIdent => "ssh-ident",
    }
);

impl Protocol {
    /// Port prefilled in forms and used when an import row leaves `port` empty. Raw TCP has
    /// no usual port: it must be given.
    pub fn default_port(self) -> Option<u16> {
        match self {
            Protocol::Ssh => Some(22),
            Protocol::Telnet => Some(23),
            Protocol::TelnetTls => Some(992),
            Protocol::Tcp => None,
        }
    }
}

/// Curated tags (SPEC §4). Extend here; there is no DB constraint on tag values.
pub const TAGS: &[&str] = &[
    "chat",
    "game",
    "art",
    "social",
    "roleplay",
    "fantasy",
    "sci-fi",
    "pvp",
    "newbie-friendly",
    "retro",
    "tool",
    "community",
    "other",
];

pub const MAX_TAGS: usize = 4;

/// Field length caps, in characters. Mirrored by CHECK constraints in the migration.
pub mod caps {
    pub const NAME: usize = 60;
    pub const TAGLINE: usize = 80;
    pub const DESCRIPTION: usize = 1000;
    pub const TERMINAL_NOTES: usize = 120;
    pub const SSH_USER: usize = 32;
    pub const URL: usize = 300;
    pub const SLUG: usize = 48;
    /// "Start here" curator's note (D31): always fits the terminal at 80 columns.
    pub const FEATURED_NOTE: usize = 32;
}

/// Current UTC time as unix seconds.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enums_round_trip() {
        for k in Kind::ALL {
            assert_eq!(k.as_str().parse::<Kind>().unwrap(), *k);
        }
        for p in Protocol::ALL {
            assert_eq!(p.as_str().parse::<Protocol>().unwrap(), *p);
        }
        for s in State::ALL {
            assert_eq!(s.as_str().parse::<State>().unwrap(), *s);
        }
        assert!("MUD".parse::<Kind>().is_err());
        assert_eq!(
            "telnet+tls".parse::<Protocol>().unwrap(),
            Protocol::TelnetTls
        );
    }

    #[test]
    fn default_ports() {
        assert_eq!(Protocol::Ssh.default_port(), Some(22));
        assert_eq!(Protocol::Telnet.default_port(), Some(23));
        assert_eq!(Protocol::TelnetTls.default_port(), Some(992));
        assert_eq!(
            Protocol::Tcp.default_port(),
            None,
            "raw TCP has no usual port"
        );
    }

    #[test]
    fn app_kind_and_its_old_name() {
        // D38: `ssh-app` became `app`; input in the old name still parses.
        assert_eq!(Kind::App.as_str(), "app");
        assert_eq!(Kind::from_input("app"), Ok(Kind::App));
        assert_eq!(Kind::from_input("ssh-app"), Ok(Kind::App));
        assert_eq!(Kind::from_input("mud"), Ok(Kind::Mud));
        assert!(Kind::from_input("sshapp").is_err());
        assert_eq!("tcp".parse::<Protocol>(), Ok(Protocol::Tcp));
    }
}
