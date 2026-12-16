//! Thin adapter over the render agent's API (`crate::render`). Everything the jobs/extensions code needs from
//! rendering goes through here, so wiring to the real pipeline is a change in this file only.

use anyhow::Result;
use serde_json::Value;

use crate::{
    render::{self, RenderRequest, Source},
    state::AppState,
};

/// Everything `Screens::Upserter` needs for an HTML screen.
#[derive(Debug, Clone, Default)]
pub struct HtmlScreen {
    pub model_id: Option<i64>,
    pub device_id: Option<i64>,
    pub extension_id: Option<i64>,
    pub name: String,
    pub label: String,
    pub mode: String,
    pub html: String,
}

/// Liquid render of `template` against `context`.
pub fn render_template(template: &str, context: &Value) -> Result<String> {
    crate::render::liquid::render(template, context)
}

pub fn sanitize(html: &str) -> String {
    crate::render::sanitize::sanitize(html)
}

/// Ruby `extension.html.erb` layout around the rendered content.
pub fn document(content: &str, screen_variables: &str) -> String {
    crate::render::layout::extension_document(content, screen_variables)
}

/// Render + store an HTML screen (Ruby `Screens::Upserter` HTML path). Render failures are logged, not retried
/// (Ruby `Failure`), so a broken Chromium never produces a retry storm.
pub async fn render_html_screen(state: &AppState, s: HtmlScreen) -> Result<()> {
    let req = RenderRequest {
        model_id: s.model_id,
        device_id: s.device_id,
        extension_id: s.extension_id,
        name: s.name,
        label: s.label,
        mode: Some(s.mode),
        source: Source::Html { content: s.html, sanitize: false },
        ..Default::default()
    };
    log_failure(render::render_screen(state, req).await.map(|_| ()))
}

fn log_failure(r: Result<()>) -> Result<()> {
    if let Err(e) = r {
        tracing::error!("screen render failed: {e:#}");
    }
    Ok(())
}

/// `Screens::Upsert` job: `attrs` is the Ruby attribute hash (`label,name,content|uri[,preprocessed,...]`).
pub async fn upsert_screen(state: &AppState, model_id: Option<i64>, attrs: &Value) -> Result<()> {
    let text = |k: &str| attrs.get(k).and_then(Value::as_str).map(str::to_owned);
    let num = |k: &str| attrs.get(k).and_then(Value::as_i64);
    let (Some(name), Some(label)) = (text("name"), text("label")) else {
        tracing::error!("Invalid attributes for screen upsert");
        return Ok(());
    };
    let source = match (text("content"), text("uri")) {
        (Some(content), _) => Source::Html { content, sanitize: true },
        (None, Some(location)) => Source::Image { location, preprocessed: attrs.get("preprocessed").and_then(Value::as_bool).unwrap_or(false) },
        _ => {
            tracing::error!("Invalid attributes for screen upsert");
            return Ok(());
        }
    };
    let req = RenderRequest {
        model_id,
        device_id: num("device_id"),
        extension_id: num("extension_id"),
        template_id: num("template_id"),
        name,
        label,
        kind: text("kind").unwrap_or_default(),
        mode: text("mode"),
        source,
    };
    log_failure(render::render_screen(state, req).await.map(|_| ()))
}

/// Delete a stored upload (`<public_root>/uploads/<id>`, or `uploads/cache/<id>`). Missing files are fine.
pub async fn delete_file(state: &AppState, id: &str, cache: bool) -> Result<()> {
    let root = &state.config.public_root;
    if cache { crate::render::storage::delete_cache(root, id) } else { crate::render::storage::delete(root, id) }
}
