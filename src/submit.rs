//! Submissions and edits (SPEC §8): validate → limits → dedupe → guard → create/update.
//! The verification itself is the scheduler's (§5): this only puts the app in `verifying`.

use sqlx::SqlitePool;

use crate::claims::ownership::{self, Follow};
use crate::claims::{Checker, Endpoint};
use crate::config::Limits;
use crate::db::apps::{self, App};
use crate::db::users::{self, SessionUser};
use crate::domain::validate::{AppInput, FieldError, ValidApp, validate};
use crate::domain::{State, now};
use crate::net_guard::{Guard, Resolve};

/// The result of a submission or edit, in terms the form can show.
#[derive(Debug)]
pub enum Outcome {
    /// Created (or, for an edit, saved). `verifying`: a verification round started.
    /// `ownership_lost`: the endpoint changed and the owner's verification wasn't found on
    /// the new address, so ownership was released (M8 point 6).
    Saved {
        id: i64,
        slug: String,
        verifying: bool,
        ownership_lost: bool,
    },
    /// Field problems, shown next to the fields.
    Invalid(Vec<FieldError>),
    /// A non-rejected app already has this endpoint (§8 step 2).
    AlreadyListed { slug: String, state: State },
    /// `net_guard` refused the address or couldn't resolve it (§8 step 3).
    Blocked(String),
    /// A per-user limit (§8). The text says when to try again.
    Limit(String),
    /// Banned, or the GitHub account is too new (§8). The text says which.
    NotAllowed(String),
}

/// Who may submit and like (§8, §10, §14.2): not banned, and a GitHub account at least
/// `min_age_days` old. `Err` is the plain reason.
pub fn may_act(user: &SessionUser, min_age_days: u64, now: i64) -> Result<(), String> {
    if user.is_banned {
        return Err("Your account can't submit, like or edit listings. Contact the admin if you think this is a mistake.".into());
    }
    let age_days = (now - user.github_created_at).div_euclid(86400);
    if age_days < min_age_days as i64 {
        let left = min_age_days as i64 - age_days;
        return Err(format!(
            "Your GitHub account is {age_days} days old; accounts need to be at least {min_age_days} days old to submit or like. That's {left} more {}.",
            if left == 1 { "day" } else { "days" }
        ));
    }
    Ok(())
}

/// "1 app", "3 apps".
fn apps_text(n: i64) -> String {
    if n == 1 {
        "1 app".into()
    } else {
        format!("{n} apps")
    }
}

fn hours(secs: i64) -> String {
    let h = (secs.max(1) + 3599) / 3600;
    if h == 1 {
        "1 hour".into()
    } else {
        format!("{h} hours")
    }
}

async fn check_limits(
    pool: &SqlitePool,
    user: &SessionUser,
    limits: &Limits,
    t: i64,
) -> anyhow::Result<Option<String>> {
    let (n, oldest) = users::submissions_since(pool, user.user_id, t - 86400).await?;
    if n >= i64::from(limits.submissions_per_day) {
        let wait = oldest.map(|o| o + 86400 - t).unwrap_or(3600);
        return Ok(Some(format!(
            "You've submitted {} in the last 24 hours, the most allowed. You can submit again in {}.",
            apps_text(n),
            hours(wait)
        )));
    }
    let v = users::verifying_count(pool, user.user_id).await?;
    if v >= i64::from(limits.verifying) {
        return Ok(Some(format!(
            "You have {} being verified right now, the most allowed. Submit again when one has finished (it takes about 5 minutes).",
            apps_text(v)
        )));
    }
    Ok(None)
}

/// A non-rejected app on this endpoint other than `except`.
async fn existing(
    pool: &SqlitePool,
    app: &ValidApp,
    except: Option<i64>,
) -> anyhow::Result<Option<(String, State)>> {
    let host = app.host.as_string();
    let found = apps::find_by_endpoint(pool, app.protocol, &host, app.port).await?;
    Ok(found
        .into_iter()
        .find(|m| m.state != State::Rejected && Some(m.id) != except)
        .map(|m| (m.slug, m.state)))
}

async fn guard_check<R: Resolve>(guard: &Guard<R>, app: &ValidApp) -> Option<String> {
    match guard.validate(&app.host.as_string(), app.port).await {
        Ok(_) => None,
        Err(e) => Some(e.to_string()),
    }
}

