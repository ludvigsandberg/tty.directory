//! Account pages (M7): the submit and edit form, the verification status page, `/me`, and
//! plain message pages (errors, limits, "log in first").

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use maud::{Markup, html};

use super::layout::{Head, Site, csrf_field, login_href, page};
use crate::db::apps::{App, CheckRow};
use crate::db::claims::Transfer;
use crate::db::users::AppRef;
use crate::domain::labels::check_failure;
use crate::domain::liveness::{VERIFY_CHECKS, VERIFY_NEEDED};
use crate::domain::text::{ago, rfc3339, span, utc_stamp};
use crate::domain::validate::{AppInput, FieldError};
use crate::domain::{Access, Kind, Protocol, State, TAGS};

pub(crate) fn time(at: i64, now: i64) -> Markup {
    html! { time datetime=(rfc3339(at)) title=(utc_stamp(at)) { (ago(at, now)) } }
}

/// A plain page (`main.plain`) with the account pages' caching rules.
pub(crate) fn html_page(
    site: Site<'_>,
    status: StatusCode,
    title: &str,
    path: Option<&str>,
    body: Markup,
) -> Response {
    let markup = page(
        site,
        Head {
            title: &format!("{title} · tty.directory"),
            description: title,
            path,
            og_type: "website",
            json_ld: None,
        },
        html! { main.plain { (body) } },
    );
    let private = site.viewer.is_some();
    let mut r = (status, markup).into_response();
    let h = r.headers_mut();
    h.insert(
        axum::http::header::CACHE_CONTROL,
        if private {
            "private, no-cache"
        } else {
            "no-cache"
        }
        .parse()
        .unwrap(),
    );
    h.insert(axum::http::header::VARY, "Cookie".parse().unwrap());
    r
}

/// A short page with one message (errors, limits, confirmations). Not indexed.
pub fn message(site: Site<'_>, status: StatusCode, title: &str, text: &str) -> Response {
    html_page(
        site,
        status,
        title,
        None,
        html! {
            h1 { (title) }
            p { (text) }
            p.quiet { a href="/" { "Back to the directory" } }
        },
    )
}

/// "Log in first", for pages that need an account.
pub fn login_needed(site: Site<'_>, what: &str, return_to: &str) -> Response {
    html_page(
        site,
        StatusCode::OK,
        "Log in",
        None,
        html! {
            h1 { "Log in to " (what) }
            p {
                "tty.directory uses your GitHub account to log in. It reads your public login "
                "and account creation date, nothing else, and asks for no permissions."
            }
            p { a.btn href=(login_href(Some(return_to))) { "Log in with GitHub" } }
        },
    )
}

// ---- The submit / edit form ---------------------------------------------------------------

fn error_for<'a>(errors: &'a [FieldError], field: &str) -> Option<&'a str> {
    errors
        .iter()
        .find(|e| e.field == field)
        .map(|e| e.message.as_str())
}

fn field_error(errors: &[FieldError], field: &str) -> Markup {
    html! {
        @if let Some(m) = error_for(errors, field) {
            span.ferr id={ "err-" (field) } { "This " (m) "." }
        }
    }
}

/// A labelled text input with help text and its error.
#[allow(clippy::too_many_arguments)]
fn text_field(
    errors: &[FieldError],
    name: &str,
    label: &str,
    value: &str,
    help: &str,
    required: bool,
    max: usize,
) -> Markup {
    let invalid = error_for(errors, name).is_some();
    html! {
        div.field {
            label for={ "f-" (name) } { (label) @if required { span.req aria-hidden="true" { " *" } } }
            input id={ "f-" (name) } name=(name) type="text" value=(value) maxlength=(max)
                required[required] aria-invalid=[invalid.then_some("true")]
                aria-describedby={ "help-" (name) @if invalid { " err-" (name) } };
            span.help id={ "help-" (name) } { (help) }
            (field_error(errors, name))
        }
    }
}

fn select_field<T: Copy + PartialEq>(
    errors: &[FieldError],
    name: &str,
    label: &str,
    choices: &[(T, &str, &str)],
    current: &str,
    help: &str,
) -> Markup {
    let invalid = error_for(errors, name).is_some();
    html! {
        div.field {
            label for={ "f-" (name) } { (label) span.req aria-hidden="true" { " *" } }
            select id={ "f-" (name) } name=(name) required aria-invalid=[invalid.then_some("true")]
                aria-describedby={ "help-" (name) } {
                option value="" selected[current.is_empty()] { "Choose…" }
                @for (_, value, text) in choices {
                    option value=(value) selected[current == *value] { (text) }
                }
            }
            span.help id={ "help-" (name) } { (help) }
            (field_error(errors, name))
        }
    }
}

