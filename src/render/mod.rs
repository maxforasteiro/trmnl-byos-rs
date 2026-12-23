//! Screen rendering pipeline: HTML -> Chromium screenshot -> dither/convert -> stored image (docs/spec/jobs.md §3).
//! Public API is documented in docs/ARCHITECTURE.md ("Render module API").
pub mod chromium;
pub mod faux;
pub mod generators;
pub mod image;
pub mod importer;
pub mod layout;
pub mod liquid;
pub mod mashup;
pub mod mold;
pub mod sanitize;
pub mod screenshot;
pub mod service;
pub mod storage;
pub mod vendor;

use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use md5::{Digest, Md5};
use serde_json::json;

use crate::{
    jobs::kind,
    models::{attrs, device::Device, screen::Screen, screen_template::ScreenTemplate},
    state::AppState,
};
pub use mold::Mold;

/// Where the pixels come from.
#[derive(Debug, Clone)]
pub enum Source {
    /// HTML document/fragment to screenshot. `sanitize`: run the sanitizer (use for user supplied HTML; extension
    /// flow sanitizes the fragment itself before wrapping with [`layout::extension_document`]).
    Html { content: String, sanitize: bool },
    /// Local path or http(s) URL of an image. `preprocessed`: already final, stored without conversion.
    Image { location: String, preprocessed: bool },
    /// http(s) page navigated to and screenshot directly (extension kind `screenshot`).
    Url { url: String },
}

