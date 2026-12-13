//! Launch safety (M9.7, your requirement): prod never creates a database, `ttyd init`
//! creates one only where none exists, and a database with no live apps is announced at
//! startup. Library functions are tested directly; the CLI is run as the real binary in a
//! temp working directory with a cleared environment (so no `.env` or shell variable leaks
//! in, and nothing is written outside the temp dir).

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use ttyd::config::Env;
use ttyd::db::{self, OpenMode};

const NOT_FOUND: &str = "run `ttyd init` for a first deploy";

fn ttyd_cmd(dir: &Path, env: &[(&str, &str)], args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ttyd"));
    c.args(args).current_dir(dir).env_clear();
    // Only what the OS needs to run a process (Windows needs SystemRoot for sockets).
    for k in [
        "SystemRoot",
        "windir",
        "PATH",
        "TEMP",
        "TMP",
        "HOME",
        "USERPROFILE",
    ] {
        if let Some(v) = std::env::var_os(k) {
            c.env(k, v);
        }
    }
    c.envs(env.iter().copied());
    c
}

fn ttyd(dir: &Path, env: &[(&str, &str)], args: &[&str]) -> Output {
    ttyd_cmd(dir, env, args).output().expect("running ttyd")
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// Everything in `dir`, recursively, as relative paths (to prove nothing else was written).
fn tree(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(base: &Path, d: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            out.push(
                p.strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/"),
            );
            if p.is_dir() {
                walk(base, &p, out);
            }
        }
    }
    walk(dir, dir, &mut out);
    out.sort();
    out
}

// ---- Library ---------------------------------------------------------------------------

#[tokio::test]
async fn prod_never_creates_a_database_dev_does() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("sub").join("ttyd.sqlite");
    let err = db::open_for_service(&missing, Env::Prod)
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(
        err,
        format!("database not found at {}; {NOT_FOUND}", missing.display())
    );
    assert!(
        tree(dir.path()).is_empty(),
        "nothing created, not even the directory"
    );

    let pool = db::open_for_service(&missing, Env::Dev).await.unwrap();
    db::migrate(&pool).await.unwrap();
    assert!(missing.exists(), "dev creates it on demand");
    pool.close().await;
    // Prod opens an existing one normally.
    let pool = db::open_for_service(&missing, Env::Prod).await.unwrap();
    db::ensure_migrated(&pool).await.unwrap();
}

#[tokio::test]
async fn init_creates_and_migrates_and_refuses_anything_existing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data").join("ttyd.sqlite");
    let pool = db::init(&path).await.unwrap();
    db::ensure_migrated(&pool).await.unwrap();
    assert_eq!(db::live_app_count(&pool).await.unwrap(), 0);
    pool.close().await;

    let before = std::fs::read(&path).unwrap();
    let err = db::init(&path).await.unwrap_err().to_string();
    assert!(err.starts_with("a database already exists at"), "{err}");
    assert_eq!(
        std::fs::read(&path).unwrap(),
        before,
        "the existing file is untouched"
    );

    // A stray WAL without its database would be picked up by SQLite: refuse that too.
    let lone = dir.path().join("lone.sqlite");
    let wal = dir.path().join("lone.sqlite-wal");
    std::fs::write(&wal, b"not ours").unwrap();
    let err = db::init(&lone).await.unwrap_err().to_string();
    assert!(
        err.contains("lone.sqlite-wal") && err.contains("move it away"),
        "{err}"
    );
    assert!(!lone.exists());
    assert_eq!(std::fs::read(&wal).unwrap(), b"not ours");
}

#[tokio::test]
async fn the_empty_database_warning() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ttyd.sqlite");
    let pool = db::init(&path).await.unwrap();
    let n = db::live_app_count(&pool).await.unwrap();
    let w = db::empty_warning(n, &path).expect("a warning for no live apps");
    assert!(w.starts_with("THE DATABASE HAS NO LIVE APPS"), "{w}");
    assert!(w.contains(&path.display().to_string()), "{w}");
    // Verifying or dormant apps don't count; one live app ends the warning.
    for (slug, state) in [("v", "verifying"), ("d", "dormant"), ("l", "live")] {
        sqlx::query(
            "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, multi_user, created_at, updated_at)
             VALUES (?, 'A', 'mud', 'open', 'telnet', ?, 23, ?, 1, 0, 0)",
        )
        .bind(slug)
        .bind(format!("{slug}.example"))
        .bind(state)
        .execute(&pool)
        .await
        .unwrap();
        let n = db::live_app_count(&pool).await.unwrap();
        assert_eq!(
            db::empty_warning(n, &path).is_some(),
            state != "live",
            "{state}"
        );
    }
    // Existing mode (import) gives the same message as prod for a missing file.
    let gone = dir.path().join("gone.sqlite");
    let err = db::open(&gone, OpenMode::Existing)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains(NOT_FOUND), "{err}");
}

