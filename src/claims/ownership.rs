//! Ownership rules (SPEC §9.1, §9.3, and the M8 decisions):
//!
//! * **Verify:** the first matching method wins. No verified owner (or the user is the
//!   owner): the user becomes (or stays) owner at once; pending transfers by others are
//!   cancelled ("unless the current owner re-verifies").
//! * **Transfer protection:** a different verified owner exists. Their token is re-checked
//!   with their recorded method; if it's still published the claim is refused, otherwise a
//!   72-hour transfer starts.
//! * **Completing a transfer** (point 3): when the 72 hours are over, both sides are checked
//!   again. The owner's proof published again, or the claimant's proof gone, cancels it.
//! * **Endpoint changes** (point 6): ownership follows the proof. The owner's token is
//!   checked on the new endpoint with every applicable method; found keeps ownership, not
//!   found releases it.
//!
//! Every change writes `audit_log` in the same transaction.

use sqlx::SqlitePool;

use super::{Checker, Endpoint, Report};
use crate::db::apps::{self, App};
use crate::db::audit;
use crate::db::claims::{self, Claim, TRANSFER_DELAY_SECS};
use crate::domain::ClaimMethod;

fn endpoint(app: &App) -> Endpoint<'_> {
    Endpoint {
        protocol: app.protocol,
        host: &app.host,
        port: u16::try_from(app.port).unwrap_or(0),
    }
}

fn all_methods() -> &'static [ClaimMethod] {
    ClaimMethod::ALL
}

/// What pressing Verify did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verified {
    /// The user is now the verified owner (or re-confirmed it).
    Owner { method: ClaimMethod, report: Report },
    /// A transfer to the user is pending until this time.
    Pending {
        method: ClaimMethod,
        until: i64,
        report: Report,
    },
    /// The current owner's proof is still published: refused (§9.3).
    ActiveOwner { report: Report },
    /// No method found the token.
    NotFound { report: Report },
    /// The user has no unexpired claim on this app.
    NoClaim,
}

/// The claim Verify should check for this user: their owner claim if they own the app,
/// else their pending transfer, else their open claim.
pub async fn claim_for(
    pool: &SqlitePool,
    app: &App,
    user_id: i64,
    now: i64,
) -> sqlx::Result<Option<Claim>> {
    if app.verified_owner() == Some(user_id) {
        let mut conn = pool.acquire().await?;
        if let Some(c) = claims::owner_claim(&mut conn, app.id, user_id).await? {
            return Ok(Some(c));
        }
    }
    if let Some(c) = claims::pending_claim(pool, app.id, user_id).await? {
        return Ok(Some(c));
    }
    claims::open_claim(pool, app.id, user_id, now).await
}

/// The user's claim on the app, created if needed (the claim page, §9.1).
pub async fn claim_or_create(
    pool: &SqlitePool,
    app: &App,
    user_id: i64,
    now: i64,
) -> sqlx::Result<Claim> {
    if let Some(c) = claim_for(pool, app, user_id, now).await? {
        return Ok(c);
    }
    // A collision of 192 random bits won't happen; the UNIQUE index would refuse it anyway.
    claims::create(pool, app.id, user_id, &super::new_token(), now).await
}

/// Cancels every pending transfer on the app except `except`, auditing each.
async fn cancel_others(
    conn: &mut sqlx::SqliteConnection,
    app: &App,
    except: Option<i64>,
    actor: Option<i64>,
    reason: &str,
    now: i64,
) -> sqlx::Result<()> {
    for p in claims::pending_on_app(conn, app.id, except).await? {
        let who = claims::login_of(conn, p.user_id).await?;
        claims::cancel_pending(conn, p.id).await?;
        audit::record(
            conn,
            now,
            actor,
            "transfer_cancelled",
            Some(app.id),
            &format!("slug={} claimant={who} reason={reason}", app.slug),
        )
        .await?;
    }
    Ok(())
}

