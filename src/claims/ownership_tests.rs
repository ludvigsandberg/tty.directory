//! Ownership rules against a real (temporary) database and a mocked resolver: expired,
//! wrong-user and wrong-app tokens, transfer protection (§9.3, points 2 and 3), admin
//! block/allow, and ownership following the proof on endpoint changes (point 6).

use sqlx::SqlitePool;

use super::ownership::{self, Follow, TransferResult, Verified};
use super::tests::{Dns, checker, mssp_mud};
use super::*;
use crate::db::{self, apps, claims};

const NOW: i64 = 1_800_000_000;
const DAY: i64 = 86400;

struct Fx {
    pool: SqlitePool,
    dns: Dns,
    checker: Checker,
    app: i64,
    alice: i64,
    bob: i64,
}

async fn user(pool: &SqlitePool, gh: i64, login: &str) -> i64 {
    db::users::upsert_on_login(pool, gh, login, 1_300_000_000, false, NOW)
        .await
        .unwrap()
}

/// A live telnet app on `mud.test` (DNS method available) and two users.
async fn fixture() -> Fx {
    let pool = db::open_memory().await.unwrap();
    db::migrate(&pool).await.unwrap();
    let dns = Dns::with_hosts(&["mud.test", "new.test", "other.test"]);
    let checker = checker(&dns, None);
    let app = new_app(&pool, "mud", "mud.test").await;
    let alice = user(&pool, 101, "alice").await;
    let bob = user(&pool, 102, "bob").await;
    Fx {
        pool,
        dns,
        checker,
        app,
        alice,
        bob,
    }
}

async fn new_app(pool: &SqlitePool, slug: &str, host: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, multi_user, created_at, updated_at)
         VALUES (?, ?, 'mud', 'open', 'telnet', ?, 4000, 'live', 1, 0, 0) RETURNING id",
    )
    .bind(slug)
    .bind(slug)
    .bind(host)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn app(fx: &Fx) -> apps::App {
    apps::get(&fx.pool, fx.app).await.unwrap().unwrap()
}

/// Opens (or reuses) the user's claim and returns its token.
async fn claim(fx: &Fx, user: i64) -> String {
    let a = app(fx).await;
    ownership::claim_or_create(&fx.pool, &a, user, NOW)
        .await
        .unwrap()
        .token
}

fn publish(fx: &Fx, host: &str, tokens: &[&str]) {
    let recs: Vec<String> = tokens.iter().map(|t| token_line(t)).collect();
    fx.dns.set_txt(&format!("_tty-directory.{host}"), &recs);
}

async fn verify(fx: &Fx, user: i64, at: i64) -> Verified {
    let a = app(fx).await;
    ownership::verify(&fx.pool, &fx.checker, &a, user, at)
        .await
        .unwrap()
}

async fn audit(pool: &SqlitePool) -> Vec<(String, String)> {
    sqlx::query_as("SELECT action, detail FROM audit_log ORDER BY id")
        .fetch_all(pool)
        .await
        .unwrap()
}

fn actions(a: &[(String, String)]) -> Vec<&str> {
    a.iter().map(|(x, _)| x.as_str()).collect()
}

