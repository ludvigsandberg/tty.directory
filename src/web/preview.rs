//! Greeting previews on the web (D46, 0.3.0): the preview block (expanded row, app page,
//! hover popup), `/previews.json` (every shown preview at once, fetched after the list
//! loads so the hover popup never waits for the network), and the app page's greeting
//! history. Previews are the operators' content, not CC BY: never in the list HTML, the
//! export or the feeds.

use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use maud::{Markup, html};

use super::{AppState, auth, rate_limit, server_error};
use crate::db::greeting::Version;
use crate::db::preview::Shown;
use crate::domain::now;
use crate::domain::text::{ago, rfc3339, utc_stamp, ymd};
use crate::preview::Preview;

/// The preview with a quiet caption saying when it was captured.
pub fn block(s: &Shown, now: i64) -> Markup {
    html! {
        figure.tpv {
            figcaption.tp-cap {
                "Greeting · first screen, captured "
                time datetime=(rfc3339(s.updated_at)) title=(utc_stamp(s.updated_at)) { (ago(s.updated_at, now)) }
            }
            div.tp-box { (s.preview.html()) }
        }
    }
}

/// A past greeting from the history, in the same preview component.
fn version_block(v: &Version, p: &Preview) -> Markup {
    html! {
        figure.tpv {
            figcaption.tp-cap { "Greeting · " (period(v)) }
            div.tp-box { (p.html()) }
        }
    }
}

fn period(v: &Version) -> String {
    let (a, b) = (ymd(v.first_seen), ymd(v.last_seen));
    if a == b { a } else { format!("{a} → {b}") }
}

/// The app page's "Greeting history" (0.3.0): every version, newest first, as links that
/// show that screen (`?greeting=<id>`, works without JS); the selected one (or the newest)
/// below, in the preview component. Nothing when there is no history (or it's hidden).
pub fn history(slug: &str, versions: &[Version], selected: Option<(&Version, &Preview)>) -> Markup {
    html! {
        @if !versions.is_empty() {
            section.greetings #greetings aria-label="Greeting history" {
                h2 { "Greeting history" }
                ul.mylist {
                    @for v in versions {
                        @let current = selected.is_some_and(|(s, _)| s.id == v.id);
                        li {
                            a href={ "/a/" (slug) "?greeting=" (v.id) "#greetings" }
                                aria-current=[current.then_some("true")] { (period(v)) }
                            " "
                            span.quiet { "· seen " (v.times_seen) (if v.times_seen == 1 { " time" } else { " times" }) }
                        }
                    }
                }
                @if let Some((v, p)) = selected { (version_block(v, p)) }
            }
        }
    }
}

/// `/previews.json`: `{slug: html}` for every public listing with a shown preview, so the
/// list's hover popup can show one the moment the pointer enters a row (one request per
/// page, after it loads; desktop only). The same for everyone: cached publicly for
/// 5 minutes. Rate-limited per IP.
pub async fn bundle(State(state): State<AppState>, auth::ClientIp(ip): auth::ClientIp) -> Response {
    if let Err(r) = state
        .limiter
        .check(rate_limit::Action::Preview, ip, state.rate_now())
    {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, r.0.to_string())],
            "Too many preview requests; try again later.",
        )
            .into_response();
    }
    let now = now();
    let rows = match state.listing(now).await {
        Ok(rows) => rows,
        Err(e) => return server_error("loading listing for previews", e),
    };
    let public: std::collections::HashSet<&str> = rows.iter().map(|r| r.slug.as_str()).collect();
    let all = if state.config.dev_fake_data.is_some() {
        Ok(rows
            .iter()
            .filter_map(|r| crate::dev_fixture::preview(&r.slug, now).map(|s| (r.slug.clone(), s)))
            .collect())
    } else {
        crate::db::preview::all_shown(&state.pool).await
    };
    match all {
        Ok(all) => {
            let map: serde_json::Map<String, serde_json::Value> = all
                .into_iter()
                .filter(|(slug, _)| public.contains(slug.as_str()))
                .map(|(slug, s)| (slug, block(&s, now).into_string().into()))
                .collect();
            (
                [
                    (header::CONTENT_TYPE, "application/json"),
                    (header::CACHE_CONTROL, "public, max-age=300"),
                ],
                serde_json::Value::Object(map).to_string(),
            )
                .into_response()
        }
        Err(e) => server_error("loading previews", e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    #[test]
    fn snapshot_previews() {
        // A MUD login drawn with cursor positioning (16 colours), a BBS menu in CP437, and
        // a screen in 256 colours and truecolor.
        for slug in ["glasswater-shores", "qsl-board", "orbital-decay"] {
            let s = crate::dev_fixture::preview(slug, NOW).unwrap();
            insta::assert_snapshot!(format!("preview_{slug}"), block(&s, NOW).into_string());
        }
    }

    #[test]
    fn history_lists_versions_newest_first_as_links() {
        let vs = crate::dev_fixture::greeting_versions("glasswater-shores", NOW);
        let p = crate::dev_fixture::preview("glasswater-shores", NOW)
            .unwrap()
            .preview;
        let html = history("glasswater-shores", &vs, Some((&vs[1], &p))).into_string();
        let hrefs: Vec<&str> = html
            .split("href=\"")
            .skip(1)
            .map(|s| &s[..s.find('"').unwrap()])
            .collect();
        assert_eq!(hrefs.len(), 3);
        assert!(hrefs[0].ends_with(&format!("?greeting={}#greetings", vs[0].id)));
        assert!(html.contains("aria-current=\"true\""));
        assert!(html.contains(" → "), "first seen → last seen");
        assert!(html.contains("<figure class=\"tpv\">"));
        assert!(history("x", &[], None).into_string().is_empty());
    }
}
