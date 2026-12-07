//! Terminal interface (SPEC §13, M6): golden output, the width and escape-injection
//! invariants, and the telnet and SSH servers end to end over loopback.
//!
//! Golden files live in `tests/snapshots/`. Times are fixed (`NOW`), so they're stable.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use proptest::prelude::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use ttyd::db::detail::Detail;
use ttyd::dev_fixture;
use ttyd::domain::listing::{self, ListingRow, Sort};
use ttyd::domain::rightnow::BackUpEvent;
use ttyd::domain::{State, Status};
use ttyd::probe::telnet_proto::{DO, Event, IAC, Parser, SB, SE, WILL, WONT};
use ttyd::term::limits::Limiter;
use ttyd::term::render::{self, PROMPT, TITLE};
use ttyd::term::{Ctx, Source, ssh, telnet};

/// 2026-11-22 12:00 UTC.
const NOW: i64 = 1_795_305_600 + 12 * 3600;
const BASE: &str = "https://tty.directory";

fn fixture() -> (Vec<ListingRow>, Vec<BackUpEvent>) {
    (dev_fixture::rows(NOW, 0), dev_fixture::back_up_events(NOW))
}

fn live_sorted(rows: &[ListingRow]) -> Vec<&ListingRow> {
    listing::order(rows, Sort::Popular)
        .into_iter()
        .map(|i| &rows[i])
        .filter(|r| r.state == State::Live)
        .collect()
}

fn slug_of(rows: &[ListingRow], name_part: &str) -> String {
    rows.iter()
        .find(|r| r.name.contains(name_part))
        .unwrap_or_else(|| panic!("no fixture app named like {name_part}"))
        .slug
        .clone()
}

fn detail(name_part: &str) -> Detail {
    let (rows, _) = fixture();
    dev_fixture::detail(&slug_of(&rows, name_part), NOW, 0).unwrap()
}

// ---------------------------------------------------------------------------------------
// Golden output

#[test]
fn golden_welcome() {
    let (rows, ev) = fixture();
    for (w, h) in [(60, 24), (80, 24), (120, 40), (80, 16)] {
        let v = render::welcome(&rows, &ev, w, h, NOW);
        insta::assert_snapshot!(format!("welcome_{w}x{h}"), v.text());
    }
}

#[test]
fn golden_welcome_quiet_directory() {
    // Few players: the headline falls back to counts (D27). Nothing up: no sections at all.
    let (mut rows, _) = fixture();
    for r in rows.iter_mut() {
        r.players = None;
        r.featured_rank = None;
        r.imported = true;
        r.status = Status::Down;
    }
    let v = render::welcome(&rows, &[], 80, 24, NOW);
    insta::assert_snapshot!("welcome_nothing_up", v.text());
    assert_eq!(v.numbered.as_deref(), Some(&[][..]));
}

#[test]
fn golden_list_and_help() {
    let (rows, _) = fixture();
    let live = live_sorted(&rows);
    let heading = format!("All live apps: {}", live.len());
    insta::assert_snapshot!(
        "list_80x24_page1",
        render::list(&heading, &live, 0, 80, 24).text()
    );
    insta::assert_snapshot!(
        "list_60x24_page2",
        render::list(&heading, &live, 1, 60, 24).text()
    );
    insta::assert_snapshot!("help_80", render::help(80, BASE).text());
}

#[test]
fn golden_details() {
    for (name, label) in [
        ("Aardwolf", "mud_players"),
        ("pixelwar", "ssh_app"),
        ("Eternal Twilight", "telnet_tls"),
        ("Level 29", "down"),
        ("Old Gods", "dormant"),
        ("ssh-chat", "key_identity"),
    ] {
        let d = detail(name);
        insta::assert_snapshot!(
            format!("details_{label}"),
            render::details(&d, 80, NOW, BASE).text()
        );
    }
}

