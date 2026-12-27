//! Greeting previews on the web (D46, 0.3.0): the preview block (expanded row, app page,
//! hover popup) and `/previews.json` (every shown preview at once, fetched after the list
//! loads so the hover popup never waits for the network). Previews are the operators'
//! content, not CC BY: never in the list HTML, the export or the feeds.

use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use maud::{Markup, html};

use super::{AppState, auth, rate_limit, server_error};
use crate::db::preview::Shown;
use crate::domain::now;
use crate::domain::text::{ago, rfc3339, utc_stamp, ymd};

/// The app page and expanded row (0.3.6): the screen, then one dim caption line below it:
/// when it was captured, or for a dormant listing the date it was last seen (D47).
pub fn block(s: &Shown, now: i64) -> Markup {
    html! {
        figure.tpv {
            div.tp-box { (s.preview.html()) }
            figcaption.tp-cap {
                @if s.dormant {
                    "Last seen "
                    time datetime=(rfc3339(s.updated_at)) title=(utc_stamp(s.updated_at)) { (ymd(s.updated_at)) }
                } @else {
                    "Captured "
                    time datetime=(rfc3339(s.updated_at)) title=(utc_stamp(s.updated_at)) { (ago(s.updated_at, now)) }
                }
            }
        }
    }
}

/// The hover popup (0.3.6): the screen alone.
pub fn screen(s: &Shown) -> Markup {
    s.preview.html()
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
                .map(|(slug, s)| (slug, screen(&s).into_string().into()))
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
    fn a_dormant_listing_shows_the_date_last_seen() {
        let mut s = crate::dev_fixture::preview("glasswater-shores", NOW).unwrap();
        s.dormant = true;
        s.updated_at = NOW - 19 * 86400;
        let html = block(&s, NOW).into_string();
        assert!(html.contains("tp-cap\">Last seen <time"), "{html}");
        assert!(html.contains(&format!(">{}</time>", ymd(NOW - 19 * 86400))));
        assert!(!html.contains("Captured"));
    }
}
