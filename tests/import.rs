//! Importer end to end against a real SQLite file, with a fake resolver (no network).

use std::collections::HashMap;
use std::net::IpAddr;

use ttyd::db::{self, OpenMode, apps};
use ttyd::domain::State;
use ttyd::import::{self, Outcome};
use ttyd::net_guard::{Guard, Resolve};

struct FakeResolver(HashMap<String, Vec<IpAddr>>);

impl Resolve for FakeResolver {
    async fn lookup(&self, host: &str) -> Result<Vec<IpAddr>, String> {
        self.0
            .get(host)
            .cloned()
            .ok_or_else(|| "NXDOMAIN".to_string())
    }
}

/// Every host resolves to a public documentation-free address except the ones listed.
fn guard() -> Guard<FakeResolver> {
    let public: IpAddr = "93.184.215.14".parse().unwrap();
    let mut map: HashMap<String, Vec<IpAddr>> = [
        "aardmud.org",
        "discworld.starturtle.net",
        "batmud.bat.org",
        "achaea.com",
        "lambda.moo.mud.org",
        "vert.synchro.net",
        "bbs.fozztexx.com",
        "sdf.org",
        "tilde.town",
        "chat.shazow.net",
        "alteraeon.com",
        "materiamagica.com",
        "avatar.outland.org",
        "thresholdrpg.com",
        "realmsofdespair.com",
        "legendsofthejedi.com",
        "towel.blinkenlights.nl",
        "xn--bcher-kva.example",
    ]
    .into_iter()
    .map(|h| (h.to_string(), vec![public]))
    .collect();
    // Every host in the seed file resolves too, so seed tests follow the file as it grows
    // (M9.5). The rows are still validated, deduped and guard-checked by the importer.
    let seed = std::fs::read_to_string("seed/sample.csv").unwrap();
    for row in import::parse(seed.as_bytes()).unwrap() {
        if let Ok(app) = row.app {
            map.entry(app.host.as_string()).or_insert(vec![public]);
        }
    }
    map.insert(
        "internal-mud.example".into(),
        vec!["10.1.2.3".parse().unwrap()],
    );
    Guard::new(FakeResolver(map), vec![])
}

async fn fresh_db() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data").join("t.sqlite");
    let pool = db::open(&path, OpenMode::Create).await.unwrap();
    db::migrate(&pool).await.unwrap();
    pool.close().await;
    (dir, path)
}

const MIXED: &str = "\
name,kind,protocol,host,port,access,homepage_url,ssh_user,tags,multi_user
Aardwolf,mud,telnet,AardMUD.org.,23,open,https://www.aardwolf.com,,game;fantasy,
Aardwolf again,mud,telnet,aardmud.org,,open,,,,
Bücher,mud,telnet,bücher.example,4000,open,,,,
Bad kind,moo,telnet,aardmud.org,24,open,,,,
Private,mud,telnet,internal-mud.example,23,open,,,,
Loopback,mud,telnet,127.0.0.1,23,open,,,,
Mail port,mud,telnet,aardmud.org,25,open,,,,
Gone,mud,telnet,gone.example,23,open,,,,
SDF,pubnix,ssh,sdf.org,,registration,https://sdf.org,new,community,
\"Evil\x1b[2J\u{202e}\",mud,telnet,batmud.bat.org,23,open,,,,
";

const HEADER: &str = "name,kind,protocol,host,port,access,homepage_url,ssh_user,tags,multi_user";

