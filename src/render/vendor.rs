//! Local cache of the TRMNL framework assets (`plugins.css` / `plugins.js`, ~19 MB) so renders do not need the network.
//! Files live in `<public_root>/vendor/` (override: `VENDOR_ROOT`); [`ensure`] downloads missing files once at startup
//! (or bake them into the image with `tools/fetch_vendor.sh`). Until present, the layout links the remote URLs.
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result};

pub const CSS_URL: &str = "https://trmnl.com/css/latest/plugins.css";
pub const JS_URL: &str = "https://trmnl.com/js/latest/plugins.js";

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// Enables local links in the extension layout (call only when Chrome runs on this host, since it loads `file://` URLs).
pub fn enable(dir: PathBuf) {
    let _ = DIR.set(dir);
}

/// The enabled vendor cache directory (served to the local renderer).
pub fn dir() -> Option<&'static Path> {
    DIR.get().map(PathBuf::as_path)
}

/// `(css href, js src)`: `file://` URLs when both cached files exist, else the remote ones.
pub fn urls() -> (String, String) {
    if let Some(d) = DIR.get() {
        let (css, js) = (d.join("plugins.css"), d.join("plugins.js"));
        if css.is_file() && js.is_file() {
            return (format!("file://{}", css.display()), format!("file://{}", js.display()));
        }
    }
    (CSS_URL.into(), JS_URL.into())
}

/// Downloads missing files into `dir`; the css gets `/fonts/` rewritten to `fonts_root` (served by `/fonts`, synced by the font job).
pub async fn ensure(dir: &Path, fonts_root: &Path) -> Result<()> {
    tokio::fs::create_dir_all(dir).await?;
    for (name, url) in [("plugins.css", CSS_URL), ("plugins.js", JS_URL)] {
        let path = dir.join(name);
        if path.is_file() {
            continue;
        }
        let mut body = reqwest::get(url).await?.error_for_status()?.text().await.with_context(|| format!("download {url}"))?;
        if name.ends_with(".css") {
            body = body.replace("url(\"/fonts/", &format!("url(\"file://{}/", fonts_root.display()));
        }
        let tmp = path.with_extension("part");
        tokio::fs::write(&tmp, body).await?;
        tokio::fs::rename(&tmp, &path).await?;
    }
    Ok(())
}
