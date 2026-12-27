//! 0.3.0 (D48): MSSP snapshots (dedupe) and reboots, protocol identity and the host-key
//! change notice, `directory_daily`, and the listing change log.

use std::collections::BTreeMap;

use crate::common::*;
use ttyd::db::identity::{self, Kind};
use ttyd::db::probe::{aggregate_daily, record_meta};
use ttyd::domain::now;
use ttyd::probe::mssp::Meta;

const DAY: i64 = 86400;

async fn insert(pool: &sqlx::SqlitePool, slug: &str, protocol: &str, port: i64) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, multi_user, created_at, updated_at, live_at)
         VALUES (?, ?, 'mud', 'open', ?, ? || '.example', ?, 'live', 1, 0, 0, 0) RETURNING id",
    )
    .bind(slug)
    .bind(slug)
    .bind(protocol)
    .bind(slug)
    .bind(port)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn mssp(vars: &[(&str, &str)]) -> Meta {
    let raw: BTreeMap<String, Vec<String>> = vars
        .iter()
        .map(|(k, v)| (k.to_string(), vec![v.to_string()]))
        .collect();
    Meta::from_vars(raw)
}

async fn count(pool: &sqlx::SqlitePool, sql: &'static str, id: i64) -> i64 {
    sqlx::query_scalar(sql)
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn mssp_snapshots_are_deduplicated_on_everything_but_volatile_fields() {
    let (_app, pool) = app_with_pool().await;
    let a = insert(&pool, "mud", "telnet", 4000).await;
    let t = 1_800_000_000;
    let boot = t - 5 * DAY;
    for (i, players) in ["12", "40", "7"].iter().enumerate() {
        let m = mssp(&[
            ("NAME", "Mud"),
            ("CODEBASE", "ROM"),
            ("PLAYERS", players),
            ("UPTIME", &(boot + i as i64).to_string()),
            ("PEAK PLAYERS", &(100 + i).to_string()),
        ]);
        record_meta(&pool, a, t + i as i64 * 600, &m).await.unwrap();
    }
    let snaps = "SELECT COUNT(*) FROM mssp_snapshots WHERE app_id = ?";
    assert_eq!(
        count(&pool, snaps, a).await,
        1,
        "players and uptime don't count"
    );
    let (data, first, last): (String, i64, i64) =
        sqlx::query_as("SELECT data, first_seen, last_seen FROM mssp_snapshots WHERE app_id = ?")
            .bind(a)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        data.contains("\"CODEBASE\":[\"ROM\"]") && data.contains("\"PLAYERS\":[\"12\"]"),
        "the full set as first seen: {data}"
    );
    assert_eq!((first, last), (t, t + 1200));
    // A real change (a new codebase version) is a new snapshot; going back is not.
    let changed = mssp(&[("NAME", "Mud"), ("CODEBASE", "ROM 2.4"), ("PLAYERS", "3")]);
    record_meta(&pool, a, t + DAY, &changed).await.unwrap();
    record_meta(
        &pool,
        a,
        t + 2 * DAY,
        &mssp(&[("NAME", "Mud"), ("CODEBASE", "ROM"), ("PLAYERS", "1")]),
    )
    .await
    .unwrap();
    assert_eq!(count(&pool, snaps, a).await, 2);
    // Deleted with the listing.
    sqlx::query("DELETE FROM apps WHERE id = ?")
        .bind(a)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(count(&pool, snaps, a).await, 0);
}

