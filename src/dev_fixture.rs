//! Fake listing data for layout work (`TTYD_DEV_FAKE_DATA`, dev only; refused in prod).
//!
//! Rows exist only in memory and replace the DB load step; they are never written to SQLite,
//! so no probe can ever connect to these hosts. Real seed apps appear without taglines
//! (imports never carry them); fictional apps use `.example` hosts and stress the layout:
//! long names and taglines, non-ASCII, a hostile name, every kind/protocol/access/status,
//! dormant rows, zero/stale/missing players, and SSH apps that never have players (D23).

use crate::db::detail::{Day, Detail, MetaInfo, last_30_days};
use crate::domain::listing::{ListingRow, fresh_players};
use crate::domain::{Access, Kind, Protocol, State, Status};
use crate::sanitize::{clean_line, truncate_chars};

use Access::*;
use Kind::*;
use Protocol::*;
use Status::*;

/// Player data: `Fresh(n)`, `Stale(n)` (older than 1 h, must be ignored), or none.
#[derive(Clone, Copy)]
enum P {
    No,
    Fresh(i64),
    Stale(i64),
}

struct F {
    name: &'static str,
    tagline: &'static str,
    kind: Kind,
    protocol: Protocol,
    access: Access,
    host: &'static str,
    port: u16,
    user: &'static str,
    key_identity: bool,
    dormant: bool,
    status: Status,
    players: P,
    likes: i64,
    /// 30-day uptime percent; negative = no data.
    uptime: f64,
    /// Days since it went live.
    age_days: i64,
    tags: &'static str,
    /// Shared live with other users (D32).
    multi: bool,
}

const fn f(name: &'static str, kind: Kind, protocol: Protocol, host: &'static str, port: u16) -> F {
    F {
        name,
        tagline: "",
        kind,
        protocol,
        access: Open,
        host,
        port,
        user: "",
        key_identity: false,
        dormant: false,
        status: Up,
        players: P::No,
        likes: 0,
        uptime: 99.9,
        age_days: 400,
        tags: "",
        multi: true,
    }
}

