//! SPEC §15 / CLAUDE.md: never log client IPs, tokens or credentials. Reads every
//! `tracing::…!(…)` call in `src/` (the whole call, across lines) and refuses ones that
//! mention a client address, a peer, a token, a password, a secret, a CSRF value or a cookie.
//! Listening addresses (`addr`, our own) are fine.

use std::path::{Path, PathBuf};

const FORBIDDEN: &[&str] = &[
    "ip",
    "peer",
    "token",
    "password",
    "secret",
    "csrf",
    "cookie",
    "credential",
    "session_key",
    "remote",
    "forwarded",
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// The text of each `tracing::<level>!( … )` call, with balanced parentheses.
fn calls(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for level in ["info", "warn", "error", "debug", "trace"] {
        let needle = format!("tracing::{level}!(");
        let mut from = 0;
        while let Some(i) = text[from..].find(&needle) {
            let start = from + i;
            let mut depth = 0i32;
            let mut end = start;
            for (j, c) in text[start..].char_indices() {
                match c {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            end = start + j;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let line = text[..start].lines().count() + 1;
            out.push((line, text[start..=end].to_string()));
            from = end.max(start + 1);
        }
    }
    out
}

/// Identifier-like words in a call (field names and the expressions logged), lowercase.
fn words(call: &str) -> Vec<String> {
    call.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

#[test]
fn no_ips_tokens_or_credentials_in_logs() {
    let mut files = Vec::new();
    rust_files(Path::new("src"), &mut files);
    let mut bad = Vec::new();
    let mut seen = 0;
    for f in files {
        let rel = f.to_string_lossy().replace('\\', "/");
        if rel.ends_with("_tests.rs") || rel.ends_with("/tests.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap();
        for (line, call) in calls(&text) {
            seen += 1;
            // Only the code part: message strings may use words like "token" in prose.
            let code: String = call
                .split('"')
                .enumerate()
                .filter(|(i, _)| i % 2 == 0)
                .map(|(_, s)| s)
                .collect();
            for w in words(&code) {
                if FORBIDDEN.contains(&w.as_str())
                    || FORBIDDEN
                        .iter()
                        .any(|f| w.starts_with(&format!("{f}_")) || w.ends_with(&format!("_{f}")))
                {
                    bad.push(format!("{rel}:{line}: `{w}` in {call}"));
                }
            }
        }
    }
    assert!(
        seen > 20,
        "found only {seen} log calls; is the parser broken?"
    );
    assert!(
        bad.is_empty(),
        "possibly sensitive values logged:\n{}",
        bad.join("\n")
    );
}