#[test]
fn details_put_the_command_right_under_the_name() {
    let d = detail("Aardwolf");
    let v = render::details(&d, 80, NOW, BASE);
    assert_eq!(v.lines[0], "");
    assert_eq!(v.lines[1], "Aardwolf");
    assert_eq!(v.lines[2], "========");
    assert_eq!(v.lines[3], "telnet aardmud.org");
    assert!(v.lines[5].starts_with("Status    Up, 212 online, checked"));
    assert!(v.lines[6].starts_with("Uptime    ["));
}

// ---------------------------------------------------------------------------------------
// Invariants: width and bytes

/// Every byte a session writes, except the echo of what the user typed: printable ASCII,
/// CR and LF. No ESC, no C1, no other controls.
fn assert_inert(bytes: &[u8], context: &str) {
    for (i, &b) in bytes.iter().enumerate() {
        assert!(
            (0x20..=0x7E).contains(&b) || b == b'\r' || b == b'\n',
            "{context}: byte 0x{b:02x} at {i}"
        );
    }
}

fn check_view(v: &render::View, w: usize, commands: &[String], context: &str) {
    for l in &v.lines {
        assert_inert(l.as_bytes(), context);
        let is_command = commands.iter().any(|c| l.trim_start() == c);
        // A label followed by one unbreakable token (a link) is never cut either.
        let is_link = l.len() > 10 && !l[10..].contains(' ') && !l[..10].trim().is_empty();
        assert!(
            is_command || is_link || l.len() < w,
            "{context}: line wider than {}: {l:?}",
            w - 1
        );
    }
}

#[test]
fn every_view_fits_every_width() {
    let (rows, ev) = fixture();
    let live = live_sorted(&rows);
    let commands: Vec<String> = rows.iter().map(render::command_text).collect();
    for w in [60, 61, 79, 80, 99, 100, 101, 119, 120] {
        for h in [12, 24, 60] {
            let v = render::welcome(&rows, &ev, w, h, NOW);
            check_view(&v, w, &commands, &format!("welcome {w}x{h}"));
            if h == 24 {
                let lines = v.lines.len() + 1; // + the prompt
                assert!(lines <= 24, "welcome {w}x24 is {lines} lines");
            }
            for page in 0..3 {
                let v = render::list("All live apps", &live, page, w, h);
                check_view(&v, w, &commands, &format!("list {w}x{h} p{page}"));
            }
        }
        for r in &rows {
            let d = dev_fixture::detail(&r.slug, NOW, 0).unwrap();
            let v = render::details(&d, w, NOW, BASE);
            check_view(&v, w, &commands, &format!("details {} at {w}", r.slug));
        }
        check_view(&render::help(w, BASE), w, &commands, "help");
        assert!(PROMPT.len() < w && render::pager_prompt(1, 3).len() < w);
    }
}

/// Text designed to break a terminal: SGR, OSC title set, cursor moves, C1 CSI, BEL,
/// backspaces, CR without LF, bidi overrides, zero-width characters, NUL and DEL.
const HOSTILE: &[&str] = &[
    "\u{1b}[31mRED\u{1b}[0m",
    "\u{1b}]0;pwned\u{7}title",
    "\u{1b}[2J\u{1b}[H clear",
    "\u{9b}31m C1 CSI",
    "bell\u{7}\u{7}",
    "back\u{8}\u{8}\u{8}space",
    "over\rwrite",
    "\u{202e}evil\u{202c} bidi",
    "zero\u{200b}width\u{feff}",
    "nul\u{0}del\u{7f}",
    "tab\there",
    "Kolm\u{e5}rdens \u{2014} \u{1f600}",
];

fn hostile_rows() -> Vec<ListingRow> {
    let (mut rows, _) = fixture();
    for (i, r) in rows.iter_mut().enumerate() {
        r.name = HOSTILE[i % HOSTILE.len()].to_string();
        r.tagline = Some(HOSTILE[(i + 3) % HOSTILE.len()].repeat(3));
        r.tags = vec![HOSTILE[(i + 5) % HOSTILE.len()].to_string()];
    }
    rows
}

