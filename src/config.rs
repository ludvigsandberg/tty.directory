//! Configuration from environment variables (SPEC §3.4). Safe dev defaults for everything
//! except secrets; `serve` fails fast in prod if a required secret is missing.

use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Env {
    Dev,
    Prod,
}

/// A secret value whose `Debug` never prints the contents.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret<T>(pub T);

impl<T> fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub env: Env,
    pub base_url: String,
    pub http_addr: SocketAddr,
    pub ssh_addr: SocketAddr,
    pub telnet_addr: SocketAddr,
    pub db_path: PathBuf,
    /// `TTYD_DB_PATH` was set (environment or `.env`), not the default. Dev-only commands
    /// that write (`dev-login`) require it, so they never write to a default path.
    pub db_path_explicit: bool,
    pub ssh_host_key: PathBuf,
    /// 64 bytes. `None` until [`Config::ensure_serve_secrets`] (dev generates one).
    pub session_key: Option<Secret<[u8; 64]>>,
    pub github_client_id: Option<String>,
    pub github_client_secret: Option<Secret<String>>,
    pub admin_github_ids: Vec<i64>,
    pub probe_interval_secs: u64,
    pub meta_interval_secs: u64,
    pub probe_concurrency: usize,
    pub min_account_age_days: u64,
    pub crawler_contact_url: String,
    pub trusted_proxies: Vec<IpAddr>,
    pub self_ips: Vec<IpAddr>,
    /// `TTYD_BACKUP_MAX_AGE_HOURS`: when set, `/healthz` answers 503 once the nightly backup
    /// job hasn't verified every layer for this long (its `backups/verified` marker). Unset:
    /// no backup check (dev, or a server without the nightly job).
    pub backup_max_age_hours: Option<u64>,
    /// The nightly job's marker: `<db dir>/backups/verified` (`backup::verified_marker`).
    /// Only read, by `/healthz`.
    pub backup_marker: PathBuf,
    /// Dev only: serve the in-memory fake listing (`src/dev_fixture.rs`) with at least this
    /// many rows instead of the DB. `TTYD_DEV_FAKE_DATA=1` (base set) or e.g. `=500`.
    pub dev_fake_data: Option<usize>,
    /// Run the scheduler and probes. Default: off in dev, on in prod; never with fake data.
    pub probes: bool,
    /// How to reach the admin: an email address or http(s) URL. Required in prod.
    pub admin_contact: Option<Contact>,
    /// Submission and rate limits (§8, §14.3).
    pub limits: Limits,
    /// `TTYD_INDEXNOW_KEY` (D40): 8–128 of `[A-Za-z0-9-]`, served at `/<key>.txt`. Pings are
    /// sent only in prod with an https, non-localhost base URL (`crate::indexnow`).
    pub indexnow_key: Option<String>,
    /// 0.3.7 (D60): the self-hosted GoatCounter page views are reported to, server-side.
    /// All three of `TTYD_GOATCOUNTER_ADDR` (a loopback address), `TTYD_GOATCOUNTER_HOST` (its
    /// vhost) and `TTYD_GOATCOUNTER_TOKEN` (a "count" API key) or none.
    pub goatcounter: Option<GoatCounter>,
}

/// Where page views go (D60). The token is a secret: kept out of logs and the repo.
#[derive(Debug, Clone)]
pub struct GoatCounter {
    pub addr: SocketAddr,
    pub host: String,
    pub token: Secret<String>,
}

