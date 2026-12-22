//! Screen generation for extensions (Ruby `Extensions::{Contextualizer,Generators,ScreenUpserter}`).

use anyhow::Result;
use serde_json::{Map, Value, json};

use super::{exchange, port};
use crate::{
    models::{device::Device, extension::Extension, model::Model},
    state::AppState,
};

/// Ruby `Failure` (logged, never retried), as opposed to raised errors which retry.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Permanent(pub String);

pub const DEFAULT_TEMPLATE: &str = r#"<div class="{{ extension.css_classes }}"><div class="view view--full"><div class="layout layout--col"></div></div></div>"#;

/// `{"label","fields","values","data"}`; values = `data.values[key]` or the field default.
pub fn liquid_attributes(ext: &Extension) -> Map<String, Value> {
    let mut values = Map::new();
    if let Some(fields) = ext.fields.as_array().filter(|a| a.iter().all(Value::is_object)) {
        for f in fields {
            let Some(key) = f.get("keyname").and_then(Value::as_str) else { continue };
            let set = ext.data.get("values").and_then(|v| v.get(key)).filter(|v| !v.is_null() && **v != Value::Bool(false));
            values.insert(key.to_owned(), set.or_else(|| f.get("default")).cloned().unwrap_or(Value::Null));
        }
    }
    let mut m = Map::new();
    m.insert("label".into(), json!(ext.label));
    m.insert("fields".into(), ext.fields.0.clone());
    m.insert("values".into(), Value::Object(values));
    m.insert("data".into(), ext.data.0.clone());
    m
}

/// Liquid context (Ruby `Contextualizer`). Without a model/device the related keys are null / `{}` / `[]`.
pub async fn context(state: &AppState, ext: &Extension, model_id: Option<i64>, device_id: Option<i64>) -> Result<Value> {
    let device = match device_id {
        Some(id) => Device::find(&state.db, id).await?,
        None => None,
    };
    let model_id = model_id.or(device.as_ref().map(|d| d.model_id));
    let model = match model_id {
        Some(id) => Model::find(&state.db, id).await?,
        None => None,
    };
    let mut extension = liquid_attributes(ext);
    extension.insert(
        "css_classes".into(),
        model.as_ref().map_or(Value::Null, |m| json!(crate::render::mashup::screen_classes(&m.css_classes().join(" "), device.as_ref().and_then(|d| d.scale_level.as_deref()), None))),
    );
    extension.insert("device".into(), device.as_ref().map_or(json!({}), |d| json!({ "id": d.id, "battery_percentage": d.battery_percentage(), "wifi_percentage": d.wifi_percentage() })));
    Ok(json!({
        "extension": extension,
        "screen_variables": model.as_ref().map_or(Value::Null, |m| json!(m.css_variables().join("\n"))),
        "sensors": sensors(state, device_id).await?,
    }))
}

async fn sensors(state: &AppState, device_id: Option<i64>) -> Result<Vec<Value>> {
    let Some(id) = device_id else { return Ok(vec![]) };
    let rows: Vec<crate::models::device_sensor::DeviceSensor> = sqlx::query_as("SELECT * FROM device_sensor WHERE device_id = ? ORDER BY created_at DESC").bind(id).fetch_all(&state.db).await?;
    Ok(rows
        .into_iter()
        .map(|s| {
            json!({ "device_id": s.device_id, "make": s.make, "model": s.model, "kind": s.kind, "value": s.value, "unit": s.unit,
                    "source": s.source, "created_at": s.created_at.format("%Y-%m-%d %H:%M:%S UTC").to_string() })
        })
        .collect())
}

fn merge(ctx: &mut Value, extra: Map<String, Value>) {
    if let Some(m) = ctx.as_object_mut() {
        m.extend(extra);
    }
}

/// Run the extension's JS transform over the polled data. Like larapaper, a failing transform keeps the untransformed data.
async fn transformed(state: &AppState, ext: &Extension, sources: Map<String, Value>) -> Map<String, Value> {
    let (Some(cfg), Some(lang), Some(code)) = (&state.config.transform, ext.transform_language.as_deref(), ext.transform_code.as_deref()) else { return sources };
    if lang.trim().is_empty() || code.trim().is_empty() {
        return sources;
    }
    let mut input = sources.clone();
    input.insert("trmnl".into(), json!({ "plugin_settings": { "instance_name": ext.label } }));
    match super::transform::run(cfg, lang, code, Value::Object(input)).await {
        Ok(Value::Object(out)) => out,
        Ok(_) => {
            tracing::warn!(extension = ext.id, "transform output is not an object; using untransformed data");
            sources
        }
        Err(e) => {
            tracing::warn!(extension = ext.id, "transform failed ({e}); using untransformed data");
            sources
        }
    }
}

/// Rendered, sanitized template for the extension kind (Ruby `Generators::*`).
pub async fn generate(state: &AppState, ext: &Extension, ctx: Value) -> Result<String> {
    generate_sized(state, ext, ctx, "full").await
}

