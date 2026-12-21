//! Native image plugins (larapaper parity): image-upload webhook, public display alias, `/api/current_screen`,
//! plus create-time helpers for the `screenshot` kind. Alias flag and screenshot URL live in `extension.data`
//! (`alias`, `url`); the public token is `extension.webhook_token`.

use axum::{
    Json,
    extract::{FromRequest, Multipart, Path, Query, Request, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{base_url, upload_path, webhooks::MAX_PAYLOAD_BYTES};
use crate::{
    extensions::generate,
    jobs::kind,
    models::{Attrs, attrs, device::Device, extension::Extension, model::Model, now, screen::Screen},
    render::{screenshot, storage},
    state::AppState,
};

fn err(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

fn message(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({ "message": msg }))).into_response()
}

/// Validation for the native kinds; `Some(message)` on failure. `data` is the submitted data object (if any).
pub fn validate(kind: &str, data: Option<&Value>) -> Option<&'static str> {
    if kind != "screenshot" {
        return None;
    }
    match data.and_then(|d| d.get("url")).and_then(Value::as_str) {
        Some(u) if screenshot::valid_url(u.trim()) => None,
        Some(_) => Some("data.url must be an http(s) URL"),
        None => Some("data.url must be filled"),
    }
}

/// Screenshot defaults: refresh hourly unless the caller picked a schedule.
pub fn apply_defaults(a: &mut Attrs) {
    if a.get("kind").and_then(Value::as_str) == Some("screenshot") && !a.contains_key("unit") {
        a.insert("unit".into(), "hour".into());
        a.insert("interval".into(), 1.into());
    }
}

/// PNG/BMP by magic bytes (larapaper sniffs the MIME type for raw bodies; trusting extensions would let junk through).
fn image_ext(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if b.starts_with(b"BM") {
        Some("bmp")
    } else {
        None
    }
}

const NO_IMAGE: &str = "No image data provided";
const BAD_FORMAT: &str = "Unsupported image format. Expected PNG or BMP.";

/// larapaper `ProcessPluginImageUpload`: multipart `image`, base64 data URI in JSON/form `image`, or a raw body.
async fn extract_image(req: Request, state: &AppState) -> Result<Vec<u8>, &'static str> {
    let ct = req.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default().to_ascii_lowercase();
    let content = if ct.starts_with("multipart/form-data") {
        let mut mp = Multipart::from_request(req, state).await.map_err(|_| NO_IMAGE)?;
        let mut found = None;
        while let Ok(Some(field)) = mp.next_field().await {
            if field.name() == Some("image") {
                found = field.bytes().await.ok().map(|b| b.to_vec());
                break;
            }
        }
        found.ok_or(NO_IMAGE)?
    } else {
        let body = axum::body::to_bytes(req.into_body(), MAX_PAYLOAD_BYTES * 2).await.map_err(|_| NO_IMAGE)?;
        if let Some(uri) = serde_json::from_slice::<Value>(&body).ok().and_then(|v| v.get("image").cloned()) {
            let uri = uri.as_str().unwrap_or_default();
            let b64 = uri.strip_prefix("data:image/").and_then(|r| r.split_once(";base64,")).ok_or("Invalid image format. Expected base64 data URI.")?.1;
            base64::engine::general_purpose::STANDARD.decode(b64.trim()).map_err(|_| "Invalid image format. Expected base64 data URI.")?
        } else if body.iter().all(u8::is_ascii_whitespace) || body.as_ref() == b"{}" || ct.contains("application/json") {
            return Err(NO_IMAGE);
        } else {
            body.to_vec()
        }
    };
    if content.is_empty() { Err(NO_IMAGE) } else { Ok(content) }
}

