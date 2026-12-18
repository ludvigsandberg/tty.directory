//! Account routes (M7): submit, verification status, edit, like, `/me`, account deletion.
//! Every POST checks CSRF (§14.2); writes need `submit::may_act` (not banned, account old
//! enough); per-IP limits apply (§14.3).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use maud::html;
use serde::Deserialize;

use super::AppState;
use super::auth::{
    ClientIp, SESSION_COOKIE, Viewer, check_csrf, cookie, csrf_refused, redirect, safe_return_to,
    too_many,
};
use super::pages::account as pages;
use super::rate_limit::Action;
use crate::db::{apps, users};
use crate::domain::validate::AppInput;
use crate::domain::{State as AppStateKind, now};
use crate::submit::{self, Outcome};

/// Form fields of the submit/edit form, plus `_csrf`. Parsed by hand: `tags` repeats.
pub fn parse_app_form(body: &[u8]) -> (AppInput, String) {
    let mut v = AppInput::default();
    let mut csrf = String::new();
    for (k, val) in url::form_urlencoded::parse(body) {
        let val = val.into_owned();
        match k.as_ref() {
            "name" => v.name = val,
            "kind" => v.kind = val,
            "protocol" => v.protocol = val,
            "host" => v.host = val,
            "port" => v.port = val,
            "access" => v.access = val,
            "ssh_user" => v.ssh_user = val,
            "tagline" => v.tagline = val,
            "description" => v.description = val,
            "homepage_url" => v.homepage_url = val,
            "source_url" => v.source_url = val,
            "terminal_notes" => v.terminal_notes = val,
            "tags" => {
                if v.tags.len() < 32 {
                    v.tags.push(val)
                }
            }
            "multi_user" => v.multi_user = val,
            "uses_key_identity" => v.uses_key_identity = val == "1",
            "_csrf" => csrf = val,
            _ => {}
        }
    }
    (v, csrf)
}

pub(crate) fn not_found(state: &AppState, viewer: Option<&users::SessionUser>) -> Response {
    let body = super::pages::layout::not_found(state.site_for(viewer)).into_string();
    (
        StatusCode::NOT_FOUND,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        body,
    )
        .into_response()
}

fn unavailable(state: &AppState, viewer: Option<&users::SessionUser>) -> Response {
    pages::message(
        state.site_for(viewer),
        StatusCode::SERVICE_UNAVAILABLE,
        "Submissions aren't available",
        "This server isn't set up to check new apps right now.",
    )
}

fn notice_for(o: &Outcome) -> Option<maud::Markup> {
    match o {
        Outcome::AlreadyListed { slug, state } => Some(html! {
            @if *state == AppStateKind::Verifying {
                "That address is already being verified: "
            } @else {
                "Already listed: "
            }
            a href={ "/a/" (slug) } { (slug) } "."
        }),
        Outcome::Blocked(msg) | Outcome::Limit(msg) => Some(html! { (msg) }),
        _ => None,
    }
}

/// `GET /submit`.
pub async fn submit_form(State(state): State<AppState>, Viewer(viewer): Viewer) -> Response {
    let site = state.site_for(viewer.as_ref());
    let Some(user) = &viewer else {
        return pages::login_needed(site, "submit an app", "/submit");
    };
    if let Err(why) = submit::may_act(user, state.config.min_account_age_days, now()) {
        return pages::message(site, StatusCode::FORBIDDEN, "You can't submit yet", &why);
    }
    pages::submit_page(site, &AppInput::default(), &[], None)
}