/// The §8 form, for both `/submit` and `/a/<slug>/edit`.
pub fn app_form(
    v: &AppInput,
    errors: &[FieldError],
    action: &str,
    csrf: &Markup,
    button: &str,
) -> Markup {
    let kinds: Vec<(Kind, &str, &str)> = vec![
        (Kind::Mud, "mud", "MUD, MUSH, MOO or MUCK"),
        (Kind::Bbs, "bbs", "BBS"),
        (
            Kind::App,
            "app",
            "App (game, chat, tool; over ssh, telnet or nc)",
        ),
        (Kind::Pubnix, "pubnix", "Pubnix / tilde server"),
        (Kind::Other, "other", "Something else"),
    ];
    let protocols: Vec<(Protocol, &str, &str)> = vec![
        (Protocol::Ssh, "ssh", "ssh"),
        (Protocol::Telnet, "telnet", "telnet"),
        (Protocol::TelnetTls, "telnet+tls", "telnet over TLS"),
        (Protocol::Tcp, "tcp", "raw TCP (nc)"),
    ];
    let accesses: Vec<(Access, &str, &str)> = vec![
        (Access::Open, "open", "Open: just connect"),
        (Access::Guest, "guest", "Guest login available"),
        (Access::Registration, "registration", "Account required"),
    ];
    let mu = v.multi_user.trim().to_ascii_lowercase();
    html! {
        form.appform method="post" action=(action) novalidate {
            (csrf)
            @if !errors.is_empty() {
                p.formerr role="alert" { "Some fields need a look; see below." }
            }
            (text_field(errors,"name", "Name", &v.name, "As the app calls itself.", true, 60))
            (select_field(errors, "kind", "Kind", &kinds, &v.kind, "What kind of thing it is."))
            (select_field(errors, "protocol", "Protocol", &protocols, &v.protocol, "How people connect."))
            (text_field(errors,"host", "Host", &v.host, "Hostname or IP address, e.g. aardmud.org.", true, 253))
            (text_field(errors,"port", "Port", &v.port, "Empty means the usual one: 22 for ssh, 23 for telnet, 992 for telnet over TLS. Raw TCP needs a port.", false, 5))
            (text_field(errors,"ssh_user", "SSH user", &v.ssh_user, "Only if people must log in as a specific user, e.g. guest or new. ssh only.", false, 32))
            (select_field(errors, "access", "Access", &accesses, &v.access, "What happens when someone connects."))
            fieldset.field #f-multi {
                legend { "Can several people use it together?" }
                label.check { input type="radio" name="multi_user" value="yes" checked[mu == "yes"]; " Yes" }
                label.check { input type="radio" name="multi_user" value="no" checked[mu == "no"]; " No, it's single-user" }
                span.help { "Leave unanswered for MUDs, BBSes and pubnixes (they're multi-user), and for raw TCP apps (single-user). Required for other apps and anything else." }
                (field_error(errors, "multi_user"))
            }
            div.field #f-kid {
                label.check {
                    input type="checkbox" name="uses_key_identity" value="1" checked[v.uses_key_identity];
                    " It uses the visitor's SSH key as their identity"
                }
                span.help { "ssh only. Then \"private connect\" leaves its command alone." }
                (field_error(errors, "uses_key_identity"))
            }
            (text_field(errors,"tagline", "Tagline", &v.tagline, "One line, up to 80 characters.", false, 80))
            div.field {
                label for="f-description" { "Description" }
                textarea id="f-description" name="description" rows="5" maxlength="1000" aria-describedby="help-description" { (v.description) }
                span.help id="help-description" { "Plain text, up to 1000 characters. A blank line starts a new paragraph." }
                (field_error(errors, "description"))
            }
            (text_field(errors,"homepage_url", "Website", &v.homepage_url, "https:// link.", false, 300))
            (text_field(errors,"source_url", "Source code", &v.source_url, "https:// link, if it's open source.", false, 300))
            (text_field(errors,"terminal_notes", "Terminal notes", &v.terminal_notes, "e.g. \"CP437, 80x25\" or \"UTF-8, 256 colors\".", false, 120))
            fieldset.field.tags {
                legend { "Tags" }
                @for t in TAGS {
                    label.check { input type="checkbox" name="tags" value=(t) checked[v.tags.iter().any(|x| x == t)]; " " (t) }
                }
                span.help { "Up to 4." }
                (field_error(errors, "tags"))
            }
            p.help { (crate::web::findability::CONSENT) }
            div.actions { button.btn type="submit" { (button) } }
        }
    }
}