fn hostile_detail(row: ListingRow, s: &str) -> Detail {
    let mut d = dev_fixture::detail(&row.slug, NOW, 0).unwrap();
    d.row = row;
    d.description = Some(format!("{s}\n\n{s}{s}"));
    d.terminal_notes = Some(s.to_string());
    d.homepage_url = Some(format!("https://x.example/{s}"));
    d.source_url = Some(s.to_string());
    if let Some(m) = d.meta.as_mut() {
        m.codebase = Some(s.to_string());
        m.genre = Some(s.to_string());
        m.website = Some(s.to_string());
    }
    d
}

#[test]
fn malicious_text_renders_inert() {
    let rows = hostile_rows();
    let ev = dev_fixture::back_up_events(NOW);
    let live = live_sorted(&rows);
    let all = |v: &render::View| ttyd::term::session::wire(&v.text());
    for w in [60, 80, 120] {
        assert_inert(&all(&render::welcome(&rows, &ev, w, 24, NOW)), "welcome");
        assert_inert(&all(&render::list("x", &live, 0, w, 24)), "list");
        for (i, r) in rows.iter().enumerate() {
            let d = hostile_detail(r.clone(), HOSTILE[i % HOSTILE.len()]);
            assert_inert(&all(&render::details(&d, w, NOW, BASE)), "details");
        }
    }
    // The text is still there, just inert.
    let v = render::welcome(&rows, &ev, 120, 60, NOW).text();
    assert!(v.contains("RED") || v.contains("title") || v.contains("bidi"));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn any_text_renders_inert(name in "\\PC{0,80}", tag in "\\PC{0,120}", desc in "\\PC{0,400}", w in 60usize..=120) {
        let (mut rows, ev) = fixture();
        rows[0].name = name.clone();
        rows[0].tagline = Some(tag);
        let commands: Vec<String> = rows.iter().map(render::command_text).collect();
        let v = render::welcome(&rows, &ev, w, 24, NOW);
        check_view(&v, w, &commands, "welcome");
        let live = live_sorted(&rows);
        check_view(&render::list("x", &live, 0, w, 24), w, &commands, "list");
        let d = hostile_detail(rows[0].clone(), &desc);
        check_view(&render::details(&d, w, NOW, BASE), w, &commands, "details");
    }
}

// ---------------------------------------------------------------------------------------
// Telnet end to end

async fn start_telnet(limiter: Limiter) -> SocketAddr {
    let ctx = Ctx::new(Source::Fixture(0), BASE.into(), limiter)
        .await
        .unwrap();
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(telnet::serve(l, ctx));
    addr
}

/// A minimal telnet client: separates negotiation from text.
struct TelnetClient {
    s: TcpStream,
    parser: Parser,
    text: Vec<u8>,
    negotiation: Vec<Event>,
}

impl TelnetClient {
    async fn connect(addr: SocketAddr) -> TelnetClient {
        TelnetClient {
            s: TcpStream::connect(addr).await.unwrap(),
            parser: Parser::default(),
            text: Vec::new(),
            negotiation: Vec::new(),
        }
    }