#[tokio::test]
async fn mixed_file_classification() {
    let (_dir, path) = fresh_db().await;
    let pool = db::open(&path, OpenMode::Existing).await.unwrap();
    let report = import::run(&pool, &guard(), MIXED.as_bytes(), false)
        .await
        .unwrap();

    let outcomes: Vec<(u64, Outcome)> = report.rows.iter().map(|r| (r.line, r.outcome)).collect();
    assert_eq!(
        outcomes,
        [
            (2, Outcome::Created),
            (3, Outcome::Duplicate), // same endpoint after host normalization + default port
            (4, Outcome::Created),   // IDN → punycode
            (5, Outcome::Invalid),
            (6, Outcome::Blocked),
            (7, Outcome::Blocked),
            (8, Outcome::Blocked),
            (9, Outcome::Invalid), // DNS failure
            (10, Outcome::Created),
            (11, Outcome::Created),
        ]
    );
    assert_eq!(apps::count(&pool).await.unwrap(), 4);

    let a = apps::get_by_slug(&pool, "aardwolf").await.unwrap().unwrap();
    assert_eq!(a.host, "aardmud.org");
    assert_eq!(a.state, State::Verifying);
    assert!(a.imported);
    assert_eq!(a.tagline, None);
    assert_eq!(a.submitted_by, None);
    assert_eq!(apps::tags(&pool, a.id).await.unwrap(), ["fantasy", "game"]);

    let b = apps::get_by_slug(&pool, "bucher").await.unwrap().unwrap();
    assert_eq!(b.host, "xn--bcher-kva.example");

    let sdf = apps::get_by_slug(&pool, "sdf").await.unwrap().unwrap();
    assert_eq!((sdf.port, sdf.ssh_user.as_deref()), (22, Some("new")));

    // Escape sequences and bidi controls are stripped before storage.
    let evil = apps::get_by_slug(&pool, "evil").await.unwrap().unwrap();
    assert_eq!(evil.name, "Evil");

    // The rendered summary is plain ASCII.
    let text = report.render();
    assert!(
        text.bytes()
            .all(|b| b == b'\n' || (0x20..=0x7E).contains(&b))
    );
    assert!(
        text.contains("4 created, 0 reverify, 1 duplicate, 2 invalid, 3 blocked"),
        "{text}"
    );
}

#[tokio::test]
async fn dry_run_writes_nothing_and_matches_real_run() {
    let (_dir, path) = fresh_db().await;
    let ro = db::open(&path, OpenMode::ReadOnly).await.unwrap();
    let dry = import::run(&ro, &guard(), MIXED.as_bytes(), true)
        .await
        .unwrap();
    assert_eq!(apps::count(&ro).await.unwrap(), 0);
    assert!(dry.render().contains("(dry run: nothing written)"));
    ro.close().await;

    let rw = db::open(&path, OpenMode::Existing).await.unwrap();
    let real = import::run(&rw, &guard(), MIXED.as_bytes(), false)
        .await
        .unwrap();
    let o = |r: &import::Report| r.rows.iter().map(|r| r.outcome).collect::<Vec<_>>();
    assert_eq!(o(&dry), o(&real));
}

#[tokio::test]
async fn second_import_is_all_duplicates() {
    let (_dir, path) = fresh_db().await;
    let pool = db::open(&path, OpenMode::Existing).await.unwrap();
    let seed = std::fs::read_to_string("seed/sample.csv").unwrap();
    let first = import::run(&pool, &guard(), seed.as_bytes(), false)
        .await
        .unwrap();
    assert_eq!(
        first.count(Outcome::Created),
        first.rows.len(),
        "{}",
        first.render()
    );
    assert!(first.rows.len() >= 10);

    let second = import::run(&pool, &guard(), seed.as_bytes(), false)
        .await
        .unwrap();
    assert_eq!(second.count(Outcome::Duplicate), second.rows.len());
    assert_eq!(apps::count(&pool).await.unwrap() as usize, first.rows.len());
}

#[tokio::test]
async fn reimport_reverifies_rejected_imported_rows() {
    let (_dir, path) = fresh_db().await;
    let pool = db::open(&path, OpenMode::Existing).await.unwrap();
    let csv = format!("{HEADER}\nAardwolf,mud,telnet,aardmud.org,23,open,,,,\n");
    import::run(&pool, &guard(), csv.as_bytes(), false)
        .await
        .unwrap();
    sqlx::query("UPDATE apps SET state = 'rejected', state_reason = 'timed out'")
        .execute(&pool)
        .await
        .unwrap();

    let r = import::run(&pool, &guard(), csv.as_bytes(), false)
        .await
        .unwrap();
    assert_eq!(r.rows[0].outcome, Outcome::Reverify);
    let a = apps::get_by_slug(&pool, "aardwolf").await.unwrap().unwrap();
    assert_eq!((a.state, a.state_reason), (State::Verifying, None));
    assert_eq!(apps::count(&pool).await.unwrap(), 1);
}

