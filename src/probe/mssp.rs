//! MSSP (Mud Server Status Protocol, telnet option 70) probe and parser (SPEC §6.3).
//!
//! On `IAC WILL MSSP` we reply `IAC DO MSSP` and read
//! `IAC SB MSSP (MSSP_VAR name (MSSP_VAL value)+)+ IAC SE`. Every other option is refused.
//! If no `WILL MSSP` arrives within the window (4 s), the app is skipped quietly; data the
//! server sends first (a login banner) is read and ignored meanwhile. All values are
//! untrusted: sanitized and capped at 200 chars.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::{Instant, timeout_at};

use crate::domain::{ErrorKind, Protocol};
use crate::net_guard::{Guard, Resolve, classify_io, connect_tcp, connect_tls};
use crate::probe::telnet_proto::{Event, Negotiator, Parser};
use crate::sanitize::{clean_line, truncate_chars};

pub const OPT_MSSP: u8 = 70;
const MSSP_VAR: u8 = 1;
const MSSP_VAL: u8 = 2;

pub const VALUE_MAX: usize = 200;
const NAME_MAX: usize = 64;
const MAX_VARS: usize = 256;
/// Sanity range for PLAYERS (flag 2): values outside it are ignored and logged.
pub const PLAYERS_MAX: i64 = 100_000;

/// Parses an MSSP subnegotiation payload into `NAME → [values]`. Names are uppercased;
/// names and values are sanitized and capped. Bytes before the first MSSP_VAR, names with
/// no values, and anything beyond [`MAX_VARS`] are ignored. Invalid UTF-8 is replaced.
pub fn parse(payload: &[u8]) -> BTreeMap<String, Vec<String>> {
    #[derive(PartialEq)]
    enum Part {
        None,
        Name,
        Value,
    }
    let mut vars: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut name: Vec<u8> = Vec::new();
    let mut val: Vec<u8> = Vec::new();
    let mut part = Part::None;
    let mut current: Option<String> = None;

    let clean = |bytes: &[u8], max: usize| {
        truncate_chars(&clean_line(&String::from_utf8_lossy(bytes)), max).to_string()
    };
    let finish_value =
        |current: &Option<String>, val: &mut Vec<u8>, vars: &mut BTreeMap<String, Vec<String>>| {
            if let Some(n) = current
                && (vars.contains_key(n) || vars.len() < MAX_VARS)
            {
                vars.entry(n.clone())
                    .or_default()
                    .push(clean(val, VALUE_MAX));
            }
            val.clear();
        };

    for &b in payload {
        match b {
            MSSP_VAR => {
                if part == Part::Value {
                    finish_value(&current, &mut val, &mut vars);
                }
                name.clear();
                part = Part::Name;
            }
            MSSP_VAL => {
                match part {
                    Part::Name => {
                        let n = clean(&name, NAME_MAX).to_ascii_uppercase();
                        current = (!n.is_empty()).then_some(n);
                    }
                    Part::Value => finish_value(&current, &mut val, &mut vars),
                    Part::None => {}
                }
                if part != Part::None {
                    part = Part::Value;
                }
            }
            _ => match part {
                Part::Name => name.push(b),
                Part::Value => val.push(b),
                Part::None => {}
            },
        }
    }
    if part == Part::Value {
        finish_value(&current, &mut val, &mut vars);
    }
    vars
}

/// The MSSP fields tty.directory stores (SPEC §6.3), plus the full set.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Meta {
    pub players: Option<i64>,
    /// A PLAYERS value outside 0–100,000 that was ignored (for the warning log).
    pub players_rejected: Option<String>,
    pub uptime: Option<i64>,
    pub name: Option<String>,
    pub codebase: Option<String>,
    pub genre: Option<String>,
    pub website: Option<String>,
    pub raw: BTreeMap<String, Vec<String>>,
}

impl Meta {
    pub fn from_vars(raw: BTreeMap<String, Vec<String>>) -> Meta {
        let first = |k: &str| {
            raw.get(k)
                .and_then(|v| v.iter().find(|s| !s.is_empty()))
                .cloned()
        };
        let int = |k: &str| first(k).and_then(|s| s.trim().parse::<i64>().ok());
        let (players, players_rejected) = match first("PLAYERS") {
            None => (None, None),
            Some(s) => match s.trim().parse::<i64>() {
                Ok(n) if (0..=PLAYERS_MAX).contains(&n) => (Some(n), None),
                _ => (None, Some(s)),
            },
        };
        Meta {
            players,
            players_rejected,
            uptime: int("UPTIME").filter(|t| *t > 0),
            name: first("NAME"),
            codebase: first("CODEBASE"),
            genre: first("GENRE"),
            website: first("WEBSITE"),
            raw,
        }
    }

