//! The line-based session shared by SSH and telnet (SPEC §13). Transports only move bytes:
//! they feed input into [`drive`] and write what it returns.
//!
//! The server echoes input (character mode) with one line editor for both transports:
//! backspace/DEL, CR / LF / CR NUL, Ctrl-C clears the line, Ctrl-D quits on an empty line,
//! Ctrl-U clears, and escape sequences (arrow keys) are swallowed rather than echoed.

use std::sync::Arc;
use std::time::Instant;

use tokio::sync::mpsc;

use super::Ctx;
use super::limits::{IDLE, MAX_LINE, MAX_SESSION};
use super::render::{self, PROMPT, TITLE, View, clamp_height, clamp_width};
use super::snapshot::Snapshot;
use crate::domain::Kind;
use crate::domain::Status;
use crate::domain::listing::{self, ListingRow, MAX_QUERY_CHARS};
use crate::sanitize::to_ascii_lossy;

/// What the line editor produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    Line(String),
    /// Ctrl-C: the line was cleared.
    Interrupt,
    /// Ctrl-D on an empty line.
    Eof,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Esc {
    #[default]
    None,
    Start,
    Csi,
    Ss3,
}

#[derive(Debug, Default)]
pub struct LineEditor {
    buf: String,
    esc: Esc,
    last_cr: bool,
}

impl LineEditor {
    /// Feeds input bytes. Echo bytes go to `echo`, finished lines and control events to
    /// `edits`. Only printable ASCII ever enters a line; at most [`MAX_LINE`] bytes.
    pub fn feed(&mut self, bytes: &[u8], echo: &mut Vec<u8>, edits: &mut Vec<Edit>) {
        for &b in bytes {
            match self.esc {
                Esc::Start => {
                    self.esc = match b {
                        b'[' => Esc::Csi,
                        b'O' => Esc::Ss3,
                        _ => Esc::None,
                    };
                    continue;
                }
                Esc::Csi => {
                    if (0x40..=0x7E).contains(&b) {
                        self.esc = Esc::None;
                    }
                    continue;
                }
                Esc::Ss3 => {
                    self.esc = Esc::None;
                    continue;
                }
                Esc::None => {}
            }
            if std::mem::take(&mut self.last_cr) && (b == b'\n' || b == 0) {
                continue; // CR LF / CR NUL is one Enter
            }
            match b {
                b'\r' | b'\n' => {
                    self.last_cr = b == b'\r';
                    echo.extend_from_slice(b"\r\n");
                    edits.push(Edit::Line(std::mem::take(&mut self.buf)));
                }
                0x1B => self.esc = Esc::Start,
                0x08 | 0x7F => {
                    if self.buf.pop().is_some() {
                        echo.extend_from_slice(b"\x08 \x08");
                    }
                }
                0x15 => {
                    for _ in 0..self.buf.len() {
                        echo.extend_from_slice(b"\x08 \x08");
                    }
                    self.buf.clear();
                }
                0x03 => {
                    self.buf.clear();
                    echo.extend_from_slice(b"^C\r\n");
                    edits.push(Edit::Interrupt);
                }
                0x04 => {
                    if self.buf.is_empty() {
                        edits.push(Edit::Eof);
                    }
                }
                0x20..=0x7E => {
                    if self.buf.len() < MAX_LINE {
                        self.buf.push(b as char);
                        echo.push(b);
                    }
                }
                _ => {} // other controls and non-ASCII bytes are ignored
            }
        }
    }
}

/// A paginated list being shown: `n` / `p` move through it.
#[derive(Debug, Clone)]
struct Pager {
    heading: String,
    slugs: Vec<String>,
    page: usize,
}

/// What a command produced: text to write (with `\n` line breaks, ending in the prompt)
/// and whether to close afterwards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub text: String,
    pub quit: bool,
}

#[derive(Debug)]
pub struct Session {
    pub width: usize,
    pub height: usize,
    /// Whether we echo input (off when the client echoes itself, e.g. `ssh -T`).
    pub echo: bool,
    editor: LineEditor,
    /// Slugs for the numbers on screen; kept until a new numbered view replaces them.
    numbered: Vec<String>,
    pager: Option<Pager>,
    prompt: String,
    last_random: Option<String>,
    /// `m` (D32): lists and `r` skip single-user apps. The welcome screen is unaffected.
    multi_only: bool,
}

