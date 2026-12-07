//! `/a/<slug>/claim` (SPEC §9.1): the token, the methods that apply with copy-paste
//! instructions, a Verify button, and what the last check found.

use axum::http::StatusCode;
use axum::response::Response;
use maud::{Markup, html};

use super::account::{html_page, time};
use super::layout::{Site, csrf_field};
use crate::claims::ownership::Verified;
use crate::claims::{
    DNS_LABEL, MSSP_VAR, MethodResult, Report, WELL_KNOWN_PATH, applicable, token_line,
};
use crate::db::apps::App;
use crate::db::claims::Claim;
use crate::domain::text::span;
use crate::domain::{ClaimMethod, Protocol};

fn method_name(m: ClaimMethod) -> &'static str {
    match m {
        ClaimMethod::Dns => "DNS TXT record",
        ClaimMethod::Https => "File on your website",
        ClaimMethod::Mssp => "MSSP variable",
        ClaimMethod::SshBanner => "SSH pre-login banner",
        ClaimMethod::SshIdent => "SSH identification line",
    }
}

/// Copy-paste instructions for one method (§9.2). The full token line is shown for every
/// method (your point 5).
fn instructions(m: ClaimMethod, app: &App, line: &str) -> Markup {
    let tok = html! { code.tok { (line) } };
    match m {
        ClaimMethod::Dns => html! {
            p { "Add a TXT record at " code.tok { (DNS_LABEL) "." (app.host) } " with this value:" }
            p { (tok) }
            p.help { "Other TXT records there are fine. DNS changes can take a while to show up." }
        },
        ClaimMethod::Https => html! {
            p { "Serve a text file at " code.tok { "https://" (app.host) (WELL_KNOWN_PATH) } " with this line in it:" }
            p { (tok) }
            p.help { "Port 443 with a valid certificate. Redirects are followed only to the same site over HTTPS, at most twice. 16 KB at most." }
        },
        ClaimMethod::Mssp => html! {
            p { "Add the MSSP variable " code { (MSSP_VAR) } " with this value:" }
            p { (tok) }
            p.help { "The token alone, without " code { "tty-directory-verify=" } ", works too." }
        },
        ClaimMethod::SshBanner => html! {
            p { "Put this line in your SSH server's pre-login banner (OpenSSH: the file named by " code { "Banner" } " in sshd_config):" }
            p { (tok) }
            p.help { "To read the banner we try " code { "none" } " authentication only. No password or key is ever sent." }
        },
        ClaimMethod::SshIdent => html! {
            p { "Make your server's identification line end with the token as its comment:" }
            p { code.tok { "SSH-2.0-<software> " (line) } }
            p.help { "Few servers let you change this; the banner is usually easier." }
        },
    }
}

fn result_list(report: &Report) -> Markup {
    html! {
        dl.found {
            @for r in &report.results { (result_item(r)) }
        }
    }
}

fn result_item(r: &MethodResult) -> Markup {
    html! {
        dt { (method_name(r.method)) }
        dd {
            @if r.found { span.ok { "Found." } } @else { span.bad { "Not found." } }
            " " (r.note)
        }
    }
}

/// What the last Verify did, as the page's notice.
fn outcome_notice(o: &Verified, now: i64) -> Markup {
    match o {
        Verified::Owner { method, .. } => html! {
            div.notice role="status" {
                p { strong { "Verified." } " You're the verified owner of this listing (" (method_name(*method)) ")." }
                p { "Keep the record published to keep your listing protected." }
            }
        },
        Verified::Pending { until, .. } => html! {
            div.notice role="status" {
                p {
                    strong { "Verified, transfer pending." }
                    " This listing has another verified owner whose verification is no longer published. "
                    "It moves to you in " (span(until - now)) " unless they publish theirs again or an admin stops it."
                }
                p { "Keep your record published: it's checked again before the transfer completes." }
            }
        },
        Verified::ActiveOwner { .. } => html! {
            div.notice role="alert" {
                p { strong { "Not transferred." } " This listing's current owner's verification is still active." }
            }
        },
        Verified::NotFound { .. } => html! {
            div.notice role="alert" {
                p { strong { "Not verified yet." } " None of the methods found your token. What each one saw is below." }
            }
        },
        Verified::NoClaim => html! {
            div.notice role="alert" { p { "Your token expired. Here's a new one." } }
        },
    }
}