#[tokio::test]
async fn live_world_counters_and_game_clocks_dont_make_snapshots() {
    // What production showed (0.3.0): Aetolia, MUME, Medievia and others change these on
    // nearly every poll.
    let (_app, pool) = app_with_pool().await;
    let a = insert(&pool, "mud", "telnet", 4000).await;
    let t = 1_800_000_000;
    for i in 0..20i64 {
        let m = mssp(&[
            ("NAME", "Mud"),
            ("CODEBASE", "SMAUG 1.4"),
            ("ROOMS", &(4_095_990 + i * 17).to_string()),
            ("MOBILES", &(101_199 - i).to_string()),
            ("GAME DAY", &(i % 30).to_string()),
            ("GAME HOUR", &(i % 24).to_string()),
            ("AREAS", &format!("{}", 554 + i / 10)),
            ("PLAYERS", &(20 + i).to_string()),
        ]);
        record_meta(&pool, a, t + i * 1800, &m).await.unwrap();
    }
    let snaps = "SELECT COUNT(*) FROM mssp_snapshots WHERE app_id = ?";
    assert_eq!(
        count(&pool, snaps, a).await,
        1,
        "numbers alone are never a new snapshot"
    );
    // A text change still is.
    record_meta(
        &pool,
        a,
        t + DAY,
        &mssp(&[("NAME", "Mud"), ("CODEBASE", "SMAUG 2.0"), ("ROOMS", "1")]),
    )
    .await
    .unwrap();
    assert_eq!(count(&pool, snaps, a).await, 2);
}

