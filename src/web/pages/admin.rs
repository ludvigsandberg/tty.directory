//! `/admin` pages (SPEC §16). Deliberately plain: lists, small forms, no tables that
//! need horizontal scrolling on a phone.

use axum::http::StatusCode;
use axum::response::Response;
use maud::{Markup, html};

use super::account::{html_page, time};
use super::layout::{Site, csrf_field};
use crate::db::admin::{Change, Submission, UserRow};
use crate::db::apps::App;
use crate::db::audit::Entry;
use crate::db::claims::Transfer;
use crate::domain::State;
use crate::domain::text::span;
use crate::sanitize::truncate_chars;

pub struct AdminData {
    pub transfers: Vec<Transfer>,
    pub submissions: Vec<Submission>,
    pub found_apps: Option<Vec<Submission>>,
    pub users: Vec<UserRow>,
    pub audit: Vec<Entry>,
    pub user_q: Option<String>,
    pub app_q: Option<String>,
}

fn state_word(s: State) -> &'static str {
    match s {
        State::Verifying => "verifying",
        State::Live => "live",
        State::Rejected => "rejected",
        State::Dormant => "dormant",
        State::Hidden => "hidden",
    }
}

fn post_button(action: &str, csrf: &Markup, label: &str, extra: Markup) -> Markup {
    html! {
        form.inline method="post" action=(action) {
            (csrf) (extra)
            button.linkbtn.underline type="submit" { (label) }
        }
    }
}

fn app_line(a: &Submission, now: i64, with_checks: bool) -> Markup {
    html! {
        li {
            a href={ "/admin/a/" (a.slug) } { (a.name) }
            " " span.quiet {
                (state_word(a.state))
                @if with_checks && matches!(a.state, State::Verifying | State::Rejected) {
                    " · " (a.checks_ok) "/" (a.checks_run) " checks passed"
                }
                " · "
                @match &a.submitter {
                    Some(s) => { "@" (s) }
                    None if a.imported => { "imported" }
                    None => { "no submitter" }
                }
                " · " (time(a.created_at, now))
            }
            @if a.state == State::Rejected {
                @if let Some(r) = &a.state_reason { br; span.help { (r) } }
            }
        }
    }
}

/// What `/admin/stats` shows (D61).
pub struct UsageData {
    pub days: Vec<crate::db::usage::Day>,
    pub months: Vec<crate::db::usage::Month>,
    pub top: Vec<crate::db::usage::Copied>,
}

/// `/admin/stats`: aggregated usage counters only (D61). Lists, not tables, so nothing
/// scrolls sideways on a phone.
pub fn usage_page(site: Site<'_>, d: &UsageData) -> Response {
    use crate::domain::text::thousands;
    html_page(
        site,
        StatusCode::OK,
        "Admin: usage",
        None,
        html! {
            p.crumb { a href="/admin" { "← Admin" } }
            h1 { "Usage" }
            p.quiet {
                "Sessions to tty.directory's own ssh and telnet, unique clients per day (a hash "
                "with a salt that is deleted after the day; no IPs kept), and connect commands "
                "copied on the site. Page views are on the public GoatCounter dashboard."
            }
            section #months {
                h2 { "By month" }
                @if d.months.is_empty() { p.quiet { "Nothing counted yet." } }
                ul.mylist {
                    @for m in &d.months {
                        li {
                            strong { (m.month) } ": "
                            (thousands(m.sessions)) " sessions · "
                            (thousands(m.daily_unique_clients)) " daily unique clients (summed) · "
                            (thousands(m.copies)) " copies"
                        }
                    }
                }
            }
            section #days {
                h2 { "Last 30 days" }
                @if d.days.is_empty() { p.quiet { "Nothing counted yet." } }
                ul.mylist {
                    @for day in &d.days {
                        li {
                            strong { (day.day) } ": "
                            (thousands(day.sessions)) " sessions ("
                            (thousands(day.ssh)) " ssh, " (thousands(day.telnet)) " telnet) · "
                            (thousands(day.unique_clients)) " unique clients · "
                            (thousands(day.copies)) " copies"
                        }
                    }
                }
            }
            section #copied {
                h2 { "Most copied, last 30 days" }
                @if d.top.is_empty() { p.quiet { "No copies yet." } }
                ol.mylist {
                    @for c in &d.top {
                        li { a href={ "/a/" (c.slug) } { (c.name) } " · " (thousands(c.copies)) }
                    }
                }
            }
        },
    )
}