/// IndexNow's key format: 8 to 128 characters of `a-z`, `A-Z`, `0-9` and `-`.
pub fn valid_indexnow_key(k: &str) -> bool {
    (8..=128).contains(&k.len()) && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// §8 limits. Per user (counted in the DB) and per IP (in-memory token buckets, §14.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// `TTYD_LIMIT_SUBMISSIONS_PER_DAY`: submissions per user per 24 h.
    pub submissions_per_day: u32,
    /// `TTYD_LIMIT_VERIFYING`: apps a user may have in `verifying` at once.
    pub verifying: u32,
    /// `TTYD_LIMIT_SUBMIT_PER_HOUR`: submit attempts per IP per hour.
    pub submit_per_hour: u32,
    /// `TTYD_LIMIT_LIKE_PER_HOUR`: likes per IP per hour.
    pub like_per_hour: u32,
    /// `TTYD_LIMIT_LOGIN_PER_HOUR`: login starts per IP per hour.
    pub login_per_hour: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            submissions_per_day: 5,
            verifying: 3,
            submit_per_hour: 10,
            like_per_hour: 60,
            login_per_hour: 20,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Contact {
    Email(String),
    Url(String),
}

impl Contact {
    fn parse(raw: &str) -> Result<Contact> {
        let v = crate::sanitize::clean_line(raw);
        if let Ok(u) = url::Url::parse(&v)
            && matches!(u.scheme(), "http" | "https")
            && u.host_str().is_some()
        {
            return Ok(Contact::Url(u.to_string()));
        }
        let ok_email = v.len() <= 254
            && v.split_once('@').is_some_and(|(local, domain)| {
                !local.is_empty() && domain.contains('.') && !v.contains(char::is_whitespace)
            });
        if ok_email {
            return Ok(Contact::Email(v));
        }
        bail!("TTYD_ADMIN_CONTACT must be an email address or an http(s) URL, got {raw:?}")
    }

    /// Link target (`mailto:` for email).
    pub fn href(&self) -> String {
        match self {
            Contact::Email(e) => format!("mailto:{e}"),
            Contact::Url(u) => u.clone(),
        }
    }

    pub fn text(&self) -> &str {
        match self {
            Contact::Email(e) | Contact::Url(e) => e,
        }
    }
}

/// Parses a `.env` file: `KEY=value` lines; blank lines and `#` comments are skipped;
/// an optional `export ` prefix and matching single or double quotes around the value are
/// removed. No interpolation or escapes. Malformed lines are errors (with the line number,
/// never the value: it may be a secret).
pub fn parse_dotenv(text: &str) -> Result<std::collections::HashMap<String, String>> {
    let mut out = std::collections::HashMap::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((k, v)) = line.split_once('=') else {
            bail!(".env line {}: expected KEY=value", i + 1);
        };
        let k = k.trim();
        if k.is_empty() || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            bail!(".env line {}: {k:?} is not a variable name", i + 1);
        }
        let v = v.trim();
        let v = match (v.chars().next(), v.chars().last()) {
            (Some(q @ ('"' | '\'')), Some(e)) if v.len() >= 2 && e == q => &v[1..v.len() - 1],
            _ => v,
        };
        out.insert(k.to_string(), v.to_string());
    }
    Ok(out)
}

impl Config {
    /// The process environment, plus `./.env` for anything it doesn't set (dev convenience;
    /// variables set in the shell win). `.env` is ignored when the real environment says
    /// `TTYD_ENV=prod`: production gets its configuration from the service manager.
    pub fn from_env() -> Result<Self> {
        let prod = std::env::var("TTYD_ENV").is_ok_and(|v| v.trim() == "prod");
        let file = match std::fs::read_to_string(".env") {
            Ok(text) if !prod => parse_dotenv(&text)?,
            _ => Default::default(),
        };
        Self::from_lookup(|k| std::env::var(k).ok().or_else(|| file.get(k).cloned()))
    }