pub fn submit_page(
    site: Site<'_>,
    v: &AppInput,
    errors: &[FieldError],
    notice: Option<Markup>,
) -> Response {
    let csrf = site.viewer.map(csrf_field).unwrap_or_default();
    let status = if errors.is_empty() && notice.is_none() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    html_page(
        site,
        status,
        "Submit an app",
        Some("/submit"),
        html! {
            h1 { "Submit an app" }
            p.lede2 {
                "Anything you can reach with a plain " code { "ssh" } " or " code { "telnet" }
                " that gives you something live. It's checked three times over about five "
                "minutes before it's listed."
            }
            @if let Some(n) = notice { div.notice role="alert" { (n) } }
            (app_form(v, errors, "/submit", &csrf, "Submit"))
        },
    )
}

/// Ownership facts and owner controls for the edit page (§9.3).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnerPanel {
    /// The verified owner's login.
    pub owner: Option<String>,
    /// How they verified (`apps.owner_method`).
    pub method: Option<String>,
    /// The viewer is the verified owner or an admin: show the controls.
    pub can_control: bool,
    /// A telnet app without MSSP data that hasn't opted out (M8): show the MSSP hint.
    pub mssp_hint: bool,
    /// The text preview shown now (D46); `None` also when an admin hid it.
    pub preview: Option<crate::db::preview::Shown>,
    /// "Now", for the preview's "captured 3 h ago".
    pub now: i64,
}

/// The owner's text preview controls (D46): what's shown now, screen capture on or off,
/// and pasting a preview of their own.
fn preview_controls(app: &App, panel: &OwnerPanel, csrf: &Markup) -> Markup {
    let capturable = matches!(
        app.protocol,
        Protocol::Telnet | Protocol::TelnetTls | Protocol::Tcp
    );
    let owner_set = panel.preview.as_ref().is_some_and(|p| p.owner);
    html! {
        section.owner #preview {
            h2 { "Text preview" }
            p.help {
                "What your app's first screen looks like, as text: shown in the list on hover, in the "
                "expanded row and on its page. Colours are kept; nothing else from the screen is stored."
            }
            @if app.preview_hidden {
                p.notice { "Hidden by an admin: no preview is shown for this listing." }
            }
            @if let Some(p) = &panel.preview {
                (crate::web::preview::block(p, panel.now))
            } @else if !app.preview_hidden {
                p { "No preview yet." }
            }
            dl.meta {
                @if capturable {
                    dt { "Screen capture" }
                    dd {
                        @if app.capture_opt_out {
                            "Off. "
                            (owner_button(&app.slug, csrf, "capture_on", "Turn capture on"))
                        } @else {
                            "On: at most once a day the crawler keeps the first screen it receives within 4 seconds. It never types or logs in. "
                            (owner_button(&app.slug, csrf, "capture_off", "Turn capture off"))
                        }
                        span.help { "Turning it off deletes the stored capture." }
                    }
                }
            }
            form.appform method="post" action={ "/a/" (app.slug) "/preview" } {
                (csrf)
                div.field {
                    label for="f-preview" { "Your own preview (shown instead of the capture)" }
                    textarea #f-preview name="text" rows="12" cols="80" spellcheck="false" maxlength="32768" {}
                    p.help { "One 80×25 screen. ANSI colour codes are kept (also written as \\e[ or ^[[); cursor movement is applied; everything else is removed." }
                }
                div.actions {
                    button.btn type="submit" name="action" value="save" { "Save preview" }
                    @if owner_set {
                        " " button.linkbtn.underline type="submit" name="action" value="remove" formnovalidate { "Remove my preview" }
                    }
                }
            }
        }
    }
}

/// One owner-control button: a small POST form.
fn owner_button(slug: &str, csrf: &Markup, action: &str, label: &str) -> Markup {
    html! {
        form.inline method="post" action={ "/a/" (slug) "/owner" } {
            (csrf)
            input type="hidden" name="action" value=(action);
            button.linkbtn.underline type="submit" { (label) }
        }
    }
}