pub fn admin_page(site: Site<'_>, d: &AdminData, now: i64) -> Response {
    let csrf = site.viewer.map(csrf_field).unwrap_or_default();
    html_page(
        site,
        StatusCode::OK,
        "Admin",
        None,
        html! {
            h1 { "Admin" }
            p.quiet {
                a href="#transfers" { "Transfers" } " · " a href="#submissions" { "Submissions" }
                " · " a href="#users" { "Users" } " · " a href="#audit" { "Audit log" }
                " · " a href="/admin/stats" { "Usage" }
            }
            section #transfers {
                h2 { "Pending ownership transfers" }
                @if d.transfers.is_empty() {
                    p.quiet { "None." }
                } @else {
                    ul.mylist {
                        @for t in &d.transfers {
                            li {
                                a href={ "/admin/a/" (t.slug) } { (t.name) } ": "
                                @match &t.owner { Some(o) => { "@" (o) }, None => { "no owner" } }
                                " → @" (t.claimant)
                                " " span.quiet { "completes in " (span(t.until - now)) }
                                " "
                                (post_button(&format!("/admin/transfers/{}/block", t.claim_id), &csrf, "Block", html!{}))
                                " · "
                                (post_button(&format!("/admin/transfers/{}/allow", t.claim_id), &csrf, "Allow now", html!{}))
                            }
                        }
                    }
                }
            }
            section #apps {
                h2 { "Find an app" }
                form.search method="get" action="/admin" {
                    label for="f-app" { "Name or slug" }
                    input #f-app type="search" name="app" value=[d.app_q.as_deref()] maxlength="60";
                    " " button.linkbtn.underline type="submit" { "Find" }
                }
                @if let Some(found) = &d.found_apps {
                    @if found.is_empty() {
                        p.quiet { "No app matches." }
                    } @else {
                        ul.mylist { @for a in found { (app_line(a, now, false)) } }
                    }
                }
            }
            section #submissions {
                h2 { "Recent submissions" }
                @if d.submissions.is_empty() {
                    p.quiet { "None." }
                } @else {
                    ul.mylist { @for a in &d.submissions { (app_line(a, now, true)) } }
                }
            }
            section #users {
                h2 { "Users" }
                form.search method="get" action="/admin#users" {
                    label for="f-user" { "Login starts with" }
                    input #f-user type="search" name="user" value=[d.user_q.as_deref()] maxlength="39";
                    " " button.linkbtn.underline type="submit" { "Find" }
                }
                @if d.users.is_empty() {
                    p.quiet { "No users." }
                } @else {
                    ul.mylist {
                        @for u in &d.users {
                            li {
                                "@" (u.login)
                                " " span.quiet {
                                    @if u.is_admin { "admin · " }
                                    @if u.is_banned { strong { "banned" } " · " }
                                    (u.submissions) " submitted · " (u.owned) " owned · joined " (time(u.created_at, now))
                                }
                                " "
                                @if u.is_banned {
                                    (post_button(&format!("/admin/users/{}/unban", u.id), &csrf, "Unban", html!{}))
                                } @else if !u.is_admin {
                                    form.inline method="post" action={ "/admin/users/" (u.id) "/ban" } {
                                        (csrf)
                                        label.sr for={ "ban-" (u.id) } { "Reason for banning @" (u.login) }
                                        input.short id={ "ban-" (u.id) } type="text" name="reason" maxlength="200" placeholder="reason";
                                        " " button.linkbtn.underline type="submit" { "Ban" }
                                    }
                                }
                            }
                        }
                    }
                }
                p.help { "Banning hides the user's submissions (unless someone else owns them) and voids their likes. Unbanning restores both." }
            }
            section #audit {
                h2 { "Audit log" }
                @if d.audit.is_empty() {
                    p.quiet { "Empty." }
                } @else {
                    ol.audit {
                        @for e in &d.audit {
                            li {
                                (time(e.at, now)) " "
                                strong { (e.action) } " "
                                span.quiet { @match &e.actor { Some(a) => { "@" (a) }, None => { "system" } } }
                                @if let Some(d) = &e.detail { " " code { (d) } }
                            }
                        }
                    }
                }
            }
        },
    )
}

