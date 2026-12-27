//! `/admin` (SPEC §16), admins only: anyone else, logged in or not, gets the 404 page, so
//! the routes don't reveal themselves. Every POST checks CSRF; every action writes exactly
//! one audit row (in `db::admin`, `db::apps` and `claims::ownership`).

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use serde::Deserialize;

use super::AppState;
use super::auth::{Viewer, check_csrf, csrf_refused, redirect};
use super::pages::account as account_pages;
use super::pages::admin as pages;
use crate::db::admin::{self, Refused};
use crate::db::apps::{self, NoteChange};
use crate::db::users::SessionUser;
use crate::db::{audit, claims};
use crate::domain::now;
use crate::sanitize::{clean_line, truncate_chars};

/// The viewer if they're an admin; anyone else gets the 404 page.
macro_rules! admin_or_404 {
    ($state:expr, $viewer:expr) => {
        match $viewer {
            Some(u) if u.is_admin => u,
            v => return super::account::not_found(&$state, v.as_ref()),
        }
    };
}

#[derive(Deserialize, Default)]
pub struct AdminQuery {
    #[serde(default)]
    user: Option<String>,
    #[serde(default)]
    app: Option<String>,
}

/// `GET /admin`.
pub async fn index(
    State(state): State<AppState>,
    Viewer(viewer): Viewer,
    Query(q): Query<AdminQuery>,
) -> Response {
    let user = admin_or_404!(state, viewer);
    let user_q = q
        .user
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_chars(&clean_line(s), 39).to_string());
    let app_q = q
        .app
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_chars(&clean_line(s), 60).to_string());
    let load = async {
        Ok::<_, sqlx::Error>(pages::AdminData {
            transfers: claims::all_transfers(&state.pool).await?,
            submissions: admin::recent_submissions(&state.pool, 50).await?,
            found_apps: match &app_q {
                Some(a) => Some(admin::find_apps(&state.pool, a).await?),
                None => None,
            },
            users: admin::users(&state.pool, user_q.as_deref()).await?,
            audit: audit::recent(&state.pool, 200).await?,
            user_q: user_q.clone(),
            app_q: app_q.clone(),
        })
    };
    match load.await {
        Ok(d) => pages::admin_page(state.site_for(Some(&user)), &d, now()),
        Err(e) => super::server_error("loading /admin", e.into()),
    }
}

/// `GET /admin/stats` (0.3.7, D61): sessions to tty.directory's terminals and connect copies,
/// per day (last 30) and per month, and the most copied listings (last 30 days).
pub async fn stats(State(state): State<AppState>, Viewer(viewer): Viewer) -> Response {
    let user = admin_or_404!(state, viewer);
    let t = now();
    let load = async {
        Ok::<_, sqlx::Error>(pages::UsageData {
            days: crate::db::usage::daily(&state.pool, t, 30).await?,
            months: crate::db::usage::monthly(&state.pool).await?,
            top: crate::db::usage::top_copied(&state.pool, t, 30, 50).await?,
        })
    };
    match load.await {
        Ok(d) => pages::usage_page(state.site_for(Some(&user)), &d),
        Err(e) => super::server_error("loading /admin/stats", e.into()),
    }
}

