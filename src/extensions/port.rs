//! Thin adapter over the render agent's API (`crate::render`). Everything the jobs/extensions code needs from
//! rendering goes through here, so wiring to the real pipeline is a change in this file only.

use anyhow::Result;
use serde_json::Value;

use crate::state::AppState;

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
    format!(
        r#"<!DOCTYPE html><html lang="en"><head>
<meta name="viewport" content="width=device-width,initial-scale=1,shrink-to-fit=no">
<title></title><meta charset="utf-8"><meta name="description" content="A TRMNL server."><meta name="author" content="TRMNL">
<link title="TRMNL: Stylesheet" rel="stylesheet" href="https://trmnl.com/css/latest/plugins.css">
<style>
  :where(body){{align-items:center;display:flex;flex-direction:column;justify-content:center;}}
  .screen {{ {screen_variables} }}
</style>
<script src="https://trmnl.com/js/latest/plugins.js"></script></head>
<body class="trmnl">
{content}
</body></html>"#
    )
}

/// Render + store an HTML screen (Ruby `Screens::Upserter` HTML path).
pub async fn render_html_screen(_state: &AppState, _screen: HtmlScreen) -> Result<()> {
    anyhow::bail!("render pipeline not wired yet")
}

/// `Screens::Upsert` job: `attrs` is the Ruby attribute hash (`label,name,content|uri[,preprocessed,...]`).
pub async fn upsert_screen(_state: &AppState, _model_id: Option<i64>, _attrs: &Value) -> Result<()> {
    anyhow::bail!("render pipeline not wired yet")
}

/// Delete a stored upload (`<public_root>/uploads/<id>`, or `uploads/cache/<id>`). Missing files are fine.
pub async fn delete_file(state: &AppState, id: &str, cache: bool) -> Result<()> {
    let root = &state.config.public_root;
    if cache { crate::render::storage::delete_cache(root, id) } else { crate::render::storage::delete(root, id) }
}
