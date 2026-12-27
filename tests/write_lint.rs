//! Tests and dev tools write only inside their own temp dirs, or to a path they were given
//! explicitly (your rule, M9.7). Three source checks:
//!
//! 1. **Configured paths are read in one place.** Only `src/main.rs` (the CLI) uses
//!    `config.db_path` or starts the terminal servers (`term::start` creates the SSH host
//!    key at `config.ssh_host_key`). So no test, and no library code a test calls, can write
//!    to `TTYD_DB_PATH`, `TTYD_SSH_HOST_KEY` or their `./data/...` defaults.
//! 2. **Every write in test code goes to a temp dir.** In `tests/` and in `src` test code,
//!    each call that creates, writes, renames or deletes files must, within its statement,
//!    use a name bound to `tempfile::tempdir()` (or derived from one by `let`). A write that
//!    gets its path another way (a helper's parameter) needs a `// write-lint:` comment on
//!    that statement saying where the path comes from; each one is a reviewed exception.
//! 3. **Scripts write only to their output argument or their own temp dir** (`OUT`, the
//!    browser `profile`), and the Python tool writes nothing.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Calls that create, write, rename or delete files or databases.
const WRITES: &[&str] = &[
    "OpenMode::Create",
    "fs::write(",
    "File::create(",
    "create_dir(",
    "create_dir_all(",
    "remove_file(",
    "remove_dir",
    "fs::rename(",
    "load_or_create_host_key(",
    "migrate_with_backup(",
    "snapshot(",
    "prune_pre_migrate(",
    "db::init(",
    "backup::run(",
    "VACUUM INTO",
];

/// Whether `line` calls a write. `backup::run` is also called unqualified as `run(` inside
/// `src/backup.rs`; other `…::run(` calls (the importer) write only to an open pool.
fn is_write(line: &str) -> bool {
    WRITES.iter().any(|w| line.contains(w))
        || line.match_indices("run(&").any(|(i, _)| {
            !line[..i].ends_with("::")
                && !line[..i].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        })
}

fn files(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, ext, out);
        } else if path.extension().is_some_and(|e| e == ext) {
            out.push(path);
        }
    }
}

