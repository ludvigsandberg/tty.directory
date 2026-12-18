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
    probe::aggregate_daily(&pool, today + 40).await.unwrap();
    probe::aggregate_daily(&pool, today + 40).await.unwrap(); // idempotent
    let rows: Vec<(String, i64, i64, Option<i64>)> =
        sqlx::query_as("SELECT day, checks_total, checks_ok, avg_latency_ms FROM daily_uptime WHERE app_id = ? ORDER BY day")
            .bind(id)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        rows,
        [
            ("2024-10-03".into(), 2, 1, Some(42)),
            ("2024-10-04".into(), 3, 3, Some(42))
        ]
    );

    // Retention (D44): checks are kept 90 days; daily figures, player samples and status
    // transitions forever; the audit log a year.
    let count = |sql: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(sql)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    sqlx::query("INSERT INTO player_samples (app_id, sampled_at, players) VALUES (?, ?, 7)")
        .bind(id)
        .bind(today - 100)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO audit_log (at, action, detail) VALUES (?, 'hide', 'slug=x')")
        .bind(today)
        .execute(&pool)
        .await
        .unwrap();
    let transitions = count("SELECT COUNT(*) FROM status_transitions").await;
    assert!(transitions >= 2, "{transitions}");
    assert_eq!(probe::retention(&pool, today + 89 * day).await.unwrap(), 0);
    assert_eq!(
        count("SELECT COUNT(*) FROM checks").await,
        5,
        "89 days: all kept"
    );
    let deleted = probe::retention(&pool, today + 91 * day).await.unwrap();
    assert_eq!(deleted, 5, "after 90 days the checks go, nothing else");
    assert_eq!(count("SELECT COUNT(*) FROM checks").await, 0);
    // Ten years on: everything but the checks and the audit log is still there.
    probe::retention(&pool, today + 3650 * day).await.unwrap();
    assert_eq!(count("SELECT COUNT(*) FROM daily_uptime").await, 2);
    assert_eq!(count("SELECT COUNT(*) FROM player_samples").await, 1);
    assert_eq!(
        count("SELECT COUNT(*) FROM status_transitions").await,
        transitions
    );
    assert_eq!(count("SELECT COUNT(*) FROM audit_log").await, 0, "a year");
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
