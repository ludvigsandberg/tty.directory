# CLAUDE.md — tty.directory

## What this is
tty.directory: every live app you can ssh or telnet into (MUDs, BBSes, SSH apps, pubnixes), served as a website plus read-only `ssh` and `telnet` interfaces. One Rust binary, SQLite.

**`SPEC.md` is the source of truth.** Read it in full at the start of every session. `PROGRESS.md` tracks where we are.

## How to work
1. At the start of a session, read `SPEC.md` and `PROGRESS.md`, then state which milestone you're on and what's left.
2. Work on **one milestone at a time** (SPEC §21). Don't start the next until the current one's acceptance criteria are met and I've confirmed.
3. Before writing code for a milestone, give a short plan (files, key types, risks). Flag anything in the spec you think is wrong, *before* building around it.
4. Ambiguity: pick the simplest option consistent with SPEC §1.4, note it under "Assumptions" in `PROGRESS.md`, and continue. Don't revisit SPEC §22 decisions without a concrete reason.
5. At the end of a milestone, update `PROGRESS.md` (status, assumptions, crates added with a one-line justification, known gaps) and tell me how to run it and what to check by hand.

## Commands
```sh
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test
cargo run -- migrate
cargo run -- import seed/sample.csv
cargo run -- serve          # web :8080, ssh :2222, telnet :2323
```
All three of fmt, clippy and test must pass before you say a milestone is done.

## Hard rules
- **All outbound connections go through `src/net_guard.rs`.** Never call `TcpStream::connect` or build an HTTP client for user-supplied hosts anywhere else.
- **All untrusted text goes through `src/sanitize.rs`** before it's stored, rendered to HTML, or written to a terminal. That covers form input, MSSP, CSV imports and GitHub profile data.
- Never proxy or relay user sessions to listed apps.
- Never authenticate to probed servers with real credentials or keys. Never log credentials received by our own SSH server.
- No TUI, chart, CSS or frontend frameworks. No third-party scripts, fonts or CDNs.
- Templates escape by default; no raw HTML from data, ever. No inline scripts or styles (CSP). One exception (D35): `<script type="application/ld+json">` data blocks, generated server-side from sanitized data with `<`, `>` and `&` escaped as `<`, `>`, `&` inside the JSON (HTML escaping doesn't apply inside a script element). Never executable script.
- New crates need a one-line justification in `PROGRESS.md`. Prefer well-maintained, widely used crates.
- Never present stubs or TODOs as finished. Say explicitly what is stubbed.
- Don't weaken a test to make it pass. If a test is wrong, explain why before changing it.

## Design reminder (SPEC §12)
Tight, clean, precise, fast. Typography-led, almost no color, strict grid. No gradients, glow, cards, borders everywhere, shadows, hero sections, marketing copy or emoji icons. Swiss timetable, not a crypto landing page. Check every UI change at 375px, 768px and 1280px, in light and dark.