#[tokio::test]
async fn snapshots_from_the_old_rule_are_merged_once() {
    let (_app, pool) = app_with_pool().await;
    let a = insert(&pool, "mud", "telnet", 4000).await;
    let b = insert(&pool, "other", "telnet", 4001).await;
    // As 0.3.0 wrote them: one row per ROOMS value (old rule), each with its own fingerprint.
    let old = |app: i64, n: u8, rooms: &str, codebase: &str, first: i64, last: i64| {
        let pool = pool.clone();
        let data = format!(r#"{{"CODEBASE":["{codebase}"],"NAME":["Mud"],"ROOMS":["{rooms}"]}}"#);
        async move {
            sqlx::query(
                "INSERT INTO mssp_snapshots (app_id, fingerprint, data, first_seen, last_seen, fp_version)
                 VALUES (?, ?, ?, ?, ?, 1)",
            )
            .bind(app)
            .bind(vec![n; 32])
            .bind(data)
            .bind(first)
            .bind(last)
            .execute(&pool)
            .await
            .unwrap();
        }
    };
    old(a, 1, "100", "ROM", 1000, 1100).await;
    old(a, 2, "101", "ROM", 2000, 2100).await;
    old(a, 3, "102", "ROM", 3000, 3900).await;
    old(a, 4, "103", "ROM 2.4", 4000, 4100).await;
    old(b, 5, "100", "ROM", 1500, 1600).await;
    let merged = identity::rekey_mssp(&pool).await.unwrap();
    assert_eq!(merged, 2, "a's three ROM rows become one");
    let rows: Vec<(i64, String, i64, i64, i64)> = sqlx::query_as(
        "SELECT app_id, data, first_seen, last_seen, fp_version FROM mssp_snapshots ORDER BY app_id, first_seen",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(
        (rows[0].0, rows[0].2, rows[0].3, rows[0].4),
        (a, 1000, 3900, 2),
        "earliest kept, latest last_seen"
    );
    assert!(
        rows[0].1.contains("\"ROOMS\":[\"100\"]"),
        "data as first seen"
    );
    assert_eq!((rows[1].0, rows[1].2), (a, 4000), "a real change stays");
    assert_eq!((rows[2].0, rows[2].2), (b, 1500), "other apps untouched");
    // The next reading matches the merged row instead of adding one; a second run is a no-op.
    record_meta(
        &pool,
        a,
        5000,
        &mssp(&[("NAME", "Mud"), ("CODEBASE", "ROM"), ("ROOMS", "999")]),
    )
    .await
    .unwrap();
    assert_eq!(
        count(
            &pool,
            "SELECT COUNT(*) FROM mssp_snapshots WHERE app_id = ?",
            a
        )
        .await,
        2
    );
    assert_eq!(identity::rekey_mssp(&pool).await.unwrap(), 0);
}

#[tokio::test]
async fn reboots_are_detected_from_mssp_uptime() {
    let (_app, pool) = app_with_pool().await;
    let a = insert(&pool, "mud", "telnet", 4000).await;
    let t = 1_800_000_000;
    let boot1 = t - 10 * DAY;
    let up = |at: i64, boot: i64| {
        mssp(&[
            ("NAME", "Mud"),
            ("UPTIME", &boot.to_string()),
            ("PLAYERS", &(at % 50).to_string()),
        ])
    };
    // The same boot, drifting by a second or so per poll (computed from the server's clock).
    for (i, drift) in [0, 1, -1, 2, 90].iter().enumerate() {
        let at = t + i as i64 * 600;
        record_meta(&pool, a, at, &up(at, boot1 + drift))
            .await
            .unwrap();
    }
    let reboots = "SELECT COUNT(*) FROM app_reboots WHERE app_id = ?";
    assert_eq!(
        count(&pool, reboots, a).await,
        1,
        "drift within 2 minutes is the same boot"
    );
    // A reboot: a boot time hours later.
    let boot2 = t + 3 * 3600;
    record_meta(&pool, a, t + 4 * 3600, &up(t, boot2))
        .await
        .unwrap();
    record_meta(&pool, a, t + 5 * 3600, &up(t, boot2 + 1))
        .await
        .unwrap();
    assert_eq!(count(&pool, reboots, a).await, 2);
    let rows: Vec<(i64, i64, i64)> = sqlx::query_as(
        "SELECT booted_at, first_seen, last_seen FROM app_reboots WHERE app_id = ? ORDER BY booted_at",
    )
    .bind(a)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(rows[0], (boot1, t, t + 2400));
    assert_eq!(rows[1], (boot2, t + 4 * 3600, t + 5 * 3600));
    // Nonsense UPTIME values are ignored: seconds since boot, the future, nothing.
    for bad in ["86400", &(t + 10 * DAY).to_string(), "soon"] {
        record_meta(
            &pool,
            a,
            t + 6 * 3600,
            &mssp(&[("NAME", "Mud"), ("UPTIME", bad)]),
        )
        .await
        .unwrap();
    }
    assert_eq!(count(&pool, reboots, a).await, 2);
}

#[tokio::test]
async fn identity_values_are_kept_once_each() {
    let (_app, pool) = app_with_pool().await;
    let a = insert(&pool, "bbs", "telnet", 23).await;
    for (i, v) in ["MSSP,NAWS", "MSSP,NAWS", "GMCP,MSSP,NAWS", "MSSP,NAWS"]
        .iter()
        .enumerate()
    {
        identity::record(&pool, a, Kind::TelnetOptions, v, 1000 + i as i64)
            .await
            .unwrap();
    }
    let rows: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT value, first_seen, last_seen FROM app_identity WHERE app_id = ? ORDER BY first_seen",
    )
    .bind(a)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        rows,
        [
            ("MSSP,NAWS".to_string(), 1000, 1003),
            ("GMCP,MSSP,NAWS".to_string(), 1002, 1002)
        ]
    );
    // Values are sanitized like any untrusted text.
    identity::record(
        &pool,
        a,
        Kind::SshVersion,
        "SSH-2.0-x\u{1b}[31m\u{202e}",
        2000,
    )
    .await
    .unwrap();
    let v: String = sqlx::query_scalar("SELECT value FROM app_identity WHERE kind = 'ssh_version'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!v.contains('\u{1b}') && !v.contains('\u{202e}'), "{v:?}");
}

#[tokio::test]
async fn a_changed_ssh_host_key_shows_on_the_listing_for_30_days() {
    let (app, pool) = app_with_pool().await;
    let a = insert(&pool, "shell", "ssh", 22).await;
    let t = now();
    let key = |k: &str| format!("ssh-ed25519 SHA256:{k}");
    // The first key ever seen is no change.
    identity::record(&pool, a, Kind::SshHostKey, &key("AAAA"), t - 90 * DAY)
        .await
        .unwrap();
    identity::record(&pool, a, Kind::SshHostKey, &key("AAAA"), t - 10 * DAY)
        .await
        .unwrap();
    let (_, page) = get(&app, "/a/shell", &[]).await;
    // 0.3.6 (D56): the key is always shown, as `ssh` shows it; one key is no change.
    assert!(
        page.contains("<dt>Host key</dt><dd>ED25519 <code class=\"fp\">SHA256:AAAA</code></dd>"),
        "one key: the fingerprint, nothing changed"
    );
    assert!(!page.contains("hanged <time"));
    // A server that only adds a key type isn't a change either.
    identity::record(
        &pool,
        a,
        Kind::SshHostKey,
        "ecdsa-sha2-nistp256 SHA256:EEEE",
        t - 9 * DAY,
    )
    .await
    .unwrap();
    assert_eq!(identity::host_key_changed(&pool, a, t).await.unwrap(), None);
    // A new key of the same type: changed, shown with the date, on the page and the row.
    let changed_at = t - 3 * DAY;
    identity::record(&pool, a, Kind::SshHostKey, &key("BBBB"), changed_at)
        .await
        .unwrap();
    let day = ttyd::domain::text::ymd(changed_at);
    for path in ["/a/shell", "/a/shell/fragment"] {
        let (_, page) = get(&app, path, &[]).await;
        assert!(page.contains("<dt>Host key</dt>"), "{path}");
        assert!(
            page.contains("SHA256:BBBB</code> · changed <time datetime="),
            "{path}"
        );
        assert!(page.contains(&format!(">{day}</time>")), "{path}");
    }
    // 30 days later it's no longer news.
    assert_eq!(
        identity::host_key_changed(&pool, a, changed_at + 30 * DAY - 1)
            .await
            .unwrap(),
        Some(changed_at)
    );
    assert_eq!(
        identity::host_key_changed(&pool, a, changed_at + 30 * DAY + 1)
            .await
            .unwrap(),
        None
    );
    // Telnet apps never show it.
    let b = insert(&pool, "mud", "telnet", 4000).await;
    identity::record(&pool, b, Kind::SshHostKey, &key("A"), t - 9 * DAY)
        .await
        .unwrap();
    identity::record(&pool, b, Kind::SshHostKey, &key("B"), t - DAY)
        .await
        .unwrap();
    let (_, page) = get(&app, "/a/mud", &[]).await;
    assert!(!page.contains("Host key"));
}

#[tokio::test]
async fn directory_daily_from_the_hourly_job() {
    let (_app, pool) = app_with_pool().await;
    let a = insert(&pool, "a", "telnet", 4000).await;
    let b = insert(&pool, "b", "telnet", 4001).await;
    insert(&pool, "c", "ssh", 22).await;
    sqlx::query("INSERT INTO app_status (app_id, status, consecutive_failures) VALUES (?, 'up', 0), (?, 'down', 3)")
        .bind(a)
        .bind(b)
        .execute(&pool)
        .await
        .unwrap();
    let t = now();
    let today = t.div_euclid(DAY) * DAY;
    let yesterday = today - DAY;
    // Yesterday: app a 10 then 30 players in hour 1, app b 20 in hour 1 and 50 in hour 5.
    for (app, at, p) in [
        (a, 3600, 10),
        (a, 3700, 30),
        (b, 3650, 20),
        (b, 5 * 3600, 50),
    ] {
        sqlx::query("INSERT INTO player_samples (app_id, sampled_at, players) VALUES (?, ?, ?)")
            .bind(app)
            .bind(yesterday + at)
            .bind(p)
            .execute(&pool)
            .await
            .unwrap();
    }
    aggregate_daily(&pool, t, false).await.unwrap();
    let y: (Option<i64>, Option<i64>, f64, i64) = sqlx::query_as(
        "SELECT listings, up, players_avg, players_peak FROM directory_daily WHERE day = ?",
    )
    .bind(ttyd::domain::text::ymd(yesterday))
    .fetch_one(&pool)
    .await
    .unwrap();
    // Average: a's day average 20 + b's 35 = 55. Peak: the busiest hour, hour 5 with 50
    // (hour 1: a's 20 on average plus b's 20 = 40).
    assert_eq!((y.0, y.1), (None, None), "no snapshot for a past day");
    assert!((y.2 - 55.0).abs() < 1e-9, "{}", y.2);
    assert_eq!(y.3, 50);
    let d: (i64, i64) = sqlx::query_as("SELECT listings, up FROM directory_daily WHERE day = ?")
        .bind(ttyd::domain::text::ymd(today))
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(d, (3, 1), "three live listings, one up");
    // Idempotent, and the peak never shrinks.
    sqlx::query("DELETE FROM player_samples WHERE players = 50")
        .execute(&pool)
        .await
        .unwrap();
    aggregate_daily(&pool, t, true).await.unwrap();
    let peak: i64 = sqlx::query_scalar("SELECT players_peak FROM directory_daily WHERE day = ?")
        .bind(ttyd::domain::text::ymd(yesterday))
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(peak, 50);
}

#[tokio::test]
async fn listing_edits_are_logged_for_admins_only() {
    use ttyd::domain::validate::{AppInput, validate};
    let (app, pool) = app_with_pool().await;
    sqlx::query("INSERT INTO users (id, github_id, github_login, github_created_at, created_at) VALUES (7, 7, 'editor', 0, 0)")
        .execute(&pool)
        .await
        .unwrap();
    let input = AppInput {
        name: "Old Name".into(),
        kind: "mud".into(),
        protocol: "telnet".into(),
        host: "old.example".into(),
        port: "4000".into(),
        access: "open".into(),
        description: "Before.".into(),
        ..Default::default()
    };
    let v = validate(&input).unwrap();
    let mut tx = pool.begin().await.unwrap();
    let (id, slug) = ttyd::db::apps::insert_verifying(&mut tx, &v, false, Some(7), 0)
        .await
        .unwrap();
    // Nothing changed: nothing logged.
    ttyd::db::apps::update_fields(&mut tx, id, &v, false, Some(7), 10)
        .await
        .unwrap();
    let edited = validate(&AppInput {
        name: "New Name".into(),
        host: "new.example".into(),
        port: "4001".into(),
        kind: "bbs".into(),
        description: String::new(),
        tagline: "taglines aren't logged".into(),
        ..input.clone()
    })
    .unwrap();
    ttyd::db::apps::update_fields(&mut tx, id, &edited, true, Some(7), 20)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let log = ttyd::db::admin::listing_changes(&pool, id).await.unwrap();
    type Row<'a> = (&'a str, Option<&'a str>, Option<&'a str>, Option<&'a str>);
    let mut got: Vec<Row> = log
        .iter()
        .map(|c| {
            (
                c.field.as_str(),
                c.old_value.as_deref(),
                c.new_value.as_deref(),
                c.login.as_deref(),
            )
        })
        .collect();
    got.sort();
    assert_eq!(
        got,
        [
            ("description", Some("Before."), None, Some("editor")),
            (
                "host",
                Some("old.example"),
                Some("new.example"),
                Some("editor")
            ),
            ("kind", Some("mud"), Some("bbs"), Some("editor")),
            ("name", Some("Old Name"), Some("New Name"), Some("editor")),
            ("port", Some("4000"), Some("4001"), Some("editor")),
        ]
    );
    assert!(log.iter().all(|c| c.at == 20));
    // Not public: the app page doesn't show it (and /admin 404s for anyone but admins).
    sqlx::query("UPDATE apps SET state = 'live' WHERE id = ?")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let (_, page) = get(&app, &format!("/a/{slug}"), &[]).await;
    assert!(
        page.contains("New Name") && !page.contains("Old Name") && !page.contains("old.example")
    );
    let (resp, _) = get(&app, &format!("/admin/a/{slug}"), &[]).await;
    assert_eq!(resp.status(), axum::http::StatusCode::NOT_FOUND);
    // The editor's account goes: the entries stay, without the user.
    sqlx::query("DELETE FROM users WHERE id = 7")
        .execute(&pool)
        .await
        .unwrap();
    let log = ttyd::db::admin::listing_changes(&pool, id).await.unwrap();
    assert_eq!(log.len(), 5);
    assert!(log.iter().all(|c| c.login.is_none()));
}