/// `POST /submit` (§8).
pub async fn submit_post(
    State(state): State<AppState>,
    Viewer(viewer): Viewer,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(user) = viewer else {
        return pages::login_needed(state.site(), "submit an app", "/submit");
    };
    let (input, token) = parse_app_form(&body);
    if check_csrf(&headers, &state.config.base_url, &user, &token).is_err() {
        return csrf_refused(&state, Some(&user));
    }
    if let Err(r) = state.limiter.check(Action::Submit, ip, state.rate_now()) {
        return too_many(&state, Some(&user), r.0);
    }
    let Some(guard) = state.guard.clone() else {
        return unavailable(&state, Some(&user));
    };
    let site = state.site_for(Some(&user));
    let outcome = match submit::submit(
        &state.pool,
        &guard,
        &user,
        &state.config.limits,
        state.config.min_account_age_days,
        &input,
    )
    .await
    {
        Ok(o) => o,
        Err(e) => return super::server_error("submitting", e),
    };
    match outcome {
        Outcome::Saved { id, .. } => {
            crate::metrics::submission();
            state.wake_scheduler();
            state.invalidate_listing().await;
            redirect(&format!("/submissions/{id}"))
        }
        Outcome::Invalid(errs) => pages::submit_page(site, &input, &errs, None),
        Outcome::NotAllowed(why) => {
            pages::message(site, StatusCode::FORBIDDEN, "You can't submit yet", &why)
        }
        other => pages::submit_page(site, &input, &[], notice_for(&other)),
    }
}

/// The app behind `/submissions/<id>`, if this viewer may see it (submitter or admin).
async fn own_app(
    state: &AppState,
    viewer: Option<&users::SessionUser>,
    id: i64,
) -> Result<Option<apps::App>, Response> {
    let Some(u) = viewer else { return Ok(None) };
    match apps::get(&state.pool, id).await {
        Ok(Some(a))
            if u.is_admin
                || a.submitted_by == Some(u.user_id)
                || a.verified_owner() == Some(u.user_id) =>
        {
            Ok(Some(a))
        }
        Ok(_) => Ok(None),
        Err(e) => Err(super::server_error("loading submission", e.into())),
    }
}

/// `GET /submissions/<id>` (§8 step 5).
pub async fn submission(
    State(state): State<AppState>,
    Viewer(viewer): Viewer,
    Path(id): Path<i64>,
) -> Response {
    let app = match own_app(&state, viewer.as_ref(), id).await {
        Ok(Some(a)) => a,
        Ok(None) if viewer.is_none() => {
            return pages::login_needed(
                state.site(),
                "see this submission",
                &format!("/submissions/{id}"),
            );
        }
        Ok(None) => return not_found(&state, viewer.as_ref()),
        Err(r) => return r,
    };
    let checks = match apps::verification_checks(&state.pool, &app).await {
        Ok(c) => c,
        Err(e) => return super::server_error("loading checks", e.into()),
    };
    let may_edit = viewer.as_ref().is_some_and(|u| submit::may_edit(u, &app));
    pages::status_page(
        state.site_for(viewer.as_ref()),
        &app,
        &checks,
        may_edit,
        now(),
    )
}

/// `GET /submissions/<id>/status`: JSON for the 5-second poll (§8 step 5).
pub async fn submission_status(
    State(state): State<AppState>,
    Viewer(viewer): Viewer,
    Path(id): Path<i64>,
) -> Response {
    let app = match own_app(&state, viewer.as_ref(), id).await {
        Ok(Some(a)) => a,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(r) => return r,
    };
    let checks = apps::verification_checks(&state.pool, &app)
        .await
        .unwrap_or_default();
    (
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(serde_json::json!({
            "state": app.state.as_str(),
            "checks": checks.len(),
            "passed": checks.iter().filter(|c| c.ok).count(),
        })),
    )
        .into_response()
}

async fn editable(
    state: &AppState,
    viewer: Option<&users::SessionUser>,
    slug: &str,
) -> Result<apps::App, Response> {
    let Some(user) = viewer else {
        return Err(pages::login_needed(
            state.site(),
            "edit this listing",
            &format!("/a/{slug}/edit"),
        ));
    };
    match apps::get_by_slug(&state.pool, slug).await {
        Ok(Some(a)) if submit::may_edit(user, &a) => Ok(a),
        Ok(Some(_)) => Err(pages::message(
            state.site_for(viewer),
            StatusCode::FORBIDDEN,
            "You can't edit this listing",
            "Only its verified owner can edit it, or the person who submitted it while it has no verified owner, and admins.",
        )),
        Ok(None) => Err(not_found(state, viewer)),
        Err(e) => Err(super::server_error("loading app to edit", e.into())),
    }
}