    pub fn raw_json(&self) -> String {
        serde_json::to_string(&self.raw).unwrap_or_else(|_| "{}".into())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetaOutcome {
    Mssp(Meta),
    /// The server didn't offer MSSP within the window (or never finished sending it).
    NoMssp,
    Failed(ErrorKind, String),
}

#[derive(Debug, Clone, Copy)]
pub struct MetaTimeouts {
    /// How long to wait for `IAC WILL MSSP` (§6.3: 4 s).
    pub offer: Duration,
    /// After `DO MSSP`, how long to wait for the subnegotiation.
    pub data: Duration,
    /// How long a screen capture reads (D46: [`CAPTURE_WINDOW`]).
    pub capture: Duration,
}

impl Default for MetaTimeouts {
    fn default() -> Self {
        MetaTimeouts {
            offer: Duration::from_secs(4),
            data: Duration::from_secs(3),
            capture: CAPTURE_WINDOW,
        }
    }
}

/// How long a capture reads an app's first screen (D46).
pub const CAPTURE_WINDOW: Duration = Duration::from_secs(4);
/// Most bytes a capture keeps.
pub const CAPTURE_MAX: usize = crate::preview::MAX_INPUT;

/// Connects (through `net_guard`), negotiates and reads MSSP. telnet and telnet+tls only.
pub async fn probe<R: Resolve>(
    guard: &Guard<R>,
    protocol: Protocol,
    host: &str,
    port: u16,
    t: MetaTimeouts,
) -> MetaOutcome {
    probe_with_capture(guard, protocol, host, port, t, true, false)
        .await
        .0
}

/// The meta probe with an optional screen capture (D46): `mssp` asks for MSSP (telnet and
/// telnet+tls), `capture` keeps the text the server sends in the first
/// [`CAPTURE_WINDOW`]. Nothing is ever sent except the telnet negotiation replies MSSP
/// already uses (accept MSSP, refuse every other option); raw TCP apps (D38) get nothing
/// at all: they're only read from. The captured bytes are `None` when no connection was
/// made, else what arrived (telnet commands already removed), at most [`CAPTURE_MAX`].
pub async fn probe_with_capture<R: Resolve>(
    guard: &Guard<R>,
    protocol: Protocol,
    host: &str,
    port: u16,
    t: MetaTimeouts,
    mssp: bool,
    capture: bool,
) -> (MetaOutcome, Option<Vec<u8>>) {
    let p = probe_full(guard, protocol, host, port, t, mssp, capture).await;
    (p.outcome, p.screen)
}

/// Everything one meta connection showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaProbe {
    pub outcome: MetaOutcome,
    /// The captured bytes (see [`probe_with_capture`]).
    pub screen: Option<Vec<u8>>,
    /// telnet and telnet+tls (D48): the options the server offered (`WILL` or `DO`), all of
    /// which but MSSP we refused. `None` when no telnet session took place.
    pub options: Option<BTreeSet<u8>>,
}

/// [`probe_with_capture`], plus the telnet options the server offered (D48).
pub async fn probe_full<R: Resolve>(
    guard: &Guard<R>,
    protocol: Protocol,
    host: &str,
    port: u16,
    t: MetaTimeouts,
    mssp: bool,
    capture: bool,
) -> MetaProbe {
    let fail = |outcome| MetaProbe {
        outcome,
        screen: None,
        options: None,
    };
    let telnet = matches!(protocol, Protocol::Telnet | Protocol::TelnetTls);
    let mssp = mssp && telnet;
    // SSH apps are never connected to here; raw TCP only to capture.
    if protocol == Protocol::Ssh || !(mssp || capture) {
        return fail(MetaOutcome::NoMssp);
    }
    let start = Instant::now();
    let connect_deadline = start + t.offer;
    let target = match timeout_at(connect_deadline, guard.validate(host, port)).await {
        Err(_) => {
            return fail(MetaOutcome::Failed(
                ErrorKind::Dns,
                "DNS lookup timed out".into(),
            ));
        }
        Ok(Err(e)) => return fail(MetaOutcome::Failed(e.kind(), e.to_string())),
        Ok(Ok(v)) => v,
    };
    let tcp = match connect_tcp(&target, connect_deadline).await {
        Ok(s) => s,
        Err(e) => return fail(MetaOutcome::Failed(e.kind, e.detail)),
    };
    match protocol {
        Protocol::Telnet => session(tcp, start, t, mssp, capture).await,
        Protocol::TelnetTls => match connect_tls(tcp, &target, connect_deadline).await {
            Ok((tls, _)) => session(tls, start, t, mssp, capture).await,
            Err(e) => fail(MetaOutcome::Failed(e.kind, e.detail)),
        },
        Protocol::Tcp => MetaProbe {
            outcome: MetaOutcome::NoMssp,
            screen: Some(read_only(tcp, start + t.capture).await),
            options: None,
        },
        Protocol::Ssh => unreachable!("returned above"),
    }
}

/// Raw TCP (D38): reads until `until` and never writes a byte.
async fn read_only<S: AsyncRead + Unpin>(mut s: S, until: Instant) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    while out.len() < CAPTURE_MAX {
        match timeout_at(until, s.read(&mut buf)).await {
            Ok(Ok(n)) if n > 0 => out.extend_from_slice(&buf[..n.min(CAPTURE_MAX - out.len())]),
            _ => break,
        }
    }
    out
}

