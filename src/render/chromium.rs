//! HTML -> PNG screenshot. Uses the headless Chrome/Chromium CLI (binary from `CHROME_BIN` or a probed path), or a
//! browserless-style service when `CHROME_URL` is configured (`POST <url>/screenshot`).
//! Divergence from Ruby (one long-lived Ferrum browser): a fresh browser process per render (no pooling, no restart
//! counter); "network idle" is approximated by `--virtual-time-budget`. Renders are capped by a semaphore.
//!
//! Hardening: the local Chromium keeps its sandbox unless `CHROME_NO_SANDBOX=true` (or the process runs as root), and
//! HTML documents are served from a one-shot loopback HTTP origin instead of `file://`, so page script cannot navigate
//! to or frame local files. Cached vendor/font `file://` links are rewritten to that origin and only files under the
//! vendor and fonts roots are served.
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::OnceLock,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use axum::{
    Router,
    extract::{Path as UrlPath, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use tokio::{process::Command, sync::Semaphore};

use crate::config::Config;

const FLAGS: [&str; 5] = ["--blink-settings=preferredColorScheme=1", "--disable-dev-shm-usage", "--disable-gpu", "--hide-scrollbars", "--headless"];
const NO_SANDBOX: &str = "--no-sandbox";
/// Applied to every locally served page: no frames/plugins/forms/base rewrites.
pub const PAGE_CSP: &str = "frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";
const CONCURRENCY: usize = 3;
const TIMEOUT: Duration = Duration::from_secs(60);

fn permits() -> &'static Semaphore {
    static S: OnceLock<Semaphore> = OnceLock::new();
    S.get_or_init(|| Semaphore::new(CONCURRENCY))
}

pub fn find_binary() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("CHROME_BIN") {
        return Some(p.into());
    }
    let fixed = ["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/Applications/Chromium.app/Contents/MacOS/Chromium"];
    if let Some(p) = fixed.iter().map(PathBuf::from).find(|p| p.exists()) {
        return Some(p);
    }
    let path = std::env::var_os("PATH")?;
    ["chromium", "chromium-browser", "google-chrome", "google-chrome-stable", "chrome"].iter().find_map(|n| std::env::split_paths(&path).map(|d| d.join(n)).find(|p| p.is_file()))
}

/// Render `html` in a `width`x`height` viewport (scale factor 1) and return PNG bytes.
pub async fn screenshot(config: &Config, html: &str, width: u32, height: u32) -> Result<Vec<u8>> {
    capture(config, Target::Html(html), width, height).await
}

/// Navigate to an http(s) `url` (no wrapper document) and screenshot it.
pub async fn screenshot_url(config: &Config, url: &str, width: u32, height: u32) -> Result<Vec<u8>> {
    capture(config, Target::Url(url), width, height).await
}

#[derive(Clone, Copy)]
enum Target<'a> {
    Html(&'a str),
    Url(&'a str),
}

async fn capture(config: &Config, target: Target<'_>, width: u32, height: u32) -> Result<Vec<u8>> {
    let _permit = permits().acquire().await?;
    match &config.chrome_url {
        Some(url) => remote(url, target, width, height).await,
        None => local(config, target, width, height).await,
    }
}

async fn remote(url: &str, target: Target<'_>, width: u32, height: u32) -> Result<Vec<u8>> {
    let mut body = serde_json::json!({
        "viewport": {"width": width, "height": height, "deviceScaleFactor": 1},
        "options": {"type": "png"},
        "gotoOptions": {"waitUntil": "networkidle0", "timeout": 60000},
        // The remote browser is its own isolated service; keep its historical launch args.
        "launch": {"args": FLAGS.iter().copied().chain([NO_SANDBOX]).collect::<Vec<_>>()},
    });
    match target {
        Target::Html(h) => body["html"] = h.into(),
        Target::Url(u) => body["url"] = u.into(),
    }
    let res = reqwest::Client::new().post(format!("{}/screenshot", url.trim_end_matches('/'))).timeout(TIMEOUT).json(&body).send().await.context("Unable to connect to chrome")?;
    if !res.status().is_success() {
        bail!("Chrome screenshot failed: {} {}", res.status(), res.text().await.unwrap_or_default());
    }
    Ok(res.bytes().await?.to_vec())
}

async fn local(config: &Config, target: Target<'_>, width: u32, height: u32) -> Result<Vec<u8>> {
    let bin = find_binary().ok_or_else(|| anyhow!("Chrome/Chromium not found (set CHROME_BIN or CHROME_URL)"))?;
    let dir = tempfile::Builder::new().prefix("trmnl-shot").tempdir()?;
    let out = dir.path().join("shot.png");
    let mut _server = None;
    let location = match target {
        Target::Html(html) => {
            let roots: Vec<PathBuf> = super::vendor::dir().into_iter().map(Path::to_path_buf).chain([config.fonts_root.clone()]).collect();
            let srv = PageServer::start(html, roots).await?;
            let url = srv.page_url();
            _server = Some(srv);
            url
        }
        Target::Url(url) => url.to_owned(),
    };
    let budget = (config.ferrum_default_timeout.clamp(1, 60) * 1000).min(15_000);
    let child = Command::new(bin)
        .args(FLAGS)
        .args(no_sandbox(config).then_some(NO_SANDBOX))
        .arg(format!("--user-data-dir={}", dir.path().join("profile").display()))
        .arg(format!("--window-size={width},{height}"))
        .arg(format!("--screenshot={}", out.display()))
        .arg(format!("--virtual-time-budget={budget}"))
        .arg("--default-background-color=FFFFFFFF")
        .arg(location)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let res = tokio::time::timeout(TIMEOUT, child.wait_with_output()).await.map_err(|_| anyhow!("Chrome timed out"))??;
    match tokio::fs::read(&out).await {
        Ok(b) if !b.is_empty() => Ok(b),
        _ => bail!("Chrome produced no screenshot ({}): {}", res.status, String::from_utf8_lossy(&res.stderr).lines().last().unwrap_or("")),
    }
}

fn no_sandbox(config: &Config) -> bool {
    config.chrome_no_sandbox || running_as_root()
}

/// Chromium refuses to start sandboxed as root, so root keeps the historical `--no-sandbox`.
fn running_as_root() -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// One-shot loopback HTTP server holding a single rendered document (stops when dropped).
struct PageServer {
    base: String,
    _stop: tokio::sync::oneshot::Sender<()>,
}

#[derive(Clone)]
struct PageState {
    token: String,
    html: std::sync::Arc<String>,
    base: String,
    roots: std::sync::Arc<Vec<PathBuf>>,
}

impl PageServer {
    async fn start(html: &str, roots: Vec<PathBuf>) -> Result<Self> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let token = crate::auth::random_token(16);
        let base = format!("http://{}/{token}", listener.local_addr()?);
        let roots = roots.iter().filter_map(|r| std::fs::canonicalize(r).ok()).collect();
        let st = PageState { token, html: std::sync::Arc::new(rewrite_local(html, &base)), base: base.clone(), roots: std::sync::Arc::new(roots) };
        let app = Router::new().route("/{token}/page.html", get(serve_page)).route("/{token}/fs/{*path}", get(serve_file)).with_state(st);
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = rx.await;
                })
                .await;
        });
        Ok(Self { base, _stop: tx })
    }

    fn page_url(&self) -> String {
        format!("{}/page.html", self.base)
    }
}

