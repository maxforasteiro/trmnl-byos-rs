//! Device-facing endpoints: `/api/setup`, `/api/display`, `/api/log` (docs/spec/api.md §1).

use axum::{
    Json,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::{
    base_url, body_value, creator, interrupts, problem,
    validate::{self, F, MAC, SEMVER, Ty, f},
};
use crate::{
    error::{AppError, AppResult},
    models::{
        Attrs, attrs,
        device::Device,
        device_log::DeviceLog,
        firmware::{Firmware, version_key},
        model::Model,
        now,
    },
    state::AppState,
};

/// (header, field, field schema). All optional; blank values are treated as absent.
fn header_schema() -> Vec<(&'static str, F)> {
    use Ty::*;
    vec![
        ("Access-Token", f("api_key", Str)),
        ("Battery-Capacity", f("battery_capacity", Str)),
        ("Battery-Charging", f("battery_charging", Int)),
        ("Battery-Count", f("battery_count", Int)),
        ("Battery-Current", f("battery_current", Int)),
        ("Battery-Health", f("battery_health", Int)),
        ("Battery-Temp", f("battery_temperature", Float)),
        ("Battery-Voltage", f("battery_voltage", Float)),
        ("FW-Version", f("firmware_version", Str).re(SEMVER)),
        ("Gauge-Capacity", f("gauge_capacity", Str)),
        ("Gauge-Health", f("gauge_health", Int)),
        ("Gauge-SOC", f("gauge_state_of_charge", Int)),
        ("Height", f("height", Int)),
        ("Width", f("width", Int)),
        ("ID", f("mac_address", Str).re(MAC)),
        ("Image-Cached", f("image_cached", Bool)),
        ("Model", f("model_name", Str)),
        ("Panel-Rev", f("panel_revision", Str)),
        ("Percent-Charged", f("battery_charge", Float)),
        ("Refresh-Rate", f("refresh_rate", Int)),
        ("RSSI", f("wifi_signal", Int)),
        ("Sensors", f("sensors", Str)),
        ("Special-Function", f("action", Str)),
        ("Temperature-Profile", f("firmware_profile", Bool)),
        ("Update-Source", f("wake_reason", Str)),
        ("USB-Connected", f("charging", Bool)),
        ("Wake-Time", f("wake_duration", Int)),
        ("WiFi-Band", f("wifi_band", Float)),
    ]
}

/// Parse the firmware headers. Errors are keyed by the Rack env name (`HTTP_FW_VERSION`).
pub fn parse_headers(headers: &HeaderMap) -> Result<Attrs, Map<String, Value>> {
    let mut out = Attrs::new();
    let mut errors = Map::new();
    for (header, field) in header_schema() {
        let Some(raw) = headers.get(header).and_then(|v| v.to_str().ok()).map(str::trim).filter(|v| !v.is_empty()) else { continue };
        match validate::check(&json!({ field.key: raw }), std::slice::from_ref(&field)) {
            Ok(a) => out.extend(a),
            Err(e) => {
                let env = format!("HTTP_{}", header.to_uppercase().replace('-', "_"));
                errors.insert(env, e.into_iter().next().map(|(_, v)| v).unwrap_or_default());
            }
        }
    }
    if errors.is_empty() { Ok(out) } else { Err(errors) }
}

fn model_name(header: Option<&str>) -> &'static str {
    match header.unwrap_or_default() {
        "og" | "og_gen2" | "xiao_epaper_display" => "og_plus",
        "og_4clr" => "og_bwry",
        "paper_s3" => "m5_paper_s3",
        "reterminal_e1001" | "seeed_esp32c3" => "seeed_e1001",
        "reterminal_e1002" | "seeed_esp32s3" => "seeed_e1002",
        "reterminal_e1003" => "seeed_e1003",
        "x" => "v2",
        "xteink_x4" => "xteink_x4",
        _ => "byod_custom",
    }
}