/// An import source as shown: "lociterm;muindex" → "LociTerm, mu*index".
fn source_label(s: &str) -> String {
    s.split(';')
        .map(|p| match p {
            "muindex" => "mu*index",
            "lociterm" => "LociTerm",
            other => other,
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// A change-log value as shown: "-" for none, long text cut.
fn shown_value(v: &Option<String>) -> String {
    match v.as_deref() {
        None | Some("") => "-".into(),
        Some(s) if s.chars().count() > 120 => format!("{}…", truncate_chars(s, 120)),
        Some(s) => s.into(),
    }
}

/// What the admin app page shows besides the app itself (loaded by the caller).
#[derive(Default)]
pub struct AppDetails<'a> {
    pub owner: Option<&'a str>,
    pub submitter: Option<&'a str>,
    /// The Start here note, as shown in its field.
    pub note: Option<&'a str>,
    /// The listing change log (0.3.0).
    pub changes: &'a [Change],
    /// Where an imported listing came from (0.3.2).
    pub source: Option<&'a str>,
    /// Who wrote the description (D58): "owner" or "editorial".
    pub description_source: Option<&'a str>,
    /// An editorial description's sources, safe http(s) URLs.
    pub description_refs: &'a [String],
}

/// One app's admin page: state, owner, Start here, hide/unhide, the change log (0.3.0),
/// delete.
pub fn app_page(
    site: Site<'_>,
    app: &App,
    details: AppDetails<'_>,
    error: Option<&str>,
) -> Response {
    let AppDetails {
        owner,
        submitter,
        note,
        changes,
        source,
        description_source,
        description_refs,
    } = details;
    let now = crate::domain::now();
    let csrf = site.viewer.map(csrf_field).unwrap_or_default();
    let base = format!("/admin/a/{}", app.slug);
    let status = if error.is_some() {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::OK
    };
    html_page(
        site,
        status,
        &format!("Admin: {}", app.name),
        None,
        html! {
            p.crumb { a href="/admin" { "← Admin" } }
            h1 { (app.name) }
            @if let Some(e) = error { div.notice role="alert" { (e) } }
            dl.meta {
                dt { "State" } dd {
                    (state_word(app.state))
                    @if app.dormant_by_owner { " (set by its owner)" }
                    @if let Some(r) = &app.state_reason { " · " (r) }
                }
                dt { "Endpoint" } dd { code { (app.protocol) " " (app.host) ":" (app.port) } }
                dt { "Submitted by" } dd { @match submitter { Some(s) => { "@" (s) }, None => { "-" } } }
                // 0.3.2: where an imported listing came from.
                @if let Some(s) = source {
                    dt { "Imported from" } dd { (source_label(s)) }
                }
                // D58: an owner's description wins; an editorial one lists its sources.
                @if let Some(s) = description_source {
                    dt { "Description" } dd {
                        @if s == "owner" { "Written by the owner or submitter" } @else { "Editorial (tty.directory)" }
                        @for (i, u) in description_refs.iter().enumerate() {
                            @if i == 0 { " · sources: " } @else { ", " }
                            a href=(u) rel="nofollow noopener" { (crate::domain::labels::short_url(u)) }
                        }
                    }
                }
                dt { "Owner" } dd {
                    @match owner { Some(o) => { "@" (o) @if let Some(m) = &app.owner_method { " (" (m) ")" } }, None => { "-" } }
                }
                dt { "Links" } dd {
                    @if matches!(app.state, State::Live | State::Dormant) { a href={ "/a/" (app.slug) } { "Public page" } " · " }
                    a href={ "/submissions/" (app.id) } { "Verification" } " · "
                    a href={ "/a/" (app.slug) "/edit" } { "Edit fields and owner settings" }
                }
            }
            section {
                h2 { "Start here" }
                form.appform method="post" action={ (base) "/feature" } {
                    (csrf)
                    div.field {
                        label for="f-rank" { "Rank" }
                        input #f-rank type="text" name="rank" inputmode="numeric" maxlength="2"
                            value=[app.featured_rank.map(|r| r.to_string())];
                        span.help { "1–99, lowest first. Empty takes it out of Start here (and clears the note)." }
                    }
                    div.field {
                        label for="f-note" { "Note" }
                        input #f-note type="text" name="note" maxlength="32" value=[note];
                        span.help { "Up to 32 characters, shown next to the pick." }
                    }
                    div.actions { button.btn type="submit" { "Save" } }
                }
            }
            section {
                h2 { "Visibility" }
                @if app.state == State::Hidden {
                    p { "Unhiding sends the listing through verification again (3 checks); it keeps its original date." }
                    (post_button(&format!("{base}/unhide"), &csrf, "Unhide", html!{}))
                } @else {
                    form method="post" action={ (base) "/hide" } {
                        (csrf)
                        div.field {
                            label for="f-reason" { "Reason (shown to the owner)" }
                            input #f-reason type="text" name="reason" maxlength="200";
                        }
                        div.actions { button.btn type="submit" { "Hide" } }
                    }
                }
            }
            section {
                h2 { "Greeting" }
                @if app.preview_hidden {
                    form method="post" action={ (base) "/show_preview" } {
                        (csrf)
                        p { "Hidden: no greeting is shown (the stored ones are kept). " button.linkbtn.underline type="submit" { "Show it again" } }
                    }
                } @else {
                    form method="post" action={ (base) "/hide_preview" } {
                        (csrf)
                        p {
                            "Shown if the app has one. "
                            a href={ "/a/" (app.slug) } { "See it on the app page" } ". "
                            button.linkbtn.underline type="submit" { "Hide the greeting" }
                        }
                    }
                }
            }
            // D48: edits to name, host, port, kind and description (admins only).
            section #changes {
                h2 { "Changes" }
                @if changes.is_empty() {
                    p.quiet { "No edits yet." }
                } @else {
                    ol.audit {
                        @for c in changes {
                            li {
                                (time(c.at, now)) " "
                                strong { (c.field) } " "
                                span.quiet { @match &c.login { Some(l) => { "@" (l) }, None => { "deleted account" } } }
                                " " code { (shown_value(&c.old_value)) } " → " code { (shown_value(&c.new_value)) }
                            }
                        }
                    }
                }
            }
            section {
                h2 { "Delete" }
                form.danger method="post" action={ (base) "/delete" } {
                    (csrf)
                    p { "Deletes the listing, its likes, claims and history. It can be submitted again." }
                    label.check { input type="checkbox" name="confirm" value="yes" required; " Delete " (app.name) }
                    div.actions { button.btn.btn-danger type="submit" { "Delete" } }
                }
            }
        },
    )
}