#[rustfmt::skip]
fn fixtures() -> Vec<F> {
    vec![
        // Real seed apps (no taglines, as imported).
        F { players: P::Fresh(212), likes: 87, uptime: 99.98, tags: "game fantasy newbie-friendly", ..f("Aardwolf", Mud, Telnet, "aardmud.org", 23) },
        F { players: P::Fresh(98), likes: 64, uptime: 99.7, tags: "game fantasy", ..f("Discworld", Mud, Telnet, "discworld.starturtle.net", 4242) },
        F { players: P::Fresh(41), likes: 33, uptime: 98.2, tags: "game fantasy pvp", ..f("BatMUD", Mud, Telnet, "batmud.bat.org", 23) },
        F { players: P::Fresh(156), likes: 51, uptime: 100.0, tags: "game fantasy roleplay", ..f("Achaea", Mud, Telnet, "achaea.com", 23) },
        F { access: Guest, players: P::Fresh(23), likes: 40, uptime: 97.1, tags: "social community", ..f("LambdaMOO", Mud, Telnet, "lambda.moo.mud.org", 8888) },
        F { likes: 12, uptime: 99.5, tags: "community retro", ..f("Vertrauen", Bbs, Telnet, "vert.synchro.net", 23) },
        F { status: Down, likes: 9, uptime: 71.2, tags: "retro community", ..f("Level 29", Bbs, Telnet, "bbs.fozztexx.com", 23) },
        F { access: Registration, user: "new", likes: 120, uptime: 99.9, tags: "community tool", ..f("SDF Public Access UNIX System", Pubnix, Ssh, "sdf.org", 22) },
        F { access: Registration, likes: 75, uptime: 99.6, tags: "community social", ..f("tilde.town", Pubnix, Ssh, "tilde.town", 22) },
        F { status: Degraded, key_identity: true, likes: 58, uptime: 96.4, tags: "chat", ..f("ssh-chat", App, Ssh, "chat.shazow.net", 22) },

        // Fictional apps.
        F { tagline: "A sprawling high-fantasy world where seasons change and the dead do not stay buried", protocol: TelnetTls, players: P::Fresh(7), likes: 4, uptime: 93.0, age_days: 3, tags: "game fantasy roleplay newbie-friendly", ..f("The Long and Winding Realms of Eternal Twilight Shadowfall", Mud, TelnetTls, "twilight-realms.example", 4443) },
        F { tagline: "Shared 256x128 canvas. One pixel every 30 seconds. No accounts.", likes: 140, uptime: 99.99, age_days: 2, tags: "art social", ..f("pixelwar", App, Ssh, "pixelwar.example", 2222) },
        F { tagline: "Door games, message bases and a sysop who still answers chat requests", status: Down, likes: 17, uptime: 0.0, tags: "retro community", ..f("Hearthstone Tavern BBS", Bbs, Telnet, "hearthstone-bbs.example", 23) },
        F { tagline: "Small, quiet pubnix for people who write in plain text", access: Registration, status: Unknown, uptime: -1.0, age_days: 0, tags: "community", ..f("nullspace", Pubnix, Ssh, "nullspace.example", 22) },
        F { tagline: "Swedish-language MUD set on a lighthouse island in Kolmården", players: P::Fresh(3), likes: 6, uptime: 98.9, tags: "game roleplay", ..f("Kolmårdens Fyrtorn", Mud, Telnet, "fyrtorn.example", 4000) },
        F { tagline: "Correspondence chess over SSH: games last days, moves take seconds", key_identity: true, likes: 29, uptime: 99.2, age_days: 5, tags: "game", ..f("chess-at-midnight", App, Ssh, "chess.example", 22) },
        F { tagline: "Hard sci-fi trading and piracy across 4,000 star systems", protocol: TelnetTls, players: P::Fresh(0), likes: 21, uptime: 99.4, tags: "game sci-fi pvp", ..f("Starport Kessel", Mud, TelnetTls, "kessel.example", 992) },
        F { tagline: "Gothic horror MUSH, consent-based roleplay, staffed nightly", dormant: true, status: Down, likes: 14, uptime: 0.0, tags: "roleplay", ..f("Old Gods MUSH", Mud, Telnet, "oldgods.example", 4201) },
        F { tagline: "The last FidoNet node in the Rust Belt", dormant: true, status: Down, likes: 3, uptime: 12.5, tags: "retro", ..f("Rust Belt BBS", Bbs, Telnet, "rustbelt.example", 23) },
        F { tagline: "Typing races against whoever else is online", likes: 47, uptime: 99.8, age_days: 6, tags: "game social", ..f("keyrace", App, Ssh, "keyrace.example", 2022) },
        F { tagline: "Cyberpunk MUD with a player-run economy", players: P::Stale(88), likes: 19, uptime: 95.1, tags: "game sci-fi", ..f("Neon Undercity", Mud, Telnet, "undercity.example", 7777) },
        F { tagline: "Anonymous IRC-style chat rooms, no accounts, nothing logged", status: Degraded, likes: 8, uptime: 91.3, tags: "chat", ..f("whisper", App, Ssh, "whisper.example", 22) },
        F { tagline: "A MOO for teaching programming with live objects", access: Guest, players: P::Fresh(2), likes: 11, uptime: 99.0, tags: "tool community", ..f("SchoolMOO", Mud, Telnet, "schoolmoo.example", 7777) },
        F { tagline: "ANSI art gallery and drawing board", access: Guest, likes: 36, uptime: 99.7, tags: "art retro", ..f("ANSI Atelier", Bbs, Ssh, "atelier.example", 2323) },
        F { tagline: "Text-only social network with a daily newspaper", likes: 52, uptime: 99.95, age_days: 1, tags: "social community", ..f("the.daily.tty", App, Ssh, "daily.example", 22) },
        F { tagline: "", players: P::Fresh(1284), likes: 210, uptime: 99.9, tags: "game fantasy pvp", ..f("Glasswater Shores", Mud, Telnet, "glasswater.example", 23) },
        F { tagline: "Wiki, mail, gopher hole and a shared tmux for every member", access: Registration, user: "join", likes: 63, uptime: 99.3, tags: "community tool", ..f("tilde.example", Pubnix, Ssh, "tilde.example", 22) },
        F { tagline: "Persistent roguelike where everyone shares one dungeon", players: P::Fresh(34), protocol: TelnetTls, likes: 44, uptime: 98.7, tags: "game", ..f("Deepdelve", Mud, TelnetTls, "deepdelve.example", 4243) },
        F { tagline: "Weather, news and train times as a BBS menu", status: Unknown, uptime: -1.0, likes: 0, age_days: 0, tags: "tool retro", ..f("Telegraph Office", Bbs, Telnet, "telegraph.example", 2323) },
        F { tagline: "Collaborative ASCII city that grows one block a day", likes: 25, uptime: 97.8, tags: "art social", ..f("asciiburg", App, Ssh, "asciiburg.example", 22) },
        F { tagline: "Pirate MUD: ships, ports, plunder and parrots that remember things", players: P::Fresh(17), likes: 15, uptime: 99.1, tags: "game fantasy", ..f("Black Flag", Mud, Telnet, "blackflag.example", 5000) },
        F { tagline: "IPv6-only pubnix", access: Registration, likes: 5, uptime: 99.6, tags: "community", ..f("v6.town", Pubnix, Ssh, "2001:db8::42", 22) },
        F { tagline: "Retro door game tournaments every Friday", status: Degraded, players: P::Fresh(9), likes: 13, uptime: 94.4, tags: "game retro", ..f("Doorway BBS", Bbs, Telnet, "doorway.example", 23) },
        F { tagline: "Murder mystery parties for 6–12 players", players: P::Fresh(12), likes: 26, uptime: 99.0, age_days: 4, tags: "game roleplay social", ..f("Manor House Mysteries", Mud, Telnet, "manor.example", 4000) },
        F { tagline: "Write a haiku, read a haiku", multi: false, likes: 31, uptime: 99.99, tags: "art", ..f("haiku", App, Ssh, "haiku.example", 22) },
        F { tagline: "Hostile-name test: must render as inert text", likes: 0, uptime: 50.0, tags: "other", ..f("<script>alert(1)</script>\u{1B}[31m\u{202E}evil", Other, Telnet, "evil.example", 23) },
        F { tagline: "Space station survival with 8-hour real-time days", players: P::Fresh(56), likes: 39, uptime: 99.5, tags: "game sci-fi", ..f("Orbital Decay", Mud, Telnet, "orbital.example", 6000) },
        F { tagline: "Bulletin board for amateur radio operators", access: Registration, likes: 7, uptime: 99.8, tags: "community", ..f("QSL Board", Bbs, Telnet, "qsl.example", 23) },
        F { tagline: "Gopher, finger and a guestbook from 1996", status: Down, likes: 22, uptime: 64.0, tags: "retro", ..f("Phlogiston Pubnix", Pubnix, Ssh, "phlog.example", 22) },
        F { tagline: "Real-time multiplayer snake", players: P::No, likes: 18, uptime: 98.0, tags: "game", ..f("snek", App, Ssh, "snek.example", 3000) },
        F { tagline: "Knights, dragons and an elaborate crafting system", players: P::Fresh(64), likes: 28, uptime: 99.6, tags: "game fantasy", ..f("Ironhold", Mud, Telnet, "ironhold.example", 4000) },
        F { tagline: "Choose-your-own-adventure stories voted on by everyone connected", likes: 10, uptime: 99.4, age_days: 6, tags: "game social", ..f("crowdfiction", App, Ssh, "crowdfiction.example", 22) },
        F { tagline: "Mars colony management MUD", protocol: TelnetTls, players: P::Stale(5), likes: 2, uptime: 88.0, tags: "game sci-fi", ..f("Red Dust", Mud, TelnetTls, "reddust.example", 992) },
        F { tagline: "A MUCK of anthropomorphic animals and slow-burn stories", access: Registration, players: P::Fresh(71), likes: 34, uptime: 99.7, tags: "roleplay social", ..f("Bramblewood MUCK", Mud, Telnet, "bramblewood.example", 8888) },
        F { tagline: "Unix shell accounts for students, free forever", access: Registration, user: "apply", status: Degraded, likes: 41, uptime: 92.6, tags: "community tool", ..f("campus.shell", Pubnix, Ssh, "campus.example", 2200) },
    ]
}

