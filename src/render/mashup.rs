//! Mashups: 2-4 extensions on one screen (larapaper `PlaylistItem` mashup + `trmnl-layouts/mashup`).
//! DOM: `<div class="screen ..."><div class="mashup mashup--{layout}"><div class="view view--{size}">..</div>..</div></div>`.

use std::sync::LazyLock;

use anyhow::{Result, anyhow, bail};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    extensions::{generate, port},
    models::{device::Device, extension::Extension, model::Model, playlist_item::PlaylistItem, screen::Screen},
    render::{self, RenderRequest, Source},
    state::AppState,
};

/// Interface scale (`screen--scale-*`), stored on `device.scale_level`.
pub const SCALE_LEVELS: [&str; 7] = ["xxsmall", "xsmall", "small", "regular", "large", "xlarge", "xxlarge"];
/// Typography scale (`screen--text-scale-*`), stored on `playlist_item.text_scale_level`.
pub const TEXT_SCALE_LEVELS: [&str; 4] = ["small", "regular", "large", "xlarge"];

/// Slot size = which extension template is used.
pub const SIZES: [&str; 4] = ["full", "half_horizontal", "half_vertical", "quadrant"];

/// Layout name -> (slot sizes). `full` is a single, non-mashup slot.
pub const LAYOUTS: [(&str, &[&str]); 8] = [
    ("full", &["full"]),
    ("1Lx1R", &["half_vertical", "half_vertical"]),
    ("1Lx2R", &["half_vertical", "quadrant", "quadrant"]),
    ("2Lx1R", &["quadrant", "quadrant", "half_vertical"]),
    ("1Tx1B", &["half_horizontal", "half_horizontal"]),
    ("2Tx1B", &["quadrant", "quadrant", "half_horizontal"]),
    ("1Tx2B", &["half_horizontal", "quadrant", "quadrant"]),
    ("2x2", &["quadrant", "quadrant", "quadrant", "quadrant"]),
];

/// Slot sizes of `layout` (`None` for unknown layouts).
pub fn slot_sizes(layout: &str) -> Option<&'static [&'static str]> {
    LAYOUTS.iter().find(|(l, _)| *l == layout).map(|(_, s)| *s)
}

/// `playlist_item.mashup`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Mashup {
    pub layout: String,
    pub extension_ids: Vec<i64>,
    #[serde(default)]
    pub name: String,
}

impl Mashup {
    pub fn from_value(v: &Value) -> Option<Self> {
        serde_json::from_value(v.clone()).ok()
    }

    pub fn label(&self) -> String {
        if self.name.is_empty() { format!("Mashup {}", self.layout) } else { self.name.clone() }
    }

    /// Layout known and exactly one distinct-or-repeated extension id per slot.
    pub fn validate(&self) -> Result<()> {
        let n = slot_sizes(&self.layout).ok_or_else(|| anyhow!("Unknown mashup layout: {}", self.layout))?.len();
        if self.extension_ids.len() != n {
            bail!("Layout {} needs {n} extension(s), got {}", self.layout, self.extension_ids.len());
        }
        Ok(())
    }
}

/// `<div class="view view--{size}">` around one slot's markup (larapaper `Plugin::wrapInView`).
pub fn slot(size: &str, html: &str) -> String {
    format!("<div class=\"view view--{size}\">\n{html}\n</div>")
}

