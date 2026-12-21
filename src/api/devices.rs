//! `/api/devices` management CRUD (docs/spec/api.md §3.1).

use std::collections::HashMap;

use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
};
use serde_json::{Map, Value, json};

use super::{
    body_value, creator, data, id, serialize,
    validate::{self, F, MAC, SEMVER, Ty, f, nest},
};
use crate::{
    auth::ApiUser,
    error::{AppError, AppResult, Problem},
    models::{Attrs, attrs, device::Device, model::Model, now, playlist::Playlist, screen::Screen},
    render,
    state::AppState,
};

const INSTANCE: &str = "/api/devices";

fn fields(create: bool) -> Vec<F> {
    use Ty::*;
    let ints = |k: &'static str| if create { f(k, Int).null() } else { f(k, Int).filled() };
    vec![
        if create { f("model_id", Int).req() } else { f("model_id", Int) },
        if create { f("playlist_id", Int).null().req() } else { f("playlist_id", Int) },
        ints("screen_id"),
        f("label", Str),
        f("mac_address", Str).re(MAC),
        f("api_key", Str),
        f("refresh_rate", Int).min(1.0),
        f("image_cached", Bool).null(),
        f("image_timeout", Int).min(0.0),
        f("panel_revision", Str),
        f("display_compatibility", Bool),
        f("display_profile", Str),
        f("firmware_update", Bool),
        f("fast_refresh", Bool),
        f("firmware_reset", Bool),
        f("firmware_profile", Bool),
        f("firmware_version", Str).re(SEMVER),
        f("charging", Bool).null(),
        f("battery_charge", Float).min(0.0),
        f("battery_voltage", Float),
        f("wifi_band", Float).min(0.0),
        f("wifi_signal", Int),
        f("command", Str),
        f("screen_duration", Int).min(0.0),
        f("touch_bar", Str),
        f("wake_duration", Int).null().min(0.0),
        f("wake_reason", Str),
        f("sleep_start_at", Str).null(),
        f("sleep_stop_at", Str).null(),
        f("synced_at", Str).null(),
    ]
}

fn msg(errors: &mut Map<String, Value>, key: &str, m: &str) {
    errors.insert(key.into(), json!([m]));
}

/// Cross-field rules + time normalization, after coercion.
fn rules(a: &mut Attrs, errors: &mut Map<String, Value>) {
    let given = |a: &Attrs, k: &str| a.get(k).is_some_and(|v| !v.is_null());
    if given(a, "screen_id") && a.get("command").and_then(Value::as_str) != Some("guest") {
        msg(errors, "screen_id", "must only be used with the guest command");
    }
    for (this, other, text) in [("sleep_start_at", "sleep_stop_at", "stop"), ("sleep_stop_at", "sleep_start_at", "start")] {
        if given(a, this) && !given(a, other) {
            msg(errors, this, &format!("must have corresponding {text} time"));
        } else if a.contains_key(this) && !given(a, this) && given(a, other) {
            msg(errors, this, "must be filled");
        }
    }
    for k in ["sleep_start_at", "sleep_stop_at"] {
        if let Some(s) = a.get(k).and_then(Value::as_str) {
            match validate::time_of_day(s) {
                Some(t) => {
                    a.insert(k.into(), t.into());
                }
                None => msg(errors, k, "must be a time"),
            }
        }
    }
    if let Some(s) = a.get("synced_at").and_then(Value::as_str) {
        match validate::timestamp(s) {
            Some(t) => {
                a.insert("synced_at".into(), t.into());
            }
            None => msg(errors, "synced_at", "must be a time"),
        }
    }
}

fn invalid(errors: Value) -> AppError {
    AppError::validation("device_payload", INSTANCE, errors)
}

fn parse(body: &Bytes, create: bool) -> AppResult<Attrs> {
    let body = body_value(body);
    let root = validate::root(&body, "device").map_err(invalid)?;
    let mut a = validate::check(root, &fields(create)).map_err(|e| invalid(nest("device", e)))?;
    let mut errors = Map::new();
    rules(&mut a, &mut errors);
    if !errors.is_empty() {
        return Err(invalid(nest("device", errors)));
    }
    if create {
        for k in ["charging", "display_compatibility", "firmware_profile", "firmware_update", "fast_refresh", "image_cached"] {
            if a.get(k).is_none_or(Value::is_null) {
                a.insert(k.into(), false.into());
            }
        }
    }
    Ok(a)
}

async fn view(state: &AppState, d: &Device) -> AppResult<Value> {
    let m = Model::find(&state.db, d.model_id).await?;
    Ok(serialize::device(d, m.as_ref()))
}

pub async fn index(_: ApiUser, State(state): State<AppState>) -> AppResult<Json<Value>> {
    let models: HashMap<i64, Model> = Model::all(&state.db).await?.into_iter().map(|m| (m.id, m)).collect();
    let list: Vec<Value> = Device::all(&state.db).await?.iter().map(|d| serialize::device(d, models.get(&d.model_id))).collect();
    Ok(data(Value::Array(list)))
}

pub async fn show(_: ApiUser, State(state): State<AppState>, Path(raw): Path<String>) -> AppResult<Json<Value>> {
    let d = Device::find(&state.db, id(&raw)?).await?.ok_or_else(AppError::not_found)?;
    Ok(data(view(&state, &d).await?))
}

pub async fn create(_: ApiUser, State(state): State<AppState>, body: Bytes) -> AppResult<Json<Value>> {
    let mut a = parse(&body, true)?;
    match a.get("playlist_id").and_then(Value::as_i64) {
        Some(pid) if Playlist::find(&state.db, pid).await?.is_some() => {}
        _ => {
            a.remove("playlist_id");
        }
    }
    match creator::create(&state, a).await? {
        Ok(d) => Ok(data(view(&state, &d).await?)),
        Err(detail) => Err(AppError::new(Problem::new(StatusCode::NOT_FOUND).typed("device_payload").detail(detail).instance(INSTANCE))),
    }
}

pub async fn update(_: ApiUser, State(state): State<AppState>, Path(raw): Path<String>, body: Bytes) -> AppResult<Json<Value>> {
    let did = id(&raw)?;
    let current = Device::find(&state.db, did).await?.ok_or_else(AppError::not_found)?;
    let mut a = parse(&body, false)?;
    let next = a.get("command").and_then(Value::as_str).unwrap_or(&current.command);
    if !(current.command == "pause" && next == "pause") {
        a.insert("paused_at".into(), Value::Null);
    }
    // Starts the timed override: `guested()` counts `screen_duration` seconds from `commanded_at`.
    if a.get("command").and_then(Value::as_str) == Some("guest") {
        a.insert("commanded_at".into(), now().format("%Y-%m-%d %H:%M:%S%.3f").to_string().into());
    }
    let d = Device::update(&state.db, did, &a).await.map_err(|e| AppError::from_db(e, Some(&a)).instance(INSTANCE))?;
    let d = d.ok_or_else(AppError::not_found)?;
    Ok(data(view(&state, &d).await?))
}

pub async fn delete(_: ApiUser, State(state): State<AppState>, Path(raw): Path<String>) -> AppResult<Json<Value>> {
    let did = id(&raw)?;
    let d = Device::find(&state.db, did).await?.ok_or_else(AppError::not_found)?;
    let out = view(&state, &d).await?;
    for kind_ in ["error", "welcome"] {
        for s in Screen::where_(&state.db, &attrs(json!({ "device_id": did, "kind": kind_ }))).await? {
            render::delete_screen(&state, s.id).await?;
        }
    }
    Device::delete(&state.db, did).await?;
    Ok(data(out))
}