/// The fixture as listing rows at `now`. `count` > base size repeats the set with
/// suffixed slugs (for checking the page budget at ~500 rows).
pub fn rows(now: i64, count: usize) -> Vec<ListingRow> {
    let base = fixtures();
    let n = count.max(base.len());
    (0..n)
        .map(|i| {
            let fx = &base[i % base.len()];
            let round = i / base.len();
            let name = truncate_chars(&clean_line(fx.name), crate::domain::caps::NAME).to_string();
            let mut slug = crate::domain::slug::base_slug(&name, fx.host);
            if round > 0 {
                slug = crate::domain::slug::candidate(&slug, round as u32 + 1);
            }
            let (players, sampled) = match fx.players {
                P::No => (None, None),
                P::Fresh(n) => (Some(n), Some(now - 120)),
                P::Stale(n) => (Some(n), Some(now - 5 * 3600)),
            };
            let tagline = clean_line(fx.tagline);
            let status_since = match fx.status {
                Up => Some(now - (3 + seed_of(&slug) % 40) * 86400 - 7 * 3600),
                Degraded => Some(now - 300),
                // Dormant means down for more than 14 days (§5).
                Down if fx.dormant => Some(now - 20 * 86400 - 3 * 3600),
                Down => Some(now - 2 * 3600 - 10 * 60),
                Unknown => None,
            };
            ListingRow {
                slug,
                name,
                tagline: (!tagline.is_empty()).then_some(tagline),
                kind: fx.kind,
                protocol: fx.protocol,
                access: fx.access,
                host: fx.host.to_string(),
                port: fx.port,
                ssh_user: (!fx.user.is_empty()).then(|| fx.user.to_string()),
                uses_key_identity: fx.key_identity,
                state: if fx.dormant {
                    State::Dormant
                } else {
                    State::Live
                },
                status: fx.status,
                status_since,
                last_checked_at: (fx.status != Unknown).then_some(now - 60 * (1 + (i as i64 % 5))),
                players: if fx.protocol == Ssh {
                    None
                } else {
                    fresh_players(players, sampled, now)
                },
                likes: fx.likes,
                uptime30: (fx.uptime >= 0.0).then_some(fx.uptime),
                // The fixture's history always spans 30 days (see `detail`).
                uptime_days: 30,
                live_at: Some(now - fx.age_days * 86400 - i as i64 * 3600),
                tags: {
                    let mut t: Vec<String> =
                        fx.tags.split_whitespace().map(str::to_string).collect();
                    t.sort();
                    t
                },
                // The first 10 fixtures are the real seed apps: imported, like in a real DB.
                imported: i % base.len() < REAL_SEED,
                featured_rank: if round == 0 { featured(fx.name) } else { None },
                featured_note: if round == 0 {
                    featured_note(fx.name).map(str::to_string)
                } else {
                    None
                },
                multi_user: fx.multi,
                // One app whose MSSP count never moves, so the dimmed count shows.
                players_static: round == 0 && fx.name == "Bramblewood MUCK",
                // D57: MSSP apps report a language; D58: one English name for a Swedish one.
                languages: match fx.players {
                    P::No => vec![],
                    _ if fx.name.starts_with("Kolmårdens") => vec!["Swedish".to_string()],
                    _ => vec!["English".to_string()],
                },
                name_en: fx
                    .name
                    .starts_with("Kolmårdens")
                    .then(|| "Kolmården Lighthouse".to_string()),
                // Genre comes from MSSP, so only apps that report players have one.
                genre: match fx.players {
                    P::No => None,
                    _ if fx.tags.contains("sci-fi") => Some("Science Fiction".to_string()),
                    _ if fx.tags.contains("fantasy") => Some("Fantasy".to_string()),
                    _ => None,
                },
            }
        })
        .collect()
}