    /// Reads until the text ends with `end` (and returns all text since the last call),
    /// or panics after 5 s.
    async fn until(&mut self, end: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut buf = [0u8; 4096];
        loop {
            if String::from_utf8_lossy(&self.text).ends_with(end) {
                let t = String::from_utf8(std::mem::take(&mut self.text)).unwrap();
                return t;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            let n = tokio::time::timeout(left, self.s.read(&mut buf))
                .await
                .unwrap_or_else(|_| {
                    panic!(
                        "timed out waiting for {end:?}; got {:?}",
                        String::from_utf8_lossy(&self.text)
                    )
                })
                .unwrap();
            assert!(n > 0, "connection closed while waiting for {end:?}");
            self.feed(&buf[..n]);
        }
    }

    /// Reads until at least one byte of text (not negotiation) has arrived.
    async fn first_text(&mut self) {
        let mut buf = [0u8; 4096];
        while self.text.is_empty() {
            let n = tokio::time::timeout(Duration::from_secs(5), self.s.read(&mut buf))
                .await
                .expect("no text within 5 s")
                .unwrap();
            assert!(n > 0, "closed before any text");
            self.feed(&buf[..n]);
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        let mut ev = Vec::new();
        self.parser.feed(bytes, &mut ev);
        for e in ev {
            match e {
                Event::Data(d) => self.text.extend(d),
                other => self.negotiation.push(other),
            }
        }
    }

    async fn send(&mut self, bytes: &[u8]) {
        self.s.write_all(bytes).await.unwrap();
    }

    async fn line(&mut self, cmd: &str) -> String {
        self.send(format!("{cmd}\r\n").as_bytes()).await;
        self.until("> ").await
    }

    /// True if the server closes the connection within 5 s.
    async fn closes(&mut self) -> bool {
        let mut buf = [0u8; 1024];
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match tokio::time::timeout(left, self.s.read(&mut buf)).await {
                Ok(Ok(0)) | Ok(Err(_)) => return true,
                Ok(Ok(n)) => self.feed(&buf[..n]),
                Err(_) => return false,
            }
        }
    }
}

fn naws(w: u16, h: u16) -> Vec<u8> {
    let [w1, w0] = w.to_be_bytes();
    let [h1, h0] = h.to_be_bytes();
    vec![IAC, SB, 31, w1, w0, h1, h0, IAC, SE]
}

fn title_of(view: &str) -> String {
    // A view: CRLF, blank line, title, underline. (The echo of the command comes first.)
    let lines: Vec<&str> = view.split("\r\n").collect();
    let i = lines
        .iter()
        .position(|l| !l.is_empty() && l.chars().all(|c| c == '='))
        .expect("an underlined title");
    lines[i - 1].to_string()
}

#[tokio::test]
async fn telnet_session_end_to_end() {
    let addr = start_telnet(Limiter::default()).await;
    let mut c = TelnetClient::connect(addr).await;

    // Server opens: WILL ECHO, WILL SGA, DO NAWS.
    let mut first = [0u8; 9];
    c.s.read_exact(&mut first).await.unwrap();
    assert_eq!(first, [IAC, WILL, 1, IAC, WILL, 3, IAC, DO, 31]);
    let mut reply = vec![IAC, DO, 1, IAC, DO, 3, IAC, WILL, 31];
    reply.extend(naws(100, 40));
    c.send(&reply).await;

    let welcome = c.until(PROMPT).await;
    assert_inert(welcome.as_bytes(), "welcome");
    assert!(welcome.starts_with(&format!("{TITLE}\r\n{}\r\n", "=".repeat(TITLE.len()))));
    assert!(welcome.contains("BUSIEST NOW") && welcome.contains("START HERE"));
    // 100 columns: the tagline column is shown.
    assert!(
        welcome.contains("Text-only social network"),
        "tagline column at 100 cols:\n{welcome}"
    );
    assert!(
        c.negotiation.is_empty(),
        "our answers needed no reply: {:?}",
        c.negotiation
    );

    // Echo is on: the typed command comes back first.
    let help = c.line("h").await;
    assert!(help.starts_with("h\r\n\r\nHelp\r\n====\r\n"), "{help:?}");

    // `r` twice: two different apps.
    let a = title_of(&c.line("r").await);
    let b = title_of(&c.line("r").await);
    assert_ne!(a, b, "r never shows the same app twice in a row");

    // Numbers keep working after a details view: 1 = the busiest app.
    let one = c.line("1").await;
    assert!(
        one.contains("Glasswater Shores\r\n=================\r\ntelnet glasswater.example\r\n"),
        "{one}"
    );

    let list = c.line("l").await;
    assert_inert(list.as_bytes(), "list");
    assert!(list.contains("All live apps: ") && list.contains(" - page 1 of "));
    assert!(list.ends_with(&format!("[n]ext  {PROMPT}")));
    let p2 = c.line("n").await;
    assert!(p2.contains(" - page 2 of ") && p2.ends_with(&format!("[n]ext  [p]rev  {PROMPT}")));
    assert!(c.line("p").await.contains(" - page 1 of "));

    let s = c.line("s kolmardens").await;
    assert!(s.contains("Search \"kolmardens\": 1 app\r\n") && s.contains("Kolmardens Fyrtorn"));
    let k = c.line("k pubnix").await;
    assert!(k.contains("Kind pubnix: ") && k.contains("tilde.town"));
    assert!(c.line("new").await.contains("New this week: "));
    assert!(c.line("bogus").await.contains("Unknown command \"bogus\""));
    assert!(c.line("999").await.contains("There's no number 999 here."));

    // `m` (D32): lists skip single-user apps while it's on, and say so in the title.
    assert!(
        c.line("s haiku")
            .await
            .contains("Search \"haiku\": 1 app\r\n")
    );
    assert!(c.line("m").await.contains("Multi-user only: on."));
    let s = c.line("s haiku").await;
    assert!(
        s.contains("Search \"haiku\": 0 apps (multi-user only)"),
        "{s}"
    );
    let l = c.line("l").await;
    assert!(l.contains(" (multi-user only) - page 1 of "), "{l}");
    assert!(c.line("m").await.contains("Multi-user only: off."));
    assert!(
        c.line("s haiku")
            .await
            .contains("Search \"haiku\": 1 app\r\n")
    );

    // Arrow keys and backspace never reach the command.
    c.send(b"\x1b[Axq\x7f\x7f").await;
    let msg = c.line("h").await;
    assert!(msg.contains("Help"), "{msg:?}");

    c.send(b"q\r\n").await;
    assert!(c.closes().await, "q closes the connection");
    assert!(String::from_utf8_lossy(&c.text).contains("Bye."));
}

#[tokio::test]
async fn telnet_without_naws_uses_80_columns_at_once() {
    let addr = start_telnet(Limiter::default()).await;
    let mut c = TelnetClient::connect(addr).await;
    let t0 = Instant::now();
    c.send(&[IAC, DO, 1, IAC, DO, 3, IAC, WONT, 31]).await;
    let welcome = c.until(PROMPT).await;
    assert!(
        t0.elapsed() < telnet::NAWS_WAIT,
        "WONT NAWS shouldn't wait for a size"
    );
    assert!(
        !welcome.contains("Text-only social network"),
        "no taglines at 80"
    );
}

#[tokio::test]
async fn telnet_refuses_over_the_per_ip_limit() {
    let addr = start_telnet(Limiter::new(2, 500)).await;
    let mut a = TelnetClient::connect(addr).await;
    let mut b = TelnetClient::connect(addr).await;
    a.until(PROMPT).await;
    b.until(PROMPT).await;
    let mut c = TelnetClient::connect(addr).await;
    assert!(c.closes().await);
    let text = String::from_utf8_lossy(&c.text).to_string();
    assert!(
        text.contains("Too many connections from your address"),
        "{text:?}"
    );
    // The first two still work.
    assert!(a.line("h").await.contains("Help"));
}

#[tokio::test]
async fn telnet_first_byte_latency() {
    let addr = start_telnet(Limiter::default()).await;
    let mut first = Vec::new();
    let mut whole = Vec::new();
    for _ in 0..30 {
        let t0 = Instant::now();
        let mut c = TelnetClient::connect(addr).await;
        let mut neg = [0u8; 9];
        c.s.read_exact(&mut neg).await.unwrap();
        // Answer as a real client does, with the window size.
        let mut reply = vec![IAC, DO, 1, IAC, DO, 3, IAC, WILL, 31];
        reply.extend(naws(80, 24));
        c.send(&reply).await;
        c.first_text().await;
        first.push(t0.elapsed());
        c.until(PROMPT).await;
        whole.push(t0.elapsed());
    }
    report("telnet", &mut first, &mut whole);
}

fn report(what: &str, first: &mut [Duration], whole: &mut [Duration]) {
    first.sort();
    whole.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    println!(
        "{what}: first byte of the welcome p50 {:.1} ms, max {:.1} ms; whole welcome p50 {:.1} ms, max {:.1} ms (n={})",
        ms(first[first.len() / 2]),
        ms(first[first.len() - 1]),
        ms(whole[whole.len() / 2]),
        ms(whole[whole.len() - 1]),
        first.len()
    );
    assert!(
        first[first.len() / 2] <= Duration::from_millis(50),
        "{what}: median first byte over 50 ms"
    );
}

// ---------------------------------------------------------------------------------------
// SSH end to end

struct Client;

impl russh::client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        _key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

async fn start_ssh(limiter: Limiter) -> (SocketAddr, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let key = ssh::load_or_create_host_key(&dir.path().join("keys/host_ed25519")).unwrap();
    let ctx = Ctx::new(Source::Fixture(0), BASE.into(), limiter)
        .await
        .unwrap();
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(ssh::serve(l, ctx, key));
    (addr, dir)
}

async fn ssh_connect(addr: SocketAddr) -> russh::client::Handle<Client> {
    let cfg = Arc::new(russh::client::Config::default());
    russh::client::connect(cfg, addr, Client).await.unwrap()
}

/// Reads channel data until it ends with `end`.
async fn ssh_until(ch: &mut russh::Channel<russh::client::Msg>, end: &str) -> String {
    let mut text = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if String::from_utf8_lossy(&text).ends_with(end) {
            return String::from_utf8(text).unwrap();
        }
        let left = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(left, ch.wait()).await {
            Ok(Some(russh::ChannelMsg::Data { data })) => text.extend_from_slice(&data),
            Ok(Some(_)) => {}
            Ok(None) => panic!("channel closed waiting for {end:?}"),
            Err(_) => panic!(
                "timed out waiting for {end:?}; got {:?}",
                String::from_utf8_lossy(&text)
            ),
        }
    }
}