/// `file:///abs/path` -> `<base>/fs/abs/path` (anything outside the allowed roots then 404s).
fn rewrite_local(text: &str, base: &str) -> String {
    text.replace("file:///", &format!("{base}/fs/"))
}

async fn serve_page(State(st): State<PageState>, UrlPath(token): UrlPath<String>) -> Response {
    if token != st.token {
        return StatusCode::NOT_FOUND.into_response();
    }
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CONTENT_SECURITY_POLICY, PAGE_CSP)], st.html.as_str().to_owned()).into_response()
}

async fn serve_file(State(st): State<PageState>, UrlPath((token, path)): UrlPath<(String, String)>) -> Response {
    if token != st.token {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(file) = allowed_file(&st.roots, &path) else { return StatusCode::NOT_FOUND.into_response() };
    let Ok(bytes) = tokio::fs::read(&file).await else { return StatusCode::NOT_FOUND.into_response() };
    let ext = file.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    let ctype = match ext.as_str() {
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        _ => "application/octet-stream",
    };
    let body = if ext == "css" { rewrite_local(&String::from_utf8_lossy(&bytes), &st.base).into_bytes() } else { bytes };
    ([(header::CONTENT_TYPE, ctype)], body).into_response()
}

/// Canonical path of `/<rel>` when it is a file under one of `roots`.
fn allowed_file(roots: &[PathBuf], rel: &str) -> Option<PathBuf> {
    let p = std::fs::canonicalize(Path::new("/").join(rel)).ok()?;
    (p.is_file() && roots.iter().any(|r| p.starts_with(r))).then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_file_urls() {
        assert_eq!(rewrite_local(r#"<link href="file:///v/p.css">"#, "http://127.0.0.1:1/t"), r#"<link href="http://127.0.0.1:1/t/fs/v/p.css">"#);
    }

    #[tokio::test]
    async fn serves_only_page_and_allowed_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("vendor");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("p.css"), format!("a{{background:url(\"file://{}/f.woff2\")}}", root.display())).unwrap();
        std::fs::write(dir.path().join("secret.txt"), "s").unwrap();
        let html = format!(r#"<link href="file://{}/p.css">"#, root.display());
        let srv = PageServer::start(&html, vec![root.clone()]).await.unwrap();
        let get = |u: String| async move { reqwest::get(u).await.unwrap() };
        let page = get(srv.page_url()).await;
        assert_eq!(page.headers()["content-security-policy"], PAGE_CSP);
        let body = page.text().await.unwrap();
        assert!(body.contains(&format!("{}/fs/", srv.base)) && !body.contains("file://"));
        let canon = std::fs::canonicalize(&root).unwrap();
        let css = get(format!("{}/fs{}/p.css", srv.base, canon.display())).await;
        assert_eq!(css.status(), 200);
        assert!(!css.text().await.unwrap().contains("file://"));
        let secret = std::fs::canonicalize(dir.path().join("secret.txt")).unwrap();
        assert_eq!(get(format!("{}/fs{}", srv.base, secret.display())).await.status(), 404);
        assert_eq!(get(format!("{}/fs{}/../secret.txt", srv.base, canon.display())).await.status(), 404);
        assert_eq!(get(format!("{}/fs/etc/passwd", srv.base)).await.status(), 404);
        let wrong = srv.base.rsplit_once('/').unwrap().0.to_owned() + "/nope/page.html";
        assert_eq!(get(wrong).await.status(), 404);
    }
}