/// Fake `down` → `up` transitions so "Back up" shows in fake-data mode. The last one is
/// too short a down period (< 6 h) and must not be shown.
pub fn back_up_events(now: i64) -> Vec<crate::domain::rightnow::BackUpEvent> {
    let h = 3600;
    let ev = |slug: &str, back_ago: i64, down_for: i64| crate::domain::rightnow::BackUpEvent {
        slug: slug.into(),
        back_at: now - back_ago,
        down_since: now - back_ago - down_for,
    };
    vec![
        ev("vertrauen", 2 * h, 3 * 86400 + 4 * h),
        ev("qsl-board", 40 * 60, 7 * h + 20 * 60),
        ev("orbital-decay", 30 * 60, 2 * h),
    ]
}

/// How many leading fixtures are the real seed apps.
const REAL_SEED: usize = 10;

/// "Start here" picks in the fixture (set with `ttyd feature` in a real DB).
fn featured(name: &str) -> Option<i64> {
    match name {
        "Aardwolf" => Some(1),
        "pixelwar" => Some(2),
        "SDF Public Access UNIX System" => Some(3),
        "LambdaMOO" => Some(4),
        "Vertrauen" => Some(5),
        _ => None,
    }
}

/// Curator's notes for some picks (`ttyd feature … --note` in a real DB). The others
/// fall back to the MSSP genre, then the kind (D31).
fn featured_note(name: &str) -> Option<&'static str> {
    match name {
        "Aardwolf" => Some("Huge, friendly, good first MUD"),
        "SDF Public Access UNIX System" => Some("Free Unix shells since 1987"),
        "pixelwar" => Some("Draw together, a pixel at a time"),
        _ => None,
    }
}

/// Deterministic per-slug number, for fake history that differs between apps.
fn seed_of(s: &str) -> i64 {
    s.bytes()
        .fold(7i64, |h, b| (h * 31 + i64::from(b)) % 1_000_003)
}

