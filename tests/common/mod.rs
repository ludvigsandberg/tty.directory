//! Shared helpers for web tests.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, Response};
use http_body_util::BodyExt;
use tower::ServiceExt;

use ttyd::config::Config;
use ttyd::db::{self, OpenMode};
use ttyd::web::{AppState, assets::Assets, router};

pub struct TestApp {
    pub router: Router,
    pub _dir: tempfile::TempDir,
}

pub async fn app(env: &[(&str, &str)], assets: Assets) -> TestApp {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.sqlite");
    let pool = db::open(&path, OpenMode::Create).await.unwrap();
    db::migrate(&pool).await.unwrap();
    let map: HashMap<String, String> = env
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let config = Config::from_lookup(|k| map.get(k).cloned()).unwrap();
    let state = AppState::new(pool, Arc::new(config), Arc::new(assets), None);
    TestApp {
        router: router(state),
        _dir: dir,
    }
}

/// A real (empty, migrated) database and the app on it, for tests that insert rows.
pub async fn app_with_pool() -> (TestApp, sqlx::SqlitePool) {
    let dir = tempfile::tempdir().unwrap();
    let pool = db::open(&dir.path().join("t.sqlite"), OpenMode::Create)
        .await
        .unwrap();
    db::migrate(&pool).await.unwrap();
    let config = Config::from_lookup(|_| None).unwrap();
    let state = AppState::new(
        pool.clone(),
        Arc::new(config),
        Arc::new(Assets::embedded()),
        None,
    );
    (
        TestApp {
            router: router(state),
            _dir: dir,
        },
        pool,
    )
}

pub async fn fake_app() -> TestApp {
    app(&[("TTYD_DEV_FAKE_DATA", "1")], Assets::embedded()).await
}

pub async fn get_bytes(
    app: &TestApp,
    uri: &str,
    headers: &[(&str, &str)],
) -> (Response<Body>, Vec<u8>) {
    let mut req = Request::builder().uri(uri);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = app
        .router
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let (parts, body) = resp.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes().to_vec();
    (Response::from_parts(parts, Body::empty()), bytes)
}

pub async fn get(app: &TestApp, uri: &str, headers: &[(&str, &str)]) -> (Response<Body>, String) {
    let (resp, bytes) = get_bytes(app, uri, headers).await;
    (resp, String::from_utf8_lossy(&bytes).into_owned())
}

/// Slugs of `<li class="row" ...>` elements in document order, with their hidden flag.
pub fn rows(html: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    for chunk in html.split("<li ").skip(1) {
        let tag = &chunk[..chunk.find('>').unwrap()];
        if !tag.contains("class=\"row\"") {
            continue;
        }
        let slug = attr(tag, "data-slug").unwrap();
        let hidden = tag.split_whitespace().any(|t| t == "hidden");
        out.push((slug, hidden));
    }
    out
}

pub fn visible(html: &str) -> Vec<String> {
    rows(html)
        .into_iter()
        .filter(|(_, h)| !h)
        .map(|(s, _)| s)
        .collect()
}

pub fn attr(tag: &str, name: &str) -> Option<String> {
    let start = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    let end = start + tag[start..].find('"')?;
    Some(tag[start..end].to_string())
}