    /// Builds config from any key lookup (tests pass a map).
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let var = |k: &str| {
            get(k)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let parsed = |k: &str, default: &str| -> Result<String> {
            Ok(var(k).unwrap_or_else(|| default.to_string()))
        };

        let env = match var("TTYD_ENV").as_deref() {
            None | Some("dev") => Env::Dev,
            Some("prod") => Env::Prod,
            Some(other) => bail!("TTYD_ENV must be \"dev\" or \"prod\", got {other:?}"),
        };
        let base_url = parsed("TTYD_BASE_URL", "http://localhost:8080")?
            .trim_end_matches('/')
            .to_string();
        let addr = |k: &str, d: &str| -> Result<SocketAddr> {
            parsed(k, d)?
                .parse()
                .with_context(|| format!("{k} must be an address like 127.0.0.1:8080"))
        };
        let num = |k: &str, d: u64| -> Result<u64> {
            match var(k) {
                None => Ok(d),
                Some(v) => v
                    .parse()
                    .with_context(|| format!("{k} must be a non-negative integer")),
            }
        };
        let list = |k: &str| -> Vec<String> {
            var(k)
                .map(|v| {
                    v.split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default()
        };
        let ip_list = |k: &str| -> Result<Vec<IpAddr>> {
            list(k)
                .iter()
                .map(|s| {
                    s.parse()
                        .with_context(|| format!("{k}: {s:?} is not an IP address"))
                })
                .collect()
        };

        let session_key = match var("TTYD_SESSION_KEY") {
            None => None,
            Some(hex) => Some(Secret(
                decode_key(&hex)
                    .context("TTYD_SESSION_KEY must be 128 hex characters (64 bytes)")?,
            )),
        };

        let probe_concurrency = num("TTYD_PROBE_CONCURRENCY", 16)? as usize;
        if probe_concurrency == 0 {
            bail!("TTYD_PROBE_CONCURRENCY must be at least 1");
        }

        // Unset or "0" = off (the real DB). Any other value is a row count.
        let dev_fake_data = match var("TTYD_DEV_FAKE_DATA").as_deref() {
            None | Some("0") => None,
            Some(_) if env == Env::Prod => {
                bail!("TTYD_DEV_FAKE_DATA is not allowed when TTYD_ENV=prod")
            }
            Some(v) => Some(
                v.parse::<usize>()
                    .ok()
                    .filter(|n| (1..=10_000).contains(n))
                    .with_context(|| {
                        format!(
                            "TTYD_DEV_FAKE_DATA must be 0 (off) or a row count from 1 to 10000, got {v:?}"
                        )
                    })?,
            ),
        };

        let probes = match var("TTYD_PROBES").as_deref() {
            None => env == Env::Prod,
            Some("on") => true,
            Some("off") => false,
            Some(other) => bail!("TTYD_PROBES must be \"on\" or \"off\", got {other:?}"),
        };
        if probes && dev_fake_data.is_some() {
            bail!(
                "TTYD_PROBES=on can't be combined with TTYD_DEV_FAKE_DATA (fake rows are never probed); \
                 unset TTYD_DEV_FAKE_DATA or set it to 0"
            );
        }

        let admin_contact = var("TTYD_ADMIN_CONTACT")
            .map(|v| Contact::parse(&v))
            .transpose()?;

        let d = Limits::default();
        let limit = |k: &str, default: u32| -> Result<u32> {
            let v = num(k, u64::from(default))?;
            u32::try_from(v)
                .ok()
                .filter(|v| *v >= 1)
                .with_context(|| format!("{k} must be a number from 1 to {}", u32::MAX))
        };
        let limits = Limits {
            submissions_per_day: limit("TTYD_LIMIT_SUBMISSIONS_PER_DAY", d.submissions_per_day)?,
            verifying: limit("TTYD_LIMIT_VERIFYING", d.verifying)?,
            submit_per_hour: limit("TTYD_LIMIT_SUBMIT_PER_HOUR", d.submit_per_hour)?,
            like_per_hour: limit("TTYD_LIMIT_LIKE_PER_HOUR", d.like_per_hour)?,
            login_per_hour: limit("TTYD_LIMIT_LOGIN_PER_HOUR", d.login_per_hour)?,
        };

        let indexnow_key = match var("TTYD_INDEXNOW_KEY") {
            Some(k) if valid_indexnow_key(&k) => Some(k),
            Some(_) => bail!(
                "TTYD_INDEXNOW_KEY must be 8 to 128 characters of letters, digits and '-' (IndexNow's key format)"
            ),
            None => None,
        };
        let db_path = PathBuf::from(parsed("TTYD_DB_PATH", "./data/ttyd.sqlite")?);
        let goatcounter = match (
            var("TTYD_GOATCOUNTER_ADDR"),
            var("TTYD_GOATCOUNTER_HOST"),
            var("TTYD_GOATCOUNTER_TOKEN"),
        ) {
            (None, None, None) => None,
            (Some(a), Some(host), Some(token)) => {
                let addr: SocketAddr = a
                    .parse()
                    .with_context(|| format!("TTYD_GOATCOUNTER_ADDR: {a:?} is not ip:port"))?;
                if !addr.ip().is_loopback() {
                    bail!(
                        "TTYD_GOATCOUNTER_ADDR must be a loopback address (GoatCounter runs on this machine)"
                    );
                }
                if host.is_empty()
                    || !host
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
                {
                    bail!("TTYD_GOATCOUNTER_HOST must be a hostname");
                }
                if token.is_empty() || !token.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    bail!("TTYD_GOATCOUNTER_TOKEN must be letters and digits");
                }
                Some(GoatCounter {
                    addr,
                    host,
                    token: Secret(token),
                })
            }
            _ => bail!(
                "set all of TTYD_GOATCOUNTER_ADDR, TTYD_GOATCOUNTER_HOST and TTYD_GOATCOUNTER_TOKEN, or none"
            ),
        };

        Ok(Config {
            goatcounter,
            backup_marker: crate::backup::verified_marker(&db_path),
            indexnow_key,
            dev_fake_data,
            probes,
            admin_contact,
            limits,
            env,
            http_addr: addr("TTYD_HTTP_ADDR", "127.0.0.1:8080")?,
            ssh_addr: addr("TTYD_SSH_ADDR", "0.0.0.0:2222")?,
            telnet_addr: addr("TTYD_TELNET_ADDR", "0.0.0.0:2323")?,
            db_path,
            db_path_explicit: var("TTYD_DB_PATH").is_some(),
            ssh_host_key: PathBuf::from(parsed("TTYD_SSH_HOST_KEY", "./data/ssh_host_ed25519")?),
            session_key,
            github_client_id: var("TTYD_GITHUB_CLIENT_ID"),
            github_client_secret: var("TTYD_GITHUB_CLIENT_SECRET").map(Secret),
            admin_github_ids: list("TTYD_ADMIN_GITHUB_IDS")
                .iter()
                .map(|s| {
                    s.parse().with_context(|| {
                        format!("TTYD_ADMIN_GITHUB_IDS: {s:?} is not a numeric GitHub id")
                    })
                })
                .collect::<Result<_>>()?,
            probe_interval_secs: num("TTYD_PROBE_INTERVAL_SECS", 300)?,
            meta_interval_secs: num("TTYD_META_INTERVAL_SECS", 1800)?,
            probe_concurrency,
            min_account_age_days: num("TTYD_MIN_ACCOUNT_AGE_DAYS", 30)?,
            crawler_contact_url: var("TTYD_CRAWLER_CONTACT_URL")
                .unwrap_or_else(|| format!("{base_url}/about/crawler")),
            trusted_proxies: ip_list("TTYD_TRUSTED_PROXIES")?,
            self_ips: ip_list("TTYD_SELF_IPS")?,
            backup_max_age_hours: match (
                var("TTYD_BACKUP_MAX_AGE_HOURS"),
                num("TTYD_BACKUP_MAX_AGE_HOURS", 0)?,
            ) {
                (None, _) => None,
                (Some(_), 0) => bail!("TTYD_BACKUP_MAX_AGE_HOURS must be at least 1"),
                (Some(_), h) => Some(h),
            },
            base_url,
        })
    }

    /// Secrets needed by `serve`. Prod: all required. Dev: a random session key is generated
    /// (sessions won't survive restarts); GitHub login is simply unavailable without a client.
    pub fn ensure_serve_secrets(&mut self) -> Result<()> {
        let mut missing = Vec::new();
        if self.session_key.is_none() {
            match self.env {
                Env::Prod => missing.push("TTYD_SESSION_KEY"),
                Env::Dev => {
                    let mut key = [0u8; 64];
                    getrandom::fill(&mut key)
                        .map_err(|e| anyhow::anyhow!("generating session key: {e}"))?;
                    self.session_key = Some(Secret(key));
                }
            }
        }
        if self.env == Env::Prod {
            if self.github_client_id.is_none() {
                missing.push("TTYD_GITHUB_CLIENT_ID");
            }
            if self.github_client_secret.is_none() {
                missing.push("TTYD_GITHUB_CLIENT_SECRET");
            }
            if self.admin_contact.is_none() {
                missing.push("TTYD_ADMIN_CONTACT");
            }
        }
        if !missing.is_empty() {
            bail!(
                "missing required configuration in prod: {}",
                missing.join(", ")
            );
        }
        Ok(())
    }
}

fn decode_key(hex: &str) -> Result<[u8; 64]> {
    let bytes = hex.as_bytes();
    if bytes.len() != 128 {
        bail!("wrong length");
    }
    let nibble = |b: u8| -> Result<u8> {
        Ok(match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            b'A'..=b'F' => b - b'A' + 10,
            _ => bail!("not hex"),
        })
    };
    let mut key = [0u8; 64];
    for (i, pair) in bytes.chunks(2).enumerate() {
        key[i] = nibble(pair[0])? << 4 | nibble(pair[1])?;
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotenv_parsing() {
        let m = parse_dotenv(
            "# GitHub app\n\nTTYD_GITHUB_CLIENT_ID=abc123\nexport TTYD_PROBES = on\n\
             TTYD_BASE_URL=\"http://localhost:8080\"\nTTYD_ADMIN_CONTACT='me@example.org'\nEMPTY=\n",
        )
        .unwrap();
        assert_eq!(m["TTYD_GITHUB_CLIENT_ID"], "abc123");
        assert_eq!(m["TTYD_PROBES"], "on");
        assert_eq!(m["TTYD_BASE_URL"], "http://localhost:8080");
        assert_eq!(m["TTYD_ADMIN_CONTACT"], "me@example.org");
        assert_eq!(m["EMPTY"], "");
        // Errors name the line, never the value (it may be a secret).
        let e = parse_dotenv("A=1\nTTYD_GITHUB_CLIENT_SECRET hunter2\n")
            .unwrap_err()
            .to_string();
        assert!(e.contains("line 2") && !e.contains("hunter2"), "{e}");
        assert!(parse_dotenv("BAD KEY=1").is_err());
    }
    use std::collections::HashMap;

    fn cfg(pairs: &[(&str, &str)]) -> Result<Config> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Config::from_lookup(|k| map.get(k).cloned())
    }