/// Greeting previews for three fixture apps (D46): a MUD login drawn with cursor
/// positioning (16 colours), a BBS menu in CP437, and a screen in 256 colours and truecolor.
/// Every other app has none.
pub fn preview(slug: &str, now: i64) -> Option<crate::db::preview::Shown> {
    use crate::preview::Preview;
    let bytes: Vec<u8> = match slug {
        "glasswater-shores" => {
            let mut s = String::from("\x1b[2J\x1b[H\x1b[1;36m");
            for (i, l) in [
                r"   ________                                 __                ",
                r"  / ____/ /___ ______________      ______ _/ /____  _____     ",
                r" / / __/ / __ `/ ___/ ___/ / | /| / / __ `/ __/ _ \/ ___/     ",
                r"/ /_/ / / /_/ (__  |__  )| |/ |/ / /_/ / /_/  __/ /         ",
                r"\____/_/\__,_/____/____/ |__/|__/\__,_/\__/\___/_/  SHORES   ",
            ]
            .iter()
            .enumerate()
            {
                s.push_str(&format!("\x1b[{};4H{l}", i + 2));
            }
            s.push_str("\x1b[0m\x1b[8;6H\x1b[33mA tide-washed world of salt, storms and sunken kingdoms.\x1b[0m");
            s.push_str("\x1b[10;6H\x1b[37mPlayers online: \x1b[1;32m1,284\x1b[0m   \x1b[37mUptime: \x1b[1;32m41 days\x1b[0m");
            s.push_str("\x1b[12;6H\x1b[1;37m[N]\x1b[0m New character     \x1b[1;37m[L]\x1b[0m Log in     \x1b[1;37m[W]\x1b[0m Who's here");
            s.push_str(
                "\x1b[14;6H\x1b[90mBuilt on GlassMUD 3.2 · est. 1997 · glasswater.example\x1b[0m",
            );
            s.push_str("\x1b[16;6HWhat is your name, traveller? ");
            s.into_bytes()
        }
        "qsl-board" => {
            // CP437 box drawing (0xC9 ╔, 0xCD ═, 0xBB ╗, 0xBA ║, 0xC8 ╚, 0xBC ╝, 0xB0 ░).
            let mut b: Vec<u8> = b"\x1b[0;1;37;44m".to_vec();
            let line = |l: u8, m: u8, r: u8| {
                let mut v = vec![l];
                v.extend(std::iter::repeat_n(m, 46));
                v.push(r);
                v
            };
            b.extend(line(0xC9, 0xCD, 0xBB));
            b.extend(b"\x1b[0m\r\n\x1b[1;37;44m");
            for text in [
                "  QSL BOARD  -  for radio amateurs since 1994  ",
                "                                              ",
                "  [M] Message bases     [F] File areas        ",
                "  [B] Band conditions   [L] Log a contact     ",
                "  [G] Goodbye                                 ",
            ] {
                b.push(0xBA);
                b.extend(text.as_bytes().iter().take(46));
                b.push(0xBA);
                b.extend(b"\x1b[0m\r\n\x1b[1;37;44m");
            }
            b.extend(line(0xC8, 0xCD, 0xBC));
            b.extend(b"\x1b[0m\r\n\x1b[36m");
            b.extend(std::iter::repeat_n(0xB0, 48));
            b.extend(b"\x1b[0m\r\n\r\nCall sign: ");
            b
        }
        "orbital-decay" => {
            let mut s = String::from(
                "\x1b[38;5;208m  ORBITAL DECAY\x1b[0m  \x1b[38;5;244mstation time 06:42\x1b[0m\r\n\r\n",
            );
            for (i, label) in ["Oxygen", "Power", "Hull", "Morale"].iter().enumerate() {
                let fill = [14, 9, 17, 6][i];
                s.push_str(&format!(
                    "  {label:<8}\x1b[48;2;{};{};60m{}\x1b[0m\x1b[48;5;236m{}\x1b[0m\r\n",
                    40 + fill * 10,
                    200 - fill * 8,
                    " ".repeat(fill),
                    " ".repeat(20 - fill)
                ));
            }
            s.push_str("\r\n  \x1b[38;5;45m56 crew awake\x1b[0m · next shift in 1h 18m\r\n  > ");
            s.into_bytes()
        }
        // 0.3.4: a Chinese greeting (two-column characters; the box drawing is two columns
        // too on a CJK screen), as a GBK MUD's looks once decoded.
        "red-dust" => {
            let rule = "─".repeat(39);
            // 0.3.6: a box-drawn logo, every piece two columns wide, to check that corners
            // meet their lines and vertical strokes join row to row.
            // Inside the boxes, ideographic spaces (U+3000): two columns, as on a CJK screen.
            let logo = "      ▁▂▃▄▅▆▇█  红  尘  █▇▆▅▄▃▂▁\r\n\
                        \x1b[1;31m  ┌──────╮╭────╮╭──────╮\r\n\
                        \x20 │\u{3000}┌──╮\u{3000}││\u{3000}╭╮\u{3000}││\u{3000}┌──╮\u{3000}│\r\n\
                        \x20 │\u{3000}│\u{3000}\u{3000}│\u{3000}││\u{3000}││\u{3000}││\u{3000}│\u{3000}\u{3000}│\u{3000}│\r\n\
                        \x20 │\u{3000}└──╯\u{3000}││\u{3000}╰╯\u{3000}││\u{3000}└──╯\u{3000}│\r\n\
                        \x20 └──────╯╰────╯╰──────╯\x1b[0m\r\n\
                        \x20 ╔══╦══╗  ┏━━┳━━┓\r\n\
                        \x20 ║火星║殖民║  ┃红尘┃客栈┃\r\n\
                        \x20 ╚══╩══╝  ┗━━┻━━┛\r\n";
            format!(
                "{logo}\x1b[36m{rule}\x1b[0m\r\n\r\n      \x1b[1;33m红尘客栈\x1b[0m   游戏地址 〖 reddust.example 992 〗\r\n\r\n  \
                 红尘客栈已经运行了三十二天六小时。\r\n  目前共有 \x1b[1;32m5\x1b[0m 位玩家在线上。\r\n\r\n\
                 \x1b[36m{rule}\x1b[0m\r\n  『您的名字』（新玩家请键入 new 注册）"
            )
            .into_bytes()
        }
        _ => return None,
    };
    Some(crate::db::preview::Shown {
        preview: Preview::from_bytes(&bytes)?,
        updated_at: now - 5 * 3600,
        dormant: false,
    })
}