// ---- The real binary -------------------------------------------------------------------

#[test]
fn prod_serve_and_migrate_refuse_a_missing_database() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("var").join("ttyd.sqlite");
    let db_s = db.to_str().unwrap();
    let env = [("TTYD_ENV", "prod"), ("TTYD_DB_PATH", db_s)];
    for args in [&["serve"][..], &["migrate"][..], &[][..]] {
        let o = ttyd(dir.path(), &env, args);
        // EX_CONFIG: the systemd unit doesn't restart on it (RestartPreventExitStatus=78).
        assert_eq!(o.status.code(), Some(78), "{args:?}: {}", stderr(&o));
        let e = stderr(&o);
        assert!(
            e.contains(&format!("database not found at {db_s}; {NOT_FOUND}")),
            "{args:?}: {e}"
        );
    }
    assert!(
        tree(dir.path()).is_empty(),
        "nothing written: {:?}",
        tree(dir.path())
    );
}

#[test]
fn init_creates_once_then_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("var").join("ttyd.sqlite");
    let db_s = db.to_str().unwrap();
    let env = [("TTYD_ENV", "prod"), ("TTYD_DB_PATH", db_s)];
    let o = ttyd(dir.path(), &env, &["init"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(String::from_utf8_lossy(&o.stdout).contains("new database created and migrated"));
    assert!(db.exists());
    let before = std::fs::read(&db).unwrap();
    let o = ttyd(dir.path(), &env, &["init"]);
    assert!(!o.status.success());
    assert!(
        stderr(&o).contains("a database already exists at"),
        "{}",
        stderr(&o)
    );
    assert_eq!(std::fs::read(&db).unwrap(), before);
    // Prod migrate now works on it (nothing pending, no backup needed).
    let o = ttyd(dir.path(), &env, &["migrate"]);
    assert!(o.status.success(), "{}", stderr(&o));
    // Only the database (and SQLite's side files) inside the temp dir.
    for p in tree(dir.path()) {
        assert!(
            p == "var" || p.starts_with("var/ttyd.sqlite"),
            "unexpected file {p}"
        );
    }
}

#[test]
fn dev_login_needs_an_explicit_database_path() {
    let dir = tempfile::tempdir().unwrap();
    let o = ttyd(dir.path(), &[], &["dev-login", "someone"]);
    assert!(!o.status.success());
    assert!(
        stderr(&o).contains("set TTYD_DB_PATH explicitly"),
        "{}",
        stderr(&o)
    );
    assert!(
        tree(dir.path()).is_empty(),
        "nothing written: {:?}",
        tree(dir.path())
    );
}

#[test]
fn serve_warns_loudly_about_an_empty_database() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("ttyd.sqlite");
    let key = dir.path().join("host_key");
    let env = [
        ("TTYD_DB_PATH", db.to_str().unwrap()),
        ("TTYD_SSH_HOST_KEY", key.to_str().unwrap()),
        ("TTYD_HTTP_ADDR", "127.0.0.1:0"),
        ("TTYD_SSH_ADDR", "127.0.0.1:0"),
        ("TTYD_TELNET_ADDR", "127.0.0.1:0"),
        ("TTYD_PROBES", "off"),
    ];
    let o = ttyd(dir.path(), &env, &["init"]);
    assert!(o.status.success(), "{}", stderr(&o));
    let mut child = ttyd_cmd(dir.path(), &env, &["serve"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let err = child.stderr.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut seen = Vec::new();
    let mut warned = false;
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(l) => {
                warned |= l.starts_with("WARNING: THE DATABASE HAS NO LIVE APPS");
                let listening = l.contains("web listening");
                seen.push(l);
                if warned && listening {
                    break;
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(warned, "no warning on stderr:\n{}", seen.join("\n"));
}

#[test]
fn version_has_the_release_and_the_commit() {
    let dir = tempfile::tempdir().unwrap();
    let o = ttyd(dir.path(), &[], &["--version"]);
    assert!(o.status.success());
    let out = String::from_utf8(o.stdout).unwrap();
    // "ttyd 0.1.0 (43a09d6)": deploy/update.sh relies on this shape.
    let commit = out
        .strip_prefix(concat!("ttyd ", env!("CARGO_PKG_VERSION"), " ("))
        .and_then(|r| r.strip_suffix(")\n"))
        .unwrap_or_else(|| panic!("{out:?}"));
    assert!(
        commit == "unknown" || (commit.len() == 7 && commit.chars().all(|c| c.is_ascii_hexdigit())),
        "{commit}"
    );
}
