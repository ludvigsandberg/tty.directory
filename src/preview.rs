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

/// A greeting's character set when it isn't UTF-8 (0.3.4): what the server declares (MSSP
/// `CHARSET`) or what a directory recorded (`apps.charset`). Without one, CP437.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Charset {
    /// The DOS code page of BBS and MUD art.
    Cp437,
    /// ISO-8859-1 / Windows-1252: accented Western European text.
    Latin1,
    /// Simplified Chinese (decoded as GB18030, its superset).
    Gbk,
    /// Traditional Chinese.
    Big5,
    /// Korean.
    EucKr,
}

impl Charset {
    /// From a name as servers and directories write it ("GBK", "big5", "ISO-8859-1",
    /// "windows-1252", "EUC-KR", "IBM437"…). UTF-8 and ASCII are `None`: nothing to do.
    pub fn parse(name: &str) -> Option<Charset> {
        let n: String = name
            .trim()
            .to_ascii_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        Some(match n.as_str() {
            "gbk" | "gb2312" | "gb18030" | "cp936" | "euccn" | "936" => Charset::Gbk,
            "big5" | "big5hkscs" | "cp950" | "950" => Charset::Big5,
            "euckr" | "ksc5601" | "cp949" | "uhc" | "949" => Charset::EucKr,
            "iso88591" | "latin1" | "l1" | "windows1252" | "cp1252" | "iso885915" | "latin9" => {
                Charset::Latin1
            }
            "cp437" | "ibm437" | "437" | "pc8" => Charset::Cp437,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Charset::Cp437 => "cp437",
            Charset::Latin1 => "latin1",
            Charset::Gbk => "gbk",
            Charset::Big5 => "big5",
            Charset::EucKr => "euc-kr",
        }
    }
}

impl Charset {
    /// How the details list writes it (D56).
    pub fn label(self) -> &'static str {
        match self {
            Charset::Cp437 => "CP437",
            Charset::Latin1 => "Latin-1",
            Charset::Gbk => "GBK",
            Charset::Big5 => "Big5",
            Charset::EucKr => "EUC-KR",
        }
    }

    fn encoding(self) -> Option<&'static encoding_rs::Encoding> {
        match self {
            Charset::Gbk => Some(encoding_rs::GB18030),
            Charset::Big5 => Some(encoding_rs::BIG5),
            Charset::EucKr => Some(encoding_rs::EUC_KR),
            Charset::Latin1 => Some(encoding_rs::WINDOWS_1252),
            Charset::Cp437 => None,
        }
    }
}

/// What a greeting's bytes were read as (0.3.6, D56): the Charset line in the details.
/// A greeting in plain ASCII says nothing, so it has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Observed {
    Utf8,
    Legacy(Charset),
}

impl Observed {
    pub fn as_str(self) -> &'static str {
        match self {
            Observed::Utf8 => "utf-8",
            Observed::Legacy(c) => c.as_str(),
        }
    }

    pub fn parse(s: &str) -> Option<Observed> {
        if s == "utf-8" {
            Some(Observed::Utf8)
        } else {
            Charset::parse(s).map(Observed::Legacy)
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Observed::Utf8 => "UTF-8",
            Observed::Legacy(c) => c.label(),
        }
    }
}

/// A CJK charset guessed from bytes that aren't UTF-8 (D56), for a server that declares
/// none and has none on record. Mozilla's detector (chardetng, as in Firefox) picks the
/// likeliest legacy encoding; only GBK, Big5 and EUC-KR are taken, and only when the bytes
/// decode without a single error and most of the non-ASCII text comes out as CJK
/// characters (Han, Hangul, Kana, CJK punctuation and fullwidth forms, or the box drawing
/// those charsets carry). CP437 art rarely passes all three, and stays CP437.
pub fn detect_cjk(bytes: &[u8]) -> Option<Charset> {
    let bytes = &bytes[..bytes.len().min(MAX_INPUT)];
    let mut d = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    d.feed(bytes, true);
    let enc = d.guess(None, chardetng::Utf8Detection::Deny);
    let cs = if enc == encoding_rs::GBK || enc == encoding_rs::GB18030 {
        Charset::Gbk
    } else if enc == encoding_rs::BIG5 {
        Charset::Big5
    } else if enc == encoding_rs::EUC_KR {
        Charset::EucKr
    } else {
        return None;
    };
    let (text, errors) = cs.encoding()?.decode_without_bom_handling(bytes);
    if errors {
        return None;
    }
    let (mut high, mut cjk) = (0usize, 0usize);
    for c in text.chars().filter(|c| !c.is_ascii()) {
        high += 1;
        // Box drawing, block elements and geometric shapes.
        if is_wide(c) || matches!(c as u32, 0x2500..=0x25FF) {
            cjk += 1;
        }
    }
    (high >= 4 && cjk * 10 >= high * 8).then_some(cs)
}