/// A dormant fixture app's latest capture (D47): Old Gods MUSH, last seen 19 days ago.
fn last_seen_greeting(slug: &str, now: i64) -> Option<crate::db::preview::Shown> {
    (slug == "old-gods-mush").then_some(())?;
    let s = "\r\n  \x1b[1;31mOLD GODS\x1b[0m \x1b[37mMUSH\x1b[0m\r\n\r\n  \x1b[90mThe candles gutter. Something below the chapel is awake.\x1b[0m\r\n\r\n  \x1b[37mconnect <name> <password>\x1b[0m   or   \x1b[37mcreate <name> <password>\x1b[0m\r\n";
    Some(crate::db::preview::Shown {
        preview: crate::preview::Preview::from_bytes(s.as_bytes())?,
        updated_at: now - 19 * 86400,
        dormant: true,
    })
}

/// History-chart rows for one fixture app (0.3.0): history since the app went live (at least
/// 60 days, 500 for apps older than that), players with a daily and weekly rhythm, and a
/// few outages matching its 30-day uptime. Purely for layout work.
pub fn chart_rows(
    slug: &str,
    range: crate::domain::range::Range,
    now: i64,
    count: usize,
) -> Option<crate::domain::range::Rows> {
    use crate::domain::range::{Rows, day_floor};
    let row = rows(now, count).into_iter().find(|r| r.slug == slug)?;
    let seed = seed_of(slug);
    let (day, hour) = (86400, 3600);
    let age = (now - row.live_at.unwrap_or(now - 60 * day)).max(60 * day);
    let age = if age > 300 * day { 500 * day } else { age };
    let oldest = now - age;
    let Some(u) = row.uptime30 else {
        return Some(Rows::default());
    };
    let fail_rate = (100.0 - u) / 100.0;
    let players = row.players;
    let level = |t: i64| -> i64 {
        let p = players.unwrap_or(0) as f64;
        let d = ((t % day) as f64 / day as f64 + seed as f64 / 13.0) * std::f64::consts::TAU;
        let w = ((t / day) as f64 / 7.0 * std::f64::consts::TAU).sin();
        (p * (0.75 + 0.2 * d.sin() + 0.05 * w)).round().max(0.0) as i64
    };
    // A down (or dormant) app has been down since its status changed: every check since
    // then failed and no players were reported, so its chart shows the outage.
    let down_from = (row.status == Down).then_some(row.status_since.unwrap_or(now));
    let down = |t: i64| down_from.is_some_and(|f| t >= f);
    // Bad hours: one outage hour every few days, scaled to the uptime, and the outage.
    let bad = |h: i64| down(h) || (fail_rate > 0.0 && (h / hour + seed).rem_euclid(97) == 0);
    let mut out = Rows {
        oldest: Some(oldest),
        ..Rows::default()
    };
    if range.is_raw() {
        let start = (now - 7 * day).max(oldest);
        let mut t = start - start.rem_euclid(1800);
        while t <= now {
            if players.is_some() && !down(t) {
                out.samples.push((t, level(t)));
            }
            t += 1800;
        }
        let mut h = start - start.rem_euclid(hour);
        while h <= now {
            let ok = if bad(h) { 0 } else { 12 };
            out.hourly_checks.push((h, 12, ok));
            h += hour;
        }
    } else {
        let mut d = day_floor(oldest);
        while d <= now {
            let fails = (0..24).filter(|i| bad(d + i * hour)).count() as i64 * 12;
            out.uptime_daily.push((d, 288, 288 - fails.min(288)));
            let vals: Vec<i64> = (0..48)
                .map(|k| d + k * 1800)
                .filter(|t| !down(*t))
                .map(level)
                .collect();
            if players.is_some() && !vals.is_empty() {
                out.players_daily.push((
                    d,
                    vals.len() as i64,
                    vals.iter().sum(),
                    *vals.iter().min().unwrap_or(&0),
                    *vals.iter().max().unwrap_or(&0),
                ));
            }
            d += day;
        }
    }
    Some(out)
}