#[tokio::test]
async fn ssh_session_end_to_end() {
    let (addr, _dir) = start_ssh(Limiter::default()).await;
    let mut h = ssh_connect(addr).await;
    // `none` auth is accepted: the client never has to offer a key.
    assert!(h.authenticate_none("anyone").await.unwrap().success());
    let mut ch = h.channel_open_session().await.unwrap();
    ch.request_pty(true, "xterm", 120, 50, 0, 0, &[])
        .await
        .unwrap();
    ch.request_shell(true).await.unwrap();
    let welcome = ssh_until(&mut ch, PROMPT).await;
    assert_inert(welcome.as_bytes(), "ssh welcome");
    assert!(welcome.starts_with(TITLE) && welcome.contains("BUSIEST NOW"));
    assert!(
        welcome.contains("Text-only social network"),
        "120 cols: taglines"
    );

    ch.data(&b"r\r"[..]).await.unwrap();
    let r = ssh_until(&mut ch, PROMPT).await;
    assert!(r.starts_with("r\r\n\r\n"), "echo, then a blank line: {r:?}");

    // Resize to 60 columns: the next view is 60 wide.
    ch.window_change(60, 24, 0, 0).await.unwrap();
    ch.data(&b"l\r"[..]).await.unwrap();
    let l = ssh_until(&mut ch, PROMPT).await;
    for line in l.split("\r\n") {
        let is_command = line.starts_with("      ") && !line.trim().is_empty();
        assert!(is_command || line.len() < 60, "{line:?}");
    }

    ch.data(&b"q\r"[..]).await.unwrap();
    let bye = ssh_until(&mut ch, "Bye.\r\n").await;
    assert!(bye.ends_with("Bye.\r\n"));
    // Then exit status 0 and the channel closes.
    let mut status = None;
    while let Ok(Some(msg)) = tokio::time::timeout(Duration::from_secs(5), ch.wait()).await {
        if let russh::ChannelMsg::ExitStatus { exit_status } = msg {
            status = Some(exit_status);
        }
    }
    assert_eq!(status, Some(0));
}