/// UTF-8 when the bytes are valid UTF-8, otherwise a detected CJK charset ([`detect_cjk`]),
/// otherwise CP437 (the DOS code page of BBS and MUD art) for bytes 0x80–0xFF.
pub fn decode(bytes: &[u8]) -> String {
    decode_as(bytes, None)
}

/// UTF-8 when the bytes are valid UTF-8 (whatever the server declares), otherwise
/// `charset`, otherwise a detected CJK charset, otherwise CP437.
pub fn decode_as(bytes: &[u8], charset: Option<Charset>) -> String {
    decode_observed(bytes, charset).0
}

/// [`decode_as`], and what the bytes were read as (`None` for plain ASCII).
pub fn decode_observed(bytes: &[u8], charset: Option<Charset>) -> (String, Option<Observed>) {
    let bytes = &bytes[..bytes.len().min(MAX_INPUT)];
    let utf8 = |s: String| {
        let o = (!s.is_ascii()).then_some(Observed::Utf8);
        (s, o)
    };
    match std::str::from_utf8(bytes) {
        Ok(s) => utf8(s.to_string()),
        // A capture can be cut in the middle of a UTF-8 character: still UTF-8.
        Err(e) if e.error_len().is_none() => {
            utf8(String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned())
        }
        Err(_) => {
            let cs = charset
                .or_else(|| detect_cjk(bytes))
                .unwrap_or(Charset::Cp437);
            let text = match cs.encoding() {
                Some(enc) => enc.decode_without_bom_handling(bytes).0.into_owned(),
                None => {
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
            };
            (text, Some(Observed::Legacy(cs)))
        }
    }
}

/// East Asian wide and fullwidth characters: two columns in a terminal (Han, Hangul, Kana,
/// fullwidth forms, CJK punctuation).
fn is_wide(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115F | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF | 0xA000..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x20000..=0x3FFFD)
}

