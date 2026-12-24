//! Greeting previews (D46): what an app's first screen looks like, as text.
//!
//! Bytes (a capture, or a stored greeting version, 0.3.0) are decoded (UTF-8, or CP437 when
//! they aren't UTF-8), then interpreted onto an 80×25 grid the way a terminal would draw
//! them, with a safe subset only:
//!
//! * kept: printable characters (through [`sanitize::screen_char`]), SGR colours (16, 256 and
//!   truecolor, the last quantized to the 256-colour palette), bold and reverse;
//! * applied to the grid, never stored: cursor position and relative moves (CUP/HVP, CUU,
//!   CUD, CUF, CUB, CNL, CPL, CHA, VPA), save/restore, clear screen and line (ED, EL), CR,
//!   LF, BS, TAB, index/reverse index; long screens scroll like a terminal;
//! * dropped: every other CSI (modes, device queries such as `ESC[6n`, scroll regions…),
//!   OSC, DCS, APC, PM and SOS strings, charset selection, C0/C1 controls.
//!
//! What's stored is only rows of `(fg, bg, flags, text)` spans as JSON, at most
//! [`MAX_BODY`] bytes, and for the stored greeting versions the same cells re-emitted as ANSI
//! ([`Preview::to_ansi`]). Nothing from the source bytes can reach a page or a terminal
//! except the characters `screen_char` allows, and HTML is escaped by the templates.

use maud::{Markup, html};
use serde::{Deserialize, Serialize};

use crate::sanitize::screen_char;

pub const COLS: usize = 80;
pub const ROWS: usize = 25;
/// Largest stored preview (JSON).
pub const MAX_BODY: usize = 16 * 1024;
/// Most input bytes interpreted (a capture or a paste); the rest is ignored.
pub const MAX_INPUT: usize = 64 * 1024;
/// Longest escape sequence parameter list or string accepted before it's abandoned.
const MAX_SEQ: usize = 256;

/// CP437 bytes 0x80–0xFF.
const CP437_HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{A0}";

/// UTF-8 when the bytes are valid UTF-8, otherwise CP437 (the DOS code page of BBS and MUD
/// art) for bytes 0x80–0xFF.
pub fn decode(bytes: &[u8]) -> String {
    let bytes = &bytes[..bytes.len().min(MAX_INPUT)];
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        // A capture can be cut in the middle of a UTF-8 character: still UTF-8.
        Err(e) if e.error_len().is_none() => {
            String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned()
        }
        Err(_) => {
            let high: Vec<char> = CP437_HIGH.chars().collect();
            bytes
                .iter()
                .map(|&b| {
                    if b < 0x80 {
                        b as char
                    } else {
                        high[(b - 0x80) as usize]
                    }
                })
                .collect()
        }
    }
}

/// The xterm 256-colour cube levels.
const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];

/// The nearest of the 256 xterm colours (cube or grey ramp) to an RGB colour.
pub fn rgb_to_256(r: u8, g: u8, b: u8) -> u8 {
    let near = |v: u8| -> usize {
        (0..6)
            .min_by_key(|&i| (CUBE[i] as i32 - v as i32).abs())
            .unwrap_or(0)
    };
    let (ri, gi, bi) = (near(r), near(g), near(b));
    let d = |a: [u8; 3]| -> i32 {
        (a[0] as i32 - r as i32).pow(2)
            + (a[1] as i32 - g as i32).pow(2)
            + (a[2] as i32 - b as i32).pow(2)
    };
    let cube = d([CUBE[ri], CUBE[gi], CUBE[bi]]);
    let avg = (r as i32 + g as i32 + b as i32) / 3;
    let gi2 = ((avg - 8).max(0) / 10).min(23) as u8;
    let gv = 8 + 10 * gi2;
    let grey = d([gv, gv, gv]);
    if grey < cube {
        232 + gi2
    } else {
        16 + 36 * ri as u8 + 6 * gi as u8 + bi as u8
    }
}

/// A cell's look. Colours are xterm indices; `None` is the panel's default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Attr {
    fg: Option<u8>,
    bg: Option<u8>,
    bold: bool,
    reverse: bool,
}