/// `POST /submit` (§8).
pub async fn submit<R: Resolve>(
    pool: &SqlitePool,
    guard: &Guard<R>,
    user: &SessionUser,
    limits: &Limits,
    min_age_days: u64,
    input: &AppInput,
) -> anyhow::Result<Outcome> {
    let t = now();
    if let Err(why) = may_act(user, min_age_days, t) {
        return Ok(Outcome::NotAllowed(why));
    }
    let app = match validate(input) {
        Ok(a) => a,
        Err(errs) => return Ok(Outcome::Invalid(errs)),
    };
    if let Some(msg) = check_limits(pool, user, limits, t).await? {
        return Ok(Outcome::Limit(msg));
    }
    if let Some((slug, state)) = existing(pool, &app, None).await? {
        return Ok(Outcome::AlreadyListed { slug, state });
    }
    if let Some(msg) = guard_check(guard, &app).await {
        return Ok(Outcome::Blocked(msg));
    }
    let mut tx = crate::db::begin_write(pool).await?;
    match apps::insert_verifying(&mut tx, &app, false, Some(user.user_id), t).await {
        Ok((id, slug)) => {
            tx.commit().await?;
            Ok(Outcome::Saved {
                id,
                slug,
                verifying: true,
                ownership_lost: false,
            })
        }
        // Lost a race with another submission of the same endpoint.
        Err(e) if apps::is_unique_violation(&e) => {
            drop(tx);
            match existing(pool, &app, None).await? {
                Some((slug, state)) => Ok(Outcome::AlreadyListed { slug, state }),
                None => Err(e.into()),
            }
        }
        Err(e) => Err(e.into()),
    }
}

/// Who may edit (§8, §9.3): the verified owner; the submitter until the app has a verified
/// owner; admins. Banned users never.
pub fn may_edit(user: &SessionUser, app: &App) -> bool {
    if user.is_banned {
        return false;
    }
    user.is_admin
        || is_owner(user, app)
        || (app.submitted_by == Some(user.user_id) && app.verified_owner().is_none())
}

/// The verified owner (§9.3).
pub fn is_owner(user: &SessionUser, app: &App) -> bool {
    app.verified_owner() == Some(user.user_id)
}

/// Owner controls (live ↔ dormant, MSSP opt-out, release, delete; §9.3): the verified owner
/// and admins. Banned users never.
pub fn may_control(user: &SessionUser, app: &App) -> bool {
    !user.is_banned && (user.is_admin || is_owner(user, app))
}

/// `POST /a/<slug>/edit` (§8). Changing host, port or protocol, or resubmitting a rejected
/// app, starts a new verification round. With a verified owner, an endpoint change first
/// re-checks the owner's verification on the new address (point 6): found keeps ownership,
/// not found releases it.
pub async fn edit<R: Resolve>(
    pool: &SqlitePool,
    guard: &Guard<R>,
    checker: Option<&Checker>,
    user: &SessionUser,
    limits: &Limits,
    app: &App,
    input: &AppInput,
) -> anyhow::Result<Outcome> {
    let t = now();
    if !may_edit(user, app) {
        return Ok(Outcome::NotAllowed("You can't edit this listing.".into()));
    }
    let new = match validate(input) {
        Ok(a) => a,
        Err(errs) => return Ok(Outcome::Invalid(errs)),
    };
    let endpoint_changed = new.protocol != app.protocol
        || new.host.as_string() != app.host
        || i64::from(new.port) != app.port;
    let reverify = endpoint_changed || app.state == State::Rejected;
    if reverify && app.state != State::Verifying {
        // A new round counts toward the "verifying at once" limit like a submission.
        let v = users::verifying_count(pool, user.user_id).await?;
        if v >= i64::from(limits.verifying) && !user.is_admin {
            return Ok(Outcome::Limit(format!(
                "You have {} being verified right now, the most allowed. Try again when one has finished.",
                apps_text(v)
            )));
        }
    }
    if endpoint_changed {
        if let Some((slug, state)) = existing(pool, &new, Some(app.id)).await? {
            return Ok(Outcome::AlreadyListed { slug, state });
        }
        if let Some(msg) = guard_check(guard, &new).await {
            return Ok(Outcome::Blocked(msg));
        }
    }
    let new_host = new.host.as_string();
    let follow = if endpoint_changed && app.verified_owner().is_some() {
        match checker {
            Some(c) => {
                let ep = Endpoint {
                    protocol: new.protocol,
                    host: &new_host,
                    port: new.port,
                };
                ownership::follow_endpoint(pool, c, app, ep).await?
            }
            // No way to check: ownership can't follow the proof, so it doesn't stay.
            None => Follow::Lost,
        }
    } else {
        Follow::NoOwner
    };
    let mut tx = crate::db::begin_write(pool).await?;
    let r = apps::update_fields(&mut tx, app.id, &new, reverify, Some(user.user_id), t).await;
    match r {
        Ok(()) => {
            if follow != Follow::NoOwner {
                let shown = format!("{} {new_host}:{}", new.protocol, new.port);
                ownership::apply_follow(&mut tx, app, &follow, user.user_id, &shown, t).await?;
            }
            tx.commit().await?;
            Ok(Outcome::Saved {
                id: app.id,
                slug: app.slug.clone(),
                verifying: reverify || app.state == State::Verifying,
                ownership_lost: follow == Follow::Lost,
            })
        }
        Err(e) if apps::is_unique_violation(&e) => {
            drop(tx);
            match existing(pool, &new, Some(app.id)).await? {
                Some((slug, state)) => Ok(Outcome::AlreadyListed { slug, state }),
                None => Err(e.into()),
            }
        }
        Err(e) => Err(e.into()),
    }
}