fn outcome_report(o: &Verified) -> Option<&Report> {
    match o {
        Verified::Owner { report, .. }
        | Verified::Pending { report, .. }
        | Verified::ActiveOwner { report }
        | Verified::NotFound { report } => Some(report),
        Verified::NoClaim => None,
    }
}

/// Context for the claim page.
pub struct ClaimView<'a> {
    pub app: &'a App,
    pub claim: &'a Claim,
    /// The viewer is the verified owner.
    pub is_owner: bool,
    /// The verified owner's login (someone else, or the viewer).
    pub owner_login: Option<&'a str>,
    pub outcome: Option<&'a Verified>,
    pub now: i64,
}

pub fn claim_page(site: Site<'_>, v: &ClaimView<'_>) -> Response {
    let app = v.app;
    let line = token_line(&v.claim.token);
    let methods = applicable(app.protocol, &app.host);
    let csrf = site.viewer.map(csrf_field).unwrap_or_default();
    let status = match v.outcome {
        Some(Verified::NotFound { .. } | Verified::ActiveOwner { .. }) => {
            StatusCode::UNPROCESSABLE_ENTITY
        }
        _ => StatusCode::OK,
    };
    html_page(
        site,
        status,
        &format!("Claim {}", app.name),
        None,
        html! {
            h1 { "Claim " (app.name) }
            p.lede2 {
                "Prove you run " code { (app.host) @if !default_port(app) { ":" (app.port) } }
                " by publishing a token where only its operator can, then press Verify. "
                "Verified owners can edit the listing and its settings."
            }
            @if let Some(o) = v.outcome { (outcome_notice(o, v.now)) }
            @if v.is_owner {
                p { "You're the verified owner. Pressing Verify checks your record again." }
            } @else if let Some(owner) = v.owner_login {
                p {
                    "This listing has a verified owner, @" (owner) ". A successful claim is refused "
                    "while their verification is still published; if it isn't, the listing moves "
                    "to you after 72 hours unless they publish it again."
                }
            }
            @if let Some(until) = v.claim.pending_transfer_until {
                p { "A transfer to you is pending: it completes in " (span(until - v.now)) "." }
            }
            section {
                h2 { "Your token" }
                p { code.tok { (line) } }
                p.help {
                    @if v.claim.verified_at.is_some() {
                        "It stays valid for as long as you own the listing."
                    } @else {
                        "It's for you and this listing only, and valid for another "
                        (span(v.claim.expires_at - v.now)) "."
                    }
                }
            }
            section {
                h2 { "Publish it with one of these" }
                ol.methods {
                    @for m in &methods {
                        li {
                            h3 { (method_name(*m)) @if *m == ClaimMethod::Dns { span.quiet { " (recommended)" } } }
                            (instructions(*m, app, &line))
                        }
                    }
                }
                p.help {
                    "Text in a login screen, MOTD, one-liner or other in-band text doesn't count: "
                    "anyone could put it there."
                }
            }
            form method="post" action={ "/a/" (app.slug) "/claim" } {
                (csrf)
                div.actions { button.btn type="submit" { "Verify" } }
            }
            @if let Some(r) = v.outcome.and_then(outcome_report) {
                section {
                    h2 { "What the check found" }
                    (result_list(r))
                }
            }
            p.quiet {
                a href={ "/a/" (app.slug) } { "Back to " (app.name) }
                " · started " (time(v.claim.created_at, v.now))
            }
        },
    )
}

fn default_port(app: &App) -> bool {
    app.protocol.default_port().map(i64::from) == Some(app.port)
        && matches!(app.protocol, Protocol::Ssh | Protocol::Telnet)
}