/// Whether the current owner's proof is still published, checked with their recorded
/// method (§9.3). An owner without a claim row or method counts as "not published".
async fn owner_still_proves(
    pool: &SqlitePool,
    checker: &Checker,
    app: &App,
    owner_id: i64,
) -> sqlx::Result<bool> {
    let mut conn = pool.acquire().await?;
    let oc = claims::owner_claim(&mut conn, app.id, owner_id).await?;
    drop(conn);
    let method = app.owner_method.as_deref().and_then(|m| m.parse().ok());
    Ok(match (oc, method) {
        (Some(oc), Some(m)) => checker
            .check(endpoint(app), &oc.token, &[m])
            .await
            .matched()
            .is_some(),
        _ => false,
    })
}

/// `POST /a/<slug>/claim` (§9.1 step 3).
pub async fn verify(
    pool: &SqlitePool,
    checker: &Checker,
    app: &App,
    user_id: i64,
    now: i64,
) -> sqlx::Result<Verified> {
    let Some(claim) = claim_for(pool, app, user_id, now).await? else {
        return Ok(Verified::NoClaim);
    };
    let report = checker
        .check(endpoint(app), &claim.token, all_methods())
        .await;
    let Some(method) = report.matched() else {
        return Ok(Verified::NotFound { report });
    };
    let login = {
        let mut c = pool.acquire().await?;
        claims::login_of(&mut c, user_id).await?
    };
    match app.verified_owner() {
        Some(owner) if owner != user_id => {
            if owner_still_proves(pool, checker, app, owner).await? {
                let mut tx = crate::db::begin_write(pool).await?;
                audit::record(
                    &mut tx,
                    now,
                    Some(user_id),
                    "claim_rejected_active_owner",
                    Some(app.id),
                    &format!("slug={} claimant={login} method={method}", app.slug),
                )
                .await?;
                tx.commit().await?;
                return Ok(Verified::ActiveOwner { report });
            }
            // Already pending: keep the original deadline (pressing Verify again mustn't
            // restart or shorten the 72 hours).
            let until = claim
                .pending_transfer_until
                .unwrap_or(now + TRANSFER_DELAY_SECS);
            let mut tx = crate::db::begin_write(pool).await?;
            claims::set_pending(&mut tx, claim.id, method.as_str(), until, now).await?;
            if claim.pending_transfer_until.is_none() {
                let owner_login = claims::login_of(&mut tx, owner).await?;
                audit::record(
                    &mut tx,
                    now,
                    Some(user_id),
                    "transfer_pending",
                    Some(app.id),
                    &format!(
                        "slug={} from={owner_login} to={login} method={method} until={until}",
                        app.slug
                    ),
                )
                .await?;
            }
            tx.commit().await?;
            Ok(Verified::Pending {
                method,
                until,
                report,
            })
        }
        current => {
            let reconfirm = current == Some(user_id);
            let mut tx = crate::db::begin_write(pool).await?;
            let reason = if reconfirm {
                "owner_reverified"
            } else {
                "claimed_by_other"
            };
            cancel_others(&mut tx, app, Some(claim.id), Some(user_id), reason, now).await?;
            claims::set_owner(&mut tx, &claim, method.as_str(), now).await?;
            let action = if reconfirm {
                "owner_reverified"
            } else {
                "claim_verified"
            };
            audit::record(
                &mut tx,
                now,
                Some(user_id),
                action,
                Some(app.id),
                &format!("slug={} login={login} method={method}", app.slug),
            )
            .await?;
            tx.commit().await?;
            Ok(Verified::Owner { method, report })
        }
    }
}

/// What happened to one due transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferResult {
    Completed,
    /// The current owner's proof is published again.
    OwnerProofBack,
    /// The claimant's proof is gone.
    ClaimantProofGone,
    /// The app or claim changed underneath (deleted, already resolved).
    Skipped,
}

