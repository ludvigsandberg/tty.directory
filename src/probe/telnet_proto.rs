//! Telnet protocol layer (RFC 854/855), shared by the MSSP probe and (from M6) the telnet
//! interface.
//!
//! * [`Parser`] is incremental: feed it bytes as they arrive (in any split) and it emits
//!   [`Event`]s: data, option negotiation, subnegotiation. `IAC IAC` is unescaped in data
//!   and in subnegotiation payloads; subnegotiations are capped.
//! * [`Negotiator`] answers negotiation politely and can't loop: it accepts only the options
//!   it is told to, refuses everything else, and replies at most once per state change
//!   (RFC 1143's "don't acknowledge what is already true").

pub const IAC: u8 = 255;
pub const DONT: u8 = 254;
pub const DO: u8 = 253;
pub const WONT: u8 = 252;
pub const WILL: u8 = 251;
pub const SB: u8 = 250;
pub const SE: u8 = 240;

/// Default subnegotiation cap (SPEC §6.3: 16 KB).
pub const SB_CAP: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Application data (IAC IAC already unescaped).
    Data(Vec<u8>),
    Will(u8),
    Wont(u8),
    Do(u8),
    Dont(u8),
    /// A complete subnegotiation: option and payload (IAC IAC unescaped).
    Subneg(u8, Vec<u8>),
    /// A subnegotiation that exceeded the cap; its payload was discarded.
    SubnegTooLong(u8),
    /// Any other two-byte command (NOP, GA, AYT, …).
    Command(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum St {
    Data,
    Iac,
    Opt(u8),
    SbOpt,
    SbData,
    SbIac,
}

#[derive(Debug)]
pub struct Parser {
    st: St,
    sb_opt: u8,
    sb: Vec<u8>,
    sb_cap: usize,
    sb_overflow: bool,
}

impl Default for Parser {
    fn default() -> Self {
        Parser::new(SB_CAP)
    }
}

impl Parser {
    pub fn new(sb_cap: usize) -> Parser {
        Parser {
            st: St::Data,
            sb_opt: 0,
            sb: Vec::new(),
            sb_cap,
            sb_overflow: false,
        }
    }

    /// True while a subnegotiation is open (bytes received, no IAC SE yet).
    pub fn in_subneg(&self) -> bool {
        matches!(self.st, St::SbOpt | St::SbData | St::SbIac)
    }

    pub fn feed(&mut self, bytes: &[u8], out: &mut Vec<Event>) {
        let mut data: Vec<u8> = Vec::new();
        let flush = |data: &mut Vec<u8>, out: &mut Vec<Event>| {
            if !data.is_empty() {
                out.push(Event::Data(std::mem::take(data)));
            }
        };
        for &b in bytes {
            match self.st {
                St::Data => {
                    if b == IAC {
                        self.st = St::Iac;
                    } else {
                        data.push(b);
                    }
                }
                St::Iac => match b {
                    IAC => {
                        data.push(IAC);
                        self.st = St::Data;
                    }
                    WILL | WONT | DO | DONT => self.st = St::Opt(b),
                    SB => self.st = St::SbOpt,
                    _ => {
                        flush(&mut data, out);
                        out.push(Event::Command(b));
                        self.st = St::Data;
                    }
                },
                St::Opt(cmd) => {
                    flush(&mut data, out);
                    out.push(match cmd {
                        WILL => Event::Will(b),
                        WONT => Event::Wont(b),
                        DO => Event::Do(b),
                        _ => Event::Dont(b),
                    });
                    self.st = St::Data;
                }
                St::SbOpt => {
                    self.sb_opt = b;
                    self.sb.clear();
                    self.sb_overflow = false;
                    self.st = St::SbData;
                }
                St::SbData => {
                    if b == IAC {
                        self.st = St::SbIac;
                    } else {
                        self.sb_push(b);
                    }
                }
                St::SbIac => match b {
                    IAC => {
                        self.sb_push(IAC);
                        self.st = St::SbData;
                    }
                    SE => {
                        flush(&mut data, out);
                        let payload = std::mem::take(&mut self.sb);
                        out.push(if self.sb_overflow {
                            Event::SubnegTooLong(self.sb_opt)
                        } else {
                            Event::Subneg(self.sb_opt, payload)
                        });
                        self.st = St::Data;
                    }
                    // IAC + anything else inside SB is malformed; ignore it and stay in SB.
                    _ => self.st = St::SbData,
                },
            }
        }
        flush(&mut data, out);
    }

    fn sb_push(&mut self, b: u8) {
        if self.sb.len() < self.sb_cap {
            self.sb.push(b);
        } else {
            self.sb_overflow = true;
        }
    }
}

/// Three-byte negotiation command.
pub fn cmd(verb: u8, opt: u8) -> [u8; 3] {
    [IAC, verb, opt]
}

/// Escapes IAC in outgoing data.
pub fn escape(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    for &b in data {
        out.push(b);
        if b == IAC {
            out.push(IAC);
        }
    }
    out
}

/// Per-option negotiation state. Options are enabled only if listed in `accept_remote`
/// (things the peer may do, e.g. MSSP) or `accept_local` (things we will do, e.g. NAWS on
/// the server side). Each refusal is sent at most once per option, so a misbehaving peer
/// can't make us loop.
#[derive(Debug)]
pub struct Negotiator {
    accept_remote: Vec<u8>,
    accept_local: Vec<u8>,
    remote_on: [bool; 256],
    local_on: [bool; 256],
    /// We asked (DO / WILL) and are waiting for the answer; the answer is not acknowledged.
    remote_pending: [bool; 256],
    local_pending: [bool; 256],
    refused_remote: [bool; 256],
    refused_local: [bool; 256],
}

impl Negotiator {
    pub fn new(accept_remote: &[u8], accept_local: &[u8]) -> Negotiator {
        Negotiator {
            accept_remote: accept_remote.to_vec(),
            accept_local: accept_local.to_vec(),
            remote_on: [false; 256],
            local_on: [false; 256],
            remote_pending: [false; 256],
            local_pending: [false; 256],
            refused_remote: [false; 256],
            refused_local: [false; 256],
        }
    }

    pub fn remote_enabled(&self, opt: u8) -> bool {
        self.remote_on[opt as usize]
    }

    pub fn local_enabled(&self, opt: u8) -> bool {
        self.local_on[opt as usize]
    }

    /// Offers an option we will do (server side: ECHO, SGA). Returns `IAC WILL opt`; the
    /// peer's DO / DONT answers it and is not acknowledged.
    pub fn offer_local(&mut self, opt: u8) -> [u8; 3] {
        debug_assert!(self.accept_local.contains(&opt));
        self.local_pending[opt as usize] = true;
        cmd(WILL, opt)
    }

    /// Asks the peer to do an option (server side: NAWS). Returns `IAC DO opt`.
    pub fn request_remote(&mut self, opt: u8) -> [u8; 3] {
        debug_assert!(self.accept_remote.contains(&opt));
        self.remote_pending[opt as usize] = true;
        cmd(DO, opt)
    }

    /// The reply (if any) to a negotiation event.
    pub fn respond(&mut self, ev: &Event) -> Option<[u8; 3]> {
        match *ev {
            Event::Will(o) => {
                let i = o as usize;
                if self.accept_remote.contains(&o) {
                    if std::mem::take(&mut self.remote_pending[i]) {
                        self.remote_on[i] = true;
                        None
                    } else if self.remote_on[i] {
                        None
                    } else {
                        self.remote_on[i] = true;
                        Some(cmd(DO, o))
                    }
                } else if self.refused_remote[i] {
                    None
                } else {
                    self.refused_remote[i] = true;
                    Some(cmd(DONT, o))
                }
            }
            Event::Wont(o) => {
                let i = o as usize;
                if std::mem::take(&mut self.remote_pending[i]) {
                    None
                } else if self.remote_on[i] {
                    self.remote_on[i] = false;
                    Some(cmd(DONT, o))
                } else {
                    None
                }
            }
            Event::Do(o) => {
                let i = o as usize;
                if self.accept_local.contains(&o) {
                    if std::mem::take(&mut self.local_pending[i]) {
                        self.local_on[i] = true;
                        None
                    } else if self.local_on[i] {
                        None
                    } else {
                        self.local_on[i] = true;
                        Some(cmd(WILL, o))
                    }
                } else if self.refused_local[i] {
                    None
                } else {
                    self.refused_local[i] = true;
                    Some(cmd(WONT, o))
                }
            }
            Event::Dont(o) => {
                let i = o as usize;
                if std::mem::take(&mut self.local_pending[i]) {
                    None
                } else if self.local_on[i] {
                    self.local_on[i] = false;
                    Some(cmd(WONT, o))
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(chunks: &[&[u8]]) -> Vec<Event> {
        let mut p = Parser::default();
        let mut out = Vec::new();
        for c in chunks {
            p.feed(c, &mut out);
        }
        out
    }

    #[test]
    fn data_and_escaped_iac() {
        assert_eq!(parse(&[b"hello"]), [Event::Data(b"hello".to_vec())]);
        assert_eq!(
            parse(&[&[b'a', IAC, IAC, b'b']]),
            [Event::Data(vec![b'a', IAC, b'b'])]
        );
    }

    #[test]
    fn negotiation_split_across_reads() {
        // IAC WILL 70 split byte by byte, around data.
        let ev = parse(&[b"hi", &[IAC], &[WILL], &[70], b"there"]);
        assert_eq!(
            ev,
            [
                Event::Data(b"hi".to_vec()),
                Event::Will(70),
                Event::Data(b"there".to_vec())
            ]
        );
        assert_eq!(
            parse(&[&[IAC, DO, 31, IAC, DONT, 1, IAC, WONT, 3]]),
            [Event::Do(31), Event::Dont(1), Event::Wont(3)]
        );
    }

    #[test]
    fn subnegotiation_with_escapes() {
        let ev = parse(&[
            &[IAC, SB, 70, 1, b'X', IAC, IAC, 2, b'Y'],
            &[IAC],
            &[SE],
            b"after",
        ]);
        assert_eq!(
            ev,
            [
                Event::Subneg(70, vec![1, b'X', IAC, 2, b'Y']),
                Event::Data(b"after".to_vec())
            ]
        );
    }

    #[test]
    fn unterminated_subnegotiation_stays_open() {
        let mut p = Parser::default();
        let mut out = Vec::new();
        p.feed(&[IAC, SB, 70, 1, b'A'], &mut out);
        assert!(out.is_empty());
        assert!(p.in_subneg());
        p.feed(&[IAC, SE], &mut out);
        assert_eq!(out, [Event::Subneg(70, vec![1, b'A'])]);
        assert!(!p.in_subneg());
    }

    #[test]
    fn oversized_subnegotiation_is_reported_not_kept() {
        let mut p = Parser::new(8);
        let mut out = Vec::new();
        let mut bytes = vec![IAC, SB, 70];
        bytes.extend(std::iter::repeat_n(b'x', 100));
        bytes.extend([IAC, SE]);
        p.feed(&bytes, &mut out);
        assert_eq!(out, [Event::SubnegTooLong(70)]);
    }

    #[test]
    fn other_commands_and_malformed_sb() {
        assert_eq!(
            parse(&[&[IAC, 241, b'x']]),
            [Event::Command(241), Event::Data(b"x".to_vec())]
        );
        // IAC + non-SE inside SB is ignored; the SB continues.
        assert_eq!(
            parse(&[&[IAC, SB, 24, b'a', IAC, 241, b'b', IAC, SE]]),
            [Event::Subneg(24, vec![b'a', b'b'])]
        );
    }

    #[test]
    fn negotiator_accepts_mssp_refuses_rest_once() {
        let mut n = Negotiator::new(&[70], &[]);
        assert_eq!(n.respond(&Event::Will(70)), Some(cmd(DO, 70)));
        assert!(n.remote_enabled(70));
        assert_eq!(n.respond(&Event::Will(70)), None); // already on: no ack loop
        assert_eq!(n.respond(&Event::Will(86)), Some(cmd(DONT, 86))); // MCCP2
        assert_eq!(n.respond(&Event::Will(86)), None); // refuse only once
        assert_eq!(n.respond(&Event::Do(31)), Some(cmd(WONT, 31))); // NAWS
        assert_eq!(n.respond(&Event::Do(31)), None);
        assert_eq!(n.respond(&Event::Dont(31)), None); // already off
        assert_eq!(n.respond(&Event::Wont(70)), Some(cmd(DONT, 70))); // acknowledge turning off
        assert_eq!(n.respond(&Event::Wont(70)), None);
        assert_eq!(n.respond(&Event::Data(vec![1])), None);
    }

    #[test]
    fn server_offers_are_not_acknowledged_twice() {
        const ECHO: u8 = 1;
        const SGA: u8 = 3;
        const NAWS: u8 = 31;
        let mut n = Negotiator::new(&[NAWS], &[ECHO, SGA]);
        assert_eq!(n.offer_local(ECHO), cmd(WILL, ECHO));
        assert_eq!(n.offer_local(SGA), cmd(WILL, SGA));
        assert_eq!(n.request_remote(NAWS), cmd(DO, NAWS));
        assert!(!n.local_enabled(ECHO));
        // The answers to our own offers get no reply (RFC 1143), but take effect.
        assert_eq!(n.respond(&Event::Do(ECHO)), None);
        assert!(n.local_enabled(ECHO));
        assert_eq!(n.respond(&Event::Dont(SGA)), None); // refused: stays off, no reply
        assert!(!n.local_enabled(SGA));
        assert_eq!(n.respond(&Event::Will(NAWS)), None);
        assert!(n.remote_enabled(NAWS));
        // A later change of mind is a request again, and is answered once.
        assert_eq!(n.respond(&Event::Dont(ECHO)), Some(cmd(WONT, ECHO)));
        assert_eq!(n.respond(&Event::Dont(ECHO)), None);
        // A client that refuses NAWS outright.
        let mut m = Negotiator::new(&[NAWS], &[ECHO]);
        m.request_remote(NAWS);
        assert_eq!(m.respond(&Event::Wont(NAWS)), None);
        assert!(!m.remote_enabled(NAWS));
    }

    #[test]
    fn escape_doubles_iac() {
        assert_eq!(escape(&[1, IAC, 2]), vec![1, IAC, IAC, 2]);
    }
}