#[tokio::test]
async fn ssh_accepts_any_password_and_works_without_a_pty() {
    let (addr, _dir) = start_ssh(Limiter::default()).await;
    let mut h = ssh_connect(addr).await;
    assert!(
        h.authenticate_password("root", "hunter2")
            .await
            .unwrap()
            .success()
    );
    let mut ch = h.channel_open_session().await.unwrap();
    ch.request_shell(true).await.unwrap(); // like `ssh -T`
    ssh_until(&mut ch, PROMPT).await;
    ch.data(&b"h\n"[..]).await.unwrap();
    let help = ssh_until(&mut ch, PROMPT).await;
    assert!(
        help.starts_with("\r\nHelp\r\n"),
        "no echo without a PTY: {help:?}"
    );
}

async fn reply_to(ch: &mut russh::Channel<russh::client::Msg>) -> &'static str {
    loop {
        match tokio::time::timeout(Duration::from_secs(5), ch.wait()).await {
            Ok(Some(russh::ChannelMsg::Success)) => return "success",
            Ok(Some(russh::ChannelMsg::Failure)) => return "failure",
            Ok(Some(_)) => continue,
            Ok(None) => return "closed",
            Err(_) => return "timeout",
        }
    }
}

#[tokio::test]
async fn ssh_refuses_exec_subsystems_forwarding_and_extra_channels() {
    let (addr, _dir) = start_ssh(Limiter::default()).await;
    let mut h = ssh_connect(addr).await;
    assert!(h.authenticate_none("x").await.unwrap().success());

    let mut ch = h.channel_open_session().await.unwrap();
    ch.exec(true, "cat /etc/passwd").await.unwrap();
    assert_eq!(reply_to(&mut ch).await, "failure", "exec");
    ch.request_subsystem(true, "sftp").await.unwrap();
    assert_eq!(reply_to(&mut ch).await, "failure", "subsystem");
    ch.agent_forward(true).await.unwrap();
    assert_eq!(reply_to(&mut ch).await, "failure", "agent forwarding");
    ch.request_x11(true, false, "MIT-MAGIC-COOKIE-1", "00", 0)
        .await
        .unwrap();
    assert_eq!(reply_to(&mut ch).await, "failure", "x11");

    assert!(
        h.channel_open_session().await.is_err(),
        "one session channel per connection"
    );
    assert!(
        h.channel_open_direct_tcpip("127.0.0.1", 80, "127.0.0.1", 5555)
            .await
            .is_err(),
        "local port forwarding"
    );
    assert!(
        h.tcpip_forward("127.0.0.1", 0).await.is_err(),
        "remote port forwarding"
    );

    // The session itself still works afterwards.
    ch.request_shell(true).await.unwrap();
    ssh_until(&mut ch, PROMPT).await;
}

