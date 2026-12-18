//! Text previews on the web (D46): the preview block (expanded row, app page, hover panel)
//! and `/a/<slug>/preview`, the fragment the hover panel loads. Previews are never part of
//! the list HTML, the export or the history data (they're the operators' content, not
//! CC BY).

use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use maud::{Markup, html};

use super::{AppState, auth, rate_limit, server_error};
use crate::db::preview::Shown;
use crate::domain::now;
use crate::domain::text::{ago, rfc3339, utc_stamp};

/// The preview with a quiet caption saying where it came from.
pub fn block(s: &Shown, now: i64) -> Markup {
    html! {
        figure.tpv {
            figcaption.tp-cap {
                "Preview · "
                @if s.owner {
                    "from the owner"
                } @else {
                    "first screen, captured "
                    time datetime=(rfc3339(s.updated_at)) title=(utc_stamp(s.updated_at)) { (ago(s.updated_at, now)) }
                }
            }
            div.tp-box { (s.preview.html()) }
        }
    }
}

/// `/a/<slug>/preview`: the preview block alone, for the list's hover panel. 204 when a
/// public app has no preview (or it's hidden), 404 when the slug isn't a public listing.
/// Same for everyone: cached publicly for 5 minutes. Rate-limited per IP.
pub async fn fragment(
    State(state): State<AppState>,
    auth::ClientIp(ip): auth::ClientIp,
    Path(slug): Path<String>,
) -> Response {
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
    let public = match state.listing(now).await {
        Ok(rows) => rows.iter().any(|r| r.slug == slug),
        Err(e) => return server_error("loading listing for a preview", e),
    };
    if !public {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    }
    let shown = if state.config.dev_fake_data.is_some() {
        Ok(crate::dev_fixture::preview(&slug, now))
    } else {
        crate::db::preview::shown_by_slug(&state.pool, &slug).await
    };
    let cache = [(header::CACHE_CONTROL, "public, max-age=300")];
    match shown {
        Ok(Some(s)) => (
            cache,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            block(&s, now).into_string(),
        )
            .into_response(),
        Ok(None) => (StatusCode::NO_CONTENT, cache).into_response(),
        Err(e) => server_error("loading a preview", e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    #[test]
    fn snapshot_previews() {
        // A MUD login drawn with cursor positioning (16 colours), a BBS menu in CP437
        // (captured), and an owner's preview in 256 colours and truecolor.
        for slug in ["glasswater-shores", "qsl-board", "orbital-decay"] {
            let s = crate::dev_fixture::preview(slug, NOW).unwrap();
            insta::assert_snapshot!(format!("preview_{slug}"), block(&s, NOW).into_string());
        }
    }

    #[test]
    fn the_terminal_gets_plain_ascii() {
        let rows = crate::dev_fixture::rows(NOW, 0);
        let qsl = rows.iter().find(|r| r.slug == "qsl-board").unwrap();
        let d = crate::dev_fixture::detail(&qsl.slug, NOW, 0).unwrap();
        let v = crate::term::render::details(&d, 80, NOW, "https://tty.directory");
        let text = v.lines.join("\n");
        assert!(text.contains("Preview (first screen, captured):"), "{text}");
        assert!(text.contains("+----"), "box drawing as ASCII: {text}");
        assert!(text.contains("|  QSL BOARD"), "{text}");
        assert!(
            text.chars().all(|c| c == '\n' || (' '..='~').contains(&c)),
            "ASCII only"
        );
        // A 60-column terminal (the narrowest the details view lays out for): the 80-column
        // preview is cut to the width.
        let v = crate::term::render::details(&d, 60, NOW, "https://tty.directory");
        let start = v
            .lines
            .iter()
            .position(|l| l.starts_with("Preview ("))
            .unwrap();
        let block: Vec<&String> = v.lines[start + 1..]
            .iter()
            .take_while(|l| !l.is_empty())
            .collect();
        assert!(block.len() >= 7, "{block:?}");
        assert!(block.iter().all(|l| l.chars().count() < 60), "{block:?}");
    }
}