fn rel(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// The test code of a file: all of it under `tests/` and for `src/**/*tests*.rs`, otherwise
/// everything from the first `#[cfg(test)]` on (with its line offset).
fn test_code(path: &str, text: &str) -> Option<(usize, String)> {
    if path.starts_with("tests/") || path.rsplit('/').next().unwrap_or("").contains("tests") {
        return Some((0, text.to_string()));
    }
    let i = text.find("#[cfg(test)]")?;
    Some((text[..i].lines().count(), text[i..].to_string()))
}

fn is_ident(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn mentions(s: &str, name: &str) -> bool {
    s.match_indices(name).any(|(i, _)| {
        let before = s[..i].chars().next_back();
        let after = s[i + name.len()..].chars().next();
        !before.is_some_and(is_ident) && !after.is_some_and(is_ident)
    })
}

/// Names bound to a temp dir, and names derived from them by `let NAME = …`, to a fixpoint.
fn temp_names(code: &str) -> BTreeSet<String> {
    let lets: Vec<(String, String)> = code
        .lines()
        .filter_map(|l| {
            let l = l.trim();
            let rest = l.strip_prefix("let ")?;
            let rest = rest.strip_prefix("mut ").unwrap_or(rest);
            let (lhs, rhs) = rest.split_once('=')?;
            let name: String = lhs.trim().chars().take_while(|c| is_ident(*c)).collect();
            (!name.is_empty()).then(|| (name, rhs.to_string()))
        })
        .collect();
    let mut names: BTreeSet<String> = lets
        .iter()
        .filter(|(_, rhs)| {
            rhs.contains("tempfile::tempdir()")
                || rhs.contains("TempDir::new")
                || rhs.contains("tempfile::Builder")
        })
        .map(|(n, _)| n.clone())
        .collect();
    loop {
        let before = names.len();
        for (n, rhs) in &lets {
            if names.iter().any(|t| mentions(rhs, t)) {
                names.insert(n.clone());
            }
        }
        if names.len() == before {
            return names;
        }
    }
}

#[test]
fn configured_paths_are_used_only_by_the_cli() {
    let mut rs = Vec::new();
    files(Path::new("src"), "rs", &mut rs);
    files(Path::new("tests"), "rs", &mut rs);
    let mut bad = Vec::new();
    for f in rs {
        let r = rel(&f);
        if r == "src/main.rs" || r == "tests/write_lint.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap();
        for (n, line) in text.lines().enumerate() {
            for pat in ["config.db_path", "term::start("] {
                if line.contains(pat) && !line.trim_start().starts_with("//") {
                    bad.push(format!("{r}:{}: {pat}", n + 1));
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "configured paths used outside src/main.rs:\n{}",
        bad.join("\n")
    );
}

/// Every transaction in `src/` starts with `db::begin_write` (`BEGIN IMMEDIATE`): a deferred
/// `.begin()` that reads and then writes fails at once if another connection committed in
/// between (`SQLITE_BUSY_SNAPSHOT`), which made submissions fail while the scheduler wrote.
#[test]
fn transactions_take_the_write_lock_up_front() {
    let mut rs = Vec::new();
    files(Path::new("src"), "rs", &mut rs);
    let mut bad = Vec::new();
    for f in rs {
        let r = rel(&f);
        let text = std::fs::read_to_string(&f).unwrap();
        for (n, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            if code.contains(".begin()") || (r != "src/db/mod.rs" && code.contains(".begin_with("))
            {
                bad.push(format!("{r}:{}: {}", n + 1, line.trim()));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "use crate::db::begin_write instead:\n{}",
        bad.join("\n")
    );
}

fn starts_fn(line: &str) -> bool {
    let t = line.trim_start();
    let t = t
        .strip_prefix("pub(crate) ")
        .or_else(|| t.strip_prefix("pub "))
        .unwrap_or(t);
    let t = t.strip_prefix("async ").unwrap_or(t);
    t.starts_with("fn ")
}

/// Writes in `code` (test code of one file) that don't visibly go to a temp dir, as
/// `(line index, line)`. Temp names are tracked per function, so a helper that writes to its
/// own parameter needs a `// write-lint:` note.
fn violations(code: &str) -> (usize, Vec<(usize, String)>) {
    let lines: Vec<&str> = code.lines().collect();
    let mut starts: Vec<usize> = (0..lines.len()).filter(|&i| starts_fn(lines[i])).collect();
    starts.insert(0, 0);
    starts.push(lines.len());
    let (mut checked, mut bad) = (0, Vec::new());
    for w in starts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let temps = temp_names(&lines[a..b].join("\n"));
        for i in a..b {
            let line = lines[i];
            if line.trim_start().starts_with("//") || !is_write(line) {
                continue;
            }
            checked += 1;
            // The statement: this line and the two before it (calls wrap after `(`).
            let window = lines[i.saturating_sub(2).max(a)..=i].join("\n");
            let ok =
                window.contains("// write-lint:") || temps.iter().any(|t| mentions(&window, t));
            if !ok {
                bad.push((i, line.trim().to_string()));
            }
        }
    }
    (checked, bad)
}

#[test]
fn the_write_lint_catches_writes_outside_temp_dirs() {
    // A write to a fixed path, and one to a name that is a temp dir only in another function.
    let code = "fn a() {\n    let path = tempfile::tempdir().unwrap();\n    std::fs::write(path.path().join(\"x\"), b\"\").unwrap();\n}\n\
                fn b() {\n    let path = PathBuf::from(\"./data/ttyd.sqlite\");\n    let pool = db::open(&path, OpenMode::Create);\n}\n\
                fn c(path: &Path) {\n    std::fs::write(path, b\"\").unwrap();\n}\n\
                fn d(path: &Path) {\n    // write-lint: callers pass a tempdir path\n    std::fs::write(path, b\"\").unwrap();\n}\n\
                fn e() {\n    let r = import::run(&pool, &guard(), csv, false);\n    run(&pool, &out_dir, 14, 0);\n}\n";
    let (checked, bad) = violations(code);
    // The importer's `import::run` is not a file write; the unqualified backup `run` is.
    assert_eq!(checked, 5);
    let lines: Vec<String> = bad.into_iter().map(|(_, l)| l).collect();
    assert_eq!(
        lines,
        [
            "let pool = db::open(&path, OpenMode::Create);",
            "std::fs::write(path, b\"\").unwrap();",
            "run(&pool, &out_dir, 14, 0);"
        ]
    );
}

#[test]
fn test_code_writes_only_to_temp_dirs() {
    let mut rs = Vec::new();
    files(Path::new("src"), "rs", &mut rs);
    files(Path::new("tests"), "rs", &mut rs);
    let mut bad = Vec::new();
    let mut checked = 0;
    for f in rs {
        let r = rel(&f);
        if r == "tests/write_lint.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap();
        let Some((offset, code)) = test_code(&r, &text) else {
            continue;
        };
        let (n, v) = violations(&code);
        checked += n;
        bad.extend(
            v.into_iter()
                .map(|(i, l)| format!("{r}:{}: {l}", offset + i + 1)),
        );
    }
    assert!(
        checked >= 10,
        "the lint found only {checked} writes; is it looking?"
    );
    assert!(
        bad.is_empty(),
        "writes in test code that don't visibly go to a temp dir (use one, or add a reviewed `// write-lint:` note):\n{}",
        bad.join("\n")
    );
}

#[test]
fn scripts_write_only_to_their_output_or_temp_dir() {
    let mut js = Vec::new();
    files(Path::new("scripts"), "mjs", &mut js);
    files(Path::new("tests/js"), "cjs", &mut js);
    let mut bad = Vec::new();
    for f in &js {
        let r = rel(f);
        let text = std::fs::read_to_string(f).unwrap();
        for (n, line) in text.lines().enumerate() {
            let writes = [
                "writeFileSync(",
                "mkdirSync(",
                "rmSync(",
                "appendFileSync(",
                "renameSync(",
                "unlinkSync(",
            ]
            .iter()
            .any(|w| line.contains(w));
            if writes
                && !line.contains("import ")
                && !mentions(line, "OUT")
                && !mentions(line, "profile")
            {
                bad.push(format!("{r}:{}: {}", n + 1, line.trim()));
            }
        }
    }
    let mut py = Vec::new();
    files(Path::new("scripts"), "py", &mut py);
    for f in &py {
        let text = std::fs::read_to_string(f).unwrap();
        for (n, line) in text.lines().enumerate() {
            let l = line.replace(' ', "");
            if l.contains(",\"w")
                || l.contains(",'w")
                || l.contains(".save(")
                || l.contains("write_")
            {
                bad.push(format!("{}:{}: {}", rel(f), n + 1, line.trim()));
            }
        }
    }
    assert!(!js.is_empty());
    assert!(
        bad.is_empty(),
        "scripts writing somewhere other than their output argument or temp dir:\n{}",
        bad.join("\n")
    );
}