#[tokio::test]
async fn rejected_user_submission_does_not_block_import() {
    let (_dir, path) = fresh_db().await;
    let pool = db::open(&path, OpenMode::Existing).await.unwrap();
    let csv = format!("{HEADER}\nAardwolf,mud,telnet,aardmud.org,23,open,,,,\n");
    import::run(&pool, &guard(), csv.as_bytes(), false)
        .await
        .unwrap();
    // Pretend it was a user submission that got rejected.
    sqlx::query("UPDATE apps SET state = 'rejected', imported = 0")
        .execute(&pool)
        .await
        .unwrap();

    let r = import::run(&pool, &guard(), csv.as_bytes(), false)
        .await
        .unwrap();
    assert_eq!(r.rows[0].outcome, Outcome::Created);
    assert_eq!(r.rows[0].detail, "aardwolf-2");
    assert_eq!(apps::count(&pool).await.unwrap(), 2);
}

#[tokio::test]
async fn multi_user_column_defaults_and_required_choice() {
    // D32: empty = yes for mud/bbs/pubnix; ssh-app and other must say yes or no.
    let (_dir, path) = fresh_db().await;
    let pool = db::open(&path, OpenMode::Existing).await.unwrap();
    let csv = format!(
        "{HEADER}\n\
         Aardwolf,mud,telnet,aardmud.org,23,open,,,,\n\
         SDF,pubnix,ssh,sdf.org,,registration,,new,,no\n\
         ssh-chat,ssh-app,ssh,chat.shazow.net,,open,,,,yes\n\
         Solo,ssh-app,ssh,alteraeon.com,2222,open,,,,no\n\
         Unsure,other,telnet,batmud.bat.org,23,open,,,,\n\
         Bad,ssh-app,ssh,achaea.com,22,open,,,,sometimes\n"
    );
    let report = import::run(&pool, &guard(), csv.as_bytes(), false)
        .await
        .unwrap();
    let outcomes: Vec<Outcome> = report.rows.iter().map(|r| r.outcome).collect();
    assert_eq!(
        outcomes,
        [
            Outcome::Created,
            Outcome::Created,
            Outcome::Created,
            Outcome::Created,
            Outcome::Invalid,
            Outcome::Invalid
        ]
    );
    assert!(
        report.rows[4].detail.contains("multi_user"),
        "{}",
        report.rows[4].detail
    );
    let mu = |slug: &'static str| {
        let pool = pool.clone();
        async move {
            apps::get_by_slug(&pool, slug)
                .await
                .unwrap()
                .unwrap()
                .multi_user
        }
    };
    assert!(mu("aardwolf").await, "a MUD defaults to multi-user");
    assert!(
        !mu("sdf").await,
        "an explicit no wins over the kind's default"
    );
    assert!(mu("ssh-chat").await);
    assert!(!mu("solo").await);

    // The column is part of the required header: an old file is refused, naming it.
    let old = "name,kind,protocol,host,port,access,homepage_url,ssh_user,tags\nA,mud,telnet,aardmud.org,23,open,,,\n";
    let err = import::run(&pool, &guard(), old.as_bytes(), false)
        .await
        .unwrap_err();
    assert!(format!("{err:#}").contains("multi_user"), "{err:#}");
}

#[tokio::test]
async fn migration_makes_existing_rows_multi_user() {
    // Rows inserted without the column (as before 0005) are multi-user.
    let (_dir, path) = fresh_db().await;
    let pool = db::open(&path, OpenMode::Existing).await.unwrap();
    sqlx::query("INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, created_at, updated_at)
                 VALUES ('x', 'X', 'app', 'open', 'ssh', 'x.example', 22, 'live', 0, 0)")
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        apps::get_by_slug(&pool, "x")
            .await
            .unwrap()
            .unwrap()
            .multi_user
    );
    let bad = sqlx::query("UPDATE apps SET multi_user = 2 WHERE slug = 'x'")
        .execute(&pool)
        .await;
    assert!(bad.is_err(), "CHECK (multi_user IN (0, 1))");
}