/// `GET /a/<slug>/edit`.
pub async fn edit_form(
    State(state): State<AppState>,
    Viewer(viewer): Viewer,
    Path(slug): Path<String>,
) -> Response {
    let app = match editable(&state, viewer.as_ref(), &slug).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let tags = apps::tags(&state.pool, app.id).await.unwrap_or_default();
    let panel = owner_panel(&state, viewer.as_ref(), &app).await;
    pages::edit_page(
        state.site_for(viewer.as_ref()),
        &app,
        &pages::input_from(&app, tags),
        &[],
        None,
        &panel,
    )
}

/// What the edit page shows about ownership (§9.3) and the MSSP hint (M8).
async fn owner_panel(
    state: &AppState,
    viewer: Option<&users::SessionUser>,
    app: &apps::App,
) -> pages::OwnerPanel {
    let owner = crate::db::claims::owner_login(&state.pool, app.id)
        .await
        .unwrap_or(None);
    let telnet = matches!(
        app.protocol,
        crate::domain::Protocol::Telnet | crate::domain::Protocol::TelnetTls
    );
    let mssp_hint =
        telnet && !app.probe_opt_out && !apps::has_meta(&state.pool, app.id).await.unwrap_or(true);
    pages::OwnerPanel {
        owner,
        method: app.owner_method.clone(),
        can_control: viewer.is_some_and(|u| submit::may_control(u, app)),
        mssp_hint,
        preview: crate::db::preview::shown(&state.pool, app.id)
            .await
            .unwrap_or(None),
        now: now(),
    }
}

/// `POST /a/<slug>/edit` (§8 "Editing").
pub async fn edit_post(
    State(state): State<AppState>,
    Viewer(viewer): Viewer,
    ClientIp(ip): ClientIp,
    Path(slug): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let app = match editable(&state, viewer.as_ref(), &slug).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let user = viewer.expect("editable() requires a viewer");
    let (input, token) = parse_app_form(&body);
    if check_csrf(&headers, &state.config.base_url, &user, &token).is_err() {
        return csrf_refused(&state, Some(&user));
    }
    if let Err(r) = state.limiter.check(Action::Submit, ip, state.rate_now()) {
        return too_many(&state, Some(&user), r.0);
    }
    let Some(guard) = state.guard.clone() else {
        return unavailable(&state, Some(&user));
    };
    let outcome = match submit::edit(
        &state.pool,
        &guard,
        state.checker.as_deref(),
        &user,
        &state.config.limits,
        &app,
        &input,
    )
    .await
    {
        Ok(o) => o,
        Err(e) => return super::server_error("editing", e),
    };
    let site = state.site_for(Some(&user));
    match outcome {
        Outcome::Saved {
            id,
            slug,
            verifying,
            ownership_lost,
        } => {
            state.invalidate_listing().await;
            if verifying {
                state.wake_scheduler();
            }
            if ownership_lost {
                return pages::ownership_lost_page(site, &slug, id);
            }
            if verifying {
                redirect(&format!("/submissions/{id}"))
            } else {
                redirect(&format!("/a/{slug}"))
            }
        }
        Outcome::Invalid(errs) => {
            let panel = owner_panel(&state, Some(&user), &app).await;
            pages::edit_page(site, &app, &input, &errs, None, &panel)
        }
        Outcome::NotAllowed(why) => pages::message(
            site,
            StatusCode::FORBIDDEN,
            "You can't edit this listing",
            &why,
        ),
        other => {
            let panel = owner_panel(&state, Some(&user), &app).await;
            pages::edit_page(site, &app, &input, &[], notice_for(&other), &panel)
        }
    }
}