pub async fn setup(State(state): State<AppState>, headers: HeaderMap) -> AppResult<Response> {
    let h = parse_headers(&headers).map_err(|errors| {
        AppError::new(crate::error::Problem::new(StatusCode::UNPROCESSABLE_ENTITY).typed("device_setup").detail("Invalid headers.").instance("/api/setup").errors(Value::Object(errors)))
    })?;
    let name = model_name(h.get("model_name").and_then(Value::as_str));
    let model = Model::find_by(&state.db, &attrs(json!({ "name": name }))).await?;
    let mut given = Attrs::new();
    for k in ["mac_address", "firmware_version"] {
        if let Some(v) = h.get(k) {
            given.insert(k.into(), v.clone());
        }
    }
    given.insert("model_id".into(), model.map_or(Value::Null, |m| m.id.into()));
    match creator::create(&state, given).await? {
        Ok(device) => Ok(Json(json!({
            "api_key": device.api_key.unwrap_or_default(),
            "image_url": format!("{}/assets/setup.bmp", base_url(&state, &headers)),
            "message": "Welcome to Terminus!",
            "status": 200,
        }))
        .into_response()),
        Err(detail) => Err(problem(StatusCode::NOT_FOUND, "device_setup", &detail, "/api/setup")),
    }
}

#[derive(Serialize)]
struct Display {
    filename: Option<String>,
    image_url: Option<String>,
    image_url_timeout: i64,
    refresh_rate: i64,
    firmware_version: Option<String>,
    firmware_url: Option<String>,
    update_firmware: bool,
    reset_firmware: bool,
    maximum_compatibility: bool,
    temperature_profile: String,
    touchbar_mode: String,
    action: Option<String>,
    special_function: Option<String>,
    playlist_image_names: Option<Vec<String>>,
}

fn invalid_api_key() -> AppError {
    problem(StatusCode::NOT_FOUND, "api_key", "Invalid API key.", "/api/display")
}

pub async fn display(State(state): State<AppState>, headers: HeaderMap) -> AppResult<Response> {
    let pool = &state.db;
    let Ok(h) = parse_headers(&headers) else { return Err(invalid_api_key()) };
    let Some(api_key) = h.get("api_key").and_then(Value::as_str) else { return Err(invalid_api_key()) };

    // Devices::Synchronizer
    let mut sync = Attrs::new();
    for k in ["battery_charge", "battery_voltage", "charging", "firmware_profile", "firmware_version", "image_cached", "panel_revision", "wake_duration", "wake_reason", "wifi_band", "wifi_signal"] {
        if let Some(v) = h.get(k).filter(|v| !v.is_null()) {
            sync.insert(k.into(), v.clone());
        }
    }
    sync.insert("synced_at".into(), now().format("%Y-%m-%d %H:%M:%S%.3f").to_string().into());
    let mut conn = pool.acquire().await?;
    let device = Device::update_by_api_key(&mut conn, api_key, &sync).await?.ok_or_else(invalid_api_key)?;
    drop(conn);

    // Firmware sends `special_function` (underscore): `true` means the device's configured command.
    let special = headers.get("special_function").and_then(|v| v.to_str().ok()).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty() && v != "none");
    let event = special
        .as_deref()
        .map(|v| if v == "true" { "button" } else { v })
        .map(str::to_owned)
        .or_else(|| ["action", "wake_reason"].iter().find_map(|k| h.get(*k).and_then(Value::as_str)).map(str::to_owned));
    let configured = device.command.clone();
    let at = now();
    let outcome = interrupts::interrupt(&state, &device, event.as_deref(), at).await?;
    let device = Device::find(pool, device.id).await?.ok_or_else(invalid_api_key)?;
    let base = base_url(&state, &headers);

    let (filename, path, action, play) = match outcome {
        Ok(s) => (s.name_with_timestamp, s.path, if special.as_deref() == Some("true") { Some(configured.clone()) } else { event }, s.refresh_rate),
        Err(message) => {
            let s = interrupts::Shown::screen(&interrupts::error_screen(&state, &device, &message).await?);
            (s.name, s.path, None, None)
        }
    };

    let (mut firmware_url, mut update_firmware) = (None, false);
    let mut conn = pool.acquire().await?;
    let linked: Vec<Firmware> = match &device.firmware_target {
        Some(t) => sqlx::query_as("SELECT * FROM firmware WHERE target = ?").bind(t).fetch_all(&mut *conn).await?,
        None => {
            sqlx::query_as("SELECT f.* FROM firmware f JOIN firmware_model fm ON fm.firmware_id = f.id WHERE fm.model_id = ? AND f.target IS NULL").bind(device.model_id).fetch_all(&mut *conn).await?
        }
    };
    drop(conn);
    if let Some(fw) = linked.iter().max_by_key(|f| version_key(&f.version)) {
        firmware_url = fw.attachment_id().map(|id| format!("{base}{}", super::upload_path(id)));
        update_firmware = device.firmware_needs_update(fw);
        if update_firmware && device.firmware_served_id != Some(fw.id) {
            device.mark_firmware_served(pool, fw.id).await?;
        }
    }

    Ok(Json(Display {
        filename,
        image_url: path.map(|p| format!("{base}{p}")),
        image_url_timeout: device.image_timeout,
        refresh_rate: device.refresh_rate_until_wake(at, play),
        firmware_version: device.firmware_version.clone(),
        firmware_url,
        update_firmware,
        reset_firmware: device.firmware_reset,
        maximum_compatibility: device.display_compatibility,
        temperature_profile: device.display_profile.clone(),
        touchbar_mode: device.touch_bar.clone(),
        action,
        // Advertise the configured double-click function (firmware-recognized names only).
        // A configured double-click function wins; fast_refresh is only a hint for custom firmware.
        special_function: ["identify", "sleep", "restart_playlist", "rewind", "send_to_me", "guest_mode"]
            .contains(&configured.as_str())
            .then_some(configured)
            .or_else(|| device.fast_refresh.then(|| "fast_refresh".to_owned())),
        playlist_image_names: None,
    })
    .into_response())
}