#[tokio::test]
async fn partial_unique_index_enforced_by_db() {
    let (_dir, path) = fresh_db().await;
    let pool = db::open(&path, OpenMode::Existing).await.unwrap();
    let insert = "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, created_at, updated_at)
                  VALUES (?, 'x', 'mud', 'open', 'telnet', 'a.example', 23, ?, 0, 0)";
    sqlx::query(insert)
        .bind("r1")
        .bind("rejected")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(insert)
        .bind("r2")
        .bind("rejected")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(insert)
        .bind("l1")
        .bind("live")
        .execute(&pool)
        .await
        .unwrap();
    let e = sqlx::query(insert)
        .bind("v1")
        .bind("verifying")
        .execute(&pool)
        .await
        .unwrap_err();
    assert!(apps::is_unique_violation(&e));
}

#[tokio::test]
async fn schema_checks_reject_bad_rows() {
    let (_dir, path) = fresh_db().await;
    let pool = db::open(&path, OpenMode::Existing).await.unwrap();
    let insert = "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, ssh_user, created_at, updated_at)
                  VALUES ('s', 'x', ?, 'open', ?, ?, ?, 'live', ?, 0, 0)";
    let bad: [(&str, &str, &str, i64, Option<&str>); 4] = [
        ("moo", "telnet", "a.example", 23, None),          // kind
        ("mud", "telnet", "A.example", 23, None),          // host not lowercase
        ("mud", "telnet", "a.example", 70000, None),       // port
        ("mud", "telnet", "a.example", 23, Some("guest")), // ssh_user on telnet
    ];
    for (kind, proto, host, port, user) in bad {
        let r = sqlx::query(insert)
            .bind(kind)
            .bind(proto)
            .bind(host)
            .bind(port)
            .bind(user)
            .execute(&pool)
            .await;
        assert!(
            r.is_err(),
            "{kind} {proto} {host} {port} {user:?} should be rejected"
        );
    }
}

