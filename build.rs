//! Embeds the version for `ttyd --version`: "0.1.0 (43a09d6)", the Cargo version plus the
//! git commit. `TTYD_GIT_COMMIT` overrides the commit (Docker builds have no `.git`); with
//! neither it says "unknown". The commit is HEAD at build time: uncommitted changes in a
//! local build aren't marked.

use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=TTYD_GIT_COMMIT");
    // `logs/HEAD` changes on every commit and checkout. Only existing files: a missing one
    // would make cargo rerun this (and rebuild the crate) every time.
    for f in [".git/HEAD", ".git/logs/HEAD"] {
        if std::path::Path::new(f).exists() {
            println!("cargo:rerun-if-changed={f}");
        }
    }
    let commit = std::env::var("TTYD_GIT_COMMIT")
        .ok()
        .or_else(|| {
            let o = Command::new("git")
                .args(["rev-parse", "HEAD"])
                .output()
                .ok()?;
            o.status
                .success()
                .then(|| String::from_utf8_lossy(&o.stdout).into_owned())
        })
        .map(|c| c.trim().chars().take(7).collect::<String>())
        .filter(|c| c.len() == 7 && c.chars().all(|x| x.is_ascii_hexdigit()))
        .unwrap_or_else(|| "unknown".into());
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    println!("cargo:rustc-env=TTYD_VERSION={version} ({commit})");
}
