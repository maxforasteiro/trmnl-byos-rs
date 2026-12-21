//! Custom firmware catalogue (larapaper #355/#356): browse builds per target, download + sha256-verify into the firmware store.

use std::{
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{Router, routing::get};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use super::{
    ctx::{Ctx, Params, R, Web},
    html::*,
    page::*,
};
use crate::{
    models::{attrs, firmware::Firmware},
    render::storage,
    state::AppState,
};

const CATALOGUE_MAX_BYTES: usize = 5 * 1024 * 1024;
const BINARY_MAX_BYTES: usize = 16 * 1024 * 1024;
const CACHE_TTL: Duration = Duration::from_secs(300);

pub fn router() -> Router<AppState> {
    Router::new().route("/firmware/catalogue", get(index).post(install))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Build {
    pub tag: String,
    pub target: String,
    pub name: String,
    pub url: String,
    pub sha256: String,
}

#[derive(Deserialize)]
struct Release {
    tag: String,
    #[serde(default)]
    targets: Vec<Target>,
}

#[derive(Deserialize)]
struct Target {
    target: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    files: Vec<File>,
}

#[derive(Deserialize)]
struct File {
    name: String,
    sha256: String,
    url: String,
}

fn https_ok(url: &str, allow_http: bool) -> bool {
    reqwest::Url::parse(url).is_ok_and(|u| (u.scheme() == "https" || (allow_http && u.scheme() == "http")) && (allow_http || !u.host_str().is_some_and(literal_blocked)))
}

fn blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_broadcast()
                || v.is_multicast()
                || (o[0] == 100 && o[1] & 0xc0 == 0x40)
                || o[..3] == [192, 0, 0]
                || (o[0] == 198 && o[1] & 0xfe == 18)
        }
        IpAddr::V6(v) => {
            let s = v.segments();
            v.is_loopback()
                || v.is_unspecified()
                || v.is_multicast()
                || s[0] & 0xfe00 == 0xfc00
                || s[0] & 0xffc0 == 0xfe80
                || (s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0; 4])
                || v.to_ipv4_mapped().is_some_and(|m| blocked_ip(IpAddr::V4(m)))
        }
    }
}

/// IP-literal hosts never reach the DNS resolver, so check them up front.
fn literal_blocked(host: &str) -> bool {
    host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok_and(blocked_ip)
}

/// Resolves normally but drops private/loopback/link-local addresses, so the check holds at connect time (and for redirects).
struct PublicOnly;

impl reqwest::dns::Resolve for PublicOnly {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0)).await?.filter(|a| !blocked_ip(a.ip())).collect();
            if addrs.is_empty() {
                return Err("blocked address".into());
            }
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// Hosts binaries may come from, including redirect hops: the catalogue's own host plus the configured allowlist.
fn allowed_hosts(state: &AppState) -> Vec<String> {
    let cfg = &state.config;
    let own = cfg.firmware_catalogue_url.as_deref().and_then(|c| reqwest::Url::parse(c).ok()).and_then(|u| u.host_str().map(str::to_ascii_lowercase));
    own.into_iter().chain(cfg.firmware_catalogue_host_allowlist.iter().map(|a| a.to_ascii_lowercase())).collect()
}

fn host_in(hosts: &[String], url: &str) -> bool {
    reqwest::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_ascii_lowercase)).is_some_and(|h| hosts.contains(&h))
}

/// One OTA build (`*application.bin`) per successful target; entries with a non-https URL or a bad digest are dropped.
pub fn parse(json: &[u8], allow_http: bool) -> Result<Vec<Build>, String> {
    let releases: Vec<Release> = serde_json::from_slice(json).map_err(|e| format!("Invalid firmware catalogue: {e}"))?;
    let mut out = vec![];
    for r in releases {
        for t in r.targets.into_iter().filter(|t| t.status == "success") {
            let Some(f) = t.files.into_iter().find(|f| f.name.ends_with("application.bin")) else { continue };
            if f.sha256.len() == 64 && f.sha256.bytes().all(|b| b.is_ascii_hexdigit()) && https_ok(&f.url, allow_http) {
                out.push(Build { tag: r.tag.clone(), target: t.target, name: f.name, url: f.url, sha256: f.sha256.to_ascii_lowercase() });
            }
        }
    }
    Ok(out)
}

