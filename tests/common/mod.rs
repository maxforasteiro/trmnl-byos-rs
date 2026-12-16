//! Shared integration-test harness: an in-memory, migrated app. Use `TestApp::new()` (empty DB) or
//! `TestApp::seeded()` (with the embedded palettes/models).

#![allow(dead_code)]

use axum::{
    Router,
    body::Body,
    http::{Request, Response, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::Value;
use sqlx::SqlitePool;
use tower::ServiceExt;
use trmnl_byos::{app, config::Config, db, state::AppState};

pub struct TestApp {
    pub state: AppState,
    pub router: Router,
}

impl TestApp {
    pub async fn new() -> Self {
        let pool = db::memory().await.expect("memory db");
        let state = AppState::new(pool, Config::for_test());
        Self { router: app(state.clone()), state }
    }

    pub async fn seeded() -> Self {
        let t = Self::new().await;
        db::seed_embedded(&t.state.db).await.expect("seed");
        t
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.state.db
    }

    pub async fn send(&self, req: Request<Body>) -> Response<Body> {
        self.router.clone().oneshot(req).await.expect("infallible")
    }

    pub async fn get(&self, uri: &str) -> Response<Body> {
        self.send(Request::get(uri).body(Body::empty()).unwrap()).await
    }

    /// JSON request with an optional `Authorization` header value.
    pub async fn json(&self, method: &str, uri: &str, auth: Option<&str>, body: Value) -> Response<Body> {
        let mut b = Request::builder().method(method).uri(uri).header("content-type", "application/json");
        if let Some(a) = auth {
            b = b.header("authorization", a);
        }
        self.send(b.body(Body::from(body.to_string())).unwrap()).await
    }
}

pub async fn body_string(res: Response<Body>) -> String {
    String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap()
}

pub async fn body_json(res: Response<Body>) -> Value {
    serde_json::from_str(&body_string(res).await).unwrap()
}

pub fn assert_status(res: &Response<Body>, status: StatusCode) {
    assert_eq!(res.status(), status);
}

/// Serve `router` on an ephemeral localhost port; returns `http://127.0.0.1:<port>`.
pub async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

/// `TestApp` whose `public_root`, `fonts_root` and `sensors_path` live in `dir`.
pub async fn app_in(dir: &std::path::Path) -> TestApp {
    let pool = db::memory().await.expect("memory db");
    let mut config = Config::for_test();
    config.public_root = dir.join("public");
    config.fonts_root = dir.join("fonts");
    config.sensors_path = dir.join("sensors.json");
    let state = AppState::new(pool, config);
    TestApp { router: app(state.clone()), state }
}
