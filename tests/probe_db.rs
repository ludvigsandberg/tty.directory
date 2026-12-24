//! Probe bookkeeping against a real SQLite file: status machine, transitions, verification
//! rounds, dormant ↔ live, daily aggregation, retention.

use ttyd::db::{self, OpenMode, probe};
use ttyd::domain::{ErrorKind, State, Status, TlsNote};
use ttyd::probe::liveness::Outcome;

fn ok() -> Outcome {
    Outcome {
        ok: true,
        latency_ms: Some(42),
        error: None,
        message: None,
        tls_note: None,
    }
}

fn fail(msg: &str) -> Outcome {
    Outcome {
        ok: false,
        latency_ms: None,
        error: Some(ErrorKind::Timeout),
        message: Some(msg.into()),
        tls_note: None,
    }
}

async fn setup() -> (tempfile::TempDir, sqlx::SqlitePool) {
    let dir = tempfile::tempdir().unwrap();
    let pool = db::open(&dir.path().join("t.sqlite"), OpenMode::Create)
        .await
        .unwrap();
    db::migrate(&pool).await.unwrap();
    (dir, pool)
}

async fn app(pool: &sqlx::SqlitePool, state: &str, verify_started_at: i64) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, created_at, updated_at, verify_started_at)
         VALUES (lower(hex(randomblob(4))), 'x', 'mud', 'open', 'telnet', lower(hex(randomblob(4))) || '.example', 23, ?, 0, 0, ?)
         RETURNING id",
    )
    .bind(state)
    .bind(verify_started_at)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn state(pool: &sqlx::SqlitePool, id: i64) -> (State, Option<String>, Option<i64>) {
    sqlx::query_as("SELECT state, state_reason, live_at FROM apps WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn status_machine_and_transitions() {
    let (_d, pool) = setup().await;
    let id = app(&pool, "live", 0).await;
    let r = probe::record(&pool, id, 100, &ok()).await.unwrap();
    assert_eq!(
        (r.status, r.transition),
        (Status::Up, Some((Status::Unknown, Status::Up)))
    );
    let r = probe::record(&pool, id, 200, &ok()).await.unwrap();
    assert_eq!(r.transition, None);
    let r = probe::record(&pool, id, 300, &fail("t")).await.unwrap();
    assert_eq!(
        (r.status, r.transition),
        (Status::Degraded, Some((Status::Up, Status::Degraded)))
    );
    let r = probe::record(&pool, id, 400, &fail("t")).await.unwrap();
    assert_eq!(
        (r.status, r.transition),
        (Status::Down, Some((Status::Degraded, Status::Down)))
    );
    let r = probe::record(&pool, id, 500, &fail("t")).await.unwrap();
    assert_eq!(r.transition, None);

    let (since, last_ok, failures): (i64, i64, i64) = sqlx::query_as(
        "SELECT status_since, last_ok_at, consecutive_failures FROM app_status WHERE app_id = ?",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((since, last_ok, failures), (400, 200, 3));
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM status_transitions WHERE app_id = ?")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 3);
    let checks: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM checks WHERE app_id = ?")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(checks, 5);
}

#[tokio::test]
async fn verification_two_of_three() {
    let (_d, pool) = setup().await;
    // pass, fail, pass → live (decided on the third check)
    let a = app(&pool, "verifying", 0).await;
    probe::record(&pool, a, 10, &ok()).await.unwrap();
    assert_eq!(
        probe::record(&pool, a, 130, &fail("x"))
            .await
            .unwrap()
            .state,
        State::Verifying
    );
    assert_eq!(
        probe::record(&pool, a, 250, &ok()).await.unwrap().state,
        State::Live
    );
    assert_eq!(state(&pool, a).await, (State::Live, None, Some(250)));

    // fail, fail → rejected early, with the latest failure's message as the reason
    let b = app(&pool, "verifying", 0).await;
    probe::record(&pool, b, 10, &fail("first")).await.unwrap();
    let r = probe::record(
        &pool,
        b,
        130,
        &fail("Couldn't connect to x.example:23: the connection timed out."),
    )
    .await
    .unwrap();
    assert_eq!(r.state, State::Rejected);
    assert_eq!(
        state(&pool, b).await.1.as_deref(),
        Some("Couldn't connect to x.example:23: the connection timed out.")
    );
}

#[tokio::test]
async fn resubmission_counts_only_the_new_round() {
    let (_d, pool) = setup().await;
    let id = app(&pool, "verifying", 0).await;
    probe::record(&pool, id, 10, &fail("a")).await.unwrap();
    probe::record(&pool, id, 20, &fail("b")).await.unwrap();
    assert_eq!(state(&pool, id).await.0, State::Rejected);

    let mut conn = pool.acquire().await.unwrap();
    assert!(db::apps::reverify(&mut conn, id, 1000).await.unwrap());
    drop(conn);
    // Old failures (before verify_started_at) don't count against the new round.
    assert_eq!(
        probe::record(&pool, id, 1001, &ok()).await.unwrap().state,
        State::Verifying
    );
    assert_eq!(
        probe::record(&pool, id, 1121, &ok()).await.unwrap().state,
        State::Live
    );
}

#[tokio::test]
async fn dormant_round_trip() {
    let (_d, pool) = setup().await;
    let id = app(&pool, "live", 0).await;
    let day = 86400;
    probe::record(&pool, id, 0, &fail("x")).await.unwrap();
    probe::record(&pool, id, 60, &fail("x")).await.unwrap(); // down since t=60
    assert_eq!(
        probe::apply_dormant(&pool, 60 + 14 * day - 1)
            .await
            .unwrap(),
        0
    );
    assert_eq!(probe::apply_dormant(&pool, 60 + 14 * day).await.unwrap(), 1);
    assert_eq!(state(&pool, id).await.0, State::Dormant);
    // A failing check keeps it dormant; the first success brings it back.
    assert_eq!(
        probe::record(&pool, id, 60 + 15 * day, &fail("x"))
            .await
            .unwrap()
            .state,
        State::Dormant
    );
    assert_eq!(
        probe::record(&pool, id, 60 + 16 * day, &ok())
            .await
            .unwrap()
            .state,
        State::Live
    );
}

#[tokio::test]
async fn tls_note_is_recorded_on_success() {
    let (_d, pool) = setup().await;
    let id = app(&pool, "live", 0).await;
    let o = Outcome {
        tls_note: Some(TlsNote::Untrusted),
        ..ok()
    };
    probe::record(&pool, id, 10, &o).await.unwrap();
    let note: Option<String> =
        sqlx::query_scalar("SELECT tls_note FROM app_status WHERE app_id = ?")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(note.as_deref(), Some("untrusted"));
}

#[tokio::test]
async fn daily_aggregation_and_retention() {
    let (_d, pool) = setup().await;
    let id = app(&pool, "live", 0).await;
    let day = 86400;
    let today = 20_000 * day; // 2024-10-04
    // yesterday: 2 checks, 1 ok; today: 3 checks, 3 ok
    probe::record(&pool, id, today - 100, &ok()).await.unwrap();
    probe::record(&pool, id, today - 50, &fail("x"))
        .await
        .unwrap();
    for t in [today + 10, today + 20, today + 30] {
        probe::record(&pool, id, t, &ok()).await.unwrap();
    }
    for (t, p) in [(today - 900, 4), (today - 300, 10), (today + 15, 7)] {
        sample(&pool, id, t, p).await;
    }
    probe::aggregate_daily(&pool, today + 40, false)
        .await
        .unwrap();
    probe::aggregate_daily(&pool, today + 40, false)
        .await
        .unwrap(); // idempotent
    let uptime = || async {
        sqlx::query_as::<_, (String, i64, i64, Option<i64>)>("SELECT day, checks_total, checks_ok, avg_latency_ms FROM daily_uptime WHERE app_id = ? ORDER BY day")
            .bind(id)
            .fetch_all(&pool)
            .await
            .unwrap()
    };
    let players = || async {
        sqlx::query_as::<_, (String, i64, i64, i64, i64)>("SELECT day, samples, players_sum, players_min, players_max FROM players_daily WHERE app_id = ? ORDER BY day")
            .bind(id)
            .fetch_all(&pool)
            .await
            .unwrap()
    };
    let want_uptime = vec![
        ("2024-10-03".to_string(), 2, 1, Some(42)),
        ("2024-10-04".to_string(), 3, 3, Some(42)),
    ];
    let want_players = vec![
        ("2024-10-03".to_string(), 2, 14, 4, 10),
        ("2024-10-04".to_string(), 1, 7, 7, 7),
    ];
    assert_eq!(uptime().await, want_uptime);
    assert_eq!(players().await, want_players);

    // Retention: raw rows older than 7 days go; daily rows stay, at any age.
    let deleted = probe::retention(&pool, today + 8 * day).await.unwrap();
    assert!(deleted >= 8, "{deleted}");
    let raw: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM checks), (SELECT COUNT(*) FROM player_samples)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(raw, (0, 0), "raw checks and samples pruned after 7 days");
    probe::retention(&pool, today + 3650 * day).await.unwrap();
    assert_eq!(uptime().await, want_uptime, "daily uptime is kept forever");
    assert_eq!(
        players().await,
        want_players,
        "daily players are kept forever"
    );
    // Rebuilding after the raw rows are gone never touches (or shrinks) a finished day.
    let later = today + 8 * day;
    assert!(!probe::rebuild_day(&pool, today, later).await.unwrap());
    probe::aggregate_daily(&pool, later, true).await.unwrap();
    assert_eq!(uptime().await, want_uptime);
    assert_eq!(players().await, want_players);
}

async fn sample(pool: &sqlx::SqlitePool, id: i64, t: i64, players: i64) {
    sqlx::query("INSERT INTO player_samples (app_id, sampled_at, players) VALUES (?, ?, ?)")
        .bind(id)
        .bind(t)
        .bind(players)
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_rebuild_never_shrinks_a_stored_day() {
    // Even inside the window, a rebuild from fewer raw rows than were counted (e.g. rows
    // deleted by hand) leaves the stored day as it was.
    let (_d, pool) = setup().await;
    let id = app(&pool, "live", 0).await;
    let day = 86400;
    let today = 20_000 * day;
    for t in [today + 10, today + 20, today + 30] {
        probe::record(&pool, id, t, &ok()).await.unwrap();
        sample(&pool, id, t, 5).await;
    }
    probe::aggregate_daily(&pool, today + 40, false)
        .await
        .unwrap();
    sqlx::query("DELETE FROM checks WHERE checked_at = ?")
        .bind(today + 10)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM player_samples WHERE sampled_at = ?")
        .bind(today + 10)
        .execute(&pool)
        .await
        .unwrap();
    probe::aggregate_daily(&pool, today + 50, true)
        .await
        .unwrap();
    let (total, samples): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT checks_total FROM daily_uptime), (SELECT samples FROM players_daily)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((total, samples), (3, 3));
    // More rows than before do update it (today is still growing).
    probe::record(&pool, id, today + 60, &ok()).await.unwrap();
    probe::aggregate_daily(&pool, today + 70, false)
        .await
        .unwrap();
    let total: i64 = sqlx::query_scalar("SELECT checks_total FROM daily_uptime")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        total, 3,
        "two raw checks left + the new one: still not fewer"
    );
}