impl Session {
    pub fn new(width: u32, height: u32, echo: bool) -> Session {
        Session {
            width: clamp_width(width),
            height: clamp_height(height),
            echo,
            editor: LineEditor::default(),
            numbered: Vec::new(),
            pager: None,
            prompt: PROMPT.to_string(),
            last_random: None,
            multi_only: false,
        }
    }

    fn keep(&self, r: &ListingRow) -> bool {
        !self.multi_only || r.multi_user
    }

    /// A list title, marked while `m` is on.
    fn titled(&self, base: String) -> String {
        if self.multi_only {
            format!("{base} (multi-user only)")
        } else {
            base
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = clamp_width(width);
        self.height = clamp_height(height);
    }

    /// The welcome screen after its title and underline (sent first, see [`head`]).
    pub fn welcome_rest(&mut self, snap: &Snapshot) -> String {
        let v = snap.welcome(self.width, self.height);
        self.numbered = v.numbered.clone().unwrap_or_default();
        self.pager = None;
        self.prompt = PROMPT.to_string();
        let mut s = v.lines[2..].join("\n");
        s.push('\n');
        s.push_str(&self.prompt);
        s
    }

    fn show(&mut self, v: View) -> Reply {
        if let Some(n) = &v.numbered {
            self.numbered = n.clone();
        }
        Reply {
            text: format!("{}{}", v.text(), self.prompt),
            quit: false,
        }
    }

    fn say(&mut self, msg: &str) -> Reply {
        let v = render::message(msg, self.width);
        self.show(v)
    }

    fn show_page(&mut self, snap: &Snapshot) -> Reply {
        let Some(p) = &self.pager else {
            return self.say("Nothing to page through. [l]ist shows every app.");
        };
        let rows: Vec<&ListingRow> = p.slugs.iter().filter_map(|s| snap.find(s)).collect();
        let per = render::per_page(self.height);
        let pages = rows.len().div_ceil(per).max(1);
        let page = p.page.min(pages - 1);
        let v = render::list(&p.heading, &rows, page, self.width, self.height);
        self.prompt = render::pager_prompt(page, pages);
        self.show(v)
    }

    fn start_list(&mut self, heading: String, rows: Vec<&ListingRow>, snap: &Snapshot) -> Reply {
        self.pager = Some(Pager {
            heading,
            slugs: rows.iter().map(|r| r.slug.clone()).collect(),
            page: 0,
        });
        self.show_page(snap)
    }

    async fn details(&mut self, slug: &str, ctx: &Ctx) -> Reply {
        self.pager = None;
        self.prompt = PROMPT.to_string();
        let now = crate::domain::now();
        match ctx.source.detail(slug, now).await {
            Ok(Some(d)) => {
                let v = render::details(&d, self.width, now, &ctx.base_url);
                self.show(v)
            }
            Ok(None) => self.say("That app isn't listed any more."),
            Err(e) => {
                tracing::error!(error = %e, "terminal: loading details failed");
                self.say("Couldn't load that app just now. Try again in a moment.")
            }
        }
    }

    /// One random app that's up (§10, D23), never the previous pick when there's a choice.
    fn pick_random(&self, snap: &Snapshot) -> Option<String> {
        let up: Vec<&ListingRow> = snap
            .live()
            .filter(|r| r.status == Status::Up && self.keep(r))
            .collect();
        let pool: Vec<&ListingRow> = if up.len() > 1 {
            up.into_iter()
                .filter(|r| Some(&r.slug) != self.last_random.as_ref())
                .collect()
        } else {
            up
        };
        if pool.is_empty() {
            return None;
        }
        Some(pool[random_below(pool.len())].slug.clone())
    }

    /// Handles one input line.
    pub async fn handle_line(&mut self, line: &str, ctx: &Ctx) -> Reply {
        let snap = ctx.store.get();
        let line = line.trim();
        let (cmd, arg) = match line.split_once(char::is_whitespace) {
            Some((c, a)) => (c.to_ascii_lowercase(), a.trim().to_string()),
            None => (line.to_ascii_lowercase(), String::new()),
        };
        if cmd.is_empty() {
            return Reply {
                text: self.prompt.clone(),
                quit: false,
            };
        }
        if let Ok(n) = cmd.parse::<usize>() {
            return match n.checked_sub(1).and_then(|i| self.numbered.get(i)).cloned() {
                Some(slug) => self.details(&slug, ctx).await,
                None if self.numbered.is_empty() => {
                    self.say("Type a number from a list. [l]ist shows every app.")
                }
                None => {
                    let msg = format!("There's no number {n} here. Use 1-{}.", self.numbered.len());
                    self.say(&msg)
                }
            };
        }
        match cmd.as_str() {
            "r" | "random" => match self.pick_random(&snap) {
                Some(slug) => {
                    self.last_random = Some(slug.clone());
                    self.details(&slug, ctx).await
                }
                None => self.say("No app is up right now."),
            },
            "l" | "list" => {
                let rows: Vec<&ListingRow> = snap.live().filter(|r| self.keep(r)).collect();
                let heading = self.titled(format!("All live apps: {}", rows.len()));
                self.start_list(heading, rows, &snap)
            }
            "m" | "multi" => {
                self.multi_only = !self.multi_only;
                self.say(if self.multi_only {
                    "Multi-user only: on. Lists and [r]andom skip single-user apps. [m] again turns it off."
                } else {
                    "Multi-user only: off. Lists and [r]andom include single-user apps again."
                })
            }
            "n" | "next" | "p" | "prev" | "previous" => {
                let forward = cmd.starts_with('n');
                let Some(p) = self.pager.as_mut() else {
                    return self.say("Nothing to page through. [l]ist shows every app.");
                };
                let per = render::per_page(self.height);
                let pages = p.slugs.len().div_ceil(per).max(1);
                if forward && p.page + 1 >= pages {
                    return self.say("That's the last page.");
                }
                if !forward && p.page == 0 {
                    return self.say("That's the first page.");
                }
                p.page = if forward { p.page + 1 } else { p.page - 1 };
                self.show_page(&snap)
            }
            "s" | "search" => {
                let q: String = arg.chars().take(MAX_QUERY_CHARS).collect();
                if q.is_empty() {
                    return self.say("Search for something, e.g. s fantasy pvp");
                }
                let rows: Vec<&ListingRow> = search(&snap, &q)
                    .into_iter()
                    .filter(|r| self.keep(r))
                    .collect();
                let heading = self.titled(format!("Search \"{q}\": {}", count(rows.len())));
                self.start_list(heading, rows, &snap)
            }
            "k" | "kind" => match parse_kind(&arg) {
                Some(k) => {
                    let rows: Vec<&ListingRow> = snap
                        .live()
                        .filter(|r| r.kind == k && self.keep(r))
                        .collect();
                    let heading =
                        self.titled(format!("Kind {}: {}", k.as_str(), count(rows.len())));
                    self.start_list(heading, rows, &snap)
                }
                None => self.say("Kinds: mud, bbs, app, pubnix, other. For example: k mud"),
            },
            "new" => {
                let rows: Vec<&ListingRow> =
                    listing::new_this_week(&snap.rows, snap.at, usize::MAX)
                        .into_iter()
                        .filter(|r| self.keep(r))
                        .collect();
                let heading = self.titled(format!("New this week: {}", count(rows.len())));
                self.start_list(heading, rows, &snap)
            }
            "h" | "help" | "?" => {
                self.pager = None;
                self.prompt = PROMPT.to_string();
                let v = render::help(self.width, &ctx.base_url);
                self.show(v)
            }
            "q" | "quit" | "exit" | "bye" | "logout" => Reply {
                text: "Bye.\n".into(),
                quit: true,
            },
            _ => {
                let shown: String = cmd.chars().take(20).collect();
                let msg = format!("Unknown command \"{shown}\". [h]elp lists them.");
                self.say(&msg)
            }
        }
    }
}

/// "1 app", "3 apps".
fn count(n: usize) -> String {
    if n == 1 {
        "1 app".into()
    } else {
        format!("{n} apps")
    }
}

fn parse_kind(s: &str) -> Option<Kind> {
    match s.trim().to_ascii_lowercase().as_str() {
        "mud" | "muds" => Some(Kind::Mud),
        "bbs" | "bbses" => Some(Kind::Bbs),
        // `app` since M9.6 (D38); the old SSH-app names still work.
        "app" | "apps" | "ssh" | "ssh-app" | "sshapp" | "ssh-apps" => Some(Kind::App),
        "pubnix" | "pubnixes" => Some(Kind::Pubnix),
        "other" => Some(Kind::Other),
        _ => None,
    }
}

/// Live apps matching every word, in the default sort. The same matching as the web
/// (§12.8), also against an ASCII form of the text so `kolmardens` finds `Kolmårdens`.
fn search<'a>(snap: &'a Snapshot, q: &str) -> Vec<&'a ListingRow> {
    let tokens: Vec<String> = q
        .to_lowercase()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    snap.live()
        .filter(|r| {
            let h = r.haystack();
            let ascii = to_ascii_lossy(&h).to_lowercase();
            tokens
                .iter()
                .all(|t| h.contains(t.as_str()) || ascii.contains(t.as_str()))
        })
        .collect()
}

