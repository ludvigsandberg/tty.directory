//! Fake listing data for layout work (`TTYD_DEV_FAKE_DATA`, dev only; refused in prod).
//!
//! Rows exist only in memory and replace the DB load step; they are never written to SQLite,
//! so no probe can ever connect to these hosts. Real seed apps appear without taglines
//! (imports never carry them); fictional apps use `.example` hosts and stress the layout:
//! long names and taglines, non-ASCII, a hostile name, every kind/protocol/access/status,
//! dormant rows, zero/stale/missing players, and SSH apps that never have players (D23).

use crate::db::detail::{Day, Detail, MetaInfo, last_30_days};
use crate::domain::history::{
    self as h, AppHistory, DAY, DailyPlayers, DirectoryHistory, HOUR, Line, Players, Point, Range,
};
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
            let preview_size = preview(&slug, now).map(|s| {
                let (c, r) = s.preview.size();
                (c as u16, r as u16)
            });
            ListingRow {
                preview_size,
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
        preview: preview(slug, now),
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
        row,
    })
}

/// Text previews for a few fictional fixture apps (D46), drawn by the real parser: a MUD
/// login in 16 colours with cursor positioning (captured), a BBS menu in CP437 bytes
/// (captured), and an owner's preview in 256 colours and truecolor. Never for real apps.
pub fn preview(slug: &str, now: i64) -> Option<crate::db::preview::Shown> {
    use crate::preview::Preview;
    let (bytes, owner): (Vec<u8>, bool) = match slug {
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
            (s.into_bytes(), false)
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
            (b, false)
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
            (s.into_bytes(), true)
        }
        _ => return None,
    };
    Some(crate::db::preview::Shown {
        preview: Preview::from_bytes(&bytes)?,
        owner,
        updated_at: now - 5 * 3600,
    })
}

/// Deterministic noise in [-0.5, 0.5) for fixture curves.
fn noise(k: i64) -> f64 {
    let x = (k.wrapping_mul(2_654_435_761) ^ (k >> 7)).rem_euclid(1000);
    x as f64 / 1000.0 - 0.5
}

/// A plausible history for a fixture app (D44), from the same builders as real data:
/// checks every 5 minutes since it went live, failures where its uptime says, and player
/// samples every half hour for apps with MSSP data. Purely for layout work.
pub fn app_history(row: &ListingRow, range: Range, now: i64) -> AppHistory {
    let seed = seed_of(&row.slug);
    let since = row.live_at.map(|t| t.min(now));
    let (grain, spans) = h::bars(range, now, since);
    let fail_rate = row.uptime30.map(|u| (100.0 - u) / 100.0).unwrap_or(0.0);
    let bars = spans
        .iter()
        .map(|&(start, end)| {
            let from = start.max(since.unwrap_or(now));
            let to = end.min(now);
            let total = ((to - from).max(0)) / 300;
            // Failures bunch up in a few periods, like real outages.
            let k = (start / 3600 + seed).rem_euclid(7);
            let mut fail = if k == 0 {
                ((total as f64) * fail_rate * 7.0).round() as i64
            } else {
                0
            };
            let down_secs = if row.state == State::Dormant {
                21 * DAY
            } else {
                2 * DAY
            };
            if row.status == Down && end > now - down_secs {
                fail = total;
            }
            h::Bar {
                start,
                end,
                total,
                ok: total - fail.min(total),
            }
        })
        .collect();
    let start = h::window_start(range, now, since);
    let players = row.players.and_then(|p| {
        // A daily cycle, a weekly drift and a little deterministic noise, scaled so the
        // curve arrives at the current value now (as real samples do).
        let factor = |t: i64| {
            let phase = (t.rem_euclid(DAY) as f64 / DAY as f64 + (seed % 12) as f64 / 12.0)
                * std::f64::consts::TAU;
            let week = ((t as f64 / (7 * DAY) as f64) + seed as f64 / 7.0) * std::f64::consts::TAU;
            let season = (t as f64 / (120 * DAY) as f64) * std::f64::consts::TAU;
            0.7 + 0.22 * phase.sin()
                + 0.08 * week.sin()
                + 0.1 * season.sin()
                + 0.05 * noise(t / 1800 + seed)
        };
        let at_now = factor(now).max(0.05);
        let wave = |t: i64| ((p as f64) * factor(t) / at_now).round().max(0.0) as i64;
        let from = start.max(since.unwrap_or(now));
        match h::players_source(range, now, since) {
            h::Source::Raw => {
                let mut pts: Vec<Point> = h::slots(from, now)
                    .into_iter()
                    .map(|t| Point::new(t, wave(t)))
                    .collect();
                // The latest sample is the current value, as with real data.
                if let Some(last) = pts.last_mut() {
                    last.v = p;
                }
                Players::from_raw(pts, Some(p))
            }
            h::Source::Daily => {
                let mut days = Vec::new();
                let mut d = h::day_floor(from);
                while d <= now {
                    let v: Vec<i64> = (0..48).map(|i| wave(d + i * 1800)).collect();
                    days.push(DailyPlayers {
                        day: d,
                        avg: (v.iter().sum::<i64>() as f64 / 48.0).round() as i64,
                        peak: *v.iter().max().unwrap_or(&0),
                        min: *v.iter().min().unwrap_or(&0),
                        samples: 48,
                    });
                    d += DAY;
                }
                Players::from_daily(days, Some(p))
            }
        }
    });
    // Down periods: apps under 99 % have one outage a day as long as their failure rate
    // says (99 % and up only have stray single failures, which never count as down); down
    // apps are down for their last 2 days (dormant: 21).
    let mut down = Vec::new();
    if fail_rate >= 0.01 {
        let first = h::day_floor(since.unwrap_or(now).max(start - DAY));
        let len = (fail_rate * DAY as f64) as i64;
        let mut d = first;
        while d <= now {
            let s = d + (seed * 7).rem_euclid(24) * 3600;
            if s < now {
                down.push((s, (s + len).min(now)));
            }
            d += DAY;
        }
    }
    if row.status == Down {
        let secs = if row.state == State::Dormant {
            21 * DAY
        } else {
            2 * DAY
        };
        down.retain(|p: &(i64, i64)| p.1 <= now - secs);
        down.push((now - secs, now));
    }
    AppHistory {
        range,
        now,
        start,
        since,
        grain,
        bars,
        collecting: row.uptime30.is_none(),
        players,
        down,
    }
}