/// Expanded-row data for one fixture app: plausible uptime history, player samples,
/// description and MSSP-style codebase/genre. Purely for layout work.
pub fn detail(slug: &str, now: i64, count: usize) -> Option<Detail> {
    let row = rows(now, count).into_iter().find(|r| r.slug == slug)?;
    let seed = seed_of(slug);
    let checks_per_day = 288;

    // 30 days ending today; failed checks spread over a few days to match uptime30.
    let days_wanted = last_30_days(now);
    let days = match row.uptime30 {
        None => days_wanted
            .into_iter()
            .map(|day| Day {
                day,
                total: 0,
                ok: 0,
            })
            .collect(),
        Some(u) => {
            let total_fail = ((100.0 - u) / 100.0 * (checks_per_day * 30) as f64).round() as i64;
            let bad: Vec<usize> = (0..30)
                .filter(|i| (*i as i64 * 7 + seed) % 6 == 0)
                .collect();
            let per_bad = if bad.is_empty() {
                0
            } else {
                total_fail / bad.len() as i64
            };
            days_wanted
                .into_iter()
                .enumerate()
                .map(|(i, day)| {
                    let mut fail = if bad.contains(&i) {
                        per_bad.min(checks_per_day)
                    } else {
                        0
                    };
                    // Down apps: the last two days are fully down (dormant: the last 21).
                    let down_days = if row.state == State::Dormant { 21 } else { 2 };
                    if row.status == Down && i >= 30 - down_days {
                        fail = checks_per_day;
                    }
                    // A few early days with no data, as for an app listed recently.
                    if i < (seed % 3) as usize {
                        return Day {
                            day,
                            total: 0,
                            ok: 0,
                        };
                    }
                    Day {
                        day,
                        total: checks_per_day,
                        ok: checks_per_day - fail,
                    }
                })
                .collect()
        }
    };

    let samples = match row.players {
        Some(p) => (0..48)
            .map(|k| {
                let t = now - 86400 + k * 1800;
                let wave = ((k + seed % 12) as f64 / 48.0 * std::f64::consts::TAU).sin();
                let v = if k == 47 {
                    p
                } else {
                    ((p as f64) * (0.75 + 0.25 * wave)).round() as i64
                };
                (t, v.max(0))
            })
            .collect(),
        None => Vec::new(),
    };

    let status_since = row.status_since;
    let last_ok_at = match row.status {
        Up => Some(now - 120),
        Degraded => Some(now - 600),
        Down => status_since.map(|s| s - 300),
        Unknown => None,
    };

    let is_fictional = row.host.ends_with(".example");
    let genre = row.genre.clone();
    Some(Detail {
        description: row.tagline.as_ref().map(|t| {
            let end = if t.ends_with('.') { "" } else { "." };
            format!(
                "{t}{end}\n\nThis description is fake data for layout work (TTYD_DEV_FAKE_DATA)."
            )
        }),
        homepage_url: is_fictional.then(|| format!("https://{}/", row.host)),
        source_url: (row.kind == App && is_fictional)
            .then(|| format!("https://git.example/{slug}")),
        terminal_notes: (row.kind == Bbs).then(|| "CP437, 80x25".to_string()),
        created_at: row.live_at.unwrap_or(now),
        updated_at: row.live_at.unwrap_or(now),
        status_since,
        last_ok_at,
        consecutive_failures: if row.status == Down { 26 } else { 0 },
        tls_note: (row.protocol == TelnetTls && is_fictional && seed % 2 == 0)
            .then_some(crate::domain::TlsNote::Untrusted),
        owner_verified: is_fictional && seed % 3 == 0,
        owner: None,
        submitted_by: None,
        meta: row.players.map(|_| MetaInfo {
            reported_name: Some(row.name.clone()),
            codebase: Some(if row.kind == Mud {
                "Custom".into()
            } else {
                "Synchronet".into()
            }),
            genre,
            website: None,
        }),
        days,
        samples,
        // D48: one SSH app whose host key changed recently.
        host_key_changed: (slug == "chess-at-midnight").then_some(now - 3 * 86400),
        facts: fixture_facts(&row, seed),
        preview: if row.state == State::Dormant {
            last_seen_greeting(slug, now)
        } else {
            preview(slug, now)
        },
        row,
    })
}