    #[test]
    fn dev_defaults() {
        let c = cfg(&[]).unwrap();
        assert_eq!(c.env, Env::Dev);
        assert_eq!(c.http_addr.to_string(), "127.0.0.1:8080");
        assert_eq!(c.ssh_addr.port(), 2222);
        assert_eq!(c.telnet_addr.port(), 2323);
        assert_eq!(c.probe_interval_secs, 300);
        assert_eq!(c.crawler_contact_url, "http://localhost:8080/about/crawler");
        assert!(c.trusted_proxies.is_empty() && c.self_ips.is_empty());
    }

    #[test]
    fn parses_lists() {
        let c = cfg(&[
            ("TTYD_ADMIN_GITHUB_IDS", "1, 42 ,"),
            ("TTYD_TRUSTED_PROXIES", "127.0.0.1,::1"),
            ("TTYD_SELF_IPS", "203.0.113.5"),
            ("TTYD_BASE_URL", "https://tty.directory/"),
        ])
        .unwrap();
        assert_eq!(c.admin_github_ids, [1, 42]);
        assert_eq!(c.trusted_proxies.len(), 2);
        assert_eq!(c.self_ips.len(), 1);
        assert_eq!(c.crawler_contact_url, "https://tty.directory/about/crawler");
    }

    #[test]
    fn rejects_bad_values() {
        assert!(cfg(&[("TTYD_ENV", "production")]).is_err());
        assert!(cfg(&[("TTYD_ADMIN_GITHUB_IDS", "octocat")]).is_err());
        assert!(cfg(&[("TTYD_TRUSTED_PROXIES", "localhost")]).is_err());
        assert!(cfg(&[("TTYD_SESSION_KEY", "abcd")]).is_err());
        assert!(cfg(&[("TTYD_PROBE_CONCURRENCY", "0")]).is_err());
    }