#[tokio::test]
async fn claim_succeeds_with_the_right_token_only() {
    let fx = fixture().await;
    let ta = claim(&fx, fx.alice).await;
    // Reused while open: the page shows the same token every time.
    assert_eq!(claim(&fx, fx.alice).await, ta);
    let tb = claim(&fx, fx.bob).await;
    assert_ne!(ta, tb);

    // Nothing published.
    assert!(matches!(
        verify(&fx, fx.alice, NOW).await,
        Verified::NotFound { .. }
    ));
    // Wrong user: Bob's token is published; Alice's claim doesn't match it.
    publish(&fx, "mud.test", &[&tb]);
    assert!(matches!(
        verify(&fx, fx.alice, NOW).await,
        Verified::NotFound { .. }
    ));
    // Near-miss.
    let mut near = ta.clone();
    near.pop();
    near.push(if ta.ends_with('A') { 'B' } else { 'A' });
    publish(&fx, "mud.test", &[&near]);
    assert!(matches!(
        verify(&fx, fx.alice, NOW).await,
        Verified::NotFound { .. }
    ));
    // Wrong app: Alice's token for another app doesn't verify this one.
    let other = new_app(&fx.pool, "other", "other.test").await;
    let other_app = apps::get(&fx.pool, other).await.unwrap().unwrap();
    let t_other = ownership::claim_or_create(&fx.pool, &other_app, fx.alice, NOW)
        .await
        .unwrap()
        .token;
    publish(&fx, "mud.test", &[&t_other]);
    assert!(matches!(
        verify(&fx, fx.alice, NOW).await,
        Verified::NotFound { .. }
    ));

    // The right one.
    publish(&fx, "mud.test", &[&ta]);
    match verify(&fx, fx.alice, NOW).await {
        Verified::Owner { method, .. } => assert_eq!(method, ClaimMethod::Dns),
        o => panic!("{o:?}"),
    }
    let a = app(&fx).await;
    assert_eq!(a.verified_owner(), Some(fx.alice));
    assert_eq!(a.owner_method.as_deref(), Some("dns"));
    assert_eq!(
        audit(&fx.pool).await,
        [(
            "claim_verified".to_string(),
            "slug=mud login=alice method=dns".to_string()
        )]
    );
}

#[tokio::test]
async fn expired_claims_dont_verify() {
    let fx = fixture().await;
    let t = claim(&fx, fx.alice).await;
    publish(&fx, "mud.test", &[&t]);
    let later = NOW + claims::CLAIM_TTL_SECS + 1;
    assert_eq!(verify(&fx, fx.alice, later).await, Verified::NoClaim);
    // A new claim gets a new token; the old published one doesn't count for it.
    let a = app(&fx).await;
    let fresh = ownership::claim_or_create(&fx.pool, &a, fx.alice, later)
        .await
        .unwrap();
    assert_ne!(fresh.token, t);
    assert!(matches!(
        verify(&fx, fx.alice, later).await,
        Verified::NotFound { .. }
    ));
}

#[tokio::test]
async fn owner_token_never_expires_while_owned() {
    // Point 2: verified owners' tokens stay valid for re-checks.
    let fx = fixture().await;
    let t = claim(&fx, fx.alice).await;
    publish(&fx, "mud.test", &[&t]);
    verify(&fx, fx.alice, NOW).await;
    let much_later = NOW + 400 * DAY;
    match verify(&fx, fx.alice, much_later).await {
        Verified::Owner { .. } => {}
        o => panic!("{o:?}"),
    }
    assert_eq!(
        actions(&audit(&fx.pool).await),
        ["claim_verified", "owner_reverified"]
    );
}

/// Alice owns the app with her DNS record published; returns her token.
async fn alice_owns(fx: &Fx) -> String {
    let t = claim(fx, fx.alice).await;
    publish(fx, "mud.test", &[&t]);
    assert!(matches!(
        verify(fx, fx.alice, NOW).await,
        Verified::Owner { .. }
    ));
    t
}

#[tokio::test]
async fn transfer_refused_while_the_owner_proof_is_published() {
    let fx = fixture().await;
    let ta = alice_owns(&fx).await;
    let tb = claim(&fx, fx.bob).await;
    publish(&fx, "mud.test", &[&ta, &tb]);
    assert!(matches!(
        verify(&fx, fx.bob, NOW).await,
        Verified::ActiveOwner { .. }
    ));
    assert_eq!(app(&fx).await.verified_owner(), Some(fx.alice));
    assert_eq!(
        actions(&audit(&fx.pool).await),
        ["claim_verified", "claim_rejected_active_owner"]
    );
}

