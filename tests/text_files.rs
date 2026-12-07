//! Every text file in the repo is valid UTF-8 with LF line endings and a final newline
//! (see `.editorconfig`), and contains no mojibake (UTF-8 text that was decoded as a legacy
//! code page and re-encoded, e.g. a section sign turning into a capital A-circumflex
//! followed by the section sign).

use std::path::{Path, PathBuf};

const ROOTS: &[&str] = &["src", "tests", "static", "scripts", "migrations", "seed"];
const ROOT_FILES: &[&str] = &[
    "SPEC.md",
    "PROGRESS.md",
    "CLAUDE.md",
    "Cargo.toml",
    ".gitignore",
    ".editorconfig",
    "rustfmt.toml",
];
const TEXT_EXT: &[&str] = &[
    "rs", "css", "js", "cjs", "mjs", "py", "sql", "csv", "svg", "txt", "md", "toml",
];

/// Vendored upstream files, kept byte-for-byte (encoding is still checked).
fn vendored(p: &Path) -> bool {
    p.starts_with("static/fonts") || p.starts_with("static\\fonts")
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries {
        let p = e.unwrap().path();
        if p.is_dir() {
            collect(&p, out);
        } else if p
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|x| TEXT_EXT.contains(&x))
        {
            out.push(p);
        }
    }
}

/// Byte sequences typical of UTF-8 mis-decoded as Windows-1252 and re-encoded. Written as
/// escapes so this file doesn't trip its own check.
const MOJIBAKE: &[&str] = &[
    "\u{c2}\u{a7}",   // garbled section sign
    "\u{c2}\u{b7}",   // garbled middle dot
    "\u{e2}\u{20ac}", // garbled dashes, curly quotes, ellipsis
    "\u{e2}\u{2020}", // garbled arrows
    "\u{e2}\u{2030}", // garbled less/greater-or-equal
    "\u{c3}\u{a5}",   // garbled a-ring
    "\u{c3}\u{a4}",   // garbled a-umlaut
    "\u{c3}\u{b6}",   // garbled o-umlaut
    "\u{c3}\u{a9}",   // garbled e-acute
];

#[test]
fn text_files_are_clean_utf8_with_lf() {
    let mut files: Vec<PathBuf> = ROOT_FILES.iter().map(PathBuf::from).collect();
    for r in ROOTS {
        collect(Path::new(r), &mut files);
    }
    assert!(
        files.len() > 40,
        "expected to scan the repo, found {} files",
        files.len()
    );
    let mut problems = Vec::new();
    for p in &files {
        let bytes = std::fs::read(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        let text = match std::str::from_utf8(&bytes) {
            Ok(t) => t,
            Err(e) => {
                problems.push(format!("{}: not valid UTF-8 ({e})", p.display()));
                continue;
            }
        };
        if text.starts_with('\u{feff}') {
            problems.push(format!("{}: has a UTF-8 BOM", p.display()));
        }
        if text.contains('\r') {
            problems.push(format!("{}: CR / CRLF line endings", p.display()));
        }
        if !vendored(p) && !text.is_empty() && !text.ends_with('\n') {
            problems.push(format!("{}: no final newline", p.display()));
        }
        for m in MOJIBAKE {
            if let Some(i) = text.find(m) {
                let line = text[..i].lines().count().max(1);
                problems.push(format!("{}:{line}: mojibake {:?}", p.display(), m));
            }
        }
    }
    assert!(
        problems.is_empty(),
        "text file problems:\n{}",
        problems.join("\n")
    );
}