    #[test]
    fn prod_requires_secrets() {
        let mut c = cfg(&[("TTYD_ENV", "prod")]).unwrap();
        let err = c.ensure_serve_secrets().unwrap_err().to_string();
        assert!(
            err.contains("TTYD_SESSION_KEY")
                && err.contains("TTYD_GITHUB_CLIENT_SECRET")
                && err.contains("TTYD_ADMIN_CONTACT"),
            "{err}"
        );

        let key = "ab".repeat(64);
        let mut c = cfg(&[
            ("TTYD_ENV", "prod"),
            ("TTYD_SESSION_KEY", &key),
            ("TTYD_GITHUB_CLIENT_ID", "id"),
            ("TTYD_GITHUB_CLIENT_SECRET", "s3cret"),
            ("TTYD_ADMIN_CONTACT", "admin@tty.directory"),
        ])
        .unwrap();
        c.ensure_serve_secrets().unwrap();
        assert_eq!(c.session_key.as_ref().unwrap().0[0], 0xab);
        assert!(!format!("{c:?}").contains("s3cret"));
    }

    #[test]
    fn admin_contact_email_or_url() {
        let c = cfg(&[("TTYD_ADMIN_CONTACT", " admin@tty.directory ")]).unwrap();
        let contact = c.admin_contact.unwrap();
        assert_eq!(contact, Contact::Email("admin@tty.directory".into()));
        assert_eq!(contact.href(), "mailto:admin@tty.directory");
        let c = cfg(&[("TTYD_ADMIN_CONTACT", "https://tty.directory/contact")]).unwrap();
        assert_eq!(
            c.admin_contact.unwrap().href(),
            "https://tty.directory/contact"
        );
        for bad in [
            "admin",
            "javascript:alert(1)",
            "a@b",
            "ftp://x.example",
            "a b@c.de",
        ] {
            assert!(
                cfg(&[("TTYD_ADMIN_CONTACT", bad)]).is_err(),
                "{bad} should be rejected"
            );
        }
        // Dev doesn't need one.
        assert!(cfg(&[]).unwrap().admin_contact.is_none());
    }