#[tokio::test]
async fn transfer_waits_72_hours_then_completes() {
    let fx = fixture().await;
    let _ta = alice_owns(&fx).await;
    let tb = claim(&fx, fx.bob).await;
    publish(&fx, "mud.test", &[&tb]); // Alice's record is gone
    let until = match verify(&fx, fx.bob, NOW).await {
        Verified::Pending { until, .. } => until,
        o => panic!("{o:?}"),
    };
    assert_eq!(until, NOW + 72 * 3600);
    assert_eq!(app(&fx).await.verified_owner(), Some(fx.alice), "not yet");
    // Pressing Verify again keeps the original deadline.
    match verify(&fx, fx.bob, NOW + 3600).await {
        Verified::Pending { until: u, .. } => assert_eq!(u, until),
        o => panic!("{o:?}"),
    }
    // Shown on both /me pages and in /admin.
    assert_eq!(
        claims::transfers_of_owner(&fx.pool, fx.alice)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        claims::transfers_to(&fx.pool, fx.bob).await.unwrap().len(),
        1
    );
    assert_eq!(claims::all_transfers(&fx.pool).await.unwrap().len(), 1);

    // Not due before the 72 hours are over.
    assert_eq!(
        ownership::settle_due(&fx.pool, &fx.checker, until - 1)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        ownership::settle_due(&fx.pool, &fx.checker, until)
            .await
            .unwrap(),
        1
    );
    let a = app(&fx).await;
    assert_eq!(a.verified_owner(), Some(fx.bob));
    assert!(claims::all_transfers(&fx.pool).await.unwrap().is_empty());
    assert_eq!(
        actions(&audit(&fx.pool).await),
        ["claim_verified", "transfer_pending", "transfer_completed"]
    );
    let detail = &audit(&fx.pool).await[2].1;
    assert_eq!(detail, "slug=mud from=alice to=bob method=dns");
}

#[tokio::test]
async fn transfer_cancelled_when_the_owner_publishes_again() {
    // Point 3: the owner's proof back at the 72-hour mark cancels the transfer.
    let fx = fixture().await;
    let ta = alice_owns(&fx).await;
    let tb = claim(&fx, fx.bob).await;
    publish(&fx, "mud.test", &[&tb]);
    let until = match verify(&fx, fx.bob, NOW).await {
        Verified::Pending { until, .. } => until,
        o => panic!("{o:?}"),
    };
    publish(&fx, "mud.test", &[&ta, &tb]);
    let due = claims::due_transfers(&fx.pool, until).await.unwrap();
    assert_eq!(
        ownership::settle(&fx.pool, &fx.checker, &due[0], until)
            .await
            .unwrap(),
        TransferResult::OwnerProofBack
    );
    assert_eq!(app(&fx).await.verified_owner(), Some(fx.alice));
    let log = audit(&fx.pool).await;
    assert_eq!(log.last().unwrap().0, "transfer_cancelled");
    assert!(
        log.last()
            .unwrap()
            .1
            .ends_with("reason=owner_proof_published")
    );
}

#[tokio::test]
async fn transfer_cancelled_when_the_claimant_proof_is_gone() {
    let fx = fixture().await;
    let _ta = alice_owns(&fx).await;
    let tb = claim(&fx, fx.bob).await;
    publish(&fx, "mud.test", &[&tb]);
    let until = match verify(&fx, fx.bob, NOW).await {
        Verified::Pending { until, .. } => until,
        o => panic!("{o:?}"),
    };
    publish(&fx, "mud.test", &[]); // Bob took his down
    let due = claims::due_transfers(&fx.pool, until).await.unwrap();
    assert_eq!(
        ownership::settle(&fx.pool, &fx.checker, &due[0], until)
            .await
            .unwrap(),
        TransferResult::ClaimantProofGone
    );
    assert_eq!(app(&fx).await.verified_owner(), Some(fx.alice));
    assert!(
        audit(&fx.pool)
            .await
            .last()
            .unwrap()
            .1
            .ends_with("reason=claimant_proof_gone")
    );
}