#[tokio::test]
async fn gaps_after_downtime_are_filled_within_the_raw_window() {
    // The server was down: days 2-4 before today have raw rows but no daily rows. The next
    // hourly run fills them; a day whose raw rows may be pruned is never rebuilt.
    let (_d, pool) = setup().await;
    let id = app(&pool, "live", 0).await;
    let day = 86400;
    let today = 20_000 * day;
    for back in [2, 3, 4, 6] {
        let t = today - back * day + 3600;
        probe::record(&pool, id, t, &ok()).await.unwrap();
        sample(&pool, id, t, 9).await;
    }
    let now = today + 12 * 3600;
    let n = probe::aggregate_daily(&pool, now, false).await.unwrap();
    let days: Vec<String> =
        sqlx::query_scalar("SELECT day FROM daily_uptime WHERE app_id = ? ORDER BY day")
            .bind(id)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        days,
        ["2024-09-28", "2024-09-30", "2024-10-01", "2024-10-02"],
        "every missing day with raw rows, back to 6 days ago"
    );
    let players: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM players_daily")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(players, 4);
    assert!(n >= 4);
    // 7 days back starts before now - 7 days: its raw rows may already be pruned.
    assert!(!probe::day_is_complete(today - 7 * day, now));
    assert!(probe::day_is_complete(today - 6 * day, now));
}

#[tokio::test]
async fn targets_exclude_rejected_and_hidden() {
    let (_d, pool) = setup().await;
    let v = app(&pool, "verifying", 0).await;
    let l = app(&pool, "live", 0).await;
    let d = app(&pool, "dormant", 0).await;
    app(&pool, "rejected", 0).await;
    app(&pool, "hidden", 0).await;
    let ids: Vec<i64> = probe::targets(&pool)
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(ids, [v, l, d]);
}