/// `GET /admin/a/<slug>`: one app's admin actions.
pub async fn app(
    State(state): State<AppState>,
    Viewer(viewer): Viewer,
    Path(slug): Path<String>,
) -> Response {
    let user = admin_or_404!(state, viewer);
    let app = match apps::get_by_slug(&state.pool, &slug).await {
        Ok(Some(a)) => a,
        Ok(None) => return super::account::not_found(&state, Some(&user)),
        Err(e) => return super::server_error("loading app for admin", e.into()),
    };
    let owner = claims::owner_login(&state.pool, app.id)
        .await
        .unwrap_or(None);
    let submitter = apps::submitter_login(&state.pool, app.id)
        .await
        .unwrap_or(None);
    let note: Option<String> = sqlx::query_scalar("SELECT featured_note FROM apps WHERE id = ?")
        .bind(app.id)
        .fetch_one(&state.pool)
        .await
        .unwrap_or(None);
    let changes = match admin::listing_changes(&state.pool, app.id).await {
        Ok(c) => c,
        Err(e) => return super::server_error("loading the change log", e.into()),
    };
    let source: Option<String> = sqlx::query_scalar("SELECT import_source FROM apps WHERE id = ?")
        .bind(app.id)
        .fetch_one(&state.pool)
        .await
        .unwrap_or(None);
    // D58: who wrote the description, and an editorial one's sources (admin only).
    let (description_source, refs): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT description_source, description_refs FROM apps WHERE id = ?")
            .bind(app.id)
            .fetch_one(&state.pool)
            .await
            .unwrap_or((None, None));
    let refs: Vec<String> = refs
        .unwrap_or_default()
        .lines()
        .filter_map(crate::domain::labels::safe_url)
        .collect();
    let details = pages::AppDetails {
        owner: owner.as_deref(),
        submitter: submitter.as_deref(),
        note: note.as_deref(),
        changes: &changes,
        source: source.as_deref(),
        description_source: description_source.as_deref(),
        description_refs: &refs,
    };
    pages::app_page(state.site_for(Some(&user)), &app, details, None)
}

#[derive(Deserialize)]
pub struct ActionForm {
    #[serde(rename = "_csrf", default)]
    csrf: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    rank: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    confirm: String,
}

/// A reason as stored and shown (sanitized, one line, ≤ 200 chars).
fn reason(raw: &str) -> String {
    truncate_chars(&clean_line(raw.trim()), 200).to_string()
}

fn refused(state: &AppState, user: &SessionUser, r: Refused) -> Response {
    match r {
        Refused::NotFound => super::account::not_found(state, Some(user)),
        Refused::Not(why) => account_pages::message(
            state.site_for(Some(user)),
            StatusCode::CONFLICT,
            "Nothing changed",
            why,
        ),
    }
}

/// `POST /admin/a/<slug>/<action>`: hide, unhide, feature, delete.
pub async fn app_action(
    State(state): State<AppState>,
    Viewer(viewer): Viewer,
    Path((slug, action)): Path<(String, String)>,
    headers: HeaderMap,
    axum::Form(form): axum::Form<ActionForm>,
) -> Response {
    let user = admin_or_404!(state, viewer);
    if check_csrf(&headers, &state.config.base_url, &user, &form.csrf).is_err() {
        return csrf_refused(&state, Some(&user));
    }
    let app = match apps::get_by_slug(&state.pool, &slug).await {
        Ok(Some(a)) => a,
        Ok(None) => return super::account::not_found(&state, Some(&user)),
        Err(e) => return super::server_error("loading app for admin action", e.into()),
    };
    let t = now();
    let back = format!("/admin/a/{}", app.slug);
    match action.as_str() {
        "hide" | "unhide" => {
            let hide = action == "hide";
            match admin::set_hidden(
                &state.pool,
                user.user_id,
                app.id,
                hide,
                &reason(&form.reason),
                t,
            )
            .await
            {
                Ok(Ok(())) => {
                    state.invalidate_listing().await;
                    state.clear_previews().await;
                    if !hide {
                        state.wake_scheduler();
                    }
                    redirect(&back)
                }
                Ok(Err(r)) => refused(&state, &user, r),
                Err(e) => super::server_error("hide/unhide", e.into()),
            }
        }
        "feature" => {
            let rank = match form.rank.trim() {
                "" | "none" => None,
                r => match r.parse::<i64>().ok().filter(|n| (1..=99).contains(n)) {
                    Some(n) => Some(n),
                    None => {
                        let owner = claims::owner_login(&state.pool, app.id)
                            .await
                            .unwrap_or(None);
                        let details = pages::AppDetails {
                            owner: owner.as_deref(),
                            note: Some(&form.note),
                            ..Default::default()
                        };
                        return pages::app_page(
                            state.site_for(Some(&user)),
                            &app,
                            details,
                            Some("The rank must be 1–99, or empty to take it out of Start here."),
                        );
                    }
                },
            };
            let note = match crate::domain::validate::featured_note(&form.note) {
                Ok(Some(n)) => NoteChange::Set(n),
                Ok(None) => NoteChange::Clear,
                Err(e) => {
                    let owner = claims::owner_login(&state.pool, app.id)
                        .await
                        .unwrap_or(None);
                    let msg = format!("Not saved: {e}.");
                    let details = pages::AppDetails {
                        owner: owner.as_deref(),
                        note: Some(&form.note),
                        ..Default::default()
                    };
                    return pages::app_page(state.site_for(Some(&user)), &app, details, Some(&msg));
                }
            };
            match apps::set_featured(
                &state.pool,
                &app.slug,
                rank,
                note,
                Some(user.user_id),
                "admin",
                t,
            )
            .await
            {
                Ok(_) => {
                    state.invalidate_listing().await;
                    redirect(&back)
                }
                Err(e) => super::server_error("feature", e.into()),
            }
        }
        // D46, 0.3.0: hide or show the greeting (latest and last stored) on the site. The
        // data is kept and capture goes on.
        "hide_preview" | "show_preview" => {
            match crate::db::preview::set_hidden(
                &state.pool,
                user.user_id,
                &app,
                action == "hide_preview",
                t,
            )
            .await
            {
                Ok(_) => {
                    state.clear_previews().await;
                    redirect(&back)
                }
                Err(e) => super::server_error("hide/show greeting", e.into()),
            }
        }
        "delete" => {
            if form.confirm != "yes" {
                return account_pages::message(
                    state.site_for(Some(&user)),
                    StatusCode::BAD_REQUEST,
                    "Not deleted",
                    "Tick the confirmation box, then press Delete again.",
                );
            }
            match admin::delete_app(&state.pool, user.user_id, app.id, "admin_delete", t).await {
                Ok(_) => {
                    state.invalidate_listing().await;
                    redirect("/admin")
                }
                Err(e) => super::server_error("admin delete", e.into()),
            }
        }
        _ => super::account::not_found(&state, Some(&user)),
    }
}