async fn session<S: AsyncRead + AsyncWrite + Unpin>(
    mut s: S,
    start: Instant,
    t: MetaTimeouts,
    mssp: bool,
    capture: bool,
) -> MetaProbe {
    let mut offered: BTreeSet<u8> = BTreeSet::new();
    let mut parser = Parser::default();
    let accept: &[u8] = if mssp { &[OPT_MSSP] } else { &[] };
    let mut neg = Negotiator::new(accept, &[]);
    // MSSP: until the offer window ends, or the data window after `DO MSSP`. Capture:
    // until CAPTURE_WINDOW. The session lasts as long as either still runs.
    let mut mssp_until = mssp.then_some(start + t.offer);
    let capture_until = capture.then_some(start + t.capture);
    let mut found: Option<MetaOutcome> = None;
    let mut screen: Vec<u8> = Vec::new();
    let mut buf = [0u8; 4096];
    let mut events = Vec::new();
    loop {
        let Some(deadline) = [mssp_until, capture_until].into_iter().flatten().max() else {
            break;
        };
        let n = match timeout_at(deadline, s.read(&mut buf)).await {
            Err(_) | Ok(Ok(0)) => break,
            Ok(Ok(n)) => n,
            Ok(Err(e)) => {
                if found.is_none() && screen.is_empty() {
                    found = Some(MetaOutcome::Failed(classify_io(&e), e.to_string()));
                }
                break;
            }
        };
        events.clear();
        parser.feed(&buf[..n], &mut events);
        let mut reply: Vec<u8> = Vec::new();
        for ev in &events {
            if let Event::Will(o) | Event::Do(o) = ev {
                offered.insert(*o);
            }
            match ev {
                Event::Data(d) if capture => {
                    let room = CAPTURE_MAX.saturating_sub(screen.len());
                    screen.extend_from_slice(&d[..d.len().min(room)]);
                }
                Event::Subneg(OPT_MSSP, payload) if mssp && found.is_none() => {
                    found = Some(MetaOutcome::Mssp(Meta::from_vars(parse(payload))));
                    mssp_until = None;
                }
                Event::SubnegTooLong(OPT_MSSP) if mssp && found.is_none() => {
                    found = Some(MetaOutcome::Failed(
                        ErrorKind::Other,
                        "MSSP data exceeded 16 KB".into(),
                    ));
                    mssp_until = None;
                }
                _ => {
                    if let Some(r) = neg.respond(ev) {
                        reply.extend_from_slice(&r);
                        if mssp && found.is_none() && *ev == Event::Will(OPT_MSSP) {
                            // Offer accepted: give the server time to send the data.
                            mssp_until = Some(Instant::now() + t.data);
                        }
                    }
                }
            }
        }
        if found.is_some() && capture_until.is_none() {
            break;
        }
        if !reply.is_empty() {
            let until = [mssp_until, capture_until]
                .into_iter()
                .flatten()
                .max()
                .unwrap_or_else(Instant::now);
            if timeout_at(until, s.write_all(&reply)).await.is_err() {
                break;
            }
        }
        if mssp_until.is_some_and(|u| Instant::now() >= u) {
            mssp_until = None;
        }
    }
    let _ = timeout_at(Instant::now() + Duration::from_millis(200), s.shutdown()).await;
    MetaProbe {
        outcome: found.unwrap_or(MetaOutcome::NoMssp),
        screen: capture.then_some(screen),
        options: Some(offered),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::liveness::tests::{guard, hold, server};
    use crate::probe::telnet_proto::{DO, DONT, IAC, SB, SE, WILL, WONT};

    fn payload(vars: &[(&str, &[&str])]) -> Vec<u8> {
        let mut p = Vec::new();
        for (n, vals) in vars {
            p.push(MSSP_VAR);
            p.extend_from_slice(n.as_bytes());
            for v in *vals {
                p.push(MSSP_VAL);
                p.extend_from_slice(v.as_bytes());
            }
        }
        p
    }

    #[test]
    fn parses_vars_and_multiple_values() {
        let v = parse(&payload(&[
            ("NAME", &["Aardwolf"]),
            ("PLAYERS", &["212"]),
            ("PORT", &["23", "4000"]),
            ("codebase", &["Custom"]),
        ]));
        assert_eq!(v["NAME"], ["Aardwolf"]);
        assert_eq!(v["PLAYERS"], ["212"]);
        assert_eq!(v["PORT"], ["23", "4000"]);
        assert_eq!(v["CODEBASE"], ["Custom"], "names are uppercased");
    }

    #[test]
    fn garbage_and_edge_cases() {
        assert!(parse(b"").is_empty());
        assert!(parse(b"garbage without markers").is_empty());
        // Leading junk, a name without values, an empty name: ignored.
        let mut p = b"junk".to_vec();
        p.extend(payload(&[
            ("NOVALUE", &[]),
            ("", &["x"]),
            ("GENRE", &["Fantasy"]),
        ]));
        let v = parse(&p);
        assert_eq!(v.len(), 1, "{v:?}");
        assert_eq!(v["GENRE"], ["Fantasy"]);
        // Truncated payload: the last value still counts.
        let mut p = payload(&[("NAME", &["Discworld"])]);
        p.extend([MSSP_VAR, b'P', b'L']);
        assert_eq!(parse(&p).len(), 1);
    }

    #[test]
    fn values_are_sanitized_and_capped() {
        let evil = format!("\u{1b}[31mRed\u{202e}{}", "x".repeat(500));
        let v = parse(&payload(&[("NAME", &[evil.as_str()])]));
        let name = &v["NAME"][0];
        assert!(name.starts_with("Red") && !name.contains('\u{1b}') && !name.contains('\u{202e}'));
        assert_eq!(name.chars().count(), VALUE_MAX);
        // Invalid UTF-8 doesn't break parsing.
        let mut p = vec![MSSP_VAR];
        p.extend(b"NAME");
        p.extend([MSSP_VAL, 0xff, b'o', b'k']);
        assert_eq!(parse(&p)["NAME"], ["\u{fffd}ok"]);
    }

    #[test]
    fn too_many_vars_are_capped() {
        let names: Vec<String> = (0..400).map(|i| format!("V{i}")).collect();
        let vars: Vec<(&str, &[&str])> = names.iter().map(|n| (n.as_str(), &["1"][..])).collect();
        assert_eq!(parse(&payload(&vars)).len(), MAX_VARS);
    }

    #[test]
    fn meta_extraction_and_players_range() {
        let m = Meta::from_vars(parse(&payload(&[
            ("PLAYERS", &["212"]),
            ("UPTIME", &["1732000000"]),
            ("NAME", &["Aardwolf"]),
            ("CODEBASE", &["ROM"]),
            ("GENRE", &["Fantasy"]),
            ("WEBSITE", &["https://www.aardwolf.com"]),
        ])));
        assert_eq!(m.players, Some(212));
        assert_eq!(m.uptime, Some(1_732_000_000));
        assert_eq!(m.name.as_deref(), Some("Aardwolf"));
        assert_eq!(m.website.as_deref(), Some("https://www.aardwolf.com"));
        assert!(m.raw_json().contains("\"CODEBASE\":[\"ROM\"]"));

        for (bad, expect_rejected) in [
            ("-1", true),
            ("100001", true),
            ("lots", true),
            ("100000", false),
            ("0", false),
        ] {
            let m = Meta::from_vars(parse(&payload(&[("PLAYERS", &[bad])])));
            assert_eq!(m.players_rejected.is_some(), expect_rejected, "{bad}");
            assert_eq!(m.players.is_some(), !expect_rejected, "{bad}");
        }
    }

    /// A fake MUD: optional banner, then (optionally) offers MSSP and answers DO MSSP.
    async fn mud(banner: &'static [u8], offer: bool, data: Vec<u8>) -> u16 {
        let data = std::sync::Arc::new(data);
        server(move |mut s| {
            let data = data.clone();
            async move {
                let _ = s.write_all(banner).await;
                // Other negotiation the probe must refuse: WILL MCCP2, DO NAWS.
                let _ = s.write_all(&[IAC, WILL, 86, IAC, DO, 31]).await;
                if offer {
                    let _ = s.write_all(&[IAC, WILL, OPT_MSSP]).await;
                }
                let mut got = Vec::new();
                let mut b = [0u8; 64];
                let until = tokio::time::Instant::now() + Duration::from_secs(2);
                while let Ok(Ok(n)) = tokio::time::timeout_at(until, s.read(&mut b)).await {
                    if n == 0 {
                        return;
                    }
                    got.extend_from_slice(&b[..n]);
                    if got.windows(3).any(|w| w == [IAC, DO, OPT_MSSP]) {
                        let mut sb = vec![IAC, SB, OPT_MSSP];
                        sb.extend(data.iter());
                        sb.extend([IAC, SE]);
                        let _ = s.write_all(&sb).await;
                        hold(s, 1).await;
                        return;
                    }
                }
            }
        })
        .await
    }

    const FAST: MetaTimeouts = MetaTimeouts {
        offer: Duration::from_millis(600),
        data: Duration::from_millis(600),
        capture: Duration::from_millis(800),
    };

    #[tokio::test]
    async fn reads_mssp_after_banner() {
        let port = mud(
            b"Welcome to Example MUD!\r\nBy what name do you wish to be known? ",
            true,
            payload(&[("PLAYERS", &["42"]), ("NAME", &["Example"])]),
        )
        .await;
        match probe(&guard(), Protocol::Telnet, "127.0.0.1", port, FAST).await {
            MetaOutcome::Mssp(m) => {
                assert_eq!((m.players, m.name.as_deref()), (Some(42), Some("Example")))
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn records_the_options_the_server_offered() {
        // The fake MUD sends WILL MCCP2, DO NAWS and WILL MSSP.
        let port = mud(b"Hi\r\n", true, payload(&[("NAME", &["X"])])).await;
        let p = probe_full(
            &guard(),
            Protocol::Telnet,
            "127.0.0.1",
            port,
            FAST,
            true,
            false,
        )
        .await;
        assert!(matches!(p.outcome, MetaOutcome::Mssp(_)), "{p:?}");
        let names = crate::db::identity::telnet_options_value(&p.options.unwrap());
        assert_eq!(names, "MCCP2,MSSP,NAWS");
        // Without MSSP the other offers still count; no connection is none.
        let port = mud(b"Hi\r\n", false, vec![]).await;
        let p = probe_full(
            &guard(),
            Protocol::Telnet,
            "127.0.0.1",
            port,
            FAST,
            true,
            false,
        )
        .await;
        assert_eq!(p.options.map(|o| o.len()), Some(2), "MCCP2 and NAWS");
        let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        let p = probe_full(
            &guard(),
            Protocol::Telnet,
            "127.0.0.1",
            port,
            FAST,
            true,
            false,
        )
        .await;
        assert_eq!(p.options, None);
    }

    #[tokio::test]
    async fn no_offer_is_skipped_quietly() {
        let port = mud(b"Welcome!\r\n", false, vec![]).await;
        assert_eq!(
            probe(&guard(), Protocol::Telnet, "127.0.0.1", port, FAST).await,
            MetaOutcome::NoMssp
        );
    }

    #[tokio::test]
    async fn refuses_other_options_and_requests_mssp() {
        let (tx, rx) = tokio::sync::oneshot::channel::<Vec<u8>>();
        let tx = std::sync::Arc::new(std::sync::Mutex::new(Some(tx)));
        let port = server(move |mut s| {
            let tx = tx.clone();
            async move {
                let _ = s
                    .write_all(&[IAC, WILL, 86, IAC, DO, 31, IAC, WILL, OPT_MSSP])
                    .await;
                let mut got = Vec::new();
                let mut b = [0u8; 64];
                let until = tokio::time::Instant::now() + Duration::from_millis(400);
                while let Ok(Ok(n)) = tokio::time::timeout_at(until, s.read(&mut b)).await {
                    if n == 0 {
                        break;
                    }
                    got.extend_from_slice(&b[..n]);
                }
                if let Some(tx) = tx.lock().unwrap().take() {
                    let _ = tx.send(got);
                }
            }
        })
        .await;
        let _ = probe(&guard(), Protocol::Telnet, "127.0.0.1", port, FAST).await;
        let got = rx.await.unwrap();
        assert_eq!(
            got,
            [
                IAC,
                DONT,
                86,
                IAC,
                crate::probe::telnet_proto::WONT,
                31,
                IAC,
                DO,
                OPT_MSSP
            ]
        );
    }

    #[tokio::test]
    async fn unterminated_mssp_is_skipped() {
        let port = server(|mut s| async move {
            let _ = s
                .write_all(&[IAC, WILL, OPT_MSSP, IAC, SB, OPT_MSSP, MSSP_VAR, b'N'])
                .await;
            hold(s, 2).await;
        })
        .await;
        assert_eq!(
            probe(&guard(), Protocol::Telnet, "127.0.0.1", port, FAST).await,
            MetaOutcome::NoMssp
        );
    }

    #[tokio::test]
    async fn blocked_targets_never_connect() {
        let g = crate::net_guard::Guard::new(crate::probe::liveness::tests::NoDns, vec![]);
        assert!(matches!(
            probe(&g, Protocol::Telnet, "127.0.0.1", 23, FAST).await,
            MetaOutcome::Failed(ErrorKind::BlockedAddress, _)
        ));
    }

    // ---- Screen capture (D46): never sends input ------------------------------------

    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    /// A server that sends a first screen in two parts (the second after MSSP would be
    /// done), with telnet negotiation and optionally an MSSP offer, and records every byte
    /// it receives and how many connections it got.
    async fn recording(
        offer_mssp: bool,
        telnet: bool,
    ) -> (u16, Arc<Mutex<Vec<u8>>>, Arc<AtomicUsize>) {
        let got = Arc::new(Mutex::new(Vec::new()));
        let conns = Arc::new(AtomicUsize::new(0));
        let (g2, c2) = (got.clone(), conns.clone());
        let port = server(move |mut s| {
            let (got, conns) = (g2.clone(), c2.clone());
            async move {
                conns.fetch_add(1, Ordering::SeqCst);
                let _ = s.write_all(b"\x1b[2J\x1b[1;33mWELCOME\x1b[0m\r\n").await;
                if telnet {
                    // Options the probe must refuse, and maybe MSSP.
                    let _ = s.write_all(&[IAC, WILL, 86, IAC, DO, 31]).await;
                    if offer_mssp {
                        let _ = s.write_all(&[IAC, WILL, OPT_MSSP]).await;
                    }
                }
                let until = tokio::time::Instant::now() + Duration::from_millis(1500);
                let mut b = [0u8; 256];
                let mut sent_rest = false;
                loop {
                    let wait = if sent_rest {
                        until
                    } else {
                        tokio::time::Instant::now() + Duration::from_millis(300)
                    };
                    match tokio::time::timeout_at(wait.min(until), s.read(&mut b)).await {
                        Ok(Ok(0)) | Ok(Err(_)) => return,
                        Ok(Ok(n)) => {
                            got.lock().unwrap().extend_from_slice(&b[..n]);
                            let all = got.lock().unwrap().clone();
                            if all.windows(3).any(|w| w == [IAC, DO, OPT_MSSP]) {
                                let mut sb = vec![IAC, SB, OPT_MSSP];
                                sb.extend(payload(&[("PLAYERS", &["7"])]));
                                sb.extend([IAC, SE]);
                                let _ = s.write_all(&sb).await;
                            }
                        }
                        Err(_) if !sent_rest => {
                            // The rest of the screen, after the MSSP exchange.
                            let _ = s.write_all(b"By what name do you wish to be known? ").await;
                            sent_rest = true;
                        }
                        Err(_) => return,
                    }
                }
            }
        })
        .await;
        (port, got, conns)
    }

    /// Every received byte is a 3-byte telnet negotiation (`IAC DO/DONT/WILL/WONT opt`):
    /// nothing typed, no login.
    fn only_negotiation(bytes: &[u8]) -> Vec<[u8; 3]> {
        assert_eq!(bytes.len() % 3, 0, "{bytes:?}");
        bytes
            .chunks(3)
            .map(|c| {
                assert!(
                    c[0] == IAC && (251..=254).contains(&c[1]),
                    "not negotiation: {c:?}"
                );
                [c[0], c[1], c[2]]
            })
            .collect()
    }

    #[tokio::test]
    async fn telnet_capture_with_mssp_sends_only_negotiation() {
        let (port, got, _) = recording(true, true).await;
        let (outcome, screen) = probe_with_capture(
            &guard(),
            Protocol::Telnet,
            "127.0.0.1",
            port,
            FAST,
            true,
            true,
        )
        .await;
        assert!(
            matches!(outcome, MetaOutcome::Mssp(ref m) if m.players == Some(7)),
            "{outcome:?}"
        );
        let screen = String::from_utf8(screen.unwrap()).unwrap();
        // Both parts: the session kept reading after MSSP was done.
        assert!(
            screen.contains("WELCOME") && screen.contains("By what name"),
            "{screen:?}"
        );
        let mut sent = only_negotiation(&got.lock().unwrap());
        sent.sort();
        let want = {
            let mut w = vec![[IAC, DO, OPT_MSSP], [IAC, DONT, 86], [IAC, WONT, 31]];
            w.sort();
            w
        };
        assert_eq!(sent, want);
        // The captured text draws the screen.
        let p = crate::preview::Preview::from_text(&screen).unwrap();
        assert_eq!(p.plain(), "WELCOME\nBy what name do you wish to be known?");
    }

    #[tokio::test]
    async fn telnet_capture_without_mssp_refuses_everything() {
        // An owner who opted out of MSSP: capture still answers the negotiation with
        // refusals only (also MSSP).
        let (port, got, _) = recording(true, true).await;
        let (outcome, screen) = probe_with_capture(
            &guard(),
            Protocol::Telnet,
            "127.0.0.1",
            port,
            FAST,
            false,
            true,
        )
        .await;
        assert_eq!(outcome, MetaOutcome::NoMssp);
        assert!(String::from_utf8_lossy(&screen.unwrap()).contains("WELCOME"));
        let sent = only_negotiation(&got.lock().unwrap());
        assert!(
            sent.iter().all(|c| c[1] == DONT || c[1] == WONT),
            "{sent:?}"
        );
    }

    #[tokio::test]
    async fn tcp_capture_sends_nothing_at_all() {
        let (port, got, conns) = recording(false, false).await;
        let (outcome, screen) =
            probe_with_capture(&guard(), Protocol::Tcp, "127.0.0.1", port, FAST, true, true).await;
        assert_eq!(outcome, MetaOutcome::NoMssp);
        let screen = String::from_utf8(screen.unwrap()).unwrap();
        assert!(
            screen.contains("WELCOME") && screen.contains("By what name"),
            "{screen:?}"
        );
        assert!(
            got.lock().unwrap().is_empty(),
            "a raw TCP app was sent {:?}",
            got.lock().unwrap()
        );
        assert_eq!(conns.load(Ordering::SeqCst), 1);
        // No capture due: a raw TCP app isn't even connected to.
        let (_, screen) = probe_with_capture(
            &guard(),
            Protocol::Tcp,
            "127.0.0.1",
            port,
            FAST,
            true,
            false,
        )
        .await;
        assert!(screen.is_none());
        assert_eq!(conns.load(Ordering::SeqCst), 1);
        // SSH apps never.
        let (_, screen) =
            probe_with_capture(&guard(), Protocol::Ssh, "127.0.0.1", port, FAST, true, true).await;
        assert!(screen.is_none());
        assert_eq!(conns.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn without_capture_mssp_is_unchanged() {
        let (port, _, _) = recording(true, true).await;
        let (outcome, screen) = probe_with_capture(
            &guard(),
            Protocol::Telnet,
            "127.0.0.1",
            port,
            FAST,
            true,
            false,
        )
        .await;
        assert!(matches!(outcome, MetaOutcome::Mssp(_)));
        assert!(screen.is_none());
    }
}