fn log_fields() -> Vec<F> {
    use Ty::*;
    vec![
        f("battery_voltage", Float).req(),
        f("created_at", Int).req(),
        f("firmware_version", Str).req().filled(),
        f("free_heap_size", Int).req(),
        f("id", Int).req(),
        f("level", Str).re("^(debug|info|warn|error|fatal|any)$"),
        f("max_alloc_size", Int),
        f("message", Str).req().filled(),
        f("refresh_rate", Int).req(),
        f("retry", Int),
        f("sleep_duration", Int).req(),
        f("source_line", Int).req(),
        f("source_path", Str).req().filled(),
        f("special_function", Str).req().filled(),
        f("wake_reason", Str).req().filled(),
        f("wifi_signal", Int).req(),
        f("wifi_status", Str).req().filled(),
    ]
}

pub async fn log(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> AppResult<Response> {
    let key = headers.get("Access-Token").and_then(|v| v.to_str().ok()).unwrap_or_default();
    let device = match key.is_empty() {
        true => None,
        false => Device::find_by(&state.db, &attrs(json!({ "api_key": key }))).await?,
    };
    let Some(device) = device else { return Err(problem(StatusCode::NOT_FOUND, "device_id", "Invalid device ID.", "/api/log")) };

    let body = body_value(&body);
    let invalid = |errors: Value| {
        AppError::new(crate::error::Problem::new(StatusCode::UNPROCESSABLE_ENTITY).typed("log_payload").detail("Validation failed due to invalid payload.").instance("/api/log").errors(errors))
    };
    let logs = match body.get("logs").and_then(Value::as_array) {
        Some(l) if !l.is_empty() => l,
        Some(_) => return Err(invalid(json!({ "logs": ["must be filled"] }))),
        None => return Err(invalid(json!({ "logs": ["is missing"] }))),
    };
    let fields = log_fields();
    let mut rows = Vec::new();
    let mut errors = Map::new();
    for (i, item) in logs.iter().enumerate() {
        match validate::check(item, &fields) {
            Ok(mut a) => {
                let epoch = a.remove("created_at").and_then(|v| v.as_i64()).unwrap_or_default();
                let created = chrono::DateTime::from_timestamp(epoch, 0).unwrap_or_default().naive_utc();
                a.insert("created_at".into(), created.format("%Y-%m-%d %H:%M:%S").to_string().into());
                if let Some(v) = a.remove("id") {
                    a.insert("external_id".into(), v);
                }
                if let Some(v) = a.remove("special_function") {
                    a.insert("command".into(), v);
                }
                a.insert("device_id".into(), device.id.into());
                rows.push(a);
            }
            Err(e) => {
                errors.insert(i.to_string(), Value::Object(e));
            }
        }
    }
    if !errors.is_empty() {
        return Err(invalid(json!({ "logs": errors })));
    }
    let mut tx = state.db.begin_with("BEGIN IMMEDIATE").await?;
    for r in &rows {
        DeviceLog::create(&mut *tx, r).await.map_err(|e| AppError::from_db(e, Some(r)).instance("/api/log"))?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
