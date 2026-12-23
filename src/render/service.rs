//! Standalone renderer: browserless-style `POST /screenshot` served in front of the local Chrome CLI capture.
use std::{path::PathBuf, sync::Arc, time::Duration};

use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use tokio::sync::Semaphore;

use super::{
    chromium::{self, Target},
    screenshot::valid_url,
};

pub const MAX_BODY: usize = 5 * 1024 * 1024;
pub const MAX_DIM: u32 = 4096;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(70);

pub struct Settings {
    pub bin: PathBuf,
    pub default_timeout: u64,
    pub concurrency: usize,
}

struct Shared {
    settings: Settings,
    permits: Semaphore,
}

#[derive(Deserialize)]
struct Viewport {
    width: u32,
    height: u32,
}

#[derive(Deserialize)]
struct Req {
    viewport: Viewport,
    html: Option<String>,
    url: Option<String>,
}

pub fn router(settings: Settings) -> Router {
    let shared = Arc::new(Shared { permits: Semaphore::new(settings.concurrency.max(1)), settings });
    Router::new().route("/up", get(|| async { "ok" })).route("/screenshot", post(screenshot)).layer(DefaultBodyLimit::max(MAX_BODY)).with_state(shared)
}

fn err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, msg.into()).into_response()
}

async fn screenshot(State(s): State<Arc<Shared>>, body: Bytes) -> Response {
    let req: Req = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => return err(StatusCode::BAD_REQUEST, format!("invalid JSON: {e}")),
    };
    let (w, h) = (req.viewport.width, req.viewport.height);
    if !(1..=MAX_DIM).contains(&w) || !(1..=MAX_DIM).contains(&h) {
        return err(StatusCode::BAD_REQUEST, format!("viewport width/height must be 1..={MAX_DIM}"));
    }
    let target = match (&req.html, &req.url) {
        (Some(h), None) => Target::Html(h),
        (None, Some(u)) if valid_url(u) => Target::Url(u),
        (None, Some(_)) => return err(StatusCode::BAD_REQUEST, "url must be http(s)"),
        _ => return err(StatusCode::BAD_REQUEST, "exactly one of html or url is required"),
    };
    let Ok(_permit) = s.permits.acquire().await else { return err(StatusCode::SERVICE_UNAVAILABLE, "shutting down") };
    let run = chromium::local(&s.settings.bin, target, w, h, s.settings.default_timeout);
    match tokio::time::timeout(REQUEST_TIMEOUT, run).await {
        Ok(Ok(png)) => ([(header::CONTENT_TYPE, "image/png")], png).into_response(),
        Ok(Err(e)) => err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        Err(_) => err(StatusCode::GATEWAY_TIMEOUT, "render timed out"),
    }
}
