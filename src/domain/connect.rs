//! Connect commands (SPEC §11). The command shown and copied must just work.

use super::Protocol;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connect {
    /// Text shown in the row.
    pub display: String,
    /// Text placed on the clipboard.
    pub copy: String,
    /// True for telnet+tls: not a shell command; shown with a TLS label and client hint.
    pub tls: bool,
    /// Private-connect form (SSH only, and not for apps that use the key as identity):
    /// shown and copied while the toggle is on (§11).
    pub private: Option<String>,
}

/// Options that stop the client offering public keys or forwarding the agent (§11).
pub const PRIVATE_OPTS: &str = "-o PubkeyAuthentication=no -o ForwardAgent=no";

pub const KEY_IDENTITY_NOTE: &str = "This app uses your SSH key as your identity";

pub const TLS_HINT: &str = "Use a MUD client with TLS (e.g. Mudlet, TinTin++)";

/// IPv6 literals need brackets in `user@host` and `host:port` forms.
fn host_for_display(host: &str) -> String {
    if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_string()
    }
}

pub fn command(
    protocol: Protocol,
    host: &str,
    port: u16,
    ssh_user: Option<&str>,
    uses_key_identity: bool,
) -> Connect {
    match protocol {
        Protocol::Ssh => {
            let mut target = String::new();
            if port != 22 {
                target.push_str(&format!("-p {port} "));
            }
            if let Some(u) = ssh_user {
                target.push_str(u);
                target.push('@');
            }
            // ssh accepts bare IPv6 literals (brackets only matter with user@ in some shells).
            target.push_str(host);
            let s = format!("ssh {target}");
            Connect {
                display: s.clone(),
                copy: s,
                tls: false,
                private: (!uses_key_identity).then(|| format!("ssh {PRIVATE_OPTS} {target}")),
            }
        }
        Protocol::Telnet => {
            let s = if port == 23 {
                format!("telnet {host}")
            } else {
                format!("telnet {host} {port}")
            };
            Connect {
                display: s.clone(),
                copy: s,
                tls: false,
                private: None,
            }
        }
        Protocol::TelnetTls => Connect {
            display: format!("{}:{port}", host_for_display(host)),
            copy: format!("{host} {port}"),
            tls: true,
            private: None,
        },
        // Raw TCP (D38): `nc host port`, always with the port (there's no usual one). `nc`
        // takes a bare IPv6 literal.
        Protocol::Tcp => {
            let s = format!("nc {host} {port}");
            Connect {
                display: s.clone(),
                copy: s,
                tls: false,
                private: None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ssh(host: &str, port: u16, user: Option<&str>) -> Connect {
        command(Protocol::Ssh, host, port, user, false)
    }

    #[test]
    fn ssh_forms() {
        assert_eq!(ssh("sdf.org", 22, Some("new")).copy, "ssh new@sdf.org");
        assert_eq!(ssh("tilde.town", 22, None).copy, "ssh tilde.town");
        assert_eq!(ssh("x.example", 2222, None).copy, "ssh -p 2222 x.example");
        assert_eq!(
            ssh("x.example", 2222, Some("guest")).copy,
            "ssh -p 2222 guest@x.example"
        );
    }

    #[test]
    fn private_connect_forms() {
        assert_eq!(
            ssh("sdf.org", 22, Some("new")).private.as_deref(),
            Some("ssh -o PubkeyAuthentication=no -o ForwardAgent=no new@sdf.org")
        );
        assert_eq!(
            ssh("x.example", 2222, Some("guest")).private.as_deref(),
            Some("ssh -o PubkeyAuthentication=no -o ForwardAgent=no -p 2222 guest@x.example")
        );
        // Apps that use the key as identity keep the plain command (§11).
        let kid = command(Protocol::Ssh, "chat.shazow.net", 22, None, true);
        assert_eq!(
            (kid.copy.as_str(), kid.private),
            ("ssh chat.shazow.net", None)
        );
        // Not an SSH command: no private form.
        assert_eq!(
            command(Protocol::Telnet, "aardmud.org", 23, None, false).private,
            None
        );
        assert_eq!(
            command(Protocol::TelnetTls, "mud.example", 992, None, false).private,
            None
        );
    }

    #[test]
    fn telnet_forms() {
        let t = |host: &str, port| command(Protocol::Telnet, host, port, None, false).copy;
        assert_eq!(t("aardmud.org", 23), "telnet aardmud.org");
        assert_eq!(
            t("discworld.starturtle.net", 4242),
            "telnet discworld.starturtle.net 4242"
        );
    }

    #[test]
    fn tcp_is_nc_with_the_port() {
        let c = command(Protocol::Tcp, "games.example", 7000, None, false);
        assert_eq!(
            (c.display.as_str(), c.copy.as_str(), c.tls, c.private),
            (
                "nc games.example 7000",
                "nc games.example 7000",
                false,
                None
            )
        );
        assert_eq!(
            command(Protocol::Tcp, "2001:db8::1", 23, None, false).copy,
            "nc 2001:db8::1 23",
            "the port is always given, even 23"
        );
    }

    #[test]
    fn telnet_tls_is_not_a_shell_command() {
        let c = command(Protocol::TelnetTls, "mud.example", 4443, None, false);
        assert_eq!(
            (c.display.as_str(), c.copy.as_str(), c.tls),
            ("mud.example:4443", "mud.example 4443", true)
        );
        assert_eq!(
            command(Protocol::TelnetTls, "2001:db8::1", 992, None, false).display,
            "[2001:db8::1]:992"
        );
    }
}