/// How many columns `c` takes. On a screen with CJK text (`cjk`), every non-ASCII
/// character does, as CJK terminals draw them: box drawing and the like are double-byte
/// characters in GBK, Big5 and EUC-KR, and the screens are laid out that way.
fn width(c: char, cjk: bool) -> usize {
    if is_wide(c) || (cjk && !c.is_ascii()) {
        2
    } else {
        1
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
    /// The right half of a wide character to its left (0.3.4): not a character itself.
    cont: bool,
}

impl Cell {
    fn blank(bg: Option<u8>) -> Cell {
        Cell {
            ch: ' ',
            fg: None,
            bg,
            bold: false,
            cont: false,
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
    /// The text has CJK characters: every non-ASCII character is two columns ([`width`]).
    cjk: bool,
}

impl Screen {
    fn new(cjk: bool) -> Screen {
        Screen {
            cells: vec![[Cell::blank(None); COLS]; ROWS],
            x: 0,
            y: 0,
            wrap: false,
            attr: Attr::default(),
            saved: (0, 0),
            state: State::Ground,
            cjk,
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
        let w = width(c, self.cjk);
        // A wide character doesn't fit in the last column: it starts the next line.
        if w == 2 && self.x + 1 >= COLS {
            self.x = 0;
            self.line_feed();
        }
        let (fg, bg, bold) = self.attr.cell();
        let cell = Cell {
            ch: c,
            fg,
            bg,
            bold,
            cont: false,
        };
        self.cells[self.y][self.x] = cell;
        if w == 2 {
            self.cells[self.y][self.x + 1] = Cell {
                ch: ' ',
                cont: true,
                ..cell
            };
        }
        if self.x + w >= COLS {
            self.x = COLS - 1;
            self.wrap = true;
        } else {
            self.x += w;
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
            // 0.3.6: the ideographic space is two columns wide (CJK screens use it inside box
            // art); stored as two plain spaces, so the columns after it stay where they are.
            '\u{3000}' => {
                self.put(' ');
                self.put(' ');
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
            'c' => *self = Screen::new(self.cjk),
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

    /// [`Preview::from_bytes`] for a server that declared (or is known to use) `charset`
    /// (0.3.4); valid UTF-8 is still read as UTF-8.
    pub fn from_bytes_as(bytes: &[u8], charset: Option<Charset>) -> Option<Preview> {
        Preview::from_text(&decode_as(bytes, charset))
    }

    /// The colours the screen uses (D56): 256 when any cell is beyond the basic 16 (true
    /// colour is stored as its nearest 256-colour shade), 16 when any is coloured at all.
    pub fn colour(&self) -> Option<crate::domain::facts::Colour> {
        use crate::domain::facts::Colour;
        let mut best = None;
        for (fg, bg, _, _) in self.rows.iter().flatten() {
            for c in [*fg, *bg] {
                if c >= 16 {
                    return Some(Colour::Xterm256);
                }
                if c >= 0 {
                    best = Some(Colour::Ansi16);
                }
            }
        }
        best
    }

    /// [`Preview::from_bytes_as`], and what the bytes were read as (0.3.6, D56).
    pub fn read(bytes: &[u8], charset: Option<Charset>) -> (Option<Preview>, Option<Observed>) {
        let (text, observed) = decode_observed(bytes, charset);
        (Preview::from_text(&text), observed)
    }

    pub fn from_text(text: &str) -> Option<Preview> {
        let mut s = Screen::new(text.chars().take(MAX_INPUT).any(is_wide));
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
                // The right halves of wide characters aren't characters.
                for c in row[..end].iter().filter(|c| !c.cont) {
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
        let cjk = p.cjk();
        for row in &mut p.rows {
            // 80 columns: a wide character takes two (0.3.4).
            let mut left = COLS;
            row.retain_mut(|s| {
                s.0 = s.0.clamp(-1, 255);
                s.1 = s.1.clamp(-1, 255);
                s.2 &= 1;
                let mut kept = String::new();
                for c in s.3.chars().filter_map(screen_char) {
                    let w = width(c, cjk);
                    if w > left {
                        break;
                    }
                    left -= w;
                    kept.push(c);
                }
                s.3 = kept;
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
        let cjk = self.cjk();
        html! {
            pre.tp {
                @for (i, row) in self.rows.iter().enumerate() {
                    @if i > 0 { "\n" }
                    @for (fg, bg, fl, text) in row {
                        @if *fg < 0 && *bg < 0 && *fl == 0 {
                            (cells(text, cjk))
                        } @else {
                            span class=(classes(*fg, *bg, *fl)) { (cells(text, cjk)) }
                        }
                    }
                }
            }
        }
    }

    /// The screen has CJK text (0.3.4): see [`width`].
    fn cjk(&self) -> bool {
        self.rows.iter().flatten().any(|s| s.3.chars().any(is_wide))
    }
}

/// A span's text with each two-column character in a `span.w`, two columns wide in the
/// stylesheet: CJK glyphs come from a fallback font whose width isn't the mono font's, so
/// without it the columns of a Chinese, Japanese or Korean screen drift apart.
fn cells(text: &str, cjk: bool) -> Markup {
    // (wide, text): runs of one-column characters, and each wide character on its own.
    let mut parts: Vec<(bool, String)> = Vec::new();
    for c in text.chars() {
        let wide = width(c, cjk) == 2;
        match parts.last_mut() {
            Some((false, run)) if !wide => run.push(c),
            _ => parts.push((wide, c.to_string())),
        }
    }
    html! {
        @for (wide, t) in &parts {
            @if *wide {
                @let (text, shift) = wide_cell(t);
                @match shift {
                    Shift::None => span.w { (text) },
                    Shift::Left => span.w.wl { (text) },
                    Shift::Right => span.w.wr { (text) },
                }
            } @else { (t) }
        }
    }
}

/// Where a wide cell's text starts (0.3.6): `.wl` half a column left, `.wr` half right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shift {
    None,
    Left,
    Right,
}

/// The horizontal arms of a box-drawing character: (left, right), each the line that
/// continues it (light, heavy or double), or `None`.
fn arms(c: char) -> Option<(Option<char>, Option<char>)> {
    const L: Option<char> = Some('─');
    const H: Option<char> = Some('━');
    const D: Option<char> = Some('═');
    Some(match c {
        '┌' | '└' | '├' | '╭' | '╰' | '┎' | '┖' | '┞' | '┟' | '┠' => (None, L),
        '┐' | '┘' | '┤' | '╮' | '╯' | '┒' | '┚' | '┦' | '┧' | '┨' => (L, None),
        '┬' | '┴' | '┼' | '┰' | '┸' | '╀' | '╁' | '╂' => (L, L),
        '┏' | '┗' | '┣' | '┍' | '┕' | '┝' | '┡' | '┢' => (None, H),
        '┓' | '┛' | '┫' | '┑' | '┙' | '┥' | '┩' | '┪' => (H, None),
        '┳' | '┻' | '╋' | '┯' | '┷' | '┿' | '╇' | '╈' => (H, H),
        '╔' | '╚' | '╠' | '╒' | '╘' | '╞' => (None, D),
        '╗' | '╝' | '╣' | '╕' | '╛' | '╡' => (D, None),
        '╦' | '╩' | '╬' | '╤' | '╧' | '╪' => (D, D),
        '╓' | '╙' | '╟' => (None, L),
        '╖' | '╜' | '╢' => (L, None),
        '╥' | '╨' | '╫' => (L, L),
        _ => return None,
    })
}

/// A wide (two-column) cell's text (0.3.4, 0.3.6). CJK terminals draw a box-drawing
/// character across both columns; one mono glyph is one column wide, so:
/// - a horizontal line is drawn twice (`──` stays a line, not dashes);
/// - a corner, tee or cross keeps its vertical stroke in the middle of the cell (where `│`
///   is, centred) and its horizontal arms run to the cell's edges: the glyph plus half a
///   column of its line on each side with an arm, the cell clipping the overhang;
/// - a block element (`▁`…`█`, shades) fills both columns.
fn wide_cell(t: &str) -> (String, Shift) {
    let mut cs = t.chars();
    let (Some(c), None) = (cs.next(), cs.next()) else {
        return (t.to_string(), Shift::None);
    };
    // ▀ ▁…█ ░▒▓ ▔ (full-width ones; left and right partial blocks stay single).
    if matches!(c, '─' | '━' | '═' | '\u{2580}'..='\u{2588}' | '\u{2591}'..='\u{2594}') {
        return (c.to_string().repeat(2), Shift::None);
    }
    match arms(c) {
        // Starts half a column left: the left arm's line fills [0, 0.5), the glyph sits in
        // [0.5, 1.5), the right arm's line fills [1.5, 2).
        Some((Some(l), r)) => (
            format!("{l}{c}{}", r.map(String::from).unwrap_or_default()),
            Shift::Left,
        ),
        // No left arm: the glyph at [0.5, 1.5), then the right arm.
        Some((None, Some(r))) => (format!("{c}{r}"), Shift::Right),
        _ => (t.to_string(), Shift::None),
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

    fn encoded(enc: &'static encoding_rs::Encoding, s: &str) -> Vec<u8> {
        enc.encode(s).0.into_owned()
    }

    #[test]
    fn charset_names() {
        for (name, want) in [
            ("GBK", Some(Charset::Gbk)),
            ("gb2312", Some(Charset::Gbk)),
            ("Big5", Some(Charset::Big5)),
            ("EUC-KR", Some(Charset::EucKr)),
            ("iso-8859-1", Some(Charset::Latin1)),
            ("windows-1252", Some(Charset::Latin1)),
            ("IBM437", Some(Charset::Cp437)),
            ("UTF-8", None),
            ("ASCII", None),
            ("klingon", None),
        ] {
            assert_eq!(Charset::parse(name), want, "{name}");
        }
    }

    #[test]
    fn cjk_charsets_are_detected_cp437_art_is_not() {
        // A GBK greeting with no declared charset (D56), like the seeded Chinese MUDs.
        let text = "\u{1b}[1;33m欢迎来到北大侠客行\u{1b}[0m\r\n\r\n    本游戏始于一九九五年，请输入您的英文名字：";
        let gbk = encoded(encoding_rs::GBK, text);
        assert_eq!(detect_cjk(&gbk), Some(Charset::Gbk));
        let (s, o) = decode_observed(&gbk, None);
        assert_eq!(s, text);
        assert_eq!(o, Some(Observed::Legacy(Charset::Gbk)));
        let big5 = encoded(
            encoding_rs::BIG5,
            "歡迎光臨失落的國度，請輸入您的英文名字：",
        );
        assert_eq!(detect_cjk(&big5), Some(Charset::Big5));
        // A declared charset still wins over the guess.
        assert_eq!(
            decode_observed(&gbk, Some(Charset::Latin1)).1,
            Some(Observed::Legacy(Charset::Latin1))
        );
        // CP437 BBS art: block shading, double-line box and a name. Stays CP437.
        let art: &[u8] = b"\xdb\xdb\xdb\xdb\xb2\xb2\xb1\xb1\xb0\xb0 \xc9\xcd\xcd\xcd\xcd\xcd\xcd\xcd\xcd\xbb\r\n\
            \xdb\xdb\xdb\xdb\xb2\xb2\xb1\xb1\xb0\xb0 \xba Vertrauen \xba\r\n\
            \xdb\xdb\xdb\xdb\xb2\xb2\xb1\xb1\xb0\xb0 \xc8\xcd\xcd\xcd\xcd\xcd\xcd\xcd\xcd\xbc\r\n\
            Login: ";
        assert_eq!(detect_cjk(art), None);
        let (s, o) = decode_observed(art, None);
        assert!(s.starts_with("████▓▓▒▒░░ ╔"), "{s}");
        assert_eq!(o, Some(Observed::Legacy(Charset::Cp437)));
        // Accented Latin-1 isn't taken for CJK either.
        assert_eq!(detect_cjk(b"Bienvenue \xe0 la Caf\xe9 des R\xeaves"), None);
        // UTF-8 and plain ASCII.
        assert_eq!(
            decode_observed("欢迎".as_bytes(), Some(Charset::Gbk)).1,
            Some(Observed::Utf8)
        );
        assert_eq!(decode_observed(b"Welcome", None).1, None);
    }

    #[test]
    fn legacy_charsets_decode_when_the_bytes_arent_utf8() {
        // A GBK greeting like 妖神之争's (0.3.4). Since 0.3.6 (D56) it is also detected
        // without a declared charset; see `cjk_charsets_are_detected_cp437_art_is_not`.
        let gbk = encoded(encoding_rs::GBK, "妖神之争 欢迎");
        assert_eq!(decode_as(&gbk, Some(Charset::Gbk)), "妖神之争 欢迎");
        assert_eq!(
            decode_as(&encoded(encoding_rs::BIG5, "歡迎光臨"), Some(Charset::Big5)),
            "歡迎光臨"
        );
        assert_eq!(
            decode_as(
                &encoded(encoding_rs::EUC_KR, "환영합니다"),
                Some(Charset::EucKr)
            ),
            "환영합니다"
        );
        assert_eq!(
            decode_as(b"Caf\xe9 \xe0 la carte", Some(Charset::Latin1)),
            "Café à la carte"
        );
        // Valid UTF-8 is UTF-8, whatever is declared.
        assert_eq!(decode_as("妖神".as_bytes(), Some(Charset::Big5)), "妖神");
    }

    #[test]
    fn wide_characters_take_two_columns() {
        // ESC[1;6H puts Z in the 6th column: after "ab" (2) and 妖 (2), one blank.
        let p = Preview::from_text("ab妖\x1b[1;6HZ").unwrap();
        assert_eq!(p.plain(), "ab妖 Z");
        // On a CJK screen box drawing is two columns too (GBK's double-byte ─).
        let p = Preview::from_text("──A\r\n妖").unwrap();
        assert_eq!(p.plain(), "──A\n妖");
        let p = Preview::from_text("──\x1b[1;5HA\r\n妖").unwrap();
        assert_eq!(
            p.plain(),
            "──A\n妖",
            "A lands right after two double-width rules"
        );
        // Without CJK text it stays one column (CP437 art).
        let p = Preview::from_text("──\x1b[1;3HA").unwrap();
        assert_eq!(p.plain(), "──A");
        // A wide character that doesn't fit in the last column starts the next line.
        let p = Preview::from_text(&format!("{}妖", "x".repeat(79))).unwrap();
        assert_eq!(p.plain(), format!("{}\n妖", "x".repeat(79)));
        // 40 wide characters fill a row of 80 columns.
        let p = Preview::from_text(&"妖".repeat(41)).unwrap();
        assert_eq!(p.plain(), format!("{}\n妖", "妖".repeat(40)));
    }

    #[test]
    fn wide_box_drawing_cells_keep_their_strokes_joined() {
        // Corners keep the stroke centred and run their arm to the cell edge.
        assert_eq!(wide_cell("┌"), ("┌─".into(), Shift::Right));
        assert_eq!(wide_cell("╮"), ("─╮".into(), Shift::Left));
        assert_eq!(wide_cell("┼"), ("─┼─".into(), Shift::Left));
        assert_eq!(wide_cell("╔"), ("╔═".into(), Shift::Right));
        assert_eq!(wide_cell("┻"), ("━┻━".into(), Shift::Left));
        // Lines and full-width blocks fill both columns; strokes and Han stay single.
        assert_eq!(wide_cell("─"), ("──".into(), Shift::None));
        assert_eq!(wide_cell("█"), ("██".into(), Shift::None));
        assert_eq!(wide_cell("▁"), ("▁▁".into(), Shift::None));
        assert_eq!(wide_cell("▌"), ("▌".into(), Shift::None));
        assert_eq!(wide_cell("│"), ("│".into(), Shift::None));
        assert_eq!(wide_cell("红"), ("红".into(), Shift::None));
        // An ideographic space keeps its two columns: the strokes below stay under the corners.
        let p = Preview::from_text("红\n┌──╮\n│\u{3000}\u{3000}│").unwrap();
        let plain = p.plain();
        let rows: Vec<&str> = plain.lines().map(str::trim_end).collect();
        assert_eq!(rows[1].chars().count(), 4);
        let cols = |s: &str| {
            s.chars()
                .map(|c| if c == ' ' { 1 } else { 2 })
                .sum::<usize>()
        };
        assert_eq!(cols(rows[1]), cols(rows[2]), "{rows:?}");
        let html = Preview::from_text("红 ┌─╮\n   │ │")
            .unwrap()
            .html()
            .into_string();
        assert!(
            html.contains(
                "<span class=\"w wr\">┌─</span><span class=\"w\">──</span><span class=\"w wl\">─╮</span>"
            ),
            "{html}"
        );
    }

    #[test]
    fn wide_characters_render_two_columns_wide_and_survive_storage() {
        let p = Preview::from_text("\x1b[33m妖神\x1b[0m ok").unwrap();
        let html = p.html().into_string();
        assert!(
            html.contains("<span class=\"w\">妖</span><span class=\"w\">神</span>"),
            "{html}"
        );
        // ASCII stays plain text (the space joins the coloured run before it, as always).
        assert!(
            html.contains("</span>ok") && !html.contains(">o<"),
            "{html}"
        );
        let back = Preview::from_body(&p.body()).unwrap();
        assert_eq!(back, p);
        // The stored form keeps at most 80 columns: 40 wide characters, not 80.
        let wide_row = Preview {
            rows: vec![vec![(-1, -1, 0, "妖".repeat(50))]],
        };
        let kept = Preview::from_body(&wide_row.body()).unwrap();
        assert_eq!(kept.rows[0][0].3.chars().count(), 40);
        // The archive's ANSI round-trips to the same screen.
        let q = Preview::from_text("── 妖神之争 ──\r\n\x1b[1;36m386\x1b[0m 位玩家").unwrap();
        assert_eq!(Preview::from_bytes(q.to_ansi().as_bytes()), Some(q));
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