fn owner_controls(app: &App, panel: &OwnerPanel, csrf: &Markup) -> Markup {
    let telnet = matches!(app.protocol, Protocol::Telnet | Protocol::TelnetTls);
    html! {
        section.owner #owner {
            h2 { "Owner settings" }
            dl.meta {
                @if matches!(app.state, State::Live | State::Dormant) {
                    dt { "Listing" }
                    dd {
                        @if app.state == State::Dormant {
                            "Dormant" @if app.dormant_by_owner { " (set by its owner)" } ". "
                            (owner_button(&app.slug, csrf, "live", "Set it live"))
                        } @else {
                            "Live. "
                            (owner_button(&app.slug, csrf, "dormant", "Set it dormant"))
                            span.help { "Dormant listings are left out of the default list. It stays dormant until you set it live." }
                        }
                    }
                }
                @if telnet {
                    dt { "Player counts" }
                    dd {
                        @if app.probe_opt_out {
                            "Off: the crawler doesn't ask for MSSP. "
                            (owner_button(&app.slug, csrf, "opt_in", "Turn MSSP back on"))
                        } @else {
                            "On: the crawler asks for MSSP. "
                            (owner_button(&app.slug, csrf, "opt_out", "Stop MSSP checks"))
                        }
                        span.help { "Liveness checks continue either way." }
                    }
                }
            }
            @if panel.mssp_hint {
                div.hint {
                    h3 { "Show live player counts" }
                    (crate::web::pages::about::mssp_hint())
                }
            }
            @if panel.owner.is_some() {
                form method="post" action={ "/a/" (app.slug) "/owner" } {
                    (csrf)
                    input type="hidden" name="action" value="release";
                    p {
                        "Releasing ownership removes the verified mark; anyone can claim the listing again. "
                        button.linkbtn.underline type="submit" { "Release ownership" }
                    }
                }
            }
            form.danger method="post" action={ "/a/" (app.slug) "/owner" } {
                (csrf)
                input type="hidden" name="action" value="delete";
                p { "Deleting removes the listing, its likes and its history." }
                label.check { input type="checkbox" name="confirm" value="yes" required; " Delete this listing" }
                div.actions { button.btn.btn-danger type="submit" { "Delete listing" } }
            }
        }
        (preview_controls(app, panel, csrf))
    }
}

pub fn edit_page(
    site: Site<'_>,
    app: &App,
    v: &AppInput,
    errors: &[FieldError],
    notice: Option<Markup>,
    panel: &OwnerPanel,
) -> Response {
    let csrf = site.viewer.map(csrf_field).unwrap_or_default();
    let status = if errors.is_empty() && notice.is_none() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let button = if app.state == State::Rejected {
        "Save and resubmit"
    } else {
        "Save"
    };
    html_page(
        site,
        status,
        &format!("Edit {}", app.name),
        None,
        html! {
            h1 { "Edit " (app.name) }
            p.lede2 {
                @if app.state == State::Rejected {
                    "Saving starts a new verification round."
                } @else {
                    "Changing the host, port or protocol starts a new verification round."
                }
            }
            @if let Some(owner) = &panel.owner {
                p {
                    "Verified owner: @" (owner)
                    @if let Some(m) = &panel.method { " (" (m) ")" }
                    ". " a href={ "/a/" (app.slug) "/claim" } { "Verification" }
                }
                p.notice role="note" {
                    "Changing the host, port or protocol? Publish your verification on the new "
                    "address first, or you'll lose verified ownership."
                }
            }
            @if let Some(n) = notice { div.notice role="alert" { (n) } }
            (app_form(v, errors, &format!("/a/{}/edit", app.slug), &csrf, button))
            // D42: only public listings have a meaningful badge (others show "not listed").
            @if matches!(app.state, State::Live | State::Dormant) {
                (crate::web::badge::section(site.base_url, &app.slug, None))
            }
            @if panel.can_control { (owner_controls(app, panel, &csrf)) }
        },
    )
}

/// After an endpoint change without the owner's verification on the new address (point 6).
pub fn ownership_lost_page(site: Site<'_>, slug: &str, id: i64) -> Response {
    html_page(
        site,
        StatusCode::OK,
        "Saved; ownership released",
        None,
        html! {
            h1 { "Saved; ownership released" }
            p {
                "Your verification wasn't found on the new address, so the listing no longer has a "
                "verified owner. It's being checked at the new address now."
            }
            p {
                "Publish your token on the new address, then claim the listing again: "
                a href={ "/a/" (slug) "/claim" } { "claim it" } "."
            }
            p.quiet { a href={ "/submissions/" (id) } { "See the verification status" } }
        },
    )
}