#[tokio::test]
async fn cascades_and_set_null() {
    let (_dir, path) = fresh_db().await;
    let pool = db::open(&path, OpenMode::Existing).await.unwrap();
    let q = |s: &'static str| sqlx::query(s);
    q("INSERT INTO users (id, github_id, github_login, github_created_at, created_at) VALUES (1, 100, 'u', 0, 0)")
        .execute(&pool)
        .await
        .unwrap();
    q("INSERT INTO apps (id, slug, name, kind, access, protocol, host, port, state, submitted_by, owner_id, owner_verified_at, created_at, updated_at)
       VALUES (1, 'a', 'A', 'mud', 'open', 'telnet', 'a.example', 23, 'live', 1, 1, 0, 0, 0)")
        .execute(&pool)
        .await
        .unwrap();
    q("INSERT INTO app_tags VALUES (1, 'game')")
        .execute(&pool)
        .await
        .unwrap();
    q("INSERT INTO likes VALUES (1, 1, 0)")
        .execute(&pool)
        .await
        .unwrap();
    q("INSERT INTO checks (app_id, checked_at, ok) VALUES (1, 0, 1)")
        .execute(&pool)
        .await
        .unwrap();
    q("INSERT INTO claims (app_id, user_id, token, created_at, expires_at) VALUES (1, 1, 't', 0, 1)")
        .execute(&pool)
        .await
        .unwrap();
    q("INSERT INTO audit_log (at, actor_user_id, action, app_id, detail) VALUES (0, 1, 'x', 1, 'slug=a')")
        .execute(&pool)
        .await
        .unwrap();

    // Deleting the user: likes/claims go, app stays with NULL submitter/owner, audit keeps the row.
    q("DELETE FROM users WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let (sub, owner): (Option<i64>, Option<i64>) =
        sqlx::query_as("SELECT submitted_by, owner_id FROM apps WHERE id = 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((sub, owner), (None, None));
    let n = |s: &'static str| sqlx::query_scalar::<_, i64>(s).fetch_one(&pool);
    assert_eq!(n("SELECT COUNT(*) FROM likes").await.unwrap(), 0);
    assert_eq!(n("SELECT COUNT(*) FROM claims").await.unwrap(), 0);
    assert_eq!(
        n("SELECT COUNT(*) FROM audit_log WHERE actor_user_id IS NULL")
            .await
            .unwrap(),
        1
    );

    // Deleting the app: dependent rows go, audit row stays with NULL app_id.
    q("DELETE FROM apps WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(n("SELECT COUNT(*) FROM app_tags").await.unwrap(), 0);
    assert_eq!(n("SELECT COUNT(*) FROM checks").await.unwrap(), 0);
    assert_eq!(
        n("SELECT COUNT(*) FROM audit_log WHERE app_id IS NULL")
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn rejects_wrong_header_and_unmigrated_db() {
    let (_dir, path) = fresh_db().await;
    let pool = db::open(&path, OpenMode::Existing).await.unwrap();
    let csv = "name,kind,host\nA,mud,a.example\n";
    assert!(
        import::run(&pool, &guard(), csv.as_bytes(), false)
            .await
            .is_err()
    );

    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("nope.sqlite");
    assert!(db::open(&missing, OpenMode::Existing).await.is_err());
    let empty = db::open(&missing, OpenMode::Create).await.unwrap();
    assert!(db::ensure_migrated(&empty).await.is_err());
}

#[tokio::test]
async fn app_meta_is_mssp_only() {
    // D23: no `source` column; rows are plain MSSP data.
    let (_dir, path) = fresh_db().await;
    let pool = db::open(&path, OpenMode::Existing).await.unwrap();
    let cols: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info('app_meta')")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert!(!cols.iter().any(|c| c == "source"), "{cols:?}");
    assert!(cols.iter().any(|c| c == "players"));
}

#[tokio::test]
async fn terminal_notes_column_is_optional_and_imported() {
    // M9.5: an optional last column; ten-column files still import.
    let (_dir, path) = fresh_db().await;
    let pool = db::open(&path, OpenMode::Existing).await.unwrap();
    let with = "name,kind,protocol,host,port,access,homepage_url,ssh_user,tags,multi_user,terminal_notes\n\
                Aardwolf,mud,telnet,aardmud.org,23,open,,,,yes,TLS on port 6788\n";
    let r = import::run(&pool, &guard(), with.as_bytes(), false)
        .await
        .unwrap();
    assert_eq!(r.count(Outcome::Created), 1, "{}", r.render());
    let notes: Option<String> = sqlx::query_scalar("SELECT terminal_notes FROM apps")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(notes.as_deref(), Some("TLS on port 6788"));
    let without = "name,kind,protocol,host,port,access,homepage_url,ssh_user,tags,multi_user\n\
                   Discworld,mud,telnet,discworld.starturtle.net,4242,open,,,,yes\n";
    let r = import::run(&pool, &guard(), without.as_bytes(), false)
        .await
        .unwrap();
    assert_eq!(r.count(Outcome::Created), 1, "{}", r.render());
}

#[tokio::test]
async fn source_column_is_optional_validated_and_stored() {
    let (_dir, path) = fresh_db().await;
    let pool = db::open(&path, OpenMode::Existing).await.unwrap();
    let file = format!(
        "{HEADER},terminal_notes,source
Aardwolf,mud,telnet,aardmud.org,23,open,,,,yes,TLS on port 4443,muindex
Achaea,mud,telnet,achaea.com,23,open,,,,yes,,lociterm;muindex
Discworld,mud,telnet,discworld.starturtle.net,4242,open,,,,yes,,
Bad,mud,telnet,batmud.bat.org,23,open,,,,yes,,MUIndex!
"
    );
    let report = import::run(&pool, &guard(), file.as_bytes(), false)
        .await
        .unwrap();
    let outcomes: Vec<Outcome> = report.rows.iter().map(|r| r.outcome).collect();
    assert_eq!(
        outcomes,
        [
            Outcome::Created,
            Outcome::Created,
            Outcome::Created,
            Outcome::Invalid
        ]
    );
    assert!(
        report.rows[3].detail.contains("source"),
        "{}",
        report.rows[3].detail
    );
    let stored: Vec<(String, Option<String>, Option<String>)> =
        sqlx::query_as("SELECT host, import_source, terminal_notes FROM apps ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        stored,
        [
            (
                "aardmud.org".into(),
                Some("muindex".into()),
                Some("TLS on port 4443".into())
            ),
            ("achaea.com".into(), Some("lociterm;muindex".into()), None),
            ("discworld.starturtle.net".into(), None, None),
        ]
    );
    // Ten- and eleven-column files still import; a wrong header still fails.
    assert!(
        import::parse(format!("{HEADER}\nX,mud,telnet,x.example,23,open,,,,\n").as_bytes()).is_ok()
    );
    assert!(
        import::parse(
            format!("{HEADER},terminal_notes\nX,mud,telnet,x.example,23,open,,,,,\n").as_bytes()
        )
        .is_ok()
    );
    assert!(
        import::parse(
            format!("{HEADER},source\nX,mud,telnet,x.example,23,open,,,,,m\n").as_bytes()
        )
        .is_err()
    );
}

#[test]
fn the_sources_seed_parses_cleanly() {
    // seed/muindex-lociterm.csv (0.3.2): every row valid, every row with a source.
    let text = std::fs::read_to_string("seed/muindex-lociterm.csv").unwrap();
    let rows = import::parse(text.as_bytes()).unwrap();
    assert!(rows.len() > 900, "{}", rows.len());
    let bad: Vec<String> = rows
        .iter()
        .filter_map(|r| {
            r.app
                .as_ref()
                .err()
                .map(|e| format!("line {}: {} ({e})", r.line, r.name))
        })
        .collect();
    assert!(bad.is_empty(), "invalid rows:\n{}", bad.join("\n"));
    assert!(rows.iter().all(|r| r.source.is_some()));
}

#[tokio::test]
async fn import_runs_while_the_server_writes() {
    // 0.3.2 in production: the import stopped with "database is locked" after 11 rows while
    // probes were writing. Another connection now writes continuously during an import.
    let (_dir, path) = fresh_db().await;
    let pool = db::open(&path, OpenMode::Existing).await.unwrap();
    let writer = db::open(&path, OpenMode::Existing).await.unwrap();
    sqlx::query(
        "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, multi_user, created_at, updated_at)
         VALUES ('busy', 'Busy', 'mud', 'open', 'telnet', 'aardmud.org', 4000, 'live', 1, 0, 0)",
    )
    .execute(&writer)
    .await
    .unwrap();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let s = stop.clone();
    let probes = tokio::spawn(async move {
        let mut n = 0i64;
        while !s.load(std::sync::atomic::Ordering::Relaxed) {
            let mut tx = writer.begin().await.unwrap();
            sqlx::query("INSERT INTO checks (app_id, checked_at, ok) VALUES (1, ?, 1)")
                .bind(n)
                .execute(&mut *tx)
                .await
                .unwrap();
            tx.commit().await.unwrap();
            n += 1;
            tokio::task::yield_now().await;
        }
        n
    });
    let mut file = format!("{HEADER}\n");
    for i in 0..40 {
        file.push_str(&format!(
            "Game {i},mud,telnet,aardmud.org,{},open,,,,yes\n",
            5000 + i
        ));
    }
    let report = import::run(&pool, &guard(), file.as_bytes(), false)
        .await
        .unwrap();
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let writes = probes.await.unwrap();
    assert_eq!(report.count(Outcome::Created), 40, "{}", report.render());
    assert!(writes > 0, "the other writer really ran");
}