/// Completes or cancels one due transfer (point 3: both sides are checked again).
pub async fn settle(
    pool: &SqlitePool,
    checker: &Checker,
    claim: &Claim,
    now: i64,
) -> sqlx::Result<TransferResult> {
    let Some(app) = apps::get(pool, claim.app_id).await? else {
        return Ok(TransferResult::Skipped);
    };
    let Some(method) = claim
        .method
        .as_deref()
        .and_then(|m| m.parse::<ClaimMethod>().ok())
    else {
        return Ok(TransferResult::Skipped);
    };
    let claimant = {
        let mut c = pool.acquire().await?;
        claims::login_of(&mut c, claim.user_id).await?
    };
    if let Some(owner) = app.verified_owner()
        && owner != claim.user_id
        && owner_still_proves(pool, checker, &app, owner).await?
    {
        let mut tx = crate::db::begin_write(pool).await?;
        claims::cancel_pending(&mut tx, claim.id).await?;
        audit::record(
            &mut tx,
            now,
            None,
            "transfer_cancelled",
            Some(app.id),
            &format!(
                "slug={} claimant={claimant} reason=owner_proof_published",
                app.slug
            ),
        )
        .await?;
        tx.commit().await?;
        return Ok(TransferResult::OwnerProofBack);
    }
    let still = checker
        .check(endpoint(&app), &claim.token, &[method])
        .await
        .matched()
        .is_some();
    if !still {
        let mut tx = crate::db::begin_write(pool).await?;
        claims::cancel_pending(&mut tx, claim.id).await?;
        audit::record(
            &mut tx,
            now,
            None,
            "transfer_cancelled",
            Some(app.id),
            &format!(
                "slug={} claimant={claimant} reason=claimant_proof_gone",
                app.slug
            ),
        )
        .await?;
        tx.commit().await?;
        return Ok(TransferResult::ClaimantProofGone);
    }
    transfer_now(pool, &app, claim, method, None, "transfer_completed", now).await?;
    Ok(TransferResult::Completed)
}

/// Moves ownership to the claim's user, cancelling other pending transfers.
async fn transfer_now(
    pool: &SqlitePool,
    app: &App,
    claim: &Claim,
    method: ClaimMethod,
    actor: Option<i64>,
    action: &str,
    now: i64,
) -> sqlx::Result<()> {
    let mut tx = crate::db::begin_write(pool).await?;
    let from = match app.verified_owner() {
        Some(o) => claims::login_of(&mut tx, o).await?,
        None => "-".into(),
    };
    let to = claims::login_of(&mut tx, claim.user_id).await?;
    cancel_others(
        &mut tx,
        app,
        Some(claim.id),
        actor,
        "transferred_to_other",
        now,
    )
    .await?;
    claims::set_owner(&mut tx, claim, method.as_str(), now).await?;
    audit::record(
        &mut tx,
        now,
        actor,
        action,
        Some(app.id),
        &format!("slug={} from={from} to={to} method={method}", app.slug),
    )
    .await?;
    tx.commit().await
}

/// Settles every transfer whose 72 hours are over. Returns how many were looked at.
pub async fn settle_due(pool: &SqlitePool, checker: &Checker, now: i64) -> sqlx::Result<usize> {
    let due = claims::due_transfers(pool, now).await?;
    for c in &due {
        let r = settle(pool, checker, c, now).await?;
        tracing::info!(claim = c.id, app = c.app_id, result = ?r, "ownership transfer settled");
    }
    Ok(due.len())
}