#[tokio::test]
async fn owner_reverifying_cancels_a_pending_transfer() {
    let fx = fixture().await;
    let ta = alice_owns(&fx).await;
    let tb = claim(&fx, fx.bob).await;
    publish(&fx, "mud.test", &[&tb]);
    assert!(matches!(
        verify(&fx, fx.bob, NOW).await,
        Verified::Pending { .. }
    ));
    publish(&fx, "mud.test", &[&ta, &tb]);
    assert!(matches!(
        verify(&fx, fx.alice, NOW + DAY).await,
        Verified::Owner { .. }
    ));
    assert!(claims::all_transfers(&fx.pool).await.unwrap().is_empty());
    let log = audit(&fx.pool).await;
    assert_eq!(
        actions(&log),
        [
            "claim_verified",
            "transfer_pending",
            "transfer_cancelled",
            "owner_reverified"
        ]
    );
    assert!(log[2].1.ends_with("reason=owner_reverified"));
}

#[tokio::test]
async fn admin_can_block_or_allow_a_pending_transfer() {
    let fx = fixture().await;
    let admin = user(&fx.pool, 999, "boss").await;
    let _ta = alice_owns(&fx).await;
    let tb = claim(&fx, fx.bob).await;
    publish(&fx, "mud.test", &[&tb]);
    assert!(matches!(
        verify(&fx, fx.bob, NOW).await,
        Verified::Pending { .. }
    ));
    let id = claims::all_transfers(&fx.pool).await.unwrap()[0].claim_id;
    assert!(
        ownership::block_transfer(&fx.pool, admin, id, NOW)
            .await
            .unwrap()
    );
    assert!(claims::all_transfers(&fx.pool).await.unwrap().is_empty());
    assert_eq!(app(&fx).await.verified_owner(), Some(fx.alice));
    // A blocked claim is spent: Bob needs a new one.
    assert!(
        !ownership::block_transfer(&fx.pool, admin, id, NOW)
            .await
            .unwrap()
    );

    let tb2 = claim(&fx, fx.bob).await;
    assert_ne!(tb2, tb);
    publish(&fx, "mud.test", &[&tb2]);
    assert!(matches!(
        verify(&fx, fx.bob, NOW).await,
        Verified::Pending { .. }
    ));
    let id = claims::all_transfers(&fx.pool).await.unwrap()[0].claim_id;
    assert!(
        ownership::allow_transfer(&fx.pool, admin, id, NOW)
            .await
            .unwrap()
    );
    assert_eq!(app(&fx).await.verified_owner(), Some(fx.bob));
    let log = audit(&fx.pool).await;
    assert_eq!(
        actions(&log),
        [
            "claim_verified",
            "transfer_pending",
            "transfer_blocked",
            "transfer_pending",
            "transfer_allowed"
        ]
    );
}

#[tokio::test]
async fn release_and_reclaim() {
    let fx = fixture().await;
    let _ = alice_owns(&fx).await;
    let a = app(&fx).await;
    assert!(
        ownership::release(&fx.pool, fx.alice, &a, NOW)
            .await
            .unwrap()
    );
    let a = app(&fx).await;
    assert_eq!(a.verified_owner(), None);
    assert_eq!(a.owner_method, None);
    // Bob can now claim it at once (no owner to protect).
    let tb = claim(&fx, fx.bob).await;
    publish(&fx, "mud.test", &[&tb]);
    assert!(matches!(
        verify(&fx, fx.bob, NOW).await,
        Verified::Owner { .. }
    ));
    assert_eq!(
        actions(&audit(&fx.pool).await),
        ["claim_verified", "release", "claim_verified"]
    );
}