/// `POST /admin/transfers/<claim_id>/<block|allow>` (§16).
pub async fn transfer_action(
    State(state): State<AppState>,
    Viewer(viewer): Viewer,
    Path((id, action)): Path<(i64, String)>,
    headers: HeaderMap,
    axum::Form(form): axum::Form<ActionForm>,
) -> Response {
    let user = admin_or_404!(state, viewer);
    if check_csrf(&headers, &state.config.base_url, &user, &form.csrf).is_err() {
        return csrf_refused(&state, Some(&user));
    }
    let t = now();
    let r = match action.as_str() {
        "block" => crate::claims::ownership::block_transfer(&state.pool, user.user_id, id, t).await,
        "allow" => crate::claims::ownership::allow_transfer(&state.pool, user.user_id, id, t).await,
        _ => return super::account::not_found(&state, Some(&user)),
    };
    match r {
        Ok(true) => {
            state.invalidate_listing().await;
            redirect("/admin#transfers")
        }
        Ok(false) => refused(
            &state,
            &user,
            Refused::Not("That transfer isn't pending any more."),
        ),
        Err(e) => super::server_error("transfer action", e.into()),
    }
}

/// `POST /admin/users/<id>/<ban|unban>` (§16, D20).
pub async fn user_action(
    State(state): State<AppState>,
    Viewer(viewer): Viewer,
    Path((id, action)): Path<(i64, String)>,
    headers: HeaderMap,
    axum::Form(form): axum::Form<ActionForm>,
) -> Response {
    let user = admin_or_404!(state, viewer);
    if check_csrf(&headers, &state.config.base_url, &user, &form.csrf).is_err() {
        return csrf_refused(&state, Some(&user));
    }
    let banned = match action.as_str() {
        "ban" => true,
        "unban" => false,
        _ => return super::account::not_found(&state, Some(&user)),
    };
    match admin::set_banned(
        &state.pool,
        user.user_id,
        id,
        banned,
        &reason(&form.reason),
        now(),
    )
    .await
    {
        Ok(Ok(())) => {
            state.invalidate_listing().await;
            redirect("/admin#users")
        }
        Ok(Err(r)) => refused(&state, &user, r),
        Err(e) => super::server_error("ban/unban", e.into()),
    }
}