/// `POST /api/webhooks/{token}/image`
pub async fn upload_image(State(state): State<AppState>, Path(token): Path<String>, headers: HeaderMap, req: Request) -> Response {
    let Ok(Some(ext)) = sqlx::query_as::<_, Extension>("SELECT * FROM extension WHERE webhook_token = ?").bind(&token).fetch_optional(&state.db).await else {
        return err(StatusCode::NOT_FOUND, "Not found");
    };
    if ext.kind != "image" {
        return err(StatusCode::BAD_REQUEST, "Extension does not use image kind");
    }
    let content = match extract_image(req, &state).await {
        Ok(c) => c,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    let Some(format) = image_ext(&content) else { return err(StatusCode::BAD_REQUEST, BAD_FORMAT) };
    let root = &state.config.public_root;
    let Ok(id) = storage::put(root, &content, format) else { return err(StatusCode::INTERNAL_SERVER_ERROR, "Failed to store image") };
    let old = screenshot::uploaded_id(&ext).map(str::to_owned);
    let mut data = ext.data.0.as_object().cloned().unwrap_or_default();
    data.insert("uploaded_image".into(), id.clone().into());
    if Extension::update(&state.db, ext.id, &attrs(json!({ "data": data }))).await.is_err() {
        let _ = storage::delete(root, &id);
        return err(StatusCode::INTERNAL_SERVER_ERROR, "Failed to store image");
    }
    if let Some(old) = old {
        let _ = storage::delete(root, &old);
    }
    if let Err(e) = state.jobs.enqueue(kind::BATCH_EXTENSION, json!([ext.id])).await {
        tracing::error!("image upload: enqueue extension {} failed: {e:#}", ext.id);
    }
    Json(json!({ "message": "Image uploaded successfully", "image_url": format!("{}{}", base_url(&state, &headers), upload_path(&id)) })).into_response()
}

#[derive(Deserialize)]
pub struct AliasQuery {
    #[serde(rename = "device-model")]
    device_model: Option<String>,
}

/// `GET /api/display/{token}/alias?device-model=og_png`: public image of an extension for a device model.
pub async fn alias(State(state): State<AppState>, Path(token): Path<String>, Query(q): Query<AliasQuery>) -> Response {
    let Ok(Some(ext)) = sqlx::query_as::<_, Extension>("SELECT * FROM extension WHERE webhook_token = ?").bind(&token).fetch_optional(&state.db).await else {
        return message(StatusCode::NOT_FOUND, "Not found");
    };
    if ext.data.get("alias").and_then(Value::as_bool) != Some(true) {
        return message(StatusCode::FORBIDDEN, "Alias is not active for this plugin");
    }
    let name = q.device_model.unwrap_or_else(|| "og_png".into());
    let Ok(Some(model)) = Model::find_by(&state.db, &attrs(json!({ "name": name }))).await else {
        return message(StatusCode::NOT_FOUND, &format!("Device model '{name}' not found"));
    };
    let filter = attrs(json!({ "model_id": model.id, "name": ext.screen_name() }));
    let mut screen = Screen::find_by(&state.db, &filter).await.ok().flatten();
    if screen.is_none() {
        // Not rendered yet for this model: generate once; scheduled batches keep it fresh afterwards.
        if let Err(e) = generate::upsert_screen(&state, ext.id, Some(model.id), None).await {
            return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "message": "Failed to generate image", "error": e.to_string() }))).into_response();
        }
        screen = Screen::find_by(&state.db, &filter).await.ok().flatten();
    }
    let bytes = screen.as_ref().and_then(Screen::image_id).and_then(|id| storage::read(&state.config.public_root, id).ok());
    match bytes {
        Some(b) => ([(header::CONTENT_TYPE, model.mime_type.clone())], b).into_response(),
        None => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "message": "Failed to generate image", "error": "no screen available" }))).into_response(),
    }
}

/// `GET /api/current_screen`: what the device is showing now, without rendering (larapaper `CurrentScreenController`).
pub async fn current_screen(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let key = headers.get("Access-Token").and_then(|v| v.to_str().ok()).unwrap_or_default();
    let device = match key.is_empty() {
        true => None,
        false => Device::find_by(&state.db, &attrs(json!({ "api_key": key }))).await.ok().flatten(),
    };
    let Some(device) = device else {
        return (StatusCode::NOT_FOUND, Json(json!({ "status": 404, "message": "Device not found or invalid access token" }))).into_response();
    };
    let base = base_url(&state, &headers);
    let screen = match device.screen_id {
        Some(id) => Screen::find(&state.db, id).await.ok().flatten(),
        None => None,
    };
    let shown = screen.as_ref().map(super::interrupts::Shown::screen);
    let (image_url, filename) = match shown.and_then(|s| Some((s.path?, s.name_with_timestamp?))) {
        Some((p, f)) => (format!("{base}{p}"), f),
        None => (format!("{base}/assets/setup.bmp"), "setup-logo".to_owned()),
    };
    let linked: Vec<crate::models::firmware::Firmware> = match &device.firmware_target {
        Some(t) => sqlx::query_as("SELECT * FROM firmware WHERE target = ?").bind(t).fetch_all(&state.db).await,
        None => {
            sqlx::query_as("SELECT f.* FROM firmware f JOIN firmware_model fm ON fm.firmware_id = f.id WHERE fm.model_id = ? AND f.target IS NULL").bind(device.model_id).fetch_all(&state.db).await
        }
    }
    .unwrap_or_default();
    let fw = linked.iter().max_by_key(|f| crate::models::firmware::version_key(&f.version));
    let update = fw.is_some_and(|f| device.firmware_needs_update(f));
    if let Some(f) = fw.filter(|f| update && device.firmware_served_id != Some(f.id)) {
        let _ = device.mark_firmware_served(&state.db, f.id).await;
    }
    Json(json!({
        "status": 200,
        "image_url": image_url,
        "filename": filename,
        "refresh_rate": device.refresh_rate_until_wake(now(), None),
        "reset_firmware": device.firmware_reset,
        "update_firmware": update,
        "firmware_url": fw.and_then(|f| f.attachment_id()).map(|id| format!("{base}{}", upload_path(id))),
        "special_function": "sleep",
        "image_url_timeout": device.image_timeout,
    }))
    .into_response()
}