#[derive(Deserialize)]
pub struct OwnerForm {
    #[serde(rename = "_csrf", default)]
    csrf: String,
    #[serde(default)]
    action: String,
    #[serde(default)]
    confirm: String,
}

/// `POST /a/<slug>/owner`: owner controls (§9.3): live ↔ dormant, MSSP opt-out, release,
/// delete. The verified owner and admins.
pub async fn owner_action(
    State(state): State<AppState>,
    Viewer(viewer): Viewer,
    Path(slug): Path<String>,
    headers: HeaderMap,
    axum::Form(form): axum::Form<OwnerForm>,
) -> Response {
    let Some(user) = viewer else {
        return pages::login_needed(
            state.site(),
            "change this listing",
            &format!("/a/{slug}/edit"),
        );
    };
    if check_csrf(&headers, &state.config.base_url, &user, &form.csrf).is_err() {
        return csrf_refused(&state, Some(&user));
    }
    let app = match apps::get_by_slug(&state.pool, &slug).await {
        Ok(Some(a)) if submit::may_control(&user, &a) => a,
        Ok(Some(_)) => {
            return pages::message(
                state.site_for(Some(&user)),
                StatusCode::FORBIDDEN,
                "You can't change this listing",
                "Only its verified owner and admins can.",
            );
        }
        Ok(None) => return not_found(&state, Some(&user)),
        Err(e) => return super::server_error("loading app for owner action", e.into()),
    };
    let t = now();
    let site = state.site_for(Some(&user));
    let result = match form.action.as_str() {
        "dormant" | "live" => {
            apps::set_owner_dormant(&state.pool, user.user_id, &app, form.action == "dormant", t)
                .await
        }
        "opt_out" | "opt_in" => {
            apps::set_probe_opt_out(&state.pool, user.user_id, &app, form.action == "opt_out", t)
                .await
        }
        // D46: screen capture off (the stored capture is deleted) or back on.
        "capture_off" | "capture_on" => {
            crate::db::preview::set_capture_opt_out(
                &state.pool,
                user.user_id,
                &app,
                form.action == "capture_off",
                t,
            )
            .await
        }
        "release" => crate::claims::ownership::release(&state.pool, user.user_id, &app, t).await,
        "delete" => {
            if form.confirm != "yes" {
                return pages::message(
                    site,
                    StatusCode::BAD_REQUEST,
                    "Not deleted",
                    "Tick \"Delete this listing\" to confirm, then press Delete listing again.",
                );
            }
            let action = if submit::is_owner(&user, &app) {
                "owner_delete"
            } else {
                "admin_delete"
            };
            match crate::db::admin::delete_app(&state.pool, user.user_id, app.id, action, t).await {
                Ok(_) => {
                    state.invalidate_listing().await;
                    return pages::message(
                        site,
                        StatusCode::OK,
                        "Listing deleted",
                        &format!("{} is no longer listed.", app.name),
                    );
                }
                Err(e) => return super::server_error("deleting app", e.into()),
            }
        }
        _ => {
            return pages::message(
                site,
                StatusCode::BAD_REQUEST,
                "That didn't work",
                "Unknown action.",
            );
        }
    };
    match result {
        Ok(_) => {
            state.invalidate_listing().await;
            if form.action == "dormant" || form.action == "live" {
                state.wake_scheduler();
            }
            redirect(&format!("/a/{}/edit", app.slug))
        }
        Err(e) => super::server_error("owner action", e.into()),
    }
}

#[derive(Deserialize)]
pub struct PreviewForm {
    #[serde(rename = "_csrf", default)]
    csrf: String,
    /// `save` or `remove`.
    #[serde(default)]
    action: String,
    #[serde(default)]
    text: String,
}

/// Longest preview paste accepted, in bytes (ANSI codes make text long).
pub const PREVIEW_PASTE_MAX: usize = 32 * 1024;