/// An app's fields as form values (for the edit form).
pub fn input_from(app: &App, tags: Vec<String>) -> AppInput {
    AppInput {
        name: app.name.clone(),
        kind: app.kind.as_str().into(),
        protocol: app.protocol.as_str().into(),
        host: app.host.clone(),
        port: app.port.to_string(),
        access: app.access.as_str().into(),
        ssh_user: app.ssh_user.clone().unwrap_or_default(),
        tagline: app.tagline.clone().unwrap_or_default(),
        description: app.description.clone().unwrap_or_default(),
        homepage_url: app.homepage_url.clone().unwrap_or_default(),
        source_url: app.source_url.clone().unwrap_or_default(),
        terminal_notes: app.terminal_notes.clone().unwrap_or_default(),
        tags,
        multi_user: if app.multi_user { "yes" } else { "no" }.into(),
        uses_key_identity: app.uses_key_identity,
    }
}

// ---- Verification status (§8 step 5) -------------------------------------------------------

fn endpoint(app: &App) -> String {
    let p = app.port;
    match app.protocol {
        Protocol::Ssh if p == 22 => app.host.clone(),
        Protocol::Telnet if p == 23 => app.host.clone(),
        _ => format!("{}:{p}", app.host),
    }
}

pub fn status_page(
    site: Site<'_>,
    app: &App,
    checks: &[CheckRow],
    may_edit: bool,
    now: i64,
) -> Response {
    let passed = checks.iter().filter(|c| c.ok).count();
    html_page(
        site,
        StatusCode::OK,
        &format!("{}: verification", app.name),
        None,
        html! {
            h1 { (app.name) }
            p.lede2 { (app.protocol.as_str()) " " code { (endpoint(app)) } }
            div #vstatus data-app=(app.id) data-state=(app.state.as_str()) data-checks=(checks.len()) {
                @match app.state {
                    State::Verifying => {
                        p.st-word { "Verifying" }
                        p { (passed) " of " (VERIFY_CHECKS) " checks passed (" (VERIFY_NEEDED) " needed). Checks run about two minutes apart; this page updates by itself." }
                    }
                    State::Live | State::Dormant => {
                        p.st-word { "Live" }
                        p { "It passed and is listed. " a href={ "/a/" (app.slug) } { "View it" } "." }
                    }
                    State::Rejected => {
                        p.st-word { "Not listed" }
                        p { (app.state_reason.as_deref().unwrap_or("The checks failed.")) }
                        @if may_edit {
                            p { a href={ "/a/" (app.slug) "/edit" } { "Edit and resubmit" } }
                        }
                    }
                    State::Hidden => {
                        p.st-word { "Hidden" }
                        p { "An admin has hidden this listing." @if let Some(r) = &app.state_reason { " " (r) } }
                    }
                }
                ol.checks {
                    @for i in 0..VERIFY_CHECKS {
                        li {
                            span.ck { "Check " (i + 1) }
                            @match checks.get(i) {
                                Some(c) if c.ok => { span.ok { "passed" } " " (time(c.checked_at, now)) }
                                Some(c) => { span.bad { "failed" } ": " (check_failure(c.error_kind)) " " (time(c.checked_at, now)) }
                                None if app.state == State::Verifying => { span.quiet { "waiting" } }
                                None => { span.quiet { "not needed" } }
                            }
                        }
                    }
                }
            }
            p.quiet {
                @if may_edit && app.state != State::Rejected { a href={ "/a/" (app.slug) "/edit" } { "Edit" } " · " }
                a href="/me" { "Your submissions" }
            }
        },
    )
}

/// `/a/<slug>` for an app that isn't public yet, seen by its submitter or an admin.
pub fn not_public(site: Site<'_>, app: &App) -> Response {
    html_page(
        site,
        StatusCode::OK,
        &app.name,
        None,
        html! {
            h1 { (app.name) }
            p.notice {
                "Only you can see this: the listing isn't public. It's "
                (match app.state { State::Verifying => "being verified", State::Rejected => "not listed (the checks failed)", _ => "hidden by an admin" })
                "."
                @if app.state == State::Hidden {
                    @if let Some(r) = &app.state_reason { " Reason: " (r) }
                }
                " " a href={ "/submissions/" (app.id) } { "See its status" } "."
            }
        },
    )
}

// ---- /me ------------------------------------------------------------------------------------

fn state_word(s: State) -> &'static str {
    match s {
        State::Verifying => "verifying",
        State::Live => "live",
        State::Rejected => "not listed",
        State::Dormant => "dormant",
        State::Hidden => "hidden",
    }
}