/// The edit as the owner, through `submit::edit`, changing the host to `new_host`.
async fn edit_host(fx: &Fx, editor: i64, new_host: &str) -> crate::submit::Outcome {
    let a = app(fx).await;
    let user = crate::db::users::SessionUser {
        user_id: editor,
        github_id: 101,
        login: "alice".into(),
        is_admin: false,
        is_banned: false,
        github_created_at: 1_300_000_000,
        csrf: String::new(),
        id_hash: String::new(),
    };
    let tags = apps::tags(&fx.pool, a.id).await.unwrap();
    let mut input = crate::web::pages::account::input_from(&a, tags);
    input.host = new_host.into();
    crate::submit::edit(
        &fx.pool,
        &fx.checker.guard,
        Some(&fx.checker),
        &user,
        &crate::config::Limits::default(),
        &a,
        &input,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn endpoint_change_keeps_ownership_when_the_proof_is_there() {
    // Point 6, first path.
    let fx = fixture().await;
    let ta = alice_owns(&fx).await;
    publish(&fx, "new.test", &[&ta]);
    match edit_host(&fx, fx.alice, "new.test").await {
        crate::submit::Outcome::Saved {
            verifying,
            ownership_lost,
            ..
        } => {
            assert!(verifying);
            assert!(!ownership_lost);
        }
        o => panic!("{o:?}"),
    }
    let a = app(&fx).await;
    assert_eq!(a.host, "new.test");
    assert_eq!(a.verified_owner(), Some(fx.alice));
    let log = audit(&fx.pool).await;
    assert_eq!(log.last().unwrap().0, "owner_endpoint_verified");
}

#[tokio::test]
async fn endpoint_change_releases_ownership_without_the_proof() {
    // Point 6, second path: the old address's proof doesn't carry over.
    let fx = fixture().await;
    let _ta = alice_owns(&fx).await;
    match edit_host(&fx, fx.alice, "new.test").await {
        crate::submit::Outcome::Saved { ownership_lost, .. } => assert!(ownership_lost),
        o => panic!("{o:?}"),
    }
    let a = app(&fx).await;
    assert_eq!(a.host, "new.test");
    assert_eq!(a.verified_owner(), None);
    assert_eq!(a.owner_method, None);
    let log = audit(&fx.pool).await;
    assert_eq!(log.last().unwrap().0, "release_endpoint_change");
    assert_eq!(
        log.last().unwrap().1,
        "slug=mud login=alice endpoint=telnet new.test:4000"
    );
    // Not the owner any more, and not the submitter either: no more edits.
    let user = crate::db::users::SessionUser {
        user_id: fx.alice,
        github_id: 101,
        login: "alice".into(),
        is_admin: false,
        is_banned: false,
        github_created_at: 0,
        csrf: String::new(),
        id_hash: String::new(),
    };
    assert!(!crate::submit::may_edit(&user, &a));
}

#[tokio::test]
async fn endpoint_change_without_owner_is_unaffected() {
    let fx = fixture().await;
    let a = app(&fx).await;
    let f = ownership::follow_endpoint(
        &fx.pool,
        &fx.checker,
        &a,
        Endpoint {
            protocol: Protocol::Telnet,
            host: "new.test",
            port: 4000,
        },
    )
    .await
    .unwrap();
    assert_eq!(f, Follow::NoOwner);
}

#[tokio::test]
async fn mssp_claim_end_to_end() {
    // A telnet app on an IP address: MSSP is the only method.
    let fx = fixture().await;
    let tok = new_token();
    let port = mssp_mud(vec![(MSSP_VAR, tok.clone())]).await;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO apps (slug, name, kind, access, protocol, host, port, state, multi_user, created_at, updated_at)
         VALUES ('ipmud', 'IP MUD', 'mud', 'open', 'telnet', '127.0.0.1', ?, 'live', 1, 0, 0) RETURNING id",
    )
    .bind(i64::from(port))
    .fetch_one(&fx.pool)
    .await
    .unwrap();
    claims::create(&fx.pool, id, fx.alice, &tok, NOW)
        .await
        .unwrap();
    let a = apps::get(&fx.pool, id).await.unwrap().unwrap();
    match ownership::verify(&fx.pool, &fx.checker, &a, fx.alice, NOW)
        .await
        .unwrap()
    {
        Verified::Owner { method, .. } => assert_eq!(method, ClaimMethod::Mssp),
        o => panic!("{o:?}"),
    }
}
