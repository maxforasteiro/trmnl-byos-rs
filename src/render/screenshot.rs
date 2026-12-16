//! Native image-based extension kinds: `screenshot` (render a URL) and uploaded images (kind `image` + webhook upload).

use anyhow::Result;
use serde_json::Value;

use super::{RenderRequest, Source, storage};
use crate::{models::extension::Extension, state::AppState};

/// `data.url` of a screenshot extension, if it is a usable http(s) URL.
pub fn url(ext: &Extension) -> Option<&str> {
    let u = ext.data.get("url")?.as_str()?.trim();
    valid_url(u).then_some(u)
}

/// Only http(s): never let a stored URL reach `file://` etc. in Chromium.
pub fn valid_url(u: &str) -> bool {
    u.parse::<reqwest::Url>().is_ok_and(|p| matches!(p.scheme(), "http" | "https") && p.host_str().is_some())
}

/// Stored upload id (`data.uploaded_image`) of an image extension.
pub fn uploaded_id(ext: &Extension) -> Option<&str> {
    ext.data.get("uploaded_image").and_then(Value::as_str)
}

/// Render a `screenshot` extension or an uploaded image; `None` when the extension is neither.
pub async fn render(state: &AppState, ext: &Extension, model_id: Option<i64>, device_id: Option<i64>) -> Option<Result<()>> {
    let source = match ext.kind.as_str() {
        "screenshot" => match url(ext) {
            Some(u) => Source::Url { url: u.to_owned() },
            None => return Some(Err(crate::extensions::generate::Permanent(format!("screenshot extension {} has no valid http(s) url", ext.id)).into())),
        },
        "image" => {
            let path = storage::path(&state.config.public_root, uploaded_id(ext)?).ok()?;
            Source::Image { location: path.to_string_lossy().into_owned(), preprocessed: false }
        }
        _ => return None,
    };
    let req = RenderRequest { model_id, device_id, extension_id: Some(ext.id), name: ext.screen_name(), label: ext.screen_label(), mode: Some(ext.mode.clone()), source, ..Default::default() };
    Some(super::render_screen(state, req).await.map(|_| ()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_http_urls() {
        assert!(valid_url("https://example.com/a?b=1"));
        assert!(!valid_url("file:///etc/passwd"));
        assert!(!valid_url("javascript:alert(1)"));
        assert!(!valid_url("nope"));
    }
}
