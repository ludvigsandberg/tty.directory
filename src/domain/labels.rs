//! Display labels shared by the web pages and the terminal interface, so both say the
//! same thing. Pure.

use super::{Access, TlsNote};

pub fn access_label(a: Access) -> &'static str {
    match a {
        Access::Open => "Open: just connect",
        Access::Guest => "Guest login available",
        Access::Registration => "Account required",
    }
}

/// Why one check failed, in plain words (the submission status page, §8).
pub fn check_failure(kind: Option<super::ErrorKind>) -> &'static str {
    use super::ErrorKind as K;
    match kind {
        Some(K::Timeout) => "the connection timed out",
        Some(K::Refused) => "the connection was refused",
        Some(K::Dns) => "the name couldn't be looked up",
        Some(K::Unreachable) => "the host is unreachable",
        Some(K::Tls) => "the TLS handshake failed",
        Some(K::BadBanner) => "it answered, but not with an SSH greeting",
        Some(K::BlockedAddress) => "the address isn't allowed",
        Some(K::Other) | None => "it couldn't be reached",
    }
}

/// The `Users` line in details (D32). The only place "multi-user" appears in user-facing
/// copy: it describes the `multi_user` flag.
pub fn users_label(multi_user: bool) -> &'static str {
    if multi_user {
        "Multi-user"
    } else {
        "Single-user"
    }
}

pub fn tls_note_label(n: TlsNote) -> &'static str {
    match n {
        TlsNote::Untrusted => "certificate is self-signed or from an unknown issuer",
        TlsNote::Expired => "certificate is expired or not yet valid",
        TlsNote::NameMismatch => "certificate is for a different name",
        TlsNote::Invalid => "certificate didn't validate",
    }
}

/// An http(s) URL safe to show as a link, else `None` (MSSP WEBSITE is untrusted, D18).
pub fn safe_url(u: &str) -> Option<String> {
    let parsed = url::Url::parse(u).ok()?;
    (matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some())
        .then(|| parsed.to_string())
}

/// `https://example.org/` → `example.org`.
pub fn short_url(u: &str) -> String {
    let s = u
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    s.strip_suffix('/').unwrap_or(s).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(
            safe_url("https://aardwolf.com").as_deref(),
            Some("https://aardwolf.com/")
        );
        assert_eq!(safe_url("javascript:alert(1)"), None);
        assert_eq!(safe_url("ftp://x.example/"), None);
        assert_eq!(short_url("https://aardwolf.com/"), "aardwolf.com");
        assert_eq!(short_url("http://x.example/a/"), "x.example/a");
    }
}