    #[test]
    fn fake_data_is_dev_only() {
        assert_eq!(cfg(&[]).unwrap().dev_fake_data, None);
        assert_eq!(
            cfg(&[("TTYD_DEV_FAKE_DATA", "500")]).unwrap().dev_fake_data,
            Some(500)
        );
        assert!(cfg(&[("TTYD_DEV_FAKE_DATA", "yes")]).is_err());
        // "0" means off, and then probes may be on.
        assert_eq!(
            cfg(&[("TTYD_DEV_FAKE_DATA", "0")]).unwrap().dev_fake_data,
            None
        );
        assert!(
            cfg(&[("TTYD_DEV_FAKE_DATA", "0"), ("TTYD_PROBES", "on")])
                .unwrap()
                .probes
        );
        assert!(cfg(&[("TTYD_DEV_FAKE_DATA", "-1")]).is_err());
        let err = cfg(&[("TTYD_ENV", "prod"), ("TTYD_DEV_FAKE_DATA", "1")]).unwrap_err();
        assert!(err.to_string().contains("not allowed"), "{err}");
    }

    #[test]
    fn probes_default_off_in_dev_on_in_prod() {
        assert!(!cfg(&[]).unwrap().probes);
        assert!(cfg(&[("TTYD_PROBES", "on")]).unwrap().probes);
        assert!(cfg(&[("TTYD_ENV", "prod")]).unwrap().probes);
        assert!(
            !cfg(&[("TTYD_ENV", "prod"), ("TTYD_PROBES", "off")])
                .unwrap()
                .probes
        );
        assert!(cfg(&[("TTYD_PROBES", "yes")]).is_err());
        assert!(cfg(&[("TTYD_PROBES", "on"), ("TTYD_DEV_FAKE_DATA", "1")]).is_err());
        assert!(!cfg(&[("TTYD_DEV_FAKE_DATA", "1")]).unwrap().probes);
    }

    #[test]
    fn dev_generates_session_key() {
        let mut c = cfg(&[]).unwrap();
        c.ensure_serve_secrets().unwrap();
        assert!(c.session_key.is_some());
    }
}
