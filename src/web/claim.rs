//! Claim routes (SPEC §9.1): `GET /a/<slug>/claim` shows (and creates) the viewer's token;
//! `POST` runs the checks. CSRF on the POST; 10 verify attempts per claim per hour.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::Deserialize;

use super::AppState;
use super::auth::{Viewer, check_csrf, csrf_refused, too_many};
use super::pages::account as account_pages;
use super::pages::claim::{ClaimView, claim_page};
use super::rate_limit::Action;
use crate::claims::ownership::{self, Verified};
use crate::db::apps::{self, App};
use crate::db::claims;
use crate::db::users::SessionUser;
use crate::domain::{State as AppStateKind, now};

/// Live and dormant apps can be claimed by anyone logged in; a hidden one only by those who
/// can see it (its owner, its submitter, admins), so the page doesn't reveal it to others.
/// Verifying and rejected apps can't be claimed (point 8).
fn claimable(app: &App, user: &SessionUser) -> bool {
    match app.state {
        AppStateKind::Live | AppStateKind::Dormant => true,
        AppStateKind::Hidden => {
            user.is_admin
                || app.verified_owner() == Some(user.user_id)
                || app.submitted_by == Some(user.user_id)
        }
        AppStateKind::Verifying | AppStateKind::Rejected => false,
    }
}

async fn load(state: &AppState, viewer: Option<&SessionUser>, slug: &str) -> Result<App, Response> {
    let Some(user) = viewer else {
        return Err(account_pages::login_needed(
            state.site(),
            "claim this listing",
            &format!("/a/{slug}/claim"),
        ));
    };
    let app = match apps::get_by_slug(&state.pool, slug).await {
        Ok(Some(a)) if claimable(&a, user) => a,
        Ok(_) => return Err(super::account::not_found(state, viewer)),
        Err(e) => return Err(super::server_error("loading app to claim", e.into())),
    };
    if user.is_banned {
        return Err(account_pages::message(
            state.site_for(viewer),
            StatusCode::FORBIDDEN,
            "You can't claim listings",
            "Your account can't submit, like, edit or claim listings. Contact the admin if you think this is a mistake.",
        ));
    }
    if state.checker.is_none() {
        return Err(account_pages::message(
            state.site_for(viewer),
            StatusCode::SERVICE_UNAVAILABLE,
            "Claims aren't available",
            "This server isn't set up to check claims right now.",
        ));
    }
    Ok(app)
}

async fn render(
    state: &AppState,
    user: &SessionUser,
    app: &App,
    outcome: Option<&Verified>,
) -> Response {
    let t = now();
    let claim = match ownership::claim_or_create(&state.pool, app, user.user_id, t).await {
        Ok(c) => c,
        Err(e) => return super::server_error("creating claim", e.into()),
    };
    let owner_login = claims::owner_login(&state.pool, app.id)
        .await
        .unwrap_or(None);
    claim_page(
        state.site_for(Some(user)),
        &ClaimView {
            app,
            claim: &claim,
            is_owner: app.verified_owner() == Some(user.user_id),
            owner_login: owner_login.as_deref(),
            outcome,
            now: t,
        },
    )
}

/// `GET /a/<slug>/claim`.
pub async fn claim_form(
    State(state): State<AppState>,
    Viewer(viewer): Viewer,
    Path(slug): Path<String>,
) -> Response {
    let app = match load(&state, viewer.as_ref(), &slug).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let user = viewer.expect("load() requires a viewer");
    render(&state, &user, &app, None).await
}

#[derive(Deserialize)]
pub struct VerifyForm {
    #[serde(rename = "_csrf", default)]
    csrf: String,
}

/// `POST /a/<slug>/claim`: Verify (§9.1 step 3).
pub async fn claim_verify(
    State(state): State<AppState>,
    Viewer(viewer): Viewer,
    Path(slug): Path<String>,
    headers: HeaderMap,
    axum::Form(form): axum::Form<VerifyForm>,
) -> Response {
    let app = match load(&state, viewer.as_ref(), &slug).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let user = viewer.expect("load() requires a viewer");
    if check_csrf(&headers, &state.config.base_url, &user, &form.csrf).is_err() {
        return csrf_refused(&state, Some(&user));
    }
    let checker = state.checker.clone().expect("load() checks the checker");
    let t = now();
    if let Ok(Some(c)) = ownership::claim_for(&state.pool, &app, user.user_id, t).await
        && let Err(r) =
            state
                .limiter
                .check_key(Action::Verify, &format!("claim:{}", c.id), state.rate_now())
    {
        return too_many(&state, Some(&user), r.0);
    }
    let outcome = match ownership::verify(&state.pool, &checker, &app, user.user_id, t).await {
        Ok(o) => o,
        Err(e) => return super::server_error("verifying claim", e.into()),
    };
    if matches!(outcome, Verified::Owner { .. } | Verified::Pending { .. }) {
        state.invalidate_listing().await;
    }
    // Reload: ownership may have changed.
    let app = apps::get(&state.pool, app.id)
        .await
        .ok()
        .flatten()
        .unwrap_or(app);
    render(&state, &user, &app, Some(&outcome)).await
}