/// Fake details facts (D56) for layout work: MSSP apps get protocols (one only reported),
/// colours, a language and a year; SSH apps a host key.
fn fixture_facts(row: &ListingRow, seed: i64) -> crate::domain::facts::Facts {
    use crate::domain::facts::{Facts, HostKey};
    let claim = |text: &str, reported: bool| crate::domain::facts::Claim {
        text: text.into(),
        reported,
    };
    match (row.protocol, row.players.is_some()) {
        (Ssh, _) => Facts {
            host_key: Some(HostKey {
                kind: "ED25519".into(),
                fingerprint: format!("SHA256:{:0>43}", format!("{seed:x}fixture")),
            }),
            ..Facts::default()
        },
        (_, true) => Facts {
            charset: Some(claim(
                if row.name.contains("Red Dust") {
                    "GBK"
                } else {
                    "UTF-8"
                },
                false,
            )),
            protocols: vec![
                claim("GMCP", false),
                claim("MCCP", false),
                claim("MXP", seed % 2 == 0),
            ],
            colour: Some(claim("256 colours", false)),
            languages: row.languages.clone(),
            online_since: Some(1990 + (seed % 30) as i32),
            host_key: None,
        },
        _ => Facts::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn a_dormant_fixture_app_charts_as_down() {
        use crate::domain::range::{Range, build};
        let now = 1_800_000_000;
        let n = 0;
        let rows = chart_rows("old-gods-mush", Range::Day, now, n).unwrap();
        assert!(!rows.hourly_checks.is_empty());
        assert!(
            rows.hourly_checks.iter().all(|(_, _, ok)| *ok == 0),
            "all failed"
        );
        assert!(rows.samples.is_empty(), "no players while down");
        let s = build(Range::Day, &rows, now);
        assert_eq!(
            s.buckets
                .iter()
                .filter_map(|b| b.uptime())
                .fold(0.0, f64::max),
            0.0
        );
        // Daily ranges: the 20 days down are 0 %, earlier ones aren't.
        let daily = chart_rows("old-gods-mush", Range::Month, now, n).unwrap();
        let ok_of = |d: i64| daily.uptime_daily.iter().find(|r| r.0 == d).map(|r| r.2);
        let today = now.div_euclid(86400) * 86400;
        assert_eq!(ok_of(today - 5 * 86400), Some(0));
        assert!(ok_of(today - 25 * 86400).unwrap() > 0);
    }

    #[test]
    fn fixture_is_well_formed() {
        let rows = rows(1_000_000, 0);
        assert!(rows.len() >= 40);
        let slugs: HashSet<_> = rows.iter().map(|r| &r.slug).collect();
        assert_eq!(slugs.len(), rows.len(), "slugs must be unique");
        for r in &rows {
            assert!(
                r.protocol != Ssh || r.players.is_none(),
                "{}: SSH apps never have players",
                r.slug
            );
            assert!(
                r.tags
                    .iter()
                    .all(|t| crate::domain::TAGS.contains(&t.as_str())),
                "{}",
                r.slug
            );
            assert!(!r.name.contains('\u{1B}') && !r.name.contains('\u{202E}'));
        }
        for k in Kind::ALL {
            assert!(rows.iter().any(|r| r.kind == *k), "{k}");
        }
        for s in Status::ALL {
            assert!(rows.iter().any(|r| r.status == *s), "{s}");
        }
        assert!(rows.iter().any(|r| r.state == State::Dormant));
        assert!(
            rows.iter().any(|r| !r.multi_user),
            "a single-user app (D32)"
        );
        assert!(rows.iter().any(|r| r.protocol == TelnetTls));
    }

    #[test]
    fn stale_players_are_dropped() {
        let rows = rows(1_000_000, 0);
        let neon = rows.iter().find(|r| r.slug == "neon-undercity").unwrap();
        assert_eq!(neon.players, None);
    }

    #[test]
    fn repeats_to_count() {
        let rows = rows(1_000_000, 500);
        assert_eq!(rows.len(), 500);
        let slugs: HashSet<_> = rows.iter().map(|r| &r.slug).collect();
        assert_eq!(slugs.len(), 500);
    }
}