/// Admin: block a pending transfer (§16).
pub async fn block_transfer(
    pool: &SqlitePool,
    admin: i64,
    claim_id: i64,
    now: i64,
) -> sqlx::Result<bool> {
    let Some(claim) = claims::get(pool, claim_id).await? else {
        return Ok(false);
    };
    let (Some(_), Some(app)) = (
        claim.pending_transfer_until,
        apps::get(pool, claim.app_id).await?,
    ) else {
        return Ok(false);
    };
    let mut tx = crate::db::begin_write(pool).await?;
    let who = claims::login_of(&mut tx, claim.user_id).await?;
    claims::cancel_pending(&mut tx, claim.id).await?;
    audit::record(
        &mut tx,
        now,
        Some(admin),
        "transfer_blocked",
        Some(app.id),
        &format!("slug={} claimant={who}", app.slug),
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// Admin: allow a pending transfer now (§16), without waiting or re-checking.
pub async fn allow_transfer(
    pool: &SqlitePool,
    admin: i64,
    claim_id: i64,
    now: i64,
) -> sqlx::Result<bool> {
    let Some(claim) = claims::get(pool, claim_id).await? else {
        return Ok(false);
    };
    let (Some(_), Some(app), Some(method)) = (
        claim.pending_transfer_until,
        apps::get(pool, claim.app_id).await?,
        claim
            .method
            .as_deref()
            .and_then(|m| m.parse::<ClaimMethod>().ok()),
    ) else {
        return Ok(false);
    };
    transfer_now(
        pool,
        &app,
        &claim,
        method,
        Some(admin),
        "transfer_allowed",
        now,
    )
    .await?;
    Ok(true)
}

/// Point 6: the result of re-checking the owner's proof on a new endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Follow {
    /// No verified owner: nothing to do.
    NoOwner,
    /// Found on the new endpoint with this method: ownership stays.
    Kept(ClaimMethod),
    /// Not found: ownership is released when the edit is saved.
    Lost,
}

/// Checks the owner's token on the new endpoint with every applicable method. Run before
/// saving the edit; apply the result with [`apply_follow`] in the edit's transaction.
pub async fn follow_endpoint(
    pool: &SqlitePool,
    checker: &Checker,
    app: &App,
    new: Endpoint<'_>,
) -> sqlx::Result<Follow> {
    let Some(owner) = app.verified_owner() else {
        return Ok(Follow::NoOwner);
    };
    let mut conn = pool.acquire().await?;
    let oc = claims::owner_claim(&mut conn, app.id, owner).await?;
    drop(conn);
    let Some(oc) = oc else {
        return Ok(Follow::Lost);
    };
    Ok(
        match checker.check(new, &oc.token, all_methods()).await.matched() {
            Some(m) => Follow::Kept(m),
            None => Follow::Lost,
        },
    )
}

/// Applies [`Follow`] inside the edit's transaction. `actor`: who edited.
pub async fn apply_follow(
    conn: &mut sqlx::SqliteConnection,
    app: &App,
    follow: &Follow,
    actor: i64,
    new_endpoint: &str,
    now: i64,
) -> sqlx::Result<()> {
    let Some(owner) = app.verified_owner() else {
        return Ok(());
    };
    let login = claims::login_of(conn, owner).await?;
    // Pending transfers were proven on the old address; they don't carry over.
    cancel_others(conn, app, None, Some(actor), "endpoint_change", now).await?;
    match follow {
        Follow::NoOwner => {}
        Follow::Kept(m) => {
            if let Some(oc) = claims::owner_claim(conn, app.id, owner).await? {
                claims::set_owner(conn, &oc, m.as_str(), now).await?;
            }
            audit::record(
                conn,
                now,
                Some(actor),
                "owner_endpoint_verified",
                Some(app.id),
                &format!(
                    "slug={} login={login} method={m} endpoint={new_endpoint}",
                    app.slug
                ),
            )
            .await?;
        }
        Follow::Lost => {
            claims::release(conn, app.id, now).await?;
            audit::record(
                conn,
                now,
                Some(actor),
                "release_endpoint_change",
                Some(app.id),
                &format!("slug={} login={login} endpoint={new_endpoint}", app.slug),
            )
            .await?;
        }
    }
    Ok(())
}

/// The owner (or admin) gives up ownership (§9.3).
pub async fn release(pool: &SqlitePool, actor: i64, app: &App, now: i64) -> sqlx::Result<bool> {
    let Some(owner) = app.verified_owner() else {
        return Ok(false);
    };
    let mut tx = crate::db::begin_write(pool).await?;
    let login = claims::login_of(&mut tx, owner).await?;
    claims::release(&mut tx, app.id, now).await?;
    audit::record(
        &mut tx,
        now,
        Some(actor),
        "release",
        Some(app.id),
        &format!("slug={} login={login}", app.slug),
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}