/// Markup for a layout size (larapaper `Plugin::getMarkupForSize`): `template_shared` + `template_<size>`, falling
/// back to `template` when the size has none. `None` when both are blank.
pub fn markup_for_size(ext: &Extension, size: &str) -> Option<String> {
    let sized = match size {
        "half_horizontal" => ext.template_half_horizontal.as_deref(),
        "half_vertical" => ext.template_half_vertical.as_deref(),
        "quadrant" => ext.template_quadrant.as_deref(),
        _ => None,
    };
    let parts: Vec<&str> = [ext.template_shared.as_deref(), sized.filter(|t| !t.is_empty()).or(ext.template.as_deref())].into_iter().flatten().filter(|t| !t.is_empty()).collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

/// [`generate`] for a mashup slot size (`full|half_horizontal|half_vertical|quadrant`); adds `size` to the context.
pub async fn generate_sized(state: &AppState, ext: &Extension, mut ctx: Value, size: &str) -> Result<String> {
    merge(&mut ctx, Map::from_iter([("size".to_owned(), json!(size))]));
    match ext.kind.as_str() {
        "poll" => {
            for ex in exchange::for_extension(state, ext.id).await? {
                exchange::refresh(state, &ex).await?;
            }
            let exchanges = exchange::for_extension(state, ext.id).await?;
            let mut sources = exchange::coalesce(&exchanges);
            sources.insert("data".into(), exchange::idx_view(&exchanges));
            let mut data = Value::Object(transformed(state, ext, sources).await);
            crate::render::sanitize::sanitize_data(&mut data);
            merge(&mut ctx, data.as_object().cloned().unwrap_or_default());
        }
        "static" => merge(&mut ctx, Map::from_iter([("source_1".to_owned(), ext.static_body.0.clone())])),
        "image" => {
            let sources = exchange::for_extension(state, ext.id).await?.iter().enumerate().map(|(i, e)| (format!("source_{}", i + 1), json!({ "url": e.template }))).collect();
            merge(&mut ctx, sources);
        }
        "webhook" => {
            let mut payload = crate::api::webhooks::payload(ext);
            crate::render::sanitize::sanitize_data(&mut payload);
            let mut m = payload.as_object().cloned().unwrap_or_default();
            m.insert("data".into(), payload);
            merge(&mut ctx, m);
        }
        other => return Err(Permanent(format!("Unsupported extension kind: {other}.")).into()),
    }
    let template = markup_for_size(ext, size).unwrap_or_else(|| DEFAULT_TEMPLATE.to_owned());
    Ok(port::sanitize(&port::render_template(&template, &ctx)?))
}

/// `TRMNL_SKIP_DISPLAY` (larapaper `RenderPluginImage`): payload flag `true` (webhook payload or any polled source) or a script setting `window.TRMNL_SKIP_DISPLAY = true`.
pub fn skip_display(payload: &Value, html: &str) -> bool {
    static SCRIPT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"(?is)<script\b[^>]*>.*?window\.TRMNL_SKIP_DISPLAY\s*=\s*true\b.*?</script>").unwrap());
    let flagged = |v: &Value| v.get("TRMNL_SKIP_DISPLAY") == Some(&Value::Bool(true));
    flagged(payload) || payload.as_object().is_some_and(|m| m.values().any(flagged)) || SCRIPT.is_match(html)
}

/// Full HTML document for the screen (layout + generated content).
pub async fn build_html(state: &AppState, ext: &Extension, model_id: Option<i64>, device_id: Option<i64>) -> Result<String> {
    let ctx = context(state, ext, model_id, device_id).await?;
    let vars = ctx["screen_variables"].as_str().unwrap_or_default().to_owned();
    let content = generate(state, ext, ctx).await?;
    Ok(port::document(&content, &vars))
}

/// Ruby `Extensions::ScreenUpserter`: generate and hand to the render pipeline.
pub async fn upsert_screen(state: &AppState, extension_id: i64, model_id: Option<i64>, device_id: Option<i64>) -> Result<()> {
    let Some(ext) = Extension::find(&state.db, extension_id).await? else {
        tracing::error!(extension_id, "extension not found");
        return Ok(());
    };
    if let Some(r) = crate::render::screenshot::render(state, &ext, model_id, device_id).await {
        return r.map_err(|e| {
            tracing::error!("native extension render failed: {e:#}");
            e
        });
    }
    let html = build_html(state, &ext, model_id, device_id).await?;
    let payload = match ext.kind.as_str() {
        "webhook" => crate::api::webhooks::payload(&ext),
        "poll" => Value::Object(exchange::coalesce(&exchange::for_extension(state, ext.id).await?)),
        _ => Value::Null,
    };
    if skip_display(&payload, &html) {
        tracing::info!(extension_id, "skipping render: TRMNL_SKIP_DISPLAY");
        return Ok(());
    }
    port::render_html_screen(state, port::HtmlScreen { model_id, device_id, extension_id: Some(ext.id), name: ext.screen_name(), label: ext.screen_label(), mode: ext.mode.clone(), html }).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_display_detection() {
        assert!(skip_display(&json!({"TRMNL_SKIP_DISPLAY": true}), ""));
        assert!(skip_display(&json!({"source_1": {"TRMNL_SKIP_DISPLAY": true}}), ""));
        assert!(!skip_display(&json!({"TRMNL_SKIP_DISPLAY": "true"}), "<p>"));
        assert!(skip_display(&json!(null), "<script>\nwindow.TRMNL_SKIP_DISPLAY = true;\n</script>"));
        assert!(!skip_display(&json!(null), "<script>window.TRMNL_SKIP_DISPLAY = false</script>"));
    }
}