/// `POST /a/<slug>/preview` (D46): the owner pastes a text preview (80×25, ANSI colours
/// kept, everything else stripped like a capture), or removes it. Shown instead of the
/// capture. The verified owner and admins.
pub async fn preview_post(
    State(state): State<AppState>,
    Viewer(viewer): Viewer,
    Path(slug): Path<String>,
    headers: HeaderMap,
    axum::Form(form): axum::Form<PreviewForm>,
) -> Response {
    let Some(user) = viewer else {
        return pages::login_needed(
            state.site(),
            "change this listing",
            &format!("/a/{slug}/edit"),
        );
    };
    if check_csrf(&headers, &state.config.base_url, &user, &form.csrf).is_err() {
        return csrf_refused(&state, Some(&user));
    }
    let site = state.site_for(Some(&user));
    let app = match apps::get_by_slug(&state.pool, &slug).await {
        Ok(Some(a)) if submit::may_control(&user, &a) => a,
        Ok(Some(_)) => {
            return pages::message(
                site,
                StatusCode::FORBIDDEN,
                "You can't change this listing",
                "Only its verified owner and admins can.",
            );
        }
        Ok(None) => return not_found(&state, Some(&user)),
        Err(e) => return super::server_error("loading app for a preview", e.into()),
    };
    let preview = match form.action.as_str() {
        "remove" => None,
        "save" => {
            if form.text.len() > PREVIEW_PASTE_MAX {
                return pages::message(
                    site,
                    StatusCode::BAD_REQUEST,
                    "Preview not saved",
                    "That's too long: a preview is one 80×25 screen (at most 32 KB with colour codes).",
                );
            }
            match crate::preview::from_paste(&form.text) {
                Some(p) => Some(p),
                None => {
                    return pages::message(
                        site,
                        StatusCode::BAD_REQUEST,
                        "Preview not saved",
                        "Nothing visible was left after removing control codes. Paste the text of one screen.",
                    );
                }
            }
        }
        _ => {
            return pages::message(
                site,
                StatusCode::BAD_REQUEST,
                "That didn't work",
                "Unknown action.",
            );
        }
    };
    match crate::db::preview::set_owner(&state.pool, user.user_id, &app, preview.as_ref(), now())
        .await
    {
        Ok(()) => redirect(&format!("/a/{}/edit#preview", app.slug)),
        Err(e) => super::server_error("saving a preview", e.into()),
    }
}

#[derive(Deserialize)]
pub struct LikeForm {
    #[serde(rename = "_csrf", default)]
    csrf: String,
    #[serde(default)]
    back: String,
}

fn wants_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("application/json"))
}

/// `POST /a/<slug>/like`: toggles (§10, D33). JSON for app.js; a redirect back without JS.
pub async fn like(
    State(state): State<AppState>,
    Viewer(viewer): Viewer,
    ClientIp(ip): ClientIp,
    Path(slug): Path<String>,
    headers: HeaderMap,
    axum::Form(form): axum::Form<LikeForm>,
) -> Response {
    let json = wants_json(&headers);
    let refuse = |status: StatusCode, title: &str, text: &str| -> Response {
        if json {
            (status, Json(serde_json::json!({ "error": text }))).into_response()
        } else {
            pages::message(state.site_for(viewer.as_ref()), status, title, text)
        }
    };
    let Some(user) = viewer.as_ref() else {
        return refuse(
            StatusCode::UNAUTHORIZED,
            "Log in to like",
            "Log in to like apps.",
        );
    };
    if check_csrf(&headers, &state.config.base_url, user, &form.csrf).is_err() {
        return if json {
            refuse(
                StatusCode::FORBIDDEN,
                "That didn't work",
                "Reload the page and try again.",
            )
        } else {
            csrf_refused(&state, Some(user))
        };
    }
    if let Err(why) = submit::may_act(user, state.config.min_account_age_days, now()) {
        return refuse(StatusCode::FORBIDDEN, "You can't like yet", &why);
    }
    if let Err(r) = state.limiter.check(Action::Like, ip, state.rate_now()) {
        return if json {
            refuse(
                StatusCode::TOO_MANY_REQUESTS,
                "Slow down a little",
                &format!(
                    "Too many likes from your network. Try again in {}.",
                    super::rate_limit::retry_text(r.0)
                ),
            )
        } else {
            too_many(&state, Some(user), r.0)
        };
    }
    // Only public apps can be liked; the listing query applies the visibility rules (D20).
    let t = now();
    let min_age = state.config.min_account_age_days as i64 * 86400;
    let public = crate::db::listing::load_one(&state.pool, &slug, t, min_age).await;
    let app = match (public, apps::get_by_slug(&state.pool, &slug).await) {
        (Ok(Some(_)), Ok(Some(a))) => a,
        (Ok(None), _) | (_, Ok(None)) => {
            return refuse(StatusCode::NOT_FOUND, "Not found", "There's no such app.");
        }
        (Err(e), _) | (_, Err(e)) => return super::server_error("loading app to like", e.into()),
    };
    let liked = match users::toggle_like(&state.pool, user.user_id, app.id, t).await {
        Ok(l) => l,
        Err(e) => return super::server_error("toggling like", e.into()),
    };
    state.invalidate_listing().await;
    if json {
        let count = users::like_count(&state.pool, app.id, t - min_age)
            .await
            .unwrap_or(0);
        Json(serde_json::json!({ "liked": liked, "count": count })).into_response()
    } else {
        let back = safe_return_to(Some(&form.back));
        redirect(if back == "/" { "/" } else { &back })
    }
}