/// Uniform in `0..n` (n > 0), from the OS CSPRNG.
fn random_below(n: usize) -> usize {
    let mut b = [0u8; 8];
    if getrandom::fill(&mut b).is_err() {
        return 0;
    }
    let n = n as u64;
    // Rejection sampling: no modulo bias.
    let zone = u64::MAX - (u64::MAX % n);
    let mut v = u64::from_le_bytes(b);
    while v >= zone {
        if getrandom::fill(&mut b).is_err() {
            return 0;
        }
        v = u64::from_le_bytes(b);
    }
    (v % n) as usize
}

/// The welcome screen's first two lines, identical at every width (the title fits 60
/// columns). Sent the moment the session starts, before the terminal size is known.
pub fn head() -> String {
    format!("{TITLE}\n{}\n", "=".repeat(TITLE.len()))
}

/// `\n` → CRLF for the wire (§13).
pub fn wire(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 16);
    for b in text.bytes() {
        if b == b'\n' {
            out.extend_from_slice(b"\r\n");
        } else {
            out.push(b);
        }
    }
    out
}

/// Input from a transport.
#[derive(Debug)]
pub enum Input {
    Data(Vec<u8>),
    Resize(u32, u32),
    /// Telnet: the client accepted (true) or refused (false) our `WILL ECHO`.
    Echo(bool),
}