/// Everything `/me` shows.
#[derive(Debug, Clone, Default)]
pub struct MeData {
    pub submissions: Vec<AppRef>,
    pub likes: Vec<AppRef>,
    /// Apps the user is the verified owner of.
    pub owned: Vec<AppRef>,
    /// Claims started but not verified yet.
    pub open_claims: Vec<AppRef>,
    /// Pending transfers of the user's apps to someone else (§9.3: shown on their `/me`).
    pub transfers_away: Vec<Transfer>,
    /// Pending transfers to the user.
    pub transfers_to: Vec<Transfer>,
}

pub fn me_page(site: Site<'_>, d: &MeData, now: i64) -> Response {
    let Some(user) = site.viewer else {
        return login_needed(site, "see your account", "/me");
    };
    let (submissions, likes) = (&d.submissions, &d.likes);
    html_page(
        site,
        StatusCode::OK,
        &format!("@{}", user.login),
        None,
        html! {
            h1 { "@" (user.login) }
            @for t in &d.transfers_away {
                div.notice role="alert" {
                    p {
                        strong { "Ownership transfer pending: " } a href={ "/a/" (t.slug) } { (t.name) }
                        ". @" (t.claimant) " verified a claim, and your own verification is no "
                        "longer published. The listing moves to them in " (span(t.until - now))
                        " unless you publish your record again and press Verify on "
                        a href={ "/a/" (t.slug) "/claim" } { "the claim page" } "."
                    }
                }
            }
            @if !d.owned.is_empty() {
                section {
                    h2 { "Your listings" }
                    ul.mylist {
                        @for a in &d.owned {
                            li {
                                a href={ "/a/" (a.slug) } { (a.name) }
                                " " span.quiet { (state_word(a.state)) " · verified owner · " }
                                a href={ "/a/" (a.slug) "/edit" } { "Edit" }
                                @if a.state == State::Hidden {
                                    @if let Some(r) = &a.state_reason { " " span.quiet { "Hidden by an admin: " (r) } }
                                }
                            }
                        }
                    }
                }
            }
            @if !d.transfers_to.is_empty() || !d.open_claims.is_empty() {
                section {
                    h2 { "Your claims" }
                    ul.mylist {
                        @for t in &d.transfers_to {
                            li {
                                a href={ "/a/" (t.slug) "/claim" } { (t.name) }
                                " " span.quiet { "transfer to you pending · completes in " (span(t.until - now)) }
                            }
                        }
                        @for a in &d.open_claims {
                            li {
                                a href={ "/a/" (a.slug) "/claim" } { (a.name) }
                                " " span.quiet { "not verified yet · started " (time(a.created_at, now)) }
                            }
                        }
                    }
                }
            }
            section {
                h2 { "Your submissions" }
                @if submissions.is_empty() {
                    p.quiet { "None yet. " a href="/submit" { "Submit an app" } "." }
                } @else {
                    ul.mylist {
                        @for a in submissions {
                            li {
                                @if matches!(a.state, State::Live | State::Dormant) {
                                    a href={ "/a/" (a.slug) } { (a.name) }
                                } @else {
                                    a href={ "/submissions/" (a.id) } { (a.name) }
                                }
                                " " span.quiet { (state_word(a.state)) " · submitted " (time(a.created_at, now)) }
                            }
                        }
                    }
                }
            }
            section {
                h2 { "Likes" }
                @if likes.is_empty() {
                    p.quiet { "None yet." }
                } @else {
                    ul.mylist {
                        @for a in likes { li { a href={ "/a/" (a.slug) } { (a.name) } } }
                    }
                }
            }
            section {
                h2 { "Account" }
                p {
                    "Logged in with GitHub as @" (user.login) ". We store your GitHub id, login and "
                    "account creation date, your likes, your submissions and your claims."
                }
                form method="post" action="/logout" {
                    (csrf_field(user))
                    p { button.linkbtn.underline type="submit" { "Log out" } }
                }
                form.danger method="post" action="/me/delete" {
                    (csrf_field(user))
                    p {
                        "Deleting your account removes it, your likes, claims and sessions. Apps you "
                        "submitted stay listed without your name; apps you own lose their verified owner."
                    }
                    label.check { input type="checkbox" name="confirm" value="yes" required; " I want to delete my account" }
                    div.actions { button.btn.btn-danger type="submit" { "Delete account" } }
                }
            }
        },
    )
}