static CLASS_ATTR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(<\w+\b[^>]*?\bclass=")([^"]*)(")"#).unwrap());

/// Legacy full-size templates carry their own `screen`/`view` wrappers; the mashup adds those, so turn them into
/// `display: contents` pass-throughs (larapaper `neutralizeLegacyViewWrappers`).
pub fn neutralize_wrappers(html: &str) -> String {
    CLASS_ATTR
        .replace_all(html, |c: &regex::Captures| {
            let is_wrapper = |t: &str| t == "view" || t == "screen" || t.starts_with("view--") || t.starts_with("screen--");
            let (wrap, keep): (Vec<&str>, Vec<&str>) = c[2].split_whitespace().partition(|t| is_wrapper(t));
            if wrap.is_empty() { c[0].to_owned() } else { format!("{}{}\" style=\"display: contents", &c[1], keep.join(" ")) + &c[3] }
        })
        .into_owned()
}

/// Screen wrapper classes plus scale classes (`screen--scale-*`, `screen--text-scale-*`; unknown values ignored).
pub fn screen_classes(base: &str, scale: Option<&str>, text_scale: Option<&str>) -> String {
    let mut c = base.to_owned();
    if let Some(s) = scale.filter(|s| SCALE_LEVELS.contains(s)) {
        c.push_str(&format!(" screen--scale-{s}"));
    }
    if let Some(s) = text_scale.filter(|s| TEXT_SCALE_LEVELS.contains(s)) {
        c.push_str(&format!(" screen--text-scale-{s}"));
    }
    c
}

/// Wrap rendered slot markup (one per slot, already `view`-wrapped) into the screen/mashup DOM. `full` has no
/// `mashup` element (larapaper renders it with the single layout).
pub fn build(layout: &str, screen_classes: &str, slots: &[String]) -> String {
    let inner = slots.concat();
    if layout == "full" { format!("<div class=\"{screen_classes}\">{inner}</div>") } else { format!("<div class=\"{screen_classes}\"><div class=\"mashup mashup--{layout}\">{inner}</div></div>") }
}

/// Render a mashup to a full HTML document for `model_id`/`device_id` (members rendered at their slot size).
pub async fn html(state: &AppState, m: &Mashup, text_scale: Option<&str>, model_id: i64, device_id: Option<i64>) -> Result<(String, String)> {
    m.validate()?;
    let sizes = slot_sizes(&m.layout).unwrap_or_default();
    let model = Model::find(&state.db, model_id).await?.ok_or_else(|| anyhow!("model {model_id} not found"))?;
    let device = match device_id {
        Some(id) => Device::find(&state.db, id).await?,
        None => None,
    };
    let mut slots = Vec::with_capacity(sizes.len());
    let mut mode = None;
    for (id, size) in m.extension_ids.iter().zip(sizes) {
        let Some(ext) = Extension::find(&state.db, *id).await? else {
            slots.push(slot(size, "<p>Extension not found.</p>"));
            continue;
        };
        mode.get_or_insert_with(|| ext.mode.clone());
        let ctx = generate::context(state, &ext, Some(model_id), device_id).await?;
        let content = generate::generate_sized(state, &ext, ctx, size).await?;
        slots.push(slot(size, &neutralize_wrappers(&content)));
    }
    let classes = screen_classes(&model.css_classes().join(" "), device.as_ref().and_then(|d| d.scale_level.as_deref()), text_scale);
    let doc = port::document(&build(&m.layout, &classes, &slots), &model.css_variables().join("\n"));
    Ok((doc, mode.unwrap_or_else(|| "text".into())))
}

/// Render + upsert the screen `name` (unique per model) for a mashup.
pub async fn render_screen(state: &AppState, m: &Mashup, text_scale: Option<&str>, model_id: i64, device_id: Option<i64>, name: &str, label: &str) -> Result<Screen> {
    let (content, mode) = html(state, m, text_scale, model_id, device_id).await?;
    let req = RenderRequest { model_id: Some(model_id), device_id, name: name.into(), label: label.into(), mode: Some(mode), source: Source::Html { content, sanitize: false }, ..Default::default() };
    render::render_screen(state, req).await
}

/// Re-render the screen of a mashup playlist item.
pub async fn render_item(state: &AppState, item: &PlaylistItem) -> Result<()> {
    let Some(m) = item.mashup.as_ref().and_then(|j| Mashup::from_value(&j.0)) else { return Ok(()) };
    let screen = Screen::find(&state.db, item.screen_id).await?.ok_or_else(|| anyhow!("screen {} not found", item.screen_id))?;
    render_screen(state, &m, item.text_scale_level.as_deref(), screen.model_id, screen.device_id, &screen.name, &m.label()).await?;
    Ok(())
}

/// After an extension refresh: re-render every mashup item that uses it. Failures are logged, never retried.
pub async fn rerender_for_extension(state: &AppState, extension_id: i64) -> Result<()> {
    let items: Vec<PlaylistItem> = sqlx::query_as("SELECT * FROM playlist_item WHERE mashup IS NOT NULL AND EXISTS (SELECT 1 FROM json_each(mashup, '$.extension_ids') WHERE value = ?)")
        .bind(extension_id)
        .fetch_all(&state.db)
        .await?;
    for item in items {
        if let Err(e) = render_item(state, &item).await {
            tracing::error!(item = item.id, "mashup render failed: {e:#}");
        }
    }
    Ok(())
}

/// JSON for `PlaylistItem.mashup`.
pub fn to_value(m: &Mashup) -> Value {
    json!(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_counts_match_layouts() {
        let counts: Vec<_> = LAYOUTS.iter().map(|(l, s)| (*l, s.len())).collect();
        assert_eq!(counts, [("full", 1), ("1Lx1R", 2), ("1Lx2R", 3), ("2Lx1R", 3), ("1Tx1B", 2), ("2Tx1B", 3), ("1Tx2B", 3), ("2x2", 4)]);
    }

    #[test]
    fn build_every_layout() {
        for (layout, sizes) in LAYOUTS {
            let slots: Vec<String> = sizes.iter().enumerate().map(|(i, s)| slot(s, &format!("<p>{i}</p>"))).collect();
            let out = build(layout, "screen", &slots);
            if layout == "full" {
                assert_eq!(out, "<div class=\"screen\"><div class=\"view view--full\">\n<p>0</p>\n</div></div>");
            } else {
                assert!(out.starts_with(&format!("<div class=\"screen\"><div class=\"mashup mashup--{layout}\">")), "{out}");
                assert_eq!(out.matches("class=\"view view--").count(), sizes.len());
                for s in sizes {
                    assert!(out.contains(&format!("view--{s}\"")));
                }
            }
        }
    }

    #[test]
    fn scale_classes() {
        assert_eq!(screen_classes("screen", Some("xlarge"), Some("small")), "screen screen--scale-xlarge screen--text-scale-small");
        assert_eq!(screen_classes("screen", Some("huge"), Some("xxlarge")), "screen");
        assert_eq!(screen_classes("screen", None, None), "screen");
    }

    #[test]
    fn neutralizes_legacy_wrappers() {
        let out = neutralize_wrappers(r#"<div class="screen screen--og"><div class="view view--full x"><p class="title">t</p></div></div>"#);
        assert_eq!(out, r#"<div class="" style="display: contents"><div class="x" style="display: contents"><p class="title">t</p></div></div>"#);
    }

    #[test]
    fn validates_mashup() {
        let ok = Mashup { layout: "1Lx1R".into(), extension_ids: vec![1, 2], name: String::new() };
        assert!(ok.validate().is_ok());
        assert!(Mashup { extension_ids: vec![1], ..ok.clone() }.validate().is_err());
        assert!(Mashup { layout: "nope".into(), ..ok }.validate().is_err());
    }
}