/// A plausible directory history for `/stats` in fake-data mode: online figures going back
/// 90 days, live/up counts 20 days (as if the history tables were added then).
pub fn directory_history(rows: &[ListingRow], range: Range, now: i64) -> DirectoryHistory {
    let totals = crate::domain::listing::totals(rows);
    let online_since = h::day_floor(now - 90 * DAY);
    let live_since = h::day_floor(now - 20 * DAY) + 9 * 3600;
    let since = Some(online_since.min(live_since));
    let start = h::window_start(range, now, since);
    let g = |t: i64| {
        let phase = t.rem_euclid(DAY) as f64 / DAY as f64 * std::f64::consts::TAU;
        let trend = 0.8 + 0.2 * ((t - start) as f64 / (now - start).max(1) as f64);
        trend * (0.75 + 0.25 * phase.sin()) + 0.04 * noise(t / 1800)
    };
    let g_now = g(now).max(0.05);
    // Scaled so the line arrives at today's total now.
    let online = |t: i64| {
        let v = (totals.online_total.max(40) as f64 * g(t) / g_now).round();
        Point {
            t,
            v: v as i64,
            n: totals.reporting.max(3) as i64 - (t / DAY) % 2,
        }
    };
    let live = |t: i64| Point {
        t,
        v: totals.live_count as i64 - ((now - t) / (5 * DAY)).min(6),
        n: totals.up_count as i64 - ((t / HOUR) % 3),
    };
    let (online_pts, live_pts, source) = match h::directory_source(range, now, since) {
        h::Source::Raw => (
            h::slots(start.max(online_since), now)
                .into_iter()
                .map(online)
                .collect::<Vec<_>>(),
            (start.max(live_since).div_euclid(HOUR)..=now.div_euclid(HOUR))
                .map(|k| live(k * HOUR))
                .collect::<Vec<_>>(),
            h::Source::Raw,
        ),
        h::Source::Daily => {
            let days = |from: i64| {
                let mut d = h::day_floor(start.max(from));
                let mut v = Vec::new();
                while d <= now {
                    v.push(h::midday(d));
                    d += DAY;
                }
                v
            };
            (
                days(online_since).into_iter().map(online).collect(),
                days(live_since).into_iter().map(live).collect(),
                h::Source::Daily,
            )
        }
    };
    let peak = online_pts.iter().map(|p| p.v + p.v / 5).max();
    DirectoryHistory {
        range,
        now,
        start,
        online: Line::new(
            source,
            online_pts,
            Some(online_since),
            totals.online_total,
            peak,
        ),
        live: Line::new(
            source,
            live_pts,
            Some(live_since),
            totals.live_count as i64,
            None,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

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
