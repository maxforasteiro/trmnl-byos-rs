//! JSON views of the management API (key order matters; see docs/spec/api.md §3).

use chrono::{Local, NaiveDateTime, NaiveTime, TimeZone, Utc};
use serde_json::{Value, json};
use sqlx::SqliteConnection;

use super::upload_path;
use crate::models::{
    device::Device, extension::Extension, extension_exchange::ExtensionExchange, firmware::Firmware, model::Model, playlist::Playlist,
    playlist_item::PlaylistItem, screen::Screen,
};

/// `%Y-%m-%dT%H:%M:%S%:z` in the server's local zone.
pub fn ts(t: NaiveDateTime) -> String {
    Utc.from_utc_datetime(&t).with_timezone(&Local).format("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

pub fn ts_opt(t: Option<NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |t| Value::String(ts(t)))
}

pub fn tod(t: Option<NaiveTime>) -> Value {
    t.map_or(Value::Null, |t| Value::String(t.format("%H:%M:%S").to_string()))
}

pub fn device(d: &Device, model: Option<&Model>) -> Value {
    json!({
        "id": d.id, "model_id": d.model_id, "playlist_id": d.playlist_id, "screen_id": d.screen_id, "label": d.label,
        "mac_address": d.mac_address, "api_key": d.api_key, "firmware_profile": d.firmware_profile, "firmware_update": d.firmware_update,
        "firmware_reset": d.firmware_reset, "firmware_version": d.firmware_version, "wifi_band": d.wifi_band, "wifi_signal": d.wifi_signal,
        "battery_charge": d.battery_charge, "battery_voltage": d.battery_voltage, "charging": d.charging, "refresh_rate": d.refresh_rate,
        "image_cached": d.image_cached, "image_timeout": d.image_timeout, "wake_reason": d.wake_reason, "wake_duration": d.wake_duration,
        "display_compatibility": d.display_compatibility, "panel_revision": d.panel_revision, "display_profile": d.display_profile,
        "command": d.command, "screen_duration": d.screen_duration, "touch_bar": d.touch_bar, "sleep_start_at": tod(d.sleep_start_at),
        "sleep_stop_at": tod(d.sleep_stop_at), "commanded_at": ts_opt(d.commanded_at), "paused_at": ts_opt(d.paused_at),
        "synced_at": ts_opt(d.synced_at), "setup_at": ts_opt(d.setup_at), "created_at": ts(d.created_at), "updated_at": ts(d.updated_at),
        "width": model.map(|m| m.width), "height": model.map(|m| m.height),
    })
}

pub fn model(m: &Model) -> Value {
    json!({
        "default_palette_id": m.default_palette_id, "id": m.id, "name": m.name, "label": m.label, "description": m.description,
        "kind": m.kind, "mime_type": m.mime_type, "colors": m.colors, "bit_depth": m.bit_depth, "rotation": m.rotation,
        "offset_x": m.offset_x, "offset_y": m.offset_y, "scale_factor": m.scale_factor, "css": m.css.0, "width": m.width,
        "height": m.height, "created_at": ts(m.created_at), "updated_at": ts(m.updated_at),
    })
}

pub fn screen(s: &Screen) -> Value {
    let mut v = json!({ "id": s.id, "model_id": s.model_id, "label": s.label, "name": s.name, "created_at": ts(s.created_at), "updated_at": ts(s.updated_at) });
    if let Some(id) = s.image_id() {
        let o = v.as_object_mut().expect("object");
        o.insert("filename".into(), json!(s.image_filename()));
        o.insert("mime_type".into(), json!(s.image_mime_type()));
        o.insert("bit_depth".into(), json!(s.image_bit_depth()));
        o.insert("width".into(), json!(s.image_width()));
        o.insert("height".into(), json!(s.image_height()));
        o.insert("size".into(), json!(s.image_size()));
        o.insert("uri".into(), json!(upload_path(id)));
    }
    v
}

fn item(i: &PlaylistItem) -> Value {
    json!({ "id": i.id, "screen_id": i.screen_id, "position": i.position, "created_at": ts(i.created_at), "updated_at": ts(i.updated_at) })
}

pub async fn playlist(conn: &mut SqliteConnection, p: &Playlist) -> sqlx::Result<Value> {
    let items: Vec<Value> = p.items(&mut *conn).await?.iter().map(item).collect();
    Ok(json!({
        "id": p.id, "name": p.name, "label": p.label, "current_item_id": p.current_item_id, "mode": p.mode,
        "created_at": ts(p.created_at), "updated_at": ts(p.updated_at), "items": items,
    }))
}

pub async fn firmware(conn: &mut SqliteConnection, f: &Firmware) -> sqlx::Result<Value> {
    let mut v = json!({ "id": f.id, "version": f.version, "created_at": ts(f.created_at), "updated_at": ts(f.updated_at), "file_name": format!("{}.bin", f.version) });
    let o = v.as_object_mut().expect("object");
    if let Some(id) = f.attachment_id() {
        let meta = f.attachment_data.get("metadata");
        o.insert("mime_type".into(), meta.and_then(|m| m.get("mime_type")).cloned().unwrap_or(Value::Null));
        o.insert("size".into(), meta.and_then(|m| m.get("size")).cloned().unwrap_or(Value::Null));
        o.insert("uri".into(), json!(upload_path(id)));
    }
    o.insert("model_ids".into(), json!(f.model_ids(&mut *conn).await?));
    Ok(v)
}

pub async fn extension(conn: &mut SqliteConnection, e: &Extension) -> sqlx::Result<Value> {
    Ok(json!({
        "id": e.id, "label": e.label, "name": e.name, "description": e.description, "kind": e.kind, "mode": e.mode, "tags": e.tags.0,
        "static_body": e.static_body.0, "fields": e.fields.0, "template": e.template, "data": e.data.0, "interval": e.interval,
        "unit": e.unit, "days": e.days.0, "last_day_of_month": e.last_day_of_month, "start_at": ts(e.start_at),
        "created_at": ts(e.created_at), "updated_at": ts(e.updated_at),
        "model_ids": e.model_ids(&mut *conn).await?, "device_ids": e.device_ids(&mut *conn).await?,
    }))
}

pub fn exchange(x: &ExtensionExchange) -> Value {
    json!({
        "id": x.id, "headers": x.headers.0, "verb": x.verb, "template": x.template, "body": x.body.0, "data": x.data.0,
        "errors": x.errors.0, "refreshed_at": ts_opt(x.refreshed_at), "created_at": ts(x.created_at), "updated_at": ts(x.updated_at),
    })
}