/// GET with timeouts, a byte cap, https-only (including redirects) and a status check.
async fn fetch(state: &AppState, url: &str, max: usize, hosts: Option<Vec<String>>) -> Result<Vec<u8>, String> {
    let cfg = &state.config;
    let allow_http = cfg.firmware_catalogue_allow_http;
    if !https_ok(url, allow_http) {
        return Err("Invalid scheme (use HTTPS)".into());
    }
    if hosts.as_deref().is_some_and(|h| !host_in(h, url)) {
        return Err("Host not allowed".into());
    }
    // no_proxy: a proxy would resolve names itself and bypass the address filter.
    let mut client = reqwest::Client::builder().no_proxy();
    if !allow_http {
        client = client.dns_resolver(Arc::new(PublicOnly));
    }
    let client = client
        .connect_timeout(Duration::from_secs(cfg.http_timeout_connect.max(1)))
        .read_timeout(Duration::from_secs(cfg.http_timeout_read.max(1)))
        .timeout(Duration::from_secs(120))
        .redirect(reqwest::redirect::Policy::custom(move |a| {
            let host_ok = hosts.as_deref().is_none_or(|h| host_in(h, a.url().as_str()));
            if a.previous().len() < 5 && host_ok && https_ok(a.url().as_str(), allow_http) { a.follow() } else { a.stop() }
        }))
        .build()
        .map_err(|_| "Request failed".to_owned())?;
    let mut res = client.get(url).send().await.map_err(|e| {
        tracing::warn!("firmware catalogue request failed: {e}");
        "Request failed".to_owned()
    })?;
    if !res.status().is_success() {
        return Err(format!("HTTP {}", res.status()));
    }
    let mut buf = vec![];
    while let Some(chunk) = res.chunk().await.map_err(|e| {
        tracing::warn!("firmware catalogue read failed: {e}");
        "Download failed".to_owned()
    })? {
        if buf.len() + chunk.len() > max {
            return Err("Response too large".into());
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

static CACHE: Mutex<Option<(String, Instant, Vec<Build>)>> = Mutex::new(None);

/// `Ok(None)` when no catalogue URL is configured.
async fn builds(state: &AppState) -> Result<Option<Vec<Build>>, String> {
    let hosts = allowed_hosts(state);
    Ok(raw_builds(state).await?.map(|mut b| {
        b.retain(|x| host_in(&hosts, &x.url));
        b
    }))
}

/// Unfiltered parsed catalogue (cached); host filtering depends on config so it happens after the cache.
async fn raw_builds(state: &AppState) -> Result<Option<Vec<Build>>, String> {
    let Some(url) = state.config.firmware_catalogue_url.as_deref().filter(|u| !u.is_empty()) else { return Ok(None) };
    if let Some((u, at, b)) = CACHE.lock().unwrap().as_ref()
        && u == url
        && at.elapsed() < CACHE_TTL
    {
        return Ok(Some(b.clone()));
    }
    let body = fetch(state, url, CATALOGUE_MAX_BYTES, None).await?;
    let b = parse(&body, state.config.firmware_catalogue_allow_http)?;
    *CACHE.lock().unwrap() = Some((url.to_owned(), Instant::now(), b.clone()));
    Ok(Some(b))
}

fn version_of(tag: &str) -> Option<&str> {
    let v = tag.strip_prefix('v').unwrap_or(tag);
    let parts: Vec<_> = v.split('.').collect();
    (parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))).then_some(v)
}

/// Download, verify and store one build as firmware for its target. Returns the stored version.
pub async fn install_build(state: &AppState, b: &Build) -> Result<String, String> {
    static BUSY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let Ok(_guard) = BUSY.try_lock() else { return Err("Another install is in progress".into()) };
    let version = version_of(&b.tag).ok_or_else(|| format!("Unsupported version tag {}", b.tag))?.to_owned();
    let exists: Option<i64> =
        sqlx::query_scalar("SELECT id FROM firmware WHERE target = ? AND version = ?").bind(&b.target).bind(&version).fetch_optional(&state.db).await.map_err(|_| "Database error".to_owned())?;
    if exists.is_some() {
        return Err(format!("{} {version} is already installed", b.target));
    }
    let bytes = fetch(state, &b.url, BINARY_MAX_BYTES, Some(allowed_hosts(state))).await?;
    if hex::encode(Sha256::digest(&bytes)) != b.sha256 {
        return Err("SHA-256 mismatch, download discarded".into());
    }
    let root = &state.config.public_root;
    let id = storage::put(root, &bytes, "bin").map_err(|_| "Storage error".to_owned())?;
    let data = json!({ "id": id, "storage": "store", "metadata": { "filename": format!("{}-{version}.bin", b.target), "size": bytes.len(), "mime_type": "application/octet-stream" } });
    if let Err(e) = Firmware::create_with_models(&state.db, &attrs(json!({ "version": version, "target": b.target, "attachment_data": data })), &[]).await {
        let _ = storage::delete(root, &id);
        if e.as_database_error().is_some_and(|d| d.is_unique_violation()) {
            return Err(format!("{} {version} is already installed", b.target));
        }
        tracing::warn!("firmware catalogue insert failed: {e}");
        return Err("Database error".into());
    }
    Ok(version)
}

async fn body(c: &Ctx, target: &str, error: Option<String>) -> String {
    let list = match builds(&c.state).await {
        Ok(Some(l)) => l,
        Ok(None) => return body_page("", &[("Firmware", Some("/firmware")), ("Catalogue", None)], "<p>No firmware catalogue configured (TRMNL_FIRMWARE_CATALOGUE_URL).</p>", &[]),
        Err(e) => return body_page("", &[("Firmware", Some("/firmware")), ("Catalogue", None)], &format!("<p>{}</p>", esc(&e)), &[]),
    };
    let mut targets: Vec<&str> = list.iter().map(|b| b.target.as_str()).collect();
    targets.sort();
    targets.dedup();
    let opts: Vec<(String, String)> = std::iter::once(("All targets".to_owned(), String::new())).chain(targets.iter().map(|t| (t.to_string(), t.to_string()))).collect();
    let filter = format!(
        r#"<form action="/firmware/catalogue" method="get" class="bit-form">{}<button type="submit" class="bit-button">Filter</button></form>"#,
        select("catalogue_target", "target", &opts, target, "")
    );
    let rows: String = list
        .iter()
        .filter(|b| target.is_empty() || b.target == target)
        .map(|b| {
            format!(
                r#"<li>{} {} <form action="/firmware/catalogue" method="post" style="display:inline" onsubmit="return confirm('Install this third-party firmware? Its checksum comes from the catalogue, so you are trusting the catalogue publisher.')">{}<input type="hidden" name="target" value="{}"><input type="hidden" name="tag" value="{}"><button type="submit" class="bit-button">Install</button></form></li>"#,
                esc(&b.target),
                esc(&b.tag),
                c.form_fields(None),
                esc(&b.target),
                esc(&b.tag)
            )
        })
        .collect();
    let err = error.map(|e| format!("<p>{}</p>", esc(&e))).unwrap_or_default();
    body_page("", &[("Firmware", Some("/firmware")), ("Catalogue", None)], &format!(r#"{err}{filter}<ul class="list">{rows}</ul>"#), &[])
}

async fn index(w: Web, p: Params) -> R {
    let b = body(&w, p.get("target").unwrap_or(""), None).await;
    Ok(w.0.page("Firmware Catalogue", b))
}

async fn install(w: Web, p: Params) -> R {
    let (target, tag) = (p.get("target").unwrap_or(""), p.get("tag").unwrap_or(""));
    let found = builds(&w.state).await.map(|l| l.and_then(|l| l.into_iter().find(|b| b.target == target && b.tag == tag)));
    let result = match found {
        Ok(Some(b)) => install_build(&w.state, &b).await,
        Ok(None) => Err("Build not found in catalogue".into()),
        Err(e) => Err(e),
    };
    match result {
        Ok(v) => Ok(w.0.redirect_notice("/firmware", format!("Installed {target} {v}."))),
        Err(e) => Ok(w.0.redirect_alert("/firmware/catalogue", e)),
    }
}