impl Attr {
    /// What a cell written now looks like: bold brightens the 8 basic colours (as BBS
    /// terminals do), reverse swaps foreground and background.
    fn cell(self) -> (Option<u8>, Option<u8>, bool) {
        let fg = match self.fg {
            Some(i) if self.bold && i < 8 => Some(i + 8),
            f => f,
        };
        if self.reverse {
            (Some(self.bg.unwrap_or(0)), Some(fg.unwrap_or(7)), self.bold)
        } else {
            (fg, self.bg, self.bold)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cell {
    ch: char,
    fg: Option<u8>,
    bg: Option<u8>,
    bold: bool,
}

impl Cell {
    fn blank(bg: Option<u8>) -> Cell {
        Cell {
            ch: ' ',
            fg: None,
            bg,
            bold: false,
        }
    }
}

enum State {
    Ground,
    Esc,
    /// `ESC (`, `ESC )`… : one more character (a charset designation), ignored.
    EscArg,
    Csi(String),
    /// An over-long CSI: skipped up to its final byte, so its parameters never print.
    CsiSkip,
    /// OSC, DCS, APC, PM, SOS: ignored until BEL or ST.
    Str {
        esc: bool,
        len: usize,
    },
}

/// An 80×25 screen that byte streams are drawn on.
struct Screen {
    cells: Vec<[Cell; COLS]>,
    x: usize,
    y: usize,
    /// The cursor is past the last column: the next character wraps first.
    wrap: bool,
    attr: Attr,
    saved: (usize, usize),
    state: State,
}

impl Screen {
    fn new() -> Screen {
        Screen {
            cells: vec![[Cell::blank(None); COLS]; ROWS],
            x: 0,
            y: 0,
            wrap: false,
            attr: Attr::default(),
            saved: (0, 0),
            state: State::Ground,
        }
    }

    fn line_feed(&mut self) {
        if self.y + 1 >= ROWS {
            self.cells.remove(0);
            self.cells.push([Cell::blank(None); COLS]);
        } else {
            self.y += 1;
        }
    }

    fn put(&mut self, c: char) {
        if self.wrap {
            self.x = 0;
            self.line_feed();
            self.wrap = false;
        }
        let (fg, bg, bold) = self.attr.cell();
        self.cells[self.y][self.x] = Cell {
            ch: c,
            fg,
            bg,
            bold,
        };
        if self.x + 1 >= COLS {
            self.wrap = true;
        } else {
            self.x += 1;
        }
    }

    fn blank(&self) -> Cell {
        Cell::blank(self.attr.cell().1)
    }

    fn erase(&mut self, from: (usize, usize), to: (usize, usize)) {
        let b = self.blank();
        for y in from.1..=to.1.min(ROWS - 1) {
            let (a, z) = (
                if y == from.1 { from.0 } else { 0 },
                if y == to.1 { to.0 } else { COLS - 1 },
            );
            for x in a..=z.min(COLS - 1) {
                self.cells[y][x] = b;
            }
        }
    }

    fn feed(&mut self, c: char) {
        match std::mem::replace(&mut self.state, State::Ground) {
            State::Ground => self.ground(c),
            State::Esc => self.escape(c),
            State::EscArg => {}
            State::Csi(mut p) => {
                if ('\u{40}'..='\u{7E}').contains(&c) {
                    self.csi(&p, c);
                } else if (' '..='?').contains(&c) {
                    if p.len() < MAX_SEQ {
                        p.push(c);
                        self.state = State::Csi(p);
                    } else {
                        self.state = State::CsiSkip;
                    }
                } else if c == '\u{1B}' {
                    self.state = State::Esc;
                }
                // Anything else (a control) abandons it.
            }
            State::CsiSkip => {
                if c == '\u{1B}' {
                    self.state = State::Esc;
                } else if !('\u{40}'..='\u{7E}').contains(&c) {
                    self.state = State::CsiSkip;
                }
            }
            State::Str { esc, len } => {
                if c == '\u{07}' || c == '\u{9C}' || (esc && c == '\\') {
                    return;
                }
                // Unterminated strings swallow what follows (harmlessly), up to a limit.
                if len < 64 * 1024 {
                    self.state = State::Str {
                        esc: c == '\u{1B}',
                        len: len + 1,
                    };
                }
            }
        }
    }

    fn ground(&mut self, c: char) {
        match c {
            '\u{1B}' => self.state = State::Esc,
            '\u{9B}' => self.state = State::Csi(String::new()),
            '\u{90}' | '\u{9D}' | '\u{98}' | '\u{9E}' | '\u{9F}' => {
                self.state = State::Str { esc: false, len: 0 }
            }
            '\r' => {
                self.x = 0;
                self.wrap = false;
            }
            '\n' | '\u{0B}' | '\u{0C}' => {
                // Servers send CRLF; MUDs often a bare LF and expect a new line.
                self.x = 0;
                self.wrap = false;
                self.line_feed();
            }
            '\u{08}' => {
                self.x = self.x.saturating_sub(1);
                self.wrap = false;
            }
            '\t' => {
                self.x = ((self.x / 8 + 1) * 8).min(COLS - 1);
                self.wrap = false;
            }
            c => {
                if let Some(c) = screen_char(c) {
                    self.put(c);
                }
            }
        }
    }

    fn escape(&mut self, c: char) {
        match c {
            '[' => self.state = State::Csi(String::new()),
            ']' | 'P' | 'X' | '^' | '_' => self.state = State::Str { esc: false, len: 0 },
            '(' | ')' | '*' | '+' | '-' | '.' | '/' | '#' | '%' | ' ' => self.state = State::EscArg,
            '7' => self.saved = (self.x, self.y),
            '8' => {
                (self.x, self.y) = self.saved;
                self.wrap = false;
            }
            'D' => self.line_feed(),
            'E' => {
                self.x = 0;
                self.line_feed();
            }
            'M' => self.y = self.y.saturating_sub(1),
            'c' => *self = Screen::new(),
            _ => {}
        }
    }

    fn csi(&mut self, params: &str, fin: char) {
        // Private (`?`, `<`, `=`, `>`) and intermediate-byte sequences are modes and
        // queries: never drawn.
        if params.starts_with(['?', '<', '=', '>'])
            || params.chars().any(|c| (' '..='/').contains(&c))
        {
            return;
        }
        let nums: Vec<u16> = params
            .split([';', ':'])
            .map(|p| p.parse::<u32>().unwrap_or(0).min(9999) as u16)
            .collect();
        let n = |i: usize, d: u16| -> usize {
            nums.get(i).copied().filter(|v| *v > 0).unwrap_or(d) as usize
        };
        self.wrap = false;
        match fin {
            'm' => self.sgr(&nums, params.is_empty()),
            'H' | 'f' => {
                self.y = (n(0, 1) - 1).min(ROWS - 1);
                self.x = (n(1, 1) - 1).min(COLS - 1);
            }
            'A' => self.y = self.y.saturating_sub(n(0, 1)),
            'B' => self.y = (self.y + n(0, 1)).min(ROWS - 1),
            'C' => self.x = (self.x + n(0, 1)).min(COLS - 1),
            'D' => self.x = self.x.saturating_sub(n(0, 1)),
            'E' => {
                self.x = 0;
                self.y = (self.y + n(0, 1)).min(ROWS - 1);
            }
            'F' => {
                self.x = 0;
                self.y = self.y.saturating_sub(n(0, 1));
            }
            'G' => self.x = (n(0, 1) - 1).min(COLS - 1),
            'd' => self.y = (n(0, 1) - 1).min(ROWS - 1),
            'J' => match nums.first().copied().unwrap_or(0) {
                0 => self.erase((self.x, self.y), (COLS - 1, ROWS - 1)),
                1 => self.erase((0, 0), (self.x, self.y)),
                _ => {
                    self.erase((0, 0), (COLS - 1, ROWS - 1));
                    // ANSI.SYS homes the cursor on a full clear; most art expects it.
                    (self.x, self.y) = (0, 0);
                }
            },
            'K' => match nums.first().copied().unwrap_or(0) {
                0 => self.erase((self.x, self.y), (COLS - 1, self.y)),
                1 => self.erase((0, self.y), (self.x, self.y)),
                _ => self.erase((0, self.y), (COLS - 1, self.y)),
            },
            's' => self.saved = (self.x, self.y),
            'u' => (self.x, self.y) = self.saved,
            _ => {}
        }
    }

    fn sgr(&mut self, p: &[u16], empty: bool) {
        if empty {
            self.attr = Attr::default();
            return;
        }
        let mut i = 0;
        while i < p.len() {
            match p[i] {
                0 => self.attr = Attr::default(),
                1 => self.attr.bold = true,
                22 => self.attr.bold = false,
                7 => self.attr.reverse = true,
                27 => self.attr.reverse = false,
                v @ 30..=37 => self.attr.fg = Some((v - 30) as u8),
                39 => self.attr.fg = None,
                v @ 40..=47 => self.attr.bg = Some((v - 40) as u8),
                49 => self.attr.bg = None,
                v @ 90..=97 => self.attr.fg = Some((v - 90 + 8) as u8),
                v @ 100..=107 => self.attr.bg = Some((v - 100 + 8) as u8),
                v @ (38 | 48) => {
                    let col = match p.get(i + 1) {
                        Some(5) => {
                            let c = p.get(i + 2).map(|c| (*c).min(255) as u8);
                            i += 2;
                            c
                        }
                        Some(2) => {
                            let ch =
                                |k: usize| p.get(i + k).map(|c| (*c).min(255) as u8).unwrap_or(0);
                            let c = rgb_to_256(ch(2), ch(3), ch(4));
                            i += 4;
                            Some(c)
                        }
                        _ => None,
                    };
                    if let Some(c) = col {
                        if v == 38 {
                            self.attr.fg = Some(c);
                        } else {
                            self.attr.bg = Some(c);
                        }
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
}

/// One run of characters with the same look: `(fg, bg, flags, text)`; colours are xterm
/// indices or -1 for the panel's default; flag 1 is bold.
pub type Span = (i16, i16, u8, String);

/// A stored preview: at most 25 rows of at most 80 characters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preview {
    pub rows: Vec<Vec<Span>>,
}

fn color(c: Option<u8>) -> i16 {
    c.map(i16::from).unwrap_or(-1)
}

impl Preview {
    /// Draws `bytes` (decoded with [`decode`]) and keeps the screen. `None` when nothing
    /// visible is left: no character other than spaces, and no coloured background.
    pub fn from_bytes(bytes: &[u8]) -> Option<Preview> {
        Preview::from_text(&decode(bytes))
    }

    pub fn from_text(text: &str) -> Option<Preview> {
        let mut s = Screen::new();
        for c in text.chars().take(MAX_INPUT) {
            s.feed(c);
        }
        let mut rows: Vec<Vec<Span>> = s
            .cells
            .iter()
            .map(|row| {
                // Trailing plain spaces carry nothing.
                let end = row
                    .iter()
                    .rposition(|c| c.ch != ' ' || c.bg.is_some())
                    .map(|i| i + 1)
                    .unwrap_or(0);
                let mut spans: Vec<Span> = Vec::new();
                for c in &row[..end] {
                    let (fg, bg, fl) = (color(c.fg), color(c.bg), u8::from(c.bold));
                    // A space shows only its background: merge it into a neighbour that
                    // has the same background.
                    match spans.last_mut() {
                        Some(last)
                            if last.1 == bg && (last.0 == fg && last.2 == fl || c.ch == ' ') =>
                        {
                            last.3.push(c.ch)
                        }
                        _ => spans.push((fg, bg, fl, c.ch.to_string())),
                    }
                }
                spans
            })
            .collect();
        while rows.last().is_some_and(|r| r.is_empty()) {
            rows.pop();
        }
        if rows.is_empty() {
            return None;
        }
        let mut p = Preview { rows };
        // At most MAX_BODY bytes: drop rows from the bottom.
        while p.body().len() > MAX_BODY && !p.rows.is_empty() {
            p.rows.pop();
        }
        (!p.rows.is_empty()).then_some(p)
    }

    /// The screen as ANSI text (0.3.0, a greeting version's stored content): each run of
    /// cells as one SGR (256-colour codes) plus its text, rows joined by CR LF. Re-emitted
    /// from the sanitized cells, so nothing the server sent survives except what the screen
    /// shows. Parsing it back gives the same screen (except bold reverse video on one of
    /// the 8 basic colours, which parses one shade brighter).
    pub fn to_ansi(&self) -> String {
        let mut out = String::new();
        for (y, row) in self.rows.iter().enumerate() {
            if y > 0 {
                out.push_str("\r\n");
            }
            for (fg, bg, fl, text) in row {
                out.push_str("\x1b[0");
                if fl & 1 == 1 {
                    out.push_str(";1");
                }
                if *fg >= 0 {
                    out.push_str(&format!(";38;5;{fg}"));
                }
                if *bg >= 0 {
                    out.push_str(&format!(";48;5;{bg}"));
                }
                out.push('m');
                out.push_str(text);
            }
        }
        out.push_str("\x1b[0m");
        out
    }

    /// A greeting version's fingerprint (0.3.0): SHA-256 of the cells and colours with
    /// every run of digits replaced by `#`, so live player counts, uptime counters, clocks
    /// and dates don't make a new version. A number's own separators belong to it ("1,284",
    /// "3.2", "12:05" are each one `#`), and a run of spaces counts as one (a number that
    /// changes length shifts the padding after it). Trailing blank cells don't count.
    pub fn fingerprint(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        for row in &self.rows {
            let mut line = String::new();
            for (fg, bg, fl, text) in row {
                line.push_str(&format!("\u{1}{fg},{bg},{fl}\u{2}"));
                line.push_str(&fingerprint_text(text));
            }
            h.update(line.trim_end().as_bytes());
            h.update(b"\n");
        }
        h.finalize().into()
    }

    /// The stored form.
    pub fn body(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// From the stored form, re-checked: at most 25 rows of 80 characters, colours in range,
    /// every character allowed by `screen_char`. `None` if it doesn't parse.
    pub fn from_body(body: &str) -> Option<Preview> {
        let mut p: Preview = serde_json::from_str(body).ok()?;
        p.rows.truncate(ROWS);
        for row in &mut p.rows {
            let mut left = COLS;
            row.retain_mut(|s| {
                s.0 = s.0.clamp(-1, 255);
                s.1 = s.1.clamp(-1, 255);
                s.2 &= 1;
                s.3 = s.3.chars().filter_map(screen_char).take(left).collect();
                left -= s.3.chars().count();
                !s.3.is_empty()
            });
        }
        Some(p)
    }

    /// Plain text, one line per row, trailing spaces trimmed (the terminal interface).
    pub fn plain(&self) -> String {
        self.rows
            .iter()
            .map(|r| {
                r.iter()
                    .map(|s| s.3.as_str())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
            .trim_end_matches('\n')
            .to_string()
    }

    /// Plain ASCII for the terminal interface: box drawing and blocks become `+-|#`, other
    /// non-ASCII characters `?` (the terminal output is ASCII only).
    pub fn ascii(&self) -> String {
        self.plain()
            .chars()
            .map(|c| match c {
                '\n' => '\n',
                c if c.is_ascii() && !c.is_ascii_control() => c,
                '─' | '━' | '═' | '╌' | '╍' => '-',
                '│' | '┃' | '║' | '╎' | '╏' => '|',
                '█' | '▓' | '▒' | '░' | '■' | '▄' | '▀' | '▌' | '▐' => '#',
                '·' | '∙' | '•' => '.',
                c if ('\u{2500}'..='\u{257F}').contains(&c) => '+',
                '\u{A0}' => ' ',
                _ => '?',
            })
            .collect()
    }

    /// The 80-column grid as HTML: a `<pre>` of spans whose classes pick colours from the
    /// terminal palette in the stylesheet (`f<n>` foreground, `g<n>` background, `b` bold).
    /// No colour values or styles in the markup (CSP).
    pub fn html(&self) -> Markup {
        html! {
            pre.tp {
                @for (i, row) in self.rows.iter().enumerate() {
                    @if i > 0 { "\n" }
                    @for (fg, bg, fl, text) in row {
                        @if *fg < 0 && *bg < 0 && *fl == 0 {
                            (text)
                        } @else {
                            span class=(classes(*fg, *bg, *fl)) { (text) }
                        }
                    }
                }
            }
        }
    }
}

fn classes(fg: i16, bg: i16, fl: u8) -> String {
    let mut c = Vec::new();
    if fg >= 0 {
        c.push(format!("f{fg}"));
    }
    if bg >= 0 {
        c.push(format!("g{bg}"));
    }
    if fl & 1 == 1 {
        c.push("b".to_string());
    }
    c.join(" ")
}

/// One span's text as the fingerprint sees it: each number (digits, and the `,` `.` `:`
/// between digits) is `#`; each run of spaces is one space.
fn fingerprint_text(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_digit() {
            // The number, separators included when a digit follows them.
            while i < chars.len()
                && (chars[i].is_ascii_digit()
                    || (matches!(chars[i], ',' | '.' | ':')
                        && chars.get(i + 1).is_some_and(char::is_ascii_digit)))
            {
                i += 1;
            }
            out.push('#');
        } else if c == ' ' {
            while i < chars.len() && chars[i] == ' ' {
                i += 1;
            }
            out.push(' ');
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(p: &Preview) -> Vec<String> {
        p.plain().lines().map(str::to_string).collect()
    }

    #[test]
    fn cp437_table_is_complete() {
        assert_eq!(CP437_HIGH.chars().count(), 128);
        assert_eq!(decode(&[0xC9, 0xCD, 0xBB]), "╔═╗");
        assert_eq!(decode(&[0xDB, b'A']), "█A");
        // Valid UTF-8 stays UTF-8, also when cut mid-character at the end.
        assert_eq!(decode("Välkommen".as_bytes()), "Välkommen");
        let mut cut = "ok é".as_bytes().to_vec();
        cut.pop();
        assert_eq!(decode(&cut), "ok ");
    }

    #[test]
    fn colours_are_kept() {
        let p =
            Preview::from_text("\x1b[1;31mRED\x1b[0m \x1b[38;5;196mX\x1b[48;2;0;0;255mY\x1b[0m")
                .unwrap();
        let row = &p.rows[0];
        // Bold red is bright red (9), bold. A plain space merges into the span before it
        // (only its background shows).
        assert_eq!(row[0], (9, -1, 1, "RED ".into()));
        assert_eq!(row[1], (196, -1, 0, "X".into()));
        // Truecolor blue → the nearest xterm colour (21).
        assert_eq!(row[2], (196, 21, 0, "Y".into()));
        // Bright colours and resets.
        let p = Preview::from_text("\x1b[92;104mok\x1b[39;49mno").unwrap();
        assert_eq!(
            p.rows[0],
            [(10, 12, 0, "ok".into()), (-1, -1, 0, "no".into())]
        );
        // Reverse video.
        let p = Preview::from_text("\x1b[7mR").unwrap();
        assert_eq!(p.rows[0], [(0, 7, 0, "R".into())]);
    }

    #[test]
    fn cursor_movement_is_applied_never_stored() {
        // Art drawn with positioning lands where a terminal would put it.
        let p =
            Preview::from_text("\x1b[2J\x1b[3;5HX\x1b[1;1HA\x1b[2CB\x1b[5;1H\x1b[10Gend").unwrap();
        let t = text(&p);
        assert_eq!(t[0], "A  B");
        assert_eq!(t[2], "    X");
        assert_eq!(t[4], "         end");
        // Erase to end of line, backspace, tab.
        let p = Preview::from_text("abcdef\x1b[3D\x1b[Kxy\r\n12\x083\tT").unwrap();
        assert_eq!(text(&p), ["abcxy", "13      T"]);
        let body = p.body();
        assert!(!body.contains('\u{1b}') && !body.contains("[3D"), "{body}");
    }

    #[test]
    fn everything_else_is_removed() {
        let p = Preview::from_text(concat!(
            "\x1b]0;window title\x07",           // OSC with BEL
            "\x1b]8;;http://evil\x1b\\",         // OSC 8 hyperlink with ST
            "\x1bP1$qm\x1b\\",                   // DCS
            "\x1b[6n\x1b[c\x1b[?25l\x1b[?1049h", // queries and private modes
            "\x1b(0",                            // charset
            "\x1b[1;5r",                         // scroll region
            "\u{9b}31mC1\u{9c}",                 // C1 CSI (a colour) and a stray ST
            "\x07\x00\x7f",                      // BEL, NUL, DEL
            "\u{202e}rtl\u{200b}x",              // bidi override and zero-width space
            "ok"
        ))
        .unwrap();
        assert_eq!(p.plain(), "C1rtlxok");
        let body = p.body();
        for bad in ["evil", "title", "\u{202e}", "\u{200b}", "\u{1b}", "$q"] {
            assert!(!body.contains(bad), "{bad:?} in {body}");
        }
    }

    #[test]
    fn hostile_sequences_are_inert() {
        // Huge parameters, endless sequences, unterminated strings.
        let mut s = String::from("\x1b[99999999;99999999H@");
        s.push_str(&"\x1b[".repeat(1000));
        s.push_str(&format!("\x1b[{}m", "1;".repeat(5000)));
        s.push_str("Z\x1b]");
        s.push_str(&"x".repeat(100_000));
        let p = Preview::from_text(&s).unwrap();
        // The cursor clamps to the grid; the unterminated OSC swallowed the rest.
        assert!(p.plain().contains('@'));
        assert!(p.rows.len() <= ROWS && p.body().len() <= MAX_BODY);
        // Random bytes never panic and never leave controls.
        let mut x: u32 = 1;
        for _ in 0..200 {
            let bytes: Vec<u8> = (0..2000)
                .map(|_| {
                    x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    (x >> 16) as u8
                })
                .collect();
            if let Some(p) = Preview::from_bytes(&bytes) {
                assert!(p.rows.len() <= ROWS);
                for r in &p.rows {
                    assert!(r.iter().map(|s| s.3.chars().count()).sum::<usize>() <= COLS);
                    assert!(r.iter().all(|s| s.3.chars().all(|c| !c.is_control())));
                }
                assert!(p.body().len() <= MAX_BODY);
            }
        }
    }

    #[test]
    fn truncated_to_80_by_25() {
        // Long lines wrap at 80; long screens scroll, keeping the last 25 lines.
        let p = Preview::from_text(&format!("{}\r\n", "x".repeat(100))).unwrap();
        assert_eq!(text(&p), ["x".repeat(80), "x".repeat(20)]);
        let lines: String = (1..=40).map(|i| format!("line {i}\r\n")).collect();
        let p = Preview::from_text(&lines).unwrap();
        let t = text(&p);
        assert_eq!(t.len(), ROWS - 1, "the cursor sits on an empty last line");
        assert_eq!(t[0], "line 17");
        assert_eq!(t.last().unwrap(), "line 40");
        // Exactly 80 columns then CRLF: no blank line in between (deferred wrap).
        let p = Preview::from_text(&format!("{}\r\nnext", "=".repeat(80))).unwrap();
        assert_eq!(text(&p), ["=".repeat(80), "next".to_string()]);
    }

    #[test]
    fn nothing_visible_is_none() {
        assert!(Preview::from_text("").is_none());
        assert!(Preview::from_text("   \r\n\x1b[0m\x1b[2J").is_none());
        // A coloured background is visible.
        assert!(Preview::from_text("\x1b[44m  ").is_some());
    }

    #[test]
    fn body_is_capped_and_round_trips() {
        // Every cell a different colour: the biggest possible body.
        let mut s = String::new();
        for y in 0..ROWS {
            for x in 0..COLS {
                s.push_str(&format!(
                    "\x1b[38;5;{}m\x1b[48;5;{}m#",
                    (x + y) % 256,
                    (x * 7 + y) % 256
                ));
            }
        }
        let p = Preview::from_text(&s).unwrap();
        assert!(p.body().len() <= MAX_BODY);
        assert!(p.rows.len() < ROWS, "rows dropped from the bottom to fit");
        assert_eq!(Preview::from_body(&p.body()), Some(p));
        // A tampered body is re-checked.
        let bad = r#"{"rows":[[[999,-5,7,"a\u001b[31mb\u202ec"]]]}"#;
        let p = Preview::from_body(bad).unwrap();
        assert_eq!(p.rows[0], [(255, -1, 1, "a[31mbc".into())]);
        assert!(Preview::from_body("not json").is_none());
    }

    #[test]
    fn html_escapes_and_uses_classes_only() {
        let p = Preview::from_text("\x1b[31m<script>&\x1b[0m plain").unwrap();
        let h = p.html().into_string();
        assert_eq!(
            h,
            "<pre class=\"tp\"><span class=\"f1\">&lt;script&gt;&amp; </span>plain</pre>"
        );
        assert!(!h.contains("style="));
    }

    #[test]
    fn ascii_for_the_terminal() {
        let p = Preview::from_bytes(&[
            0xC9, 0xCD, 0xBB, b'\r', b'\n', 0xBA, b'A', 0xBA, b'\r', b'\n', 0xDB, 0xE9,
        ])
        .unwrap();
        assert_eq!(p.ascii(), "+-+\n|A|\n#?");
    }

    #[test]
    fn fingerprints_ignore_digit_only_changes() {
        // 0.3.0: live player counts, uptime counters, clocks and dates don't make a new
        // version; any other text, or a colour, does.
        let fp = |s: &str| Preview::from_text(s).unwrap().fingerprint();
        let base = fp("WELCOME\r\nPlayers: \x1b[32m1,284\x1b[0m  up 41 days  12:05 2026-12-24");
        assert_eq!(
            base,
            fp("WELCOME\r\nPlayers: \x1b[32m7\x1b[0m  up 2 days  09:59 2027-01-03")
        );
        assert_ne!(
            base,
            fp("WELCOME!\r\nPlayers: \x1b[32m7\x1b[0m  up 2 days  09:59 2027-01-03")
        );
        assert_ne!(
            base,
            fp("WELCOME\r\nPlayers: \x1b[31m7\x1b[0m  up 2 days  09:59 2027-01-03")
        );
        assert_ne!(
            fp("v1 menu"),
            fp("v menu"),
            "a digit run is still a placeholder, not nothing"
        );
    }

    #[test]
    fn ansi_round_trips_to_the_same_screen() {
        // What a stored greeting version holds parses back to exactly the screen captured.
        for raw in [
            "\x1b[1;36m  BIG\x1b[0m \x1b[33mtext\x1b[0m\r\n\x1b[44m  \x1b[0m\r\n\r\nend",
            "\x1b[2J\x1b[5;10H\x1b[38;5;208morange\x1b[48;2;10;200;60m  \x1b[0m",
            "plain",
        ] {
            let p = Preview::from_text(raw).unwrap();
            assert_eq!(Preview::from_text(&p.to_ansi()), Some(p.clone()), "{raw:?}");
        }
        for slug in ["glasswater-shores", "qsl-board", "orbital-decay"] {
            let p = crate::dev_fixture::preview(slug, 0).unwrap().preview;
            assert_eq!(Preview::from_text(&p.to_ansi()), Some(p), "{slug}");
        }
    }

    #[test]
    fn rgb_quantizing() {
        assert_eq!(rgb_to_256(0, 0, 0), 16);
        assert_eq!(rgb_to_256(255, 255, 255), 231);
        assert_eq!(rgb_to_256(128, 128, 128), 244);
        assert_eq!(rgb_to_256(255, 0, 0), 196);
    }
}