/// Where a session writes. Implemented by the SSH and telnet transports.
pub trait Out: Send {
    fn write(&mut self, bytes: &[u8]) -> impl Future<Output = std::io::Result<()>> + Send;
}

/// How a session ended (for logs and tests).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Quit,
    Closed,
    Idle,
    TimeLimit,
}

/// Runs a session until it ends. `wait_for_size`: telnet learns the window size after
/// connecting (NAWS), so the welcome's title goes out at once and the rest waits briefly
/// for the size. `opened`: when the channel opened, for the first-byte measurement.
pub async fn drive<O: Out>(
    ctx: Arc<Ctx>,
    mut session: Session,
    mut rx: mpsc::Receiver<Input>,
    out: &mut O,
    wait_for_size: Option<std::time::Duration>,
    opened: Instant,
) -> std::io::Result<End> {
    let started = Instant::now();
    out.write(&wire(&head())).await?;
    let first_byte = opened.elapsed();

    // Input that arrives while waiting for the size is handled after the welcome.
    let mut early: Vec<Vec<u8>> = Vec::new();
    if let Some(wait) = wait_for_size {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Some(Input::Resize(w, h))) => {
                    session.resize(w, h);
                    break;
                }
                Ok(Some(Input::Data(d))) => early.push(d),
                Ok(Some(Input::Echo(on))) => session.echo = on,
                Ok(None) => return Ok(End::Closed),
                Err(_) => break,
            }
        }
    }
    let snap = ctx.store.get();
    let rest = session.welcome_rest(&snap);
    out.write(&wire(&rest)).await?;
    tracing::debug!(
        first_byte_ms = first_byte.as_secs_f64() * 1000.0,
        welcome_ms = opened.elapsed().as_secs_f64() * 1000.0,
        "terminal: welcome sent"
    );

    let hard_stop = tokio::time::Instant::from_std(started + MAX_SESSION);
    let mut pending = early;
    loop {
        let input = if !pending.is_empty() {
            Input::Data(pending.remove(0))
        } else {
            tokio::select! {
                _ = tokio::time::sleep_until(hard_stop) => {
                    out.write(&wire("\nThis session reached its 2-hour limit. Bye.\n")).await?;
                    return Ok(End::TimeLimit);
                }
                r = tokio::time::timeout(IDLE, rx.recv()) => match r {
                    Err(_) => {
                        out.write(&wire("\nClosed after 10 minutes without input. Bye.\n")).await?;
                        return Ok(End::Idle);
                    }
                    Ok(None) => return Ok(End::Closed),
                    Ok(Some(i)) => i,
                }
            }
        };
        match input {
            Input::Resize(w, h) => session.resize(w, h),
            Input::Echo(on) => session.echo = on,
            Input::Data(bytes) => {
                let mut echo = Vec::new();
                let mut edits = Vec::new();
                session.editor.feed(&bytes, &mut echo, &mut edits);
                if session.echo && !echo.is_empty() {
                    out.write(&echo).await?;
                }
                for e in edits {
                    let reply = match e {
                        Edit::Line(l) => session.handle_line(&l, &ctx).await,
                        Edit::Interrupt => Reply {
                            text: session.prompt.clone(),
                            quit: false,
                        },
                        Edit::Eof => Reply {
                            text: "\nBye.\n".into(),
                            quit: true,
                        },
                    };
                    out.write(&wire(&reply.text)).await?;
                    if reply.quit {
                        return Ok(End::Quit);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(e: &mut LineEditor, bytes: &[u8]) -> (Vec<u8>, Vec<Edit>) {
        let mut echo = Vec::new();
        let mut edits = Vec::new();
        e.feed(bytes, &mut echo, &mut edits);
        (echo, edits)
    }

    #[test]
    fn editor_lines_and_line_endings() {
        let mut e = LineEditor::default();
        let (echo, edits) = feed(&mut e, b"ab\r\ncd\r\0ef\n");
        assert_eq!(
            edits,
            [
                Edit::Line("ab".into()),
                Edit::Line("cd".into()),
                Edit::Line("ef".into())
            ]
        );
        assert_eq!(echo, b"ab\r\ncd\r\nef\r\n");
        // CR at the end of one read, LF at the start of the next: still one Enter.
        let (_, edits) = feed(&mut e, b"x\r");
        assert_eq!(edits, [Edit::Line("x".into())]);
        let (_, edits) = feed(&mut e, b"\ny\r");
        assert_eq!(edits, [Edit::Line("y".into())]);
    }

    #[test]
    fn editor_backspace_ctrl_and_escapes() {
        let mut e = LineEditor::default();
        let (echo, edits) = feed(&mut e, b"abc\x7f\x08d\x1b[A\x1bOB\x1b[1;5Ce\r");
        assert_eq!(edits, [Edit::Line("ad".to_string() + "e")]);
        assert_eq!(echo, b"abc\x08 \x08\x08 \x08de\r\n");
        let (_, edits) = feed(&mut e, b"zz\x03");
        assert_eq!(edits, [Edit::Interrupt]);
        let (_, edits) = feed(&mut e, b"\r");
        assert_eq!(
            edits,
            [Edit::Line(String::new())],
            "Ctrl-C cleared the line"
        );
        let (_, edits) = feed(&mut e, b"q\x04");
        assert!(edits.is_empty(), "Ctrl-D on a non-empty line does nothing");
        let (_, edits) = feed(&mut e, b"\x15\x04");
        assert_eq!(edits, [Edit::Eof]);
        // Non-ASCII and other controls never reach the line.
        let mut e = LineEditor::default();
        let (_, edits) = feed(&mut e, "k\u{e5}\x07\x00x\r".as_bytes());
        assert_eq!(edits, [Edit::Line("kx".into())]);
    }

    #[test]
    fn editor_caps_line_length() {
        let mut e = LineEditor::default();
        let long = vec![b'a'; MAX_LINE + 50];
        let (echo, _) = feed(&mut e, &long);
        assert_eq!(echo.len(), MAX_LINE);
        let (_, edits) = feed(&mut e, b"\r");
        assert_eq!(edits, [Edit::Line("a".repeat(MAX_LINE))]);
    }

    #[test]
    fn wire_uses_crlf() {
        assert_eq!(wire("a\nb\n"), b"a\r\nb\r\n");
        assert!(head().starts_with(TITLE));
    }

    #[test]
    fn random_is_in_range() {
        for n in 1..20 {
            assert!(random_below(n) < n);
        }
    }

    #[test]
    fn kinds() {
        assert_eq!(parse_kind("MUD"), Some(Kind::Mud));
        assert_eq!(parse_kind("ssh"), Some(Kind::App));
        assert_eq!(parse_kind("moo"), None);
    }
}
