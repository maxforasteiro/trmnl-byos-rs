//! HTML -> PNG screenshot. Uses the headless Chrome/Chromium CLI (binary from `CHROME_BIN` or a probed path), or a
//! browserless-style service when `CHROME_URL` is configured (`POST <url>/screenshot`).
//! Divergence from Ruby (one long-lived Ferrum browser): a fresh browser process per render (no pooling, no restart
//! counter); "network idle" is approximated by `--virtual-time-budget`. Renders are capped by a semaphore.
use std::{path::PathBuf, process::Stdio, sync::OnceLock, time::Duration};

use anyhow::{Context, Result, anyhow, bail};
use tokio::{process::Command, sync::Semaphore};

use crate::config::Config;

const FLAGS: [&str; 6] = ["--blink-settings=preferredColorScheme=1", "--disable-dev-shm-usage", "--disable-gpu", "--hide-scrollbars", "--no-sandbox", "--headless"];
const CONCURRENCY: usize = 3;
/// Distinguishable (via `anyhow::Error::is`) so the renderer service can answer 504.
#[derive(Debug, thiserror::Error)]
#[error("Chrome timed out")]
pub struct ChromeTimeout;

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
pub enum Target<'a> {
    Html(&'a str),
    Url(&'a str),
}

async fn capture(config: &Config, target: Target<'_>, width: u32, height: u32) -> Result<Vec<u8>> {
    let _permit = permits().acquire().await?;
    match &config.chrome_url {
        Some(url) => remote(url, target, width, height).await,
        None => {
            let bin = find_binary().ok_or_else(|| anyhow!("Chrome/Chromium not found (set CHROME_BIN or CHROME_URL)"))?;
            local(&bin, target, width, height, config.ferrum_default_timeout, TIMEOUT).await
        }
    }
}

async fn remote(url: &str, target: Target<'_>, width: u32, height: u32) -> Result<Vec<u8>> {
    let mut body = serde_json::json!({
        "viewport": {"width": width, "height": height, "deviceScaleFactor": 1},
        "options": {"type": "png"},
        "gotoOptions": {"waitUntil": "networkidle0", "timeout": 60000},
        "launch": {"args": FLAGS},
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

/// Run the Chrome CLI at `bin` once (no semaphore); `default_timeout` is `FERRUM_DEFAULT_TIMEOUT` seconds, `timeout`
/// the hard wall-clock limit (`ChromeTimeout` on expiry).
pub async fn local(bin: &std::path::Path, target: Target<'_>, width: u32, height: u32, default_timeout: u64, timeout: Duration) -> Result<Vec<u8>> {
    let dir = tempfile::Builder::new().prefix("trmnl-shot").tempdir()?;
    let (page, out) = (dir.path().join("page.html"), dir.path().join("shot.png"));
    let location = match target {
        Target::Html(html) => {
            tokio::fs::write(&page, html).await?;
            format!("file://{}", page.display())
        }
        Target::Url(url) => url.to_owned(),
    };
    let budget = (default_timeout.clamp(1, 60) * 1000).min(15_000);
    // New process group so a timeout/drop can kill Chrome's zygote/GPU/renderer children too, not just the leader.
    // `--no-sandbox` (in FLAGS) is needed in containers without user namespaces; mitigate with container hardening.
    let mut child = Command::new(bin)
        .args(FLAGS)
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
        .process_group(0)
        .spawn()?;
    let mut stderr = child.stderr.take().expect("stderr is piped");
    // Keep draining (so Chrome never blocks on a full pipe) but retain only the last 64 KiB.
    let mut stderr_task = tokio::spawn(async move {
        const CAP: usize = 64 * 1024;
        let (mut buf, mut chunk) = (Vec::new(), [0u8; 8192]);
        while let Ok(n @ 1..) = tokio::io::AsyncReadExt::read(&mut stderr, &mut chunk).await {
            buf.extend_from_slice(&chunk[..n]);
            if buf.len() > CAP {
                buf.drain(..buf.len() - CAP);
            }
        }
        buf
    });
    let mut run = Running { child, reaped: false };
    let status = match tokio::time::timeout(timeout, run.child.wait()).await {
        Ok(st) => {
            run.reaped = true;
            st?
        }
        Err(_) => {
            // Signal the group while the leader is still unreaped (a zombie keeps the pgid reserved), then reap it.
            run.kill_group();
            let _ = run.child.wait().await;
            run.reaped = true;
            stderr_task.abort();
            return Err(ChromeTimeout.into());
        }
    };
    // A descendant may still hold the pipe open after the leader exits: bound the wait and abort the reader.
    let stderr = match tokio::time::timeout(Duration::from_secs(1), &mut stderr_task).await {
        Ok(joined) => joined.unwrap_or_default(),
        Err(_) => {
            stderr_task.abort();
            Vec::new()
        }
    };
    match tokio::fs::read(&out).await {
        Ok(b) if !b.is_empty() => Ok(b),
        _ => bail!("Chrome produced no screenshot ({}): {}", status, String::from_utf8_lossy(&stderr).lines().last().unwrap_or("")),
    }
}

/// Owns the Chrome leader. Until it has been waited on it is a zombie at worst, so its pgid cannot be reused and
/// `kill(-pgid)` is safe. On drop without reaping (cancelled request) the whole group is killed first; tokio then
/// kills and reaps the leader (`kill_on_drop`).
struct Running {
    child: tokio::process::Child,
    reaped: bool,
}

impl Running {
    fn kill_group(&self) {
        if let Some(pgid) = self.child.id().and_then(|p| i32::try_from(p).ok()) {
            // SAFETY: plain kill(2) on the process group we created with process_group(0); leader not yet reaped.
            unsafe { libc::kill(-pgid, libc::SIGKILL) };
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if !self.reaped {
            self.kill_group();
        }
    }
}
