//! `Devices::Creator`: find-or-create a device by MAC, with its welcome screen and playlist.

use serde_json::json;

use super::interrupts;
use crate::{
    error::{AppError, AppResult},
    models::{
        Attrs, attrs,
        device::Device,
        model::Model,
        playlist::Playlist,
    },
    state::AppState,
};

/// Ok(Err(message)) is the Ruby `Failure(string)` (callers answer 404 problems).
pub async fn create(state: &AppState, given: Attrs) -> AppResult<Result<Device, String>> {
    let pool = &state.db;
    if let Some(mac) = given.get("mac_address").and_then(|m| m.as_str())
        && let Some(mut found) = Device::find_by(pool, &attrs(json!({ "mac_address": mac }))).await?
    {
        if found.firmware_reset {
            found = Device::update(pool, found.id, &attrs(json!({ "firmware_reset": false }))).await?.unwrap_or(found);
        } else {
            found.api_key = Some(String::new());
        }
        return Ok(Ok(found));
    }
    let Some(model_id) = given.get("model_id").and_then(|v| v.as_i64()) else { return Ok(Err("Model_id must be filled.".into())) };
    if Model::find(pool, model_id).await?.is_none() {
        return Ok(Err(format!("Key (model_id)=({model_id}) is not present in table \"model\".")));
    }
    let mut row = Device::defaults(model_id);
    for (k, v) in given {
        if !(k == "api_key" && v.is_null()) {
            row.insert(k, v);
        }
    }
    let device = match Device::create(pool, &row).await {
        Ok(d) => d,
        Err(e) => return Ok(Err(AppError::from_db(e, Some(&row)).problem.detail.unwrap_or_else(|| "Unable to create device.".into()))),
    };
    let screen = interrupts::welcome(state, &device).await?;
    if device.playlist_id.is_none() {
        let p = Playlist::create_with_items(
            pool,
            &attrs(json!({ "name": format!("device_{}", device.id), "label": device.label })),
            &[screen.id],
        )
        .await?;
        Device::update(pool, device.id, &attrs(json!({ "playlist_id": p.id }))).await?;
    }
    Ok(Ok(Device::find(pool, device.id).await?.ok_or_else(AppError::not_found)?))
}