impl Default for Source {
    fn default() -> Self {
        Source::Html { content: String::new(), sanitize: true }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RenderRequest {
    /// Model; defaults to the device's model.
    pub model_id: Option<i64>,
    pub device_id: Option<i64>,
    pub extension_id: Option<i64>,
    pub template_id: Option<i64>,
    pub name: String,
    pub label: String,
    /// `general` when empty.
    pub kind: String,
    /// `dither` enables FS dithering/palette mapping; anything else thresholds.
    pub mode: Option<String>,
    pub source: Source,
}

impl RenderRequest {
    pub fn html(name: impl Into<String>, label: impl Into<String>, content: impl Into<String>) -> Self {
        Self { name: name.into(), label: label.into(), source: Source::Html { content: content.into(), sanitize: true }, ..Default::default() }
    }

    pub fn image(name: impl Into<String>, label: impl Into<String>, location: impl Into<String>, preprocessed: bool) -> Self {
        Self { name: name.into(), label: label.into(), source: Source::Image { location: location.into(), preprocessed }, ..Default::default() }
    }

    /// Design (screen template) -> request (Ruby `ScreenTemplate#screen_attributes`).
    pub fn from_template(t: &ScreenTemplate, model_id: i64) -> Self {
        Self {
            model_id: Some(model_id),
            template_id: Some(t.id),
            name: t.name.clone(),
            label: t.label.clone(),
            mode: Some(t.mode.clone()),
            source: Source::Html { content: t.content.clone(), sanitize: true },
            ..Default::default()
        }
    }

    /// Interrupt screen for a device (welcome, sleep, identify, error, guest, refresh).
    pub fn interrupt(device: &Device, kind: &str, message: Option<&str>) -> Result<Self> {
        let html = generators::interrupt_html(kind, device, message).ok_or_else(|| anyhow!("Unknown interrupt kind: {kind}"))?;
        Ok(Self {
            model_id: Some(device.model_id),
            device_id: Some(device.id),
            name: generators::screen_name(kind, device.id),
            label: generators::screen_label(kind, device.label.as_deref().unwrap_or_default()),
            kind: kind.into(),
            source: Source::Html { content: html, sanitize: false },
            ..Default::default()
        })
    }
}

/// Produce the final image bytes (and mold) without touching the DB or storage.
pub async fn render_bytes(state: &AppState, req: &RenderRequest) -> Result<(Mold, Vec<u8>)> {
    let mut mold = Mold::build(&state.db, req.model_id, req.device_id).await?;
    mold.name = req.name.clone();
    mold.label = req.label.clone();
    mold.mode = req.mode.clone();
    mold.extension_id = req.extension_id;
    mold.template_id = req.template_id;
    if !req.kind.is_empty() {
        mold.kind = req.kind.clone();
    }
    if mold.name.is_empty() {
        bail!("Invalid attributes for screen upsert: name required");
    }
    let bytes = match &req.source {
        Source::Html { content, sanitize } => {
            let html = if *sanitize { layout::plain_document(&sanitize::sanitize(content)) } else { content.clone() };
            let (w, h) = mold.viewport();
            let shot = chromium::screenshot(&state.config, &html, w, h).await?;
            let mold = mold.clone();
            tokio::task::spawn_blocking(move || image::render_bytes(&shot, &mold)).await??
        }
        Source::Url { url } => {
            let (w, h) = mold.viewport();
            let shot = chromium::screenshot_url(&state.config, url, w, h).await?;
            let mold = mold.clone();
            tokio::task::spawn_blocking(move || image::render_bytes(&shot, &mold)).await??
        }
        Source::Image { location, preprocessed } => {
            let src = load(location).await?;
            let mold = mold.clone();
            let pre = *preprocessed;
            tokio::task::spawn_blocking(move || if pre { passthrough(&src, &mold) } else { image::render_bytes(&to_png(&src)?, &mold) }).await??
        }
    };
    Ok((mold, bytes))
}

async fn load(location: &str) -> Result<Vec<u8>> {
    if location.starts_with("http://") || location.starts_with("https://") {
        let res = reqwest::get(location).await?.error_for_status()?;
        Ok(res.bytes().await?.to_vec())
    } else {
        Ok(tokio::fs::read(location.strip_prefix("file://").unwrap_or(location)).await?)
    }
}

fn to_png(src: &[u8]) -> Result<Vec<u8>> {
    let mut out = std::io::Cursor::new(Vec::new());
    ::image::load_from_memory(src)?.write_to(&mut out, ::image::ImageFormat::Png)?;
    Ok(out.into_inner())
}

/// Preprocessed images are stored as-is when already in the model's format, else transcoded (no quantization).
fn passthrough(src: &[u8], mold: &Mold) -> Result<Vec<u8>> {
    let want = if mold.subtype() == "bmp" { "BM".as_bytes() } else { b"\x89PNG" };
    if src.starts_with(want) {
        return Ok(src.to_vec());
    }
    let fmt = if mold.subtype() == "bmp" { ::image::ImageFormat::Bmp } else { ::image::ImageFormat::Png };
    let mut out = std::io::Cursor::new(Vec::new());
    ::image::load_from_memory(src)?.write_to(&mut out, fmt)?;
    Ok(out.into_inner())
}

fn image_data(id: &str, filename: &str, bytes: &[u8]) -> Result<serde_json::Value> {
    let (width, height, bit_depth) = image::inspect(bytes)?;
    let mime = if bytes.starts_with(b"BM") { "image/bmp" } else { "image/png" };
    Ok(json!({
        "id": id,
        "storage": "store",
        "metadata": {
            "filename": filename, "size": bytes.len(), "mime_type": mime, "width": width, "height": height,
            "bit_depth": bit_depth, "checksum": hex::encode(Md5::digest(bytes)),
        }
    }))
}

/// Render, store the file and upsert the `screen` row on `(name, model_id)`. The replaced file is removed by a
/// delayed `store_delete` job (60 s, so a device mid-download still succeeds).
pub async fn render_screen(state: &AppState, req: RenderRequest) -> Result<Screen> {
    let (mold, bytes) = render_bytes(state, &req).await?;
    save(state, &mold, &bytes, true).await
}

async fn save(state: &AppState, mold: &Mold, bytes: &[u8], upsert: bool) -> Result<Screen> {
    let root = &state.config.public_root;
    let id = storage::put(root, bytes, mold.subtype())?;
    let data = image_data(&id, &mold.file_name(), bytes)?;
    let mut a = attrs(json!({"label": mold.label, "kind": mold.kind, "image_data": data}));
    for (k, v) in [("device_id", mold.device_id), ("extension_id", mold.extension_id), ("template_id", mold.template_id)] {
        if let Some(v) = v {
            a.insert(k.into(), v.into());
        }
    }
    let mut conn = state.db.acquire().await?;
    let result = if upsert {
        let old = Screen::find_by(&mut *conn, &attrs(json!({"model_id": mold.model_id, "name": mold.name}))).await?;
        let s = Screen::upsert(&mut conn, mold.model_id, &mold.name, &a).await;
        if let (Ok(_), Some(old)) = (&s, old) {
            drop(conn);
            schedule_delete(state, old.image_id()).await;
        }
        s
    } else {
        a.insert("model_id".into(), mold.model_id.into());
        a.insert("name".into(), mold.name.clone().into());
        Screen::create(&mut *conn, &a).await
    };
    match result {
        Ok(s) => Ok(s),
        Err(e) => {
            let _ = storage::delete(root, &id);
            Err(e.into())
        }
    }
}

async fn schedule_delete(state: &AppState, id: Option<&str>) {
    if let Some(id) = id {
        let _ = state.jobs.enqueue_in(kind::STORE_DELETE, json!([id]), Duration::from_secs(60)).await;
    }
}

/// Ruby `Screens::Creator`: reuse the screen for `(device_id, model_id, kind)` if it exists, else render + insert.
pub async fn render_screen_cached(state: &AppState, req: RenderRequest) -> Result<Screen> {
    let model_id = match (req.model_id, req.device_id) {
        (Some(m), _) => m,
        (None, Some(d)) => Device::find(&state.db, d).await?.ok_or_else(|| anyhow!("Unable to find device {d}"))?.model_id,
        _ => bail!("Unable to find model: no model_id or device_id"),
    };
    let kind = if req.kind.is_empty() { "general" } else { &req.kind };
    let mut f = attrs(json!({"model_id": model_id, "kind": kind}));
    if let Some(d) = req.device_id {
        f.insert("device_id".into(), d.into());
    }
    if let Some(s) = Screen::find_by(&state.db, &f).await? {
        return Ok(s);
    }
    let (mold, bytes) = render_bytes(state, &req).await?;
    save(state, &mold, &bytes, false).await
}

/// Render a device interrupt screen: welcome/sleep/identify are cached, error/guest/refresh re-render and upsert.
pub async fn render_interrupt(state: &AppState, device: &Device, kind: &str, message: Option<&str>) -> Result<Screen> {
    let req = RenderRequest::interrupt(device, kind, message)?;
    if generators::cached_kind(kind) { render_screen_cached(state, req).await } else { render_screen(state, req).await }
}

/// Delete the screen row and its image file.
pub async fn delete_screen(state: &AppState, screen_id: i64) -> Result<bool> {
    let Some(s) = Screen::find(&state.db, screen_id).await? else { return Ok(false) };
    if let Some(id) = s.image_id() {
        storage::delete(&state.config.public_root, id)?;
    }
    Ok(Screen::delete(&state.db, screen_id).await?)
}

/// Validate (png/bmp by magic bytes, `png|bmp` extension) an uploaded image.
pub fn validate_upload(bytes: &[u8], filename: &str) -> Result<&'static str> {
    let ext = filename.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let kind = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if bytes.starts_with(b"BM") {
        "bmp"
    } else {
        bail!("Invalid file type: must be image/bmp or image/png")
    };
    if ext != kind {
        bail!("Invalid file extension: must be bmp or png");
    }
    image::inspect(bytes)?;
    Ok(kind)
}

/// Replace a screen's image with an uploaded file (no conversion). Old file removed by a delayed `store_delete`.
pub async fn store_upload(state: &AppState, screen_id: i64, bytes: &[u8], filename: &str) -> Result<Screen> {
    let ext = validate_upload(bytes, filename)?;
    let s = Screen::find(&state.db, screen_id).await?.ok_or_else(|| anyhow!("screen {screen_id} not found"))?;
    let root = &state.config.public_root;
    let cache = storage::put_cache(root, bytes, ext)?;
    let id = storage::promote(root, &cache)?;
    storage::delete_cache(root, &cache)?;
    let data = image_data(&id, filename, bytes)?;
    let updated = Screen::update(&state.db, screen_id, &attrs(json!({"image_data": data}))).await?.ok_or_else(|| anyhow!("screen {screen_id} not found"))?;
    schedule_delete(state, s.image_id()).await;
    Ok(updated)
}

/// Create a screen from an uploaded image (no conversion), for `model_id`. Fails on duplicate `(name, model_id)`.
pub async fn create_from_upload(state: &AppState, model_id: i64, name: &str, label: &str, bytes: &[u8], filename: &str) -> Result<Screen> {
    let ext = validate_upload(bytes, filename)?;
    let id = storage::put(&state.config.public_root, bytes, ext)?;
    let data = image_data(&id, filename, bytes)?;
    let a = attrs(json!({"model_id": model_id, "name": name, "label": label, "image_data": data}));
    match Screen::create(&state.db, &a).await {
        Ok(s) => Ok(s),
        Err(e) => {
            let _ = storage::delete(&state.config.public_root, &id);
            Err(e.into())
        }
    }
}

/// Handler body for `store_delete` jobs (args `[id]`).
pub fn delete_stored(state: &AppState, id: &str) -> Result<()> {
    storage::delete(&state.config.public_root, id)
}

/// Handler body for `cache_delete` jobs (args `[id]`).
pub fn delete_cached(state: &AppState, id: &str) -> Result<()> {
    storage::delete_cache(&state.config.public_root, id)
}
