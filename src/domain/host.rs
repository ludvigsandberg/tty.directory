//! Host normalization (D17): lowercase, trailing dot stripped, IDN → punycode.
//! IP literals are rendered in canonical form (IPv6 without brackets).
//!
//! This is syntax only. Policy (localhost, private ranges, …) lives in `net_guard`.

use std::net::IpAddr;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HostError {
    #[error("the host is empty")]
    Empty,
    #[error("the host isn't a valid hostname or IP address")]
    Invalid,
    #[error("the host is too long")]
    TooLong,
}

/// A normalized host: either a canonical IP literal or a lowercase ASCII (punycode) name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Host {
    Ip(IpAddr),
    Name(String),
}

impl Host {
    pub fn as_string(&self) -> String {
        match self {
            Host::Ip(ip) => ip.to_string(),
            Host::Name(n) => n.clone(),
        }
    }
}

pub fn normalize(raw: &str) -> Result<Host, HostError> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(HostError::Empty);
    }
    let unbracketed = s
        .strip_prefix('[')
        .and_then(|t| t.strip_suffix(']'))
        .unwrap_or(s);
    if let Ok(ip) = unbracketed.parse::<IpAddr>() {
        return Ok(Host::Ip(ip));
    }
    if s.contains(['[', ']', ':', '/', '@', ' ']) {
        return Err(HostError::Invalid);
    }
    let s = s.strip_suffix('.').unwrap_or(s);
    // domain_to_ascii lowercases, maps (UTS #46) and punycode-encodes non-ASCII labels.
    let ascii = idna::domain_to_ascii(s).map_err(|_| HostError::Invalid)?;
    if ascii.is_empty() {
        return Err(HostError::Empty);
    }
    if ascii.len() > 253 {
        return Err(HostError::TooLong);
    }
    let labels: Vec<&str> = ascii.split('.').collect();
    for label in &labels {
        let ok = !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !ok {
            return Err(HostError::Invalid);
        }
    }
    // An all-numeric final label means a malformed IP (e.g. "1.2.3"), not a hostname.
    if labels
        .last()
        .is_some_and(|l| l.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(HostError::Invalid);
    }
    Ok(Host::Name(ascii))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(s: &str) -> String {
        match normalize(s).unwrap() {
            Host::Name(n) => n,
            Host::Ip(ip) => panic!("unexpected ip {ip}"),
        }
    }

    #[test]
    fn lowercases_and_strips_dot() {
        assert_eq!(name("  AardMUD.org. "), "aardmud.org");
    }

    #[test]
    fn idn_to_punycode() {
        assert_eq!(name("bücher.example"), "xn--bcher-kva.example");
        assert_eq!(name("BÜCHER.example"), "xn--bcher-kva.example");
    }

    #[test]
    fn ip_literals() {
        assert_eq!(normalize("192.0.2.1").unwrap().as_string(), "192.0.2.1");
        assert_eq!(
            normalize("[2001:DB8::1]").unwrap().as_string(),
            "2001:db8::1"
        );
        assert_eq!(
            normalize("2001:0db8:0::1").unwrap().as_string(),
            "2001:db8::1"
        );
    }

    #[test]
    fn rejects_garbage() {
        for bad in [
            "",
            " ",
            "a..b",
            "-a.com",
            "a-.com",
            "a_b.com",
            "host:22",
            "http://x.com",
            "1.2.3",
            "a b",
            "u@h",
        ] {
            assert!(normalize(bad).is_err(), "{bad:?} should be invalid");
        }
        assert_eq!(
            normalize(&format!("{}.com", "a".repeat(64))),
            Err(HostError::Invalid)
        );
    }
}