#[tokio::test]
async fn ssh_over_the_limit_gets_a_message_and_no_session() {
    let (addr, _dir) = start_ssh(Limiter::new(1, 500)).await;
    let mut a = ssh_connect(addr).await;
    assert!(a.authenticate_none("a").await.unwrap().success());
    let mut b = ssh_connect(addr).await;
    assert!(
        !b.authenticate_none("b").await.unwrap().success(),
        "over the per-IP limit: auth is refused"
    );
}

#[test]
fn host_key_is_created_once_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data/ssh_host_ed25519");
    let a = ssh::load_or_create_host_key(&path).unwrap();
    let b = ssh::load_or_create_host_key(&path).unwrap();
    let fp = |k: &russh::keys::PrivateKey| k.fingerprint(russh::keys::HashAlg::Sha256).to_string();
    assert_eq!(fp(&a), fp(&b));
    assert_eq!(a.algorithm(), russh::keys::Algorithm::Ed25519);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[tokio::test]
async fn ssh_first_byte_latency() {
    let (addr, _dir) = start_ssh(Limiter::default()).await;
    let mut first = Vec::new();
    let mut whole = Vec::new();
    for _ in 0..20 {
        let mut h = ssh_connect(addr).await;
        assert!(h.authenticate_none("t").await.unwrap().success());
        let mut ch = h.channel_open_session().await.unwrap();
        ch.request_pty(false, "xterm", 80, 24, 0, 0, &[])
            .await
            .unwrap();
        // Measured from the shell request (the channel is open and the PTY set).
        let t0 = Instant::now();
        ch.request_shell(false).await.unwrap();
        loop {
            match ch.wait().await {
                Some(russh::ChannelMsg::Data { .. }) => break,
                Some(_) => continue,
                None => panic!("closed"),
            }
        }
        first.push(t0.elapsed());
        ssh_until(&mut ch, PROMPT).await;
        whole.push(t0.elapsed());
    }
    report("ssh", &mut first, &mut whole);
}