/// `GET /me` (§12.1).
pub async fn me(State(state): State<AppState>, Viewer(viewer): Viewer) -> Response {
    let site = state.site_for(viewer.as_ref());
    let Some(user) = &viewer else {
        return pages::login_needed(site, "see your account", "/me");
    };
    let t = now();
    let load = async {
        use crate::db::claims;
        Ok::<_, sqlx::Error>(pages::MeData {
            submissions: users::submissions_by(&state.pool, user.user_id).await?,
            likes: users::liked_apps(&state.pool, user.user_id).await?,
            owned: claims::owned_by(&state.pool, user.user_id).await?,
            open_claims: claims::open_claims_of(&state.pool, user.user_id, t).await?,
            transfers_away: claims::transfers_of_owner(&state.pool, user.user_id).await?,
            transfers_to: claims::transfers_to(&state.pool, user.user_id).await?,
        })
    };
    match load.await {
        Ok(d) => pages::me_page(site, &d, t),
        Err(e) => super::server_error("loading /me", e.into()),
    }
}

#[derive(Deserialize)]
pub struct DeleteForm {
    #[serde(rename = "_csrf", default)]
    csrf: String,
    #[serde(default)]
    confirm: String,
}

/// `POST /me/delete` (§15, D33).
pub async fn delete_account(
    State(state): State<AppState>,
    Viewer(viewer): Viewer,
    headers: HeaderMap,
    axum::Form(form): axum::Form<DeleteForm>,
) -> Response {
    let Some(user) = viewer else {
        return redirect("/");
    };
    if check_csrf(&headers, &state.config.base_url, &user, &form.csrf).is_err() {
        return csrf_refused(&state, Some(&user));
    }
    if form.confirm != "yes" {
        return pages::message(
            state.site_for(Some(&user)),
            StatusCode::BAD_REQUEST,
            "Not deleted",
            "Tick \"I want to delete my account\" to confirm, then press Delete account again.",
        );
    }
    if let Err(e) = users::delete_account(&state.pool, user.user_id, now()).await {
        return super::server_error("deleting account", e.into());
    }
    state.invalidate_listing().await;
    tracing::info!(user_id = user.user_id, "account deleted");
    let mut r = pages::message(
        state.site_for(None),
        StatusCode::OK,
        "Account deleted",
        "Your account, likes and sessions are gone. Apps you submitted stay listed without your name.",
    );
    r.headers_mut().append(
        header::SET_COOKIE,
        cookie(SESSION_COOKIE, "", 0, state.config.env),
    );
    r
}
