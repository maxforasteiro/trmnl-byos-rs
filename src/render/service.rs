//! Standalone renderer: browserless-style `POST /screenshot` served in front of the local Chrome CLI capture.
use std::{
    net::{IpAddr, Ipv4Addr},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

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
/// One deadline for queue wait + render, kept under the app client's 60s so the service answers (503/504) first.
pub const TOTAL_TIMEOUT: Duration = Duration::from_secs(55);
const DNS_TIMEOUT: Duration = Duration::from_secs(5);
pub const QUEUE_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Settings {
    pub bin: PathBuf,
    pub default_timeout: u64,
    pub concurrency: usize,
    /// Also reject loopback, RFC1918, CGNAT and unique-local url targets (`RENDERER_BLOCK_PRIVATE_HOSTS`).
    pub block_private: bool,
    pub queue_timeout: Duration,
    pub total_timeout: Duration,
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

fn err(status: StatusCode, msg: &'static str) -> Response {
    (status, msg).into_response()
}

fn bad(why: impl std::fmt::Display) -> Response {
    tracing::warn!("rejected request: {why}");
    err(StatusCode::BAD_REQUEST, "invalid request")
}

fn blocked_v4(ip: Ipv4Addr, private: bool) -> bool {
    let always = ip.is_link_local() || ip.is_unspecified();
    let o = ip.octets();
    always || (private && (ip.is_loopback() || ip.is_private() || (o[0] == 100 && (64..128).contains(&o[1]))))
}

/// Link-local (cloud metadata) and unspecified are always blocked; `private` adds loopback, RFC1918, CGNAT, ULA.
pub fn blocked_ip(ip: IpAddr, private: bool) -> bool {
    match ip {
        IpAddr::V4(v4) => blocked_v4(v4, private),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => blocked_v4(v4, private),
            None => {
                let seg0 = v6.segments()[0];
                v6.is_unspecified() || seg0 & 0xffc0 == 0xfe80 || (private && (v6.is_loopback() || seg0 & 0xfe00 == 0xfc00))
            }
        },
    }
}

/// Resolve the url host now and reject if any address is blocked. Redirects and subresources are resolved by Chromium
/// itself and are NOT covered; network isolation is the real control.
async fn host_allowed(url: &str, private: bool) -> bool {
    let Ok(u) = url.parse::<reqwest::Url>() else { return false };
    let Some(host) = u.host_str() else { return false };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host.parse::<IpAddr>() {
        return !blocked_ip(ip, private);
    }
    match tokio::time::timeout(DNS_TIMEOUT, tokio::net::lookup_host((host, u.port_or_known_default().unwrap_or(80)))).await {
        Ok(Ok(addrs)) => {
            let addrs: Vec<_> = addrs.collect();
            !addrs.is_empty() && addrs.iter().all(|a| !blocked_ip(a.ip(), private))
        }
        _ => false,
    }
}

/// Run `work` (DNS, queue, render) under one absolute deadline; expiry is a 504.
pub async fn with_deadline(deadline: tokio::time::Instant, work: impl std::future::Future<Output = Response>) -> Response {
    match tokio::time::timeout_at(deadline, work).await {
        Ok(r) => r,
        Err(_) => {
            tracing::error!("request deadline exceeded");
            err(StatusCode::GATEWAY_TIMEOUT, "render timed out")
        }
    }
}

/// Boolean env flag, same accepted set as `Config`. Unset/empty gives `default`; anything unrecognised is an error so a
/// security flag can never silently fall back.
pub fn parse_flag(key: &str, raw: Option<&str>, default: bool) -> Result<bool, String> {
    match raw.map(|v| v.trim().to_lowercase()).as_deref() {
        None | Some("") => Ok(default),
        Some("true" | "1" | "yes" | "on" | "t") => Ok(true),
        Some("false" | "0" | "no" | "off" | "f") => Ok(false),
        Some(_) => Err(format!("{key} must be a boolean")),
    }
}

/// GET `url`; true only for a 2xx answer. Redirects are not followed.
pub async fn healthcheck(url: &str) -> bool {
    let Ok(client) = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(3)).build() else { return false };
    client.get(url).send().await.is_ok_and(|r| r.status().is_success())
}

async fn screenshot(State(s): State<Arc<Shared>>, body: Bytes) -> Response {
    let deadline = tokio::time::Instant::now() + s.settings.total_timeout;
    with_deadline(deadline, handle(s, body, deadline)).await
}

async fn handle(s: Arc<Shared>, body: Bytes, deadline: tokio::time::Instant) -> Response {
    let req: Req = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => return bad(e),
    };
    let (w, h) = (req.viewport.width, req.viewport.height);
    if !(1..=MAX_DIM).contains(&w) || !(1..=MAX_DIM).contains(&h) {
        return bad("viewport out of range");
    }
    let target = match (&req.html, &req.url) {
        (Some(h), None) => Target::Html(h),
        (None, Some(u)) if valid_url(u) => {
            if !host_allowed(u, s.settings.block_private).await {
                return bad(format!("blocked host in {u}"));
            }
            Target::Url(u)
        }
        (None, Some(u)) => return bad(format!("not an http(s) url: {u}")),
        _ => return bad("need exactly one of html or url"),
    };
    let queue = s.settings.queue_timeout.min(deadline.saturating_duration_since(tokio::time::Instant::now()));
    let permit = match tokio::time::timeout(queue, s.permits.acquire()).await {
        Ok(Ok(p)) => p,
        _ => return err(StatusCode::SERVICE_UNAVAILABLE, "busy"),
    };
    let left = deadline.saturating_duration_since(tokio::time::Instant::now());
    let res = chromium::local(&s.settings.bin, target, w, h, s.settings.default_timeout, left).await;
    drop(permit);
    match res {
        Ok(png) => ([(header::CONTENT_TYPE, "image/png")], png).into_response(),
        Err(e) if e.is::<chromium::ChromeTimeout>() => {
            tracing::error!("render timed out");
            err(StatusCode::GATEWAY_TIMEOUT, "render timed out")
        }
        Err(e) => {
            tracing::error!("render failed: {e:#}");
            err(StatusCode::INTERNAL_SERVER_ERROR, "render failed")
        }
    }
}
