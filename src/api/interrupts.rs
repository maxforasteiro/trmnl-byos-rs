//! `Screens::Interrupter`, `Screens::Positioner` and the interrupt screens (docs/spec/api.md §1.2, jobs.md §2).

use chrono::NaiveDateTime;
use serde_json::json;

use super::upload_path;
use crate::{
    render,
    state::AppState,
    error::{AppError, AppResult},
    jobs::kind,
    models::{
        Attrs, attrs, now,
        device::Device,
        playlist::Playlist,
        playlist_item::PlaylistItem,
        screen::Screen,
    },
};

/// What `/api/display` shows: a stored screen or a faux (non-DB) one.
pub struct Shown {
    /// `Screen#image_name_with_timestamp` (or the faux name).
    pub name_with_timestamp: Option<String>,
    /// Plain filename (`error_3.png`), used for error screens.
    pub name: Option<String>,
    /// Path relative to the host, `/uploads/<id>` or an asset path.
    pub path: Option<String>,
}

impl Shown {
    pub fn screen(s: &Screen) -> Self {
        Self {
            name_with_timestamp: s.image_name_with_timestamp(),
            name: s.image_filename().map(str::to_owned),
            path: s.image_id().map(upload_path),
        }
    }
}

pub type Outcome = Result<Shown, String>;

const BUTTONS: [&str; 2] = ["button", "EXT0"];
const COMMANDS: [&str; 14] = [
    "guest", "identify", "pause", "screen_backward", "screen_first", "screen_forward", "screen_last", "screen_refresh", "screen_wipe",
    "sleep", "restart_playlist", "rewind", "send_to_me", "guest_mode",
];

#[derive(Clone, Copy, PartialEq)]
enum Dir {
    None,
    Forward,
    Backward,
    First,
    Last,
}

/// Render (or fetch the cached) interrupt screen via the render pipeline. If rendering is unavailable (no
/// Chromium, ...) fall back to an image-less screen row so the device loop keeps working.
async fn interrupt_screen(state: &AppState, device: &Device, kind_: &str, message: Option<&str>) -> AppResult<Screen> {
    match render::render_interrupt(state, device, kind_, message).await {
        Ok(s) => Ok(s),
        Err(e) => {
            tracing::warn!(error = %e, kind = kind_, "interrupt screen render failed; using placeholder");
            let a = device.screen_attributes(kind_);
            let name = a["name"].as_str().unwrap_or_default().to_owned();
            let mut row = Attrs::new();
            for k in ["label", "device_id", "kind"] {
                row.insert(k.into(), a[k].clone());
            }
            let mut conn = state.db.acquire().await?;
            Ok(Screen::upsert(&mut conn, device.model_id, &name, &row).await?)
        }
    }
}

pub async fn welcome(state: &AppState, d: &Device) -> AppResult<Screen> {
    interrupt_screen(state, d, "welcome", None).await
}

pub async fn error_screen(state: &AppState, d: &Device, message: &str) -> AppResult<Screen> {
    interrupt_screen(state, d, "error", Some(message)).await
}

async fn sleep_screen(state: &AppState, d: &Device) -> AppResult<Screen> {
    interrupt_screen(state, d, "sleep", None).await
}

async fn identify_screen(state: &AppState, d: &Device) -> AppResult<Screen> {
    interrupt_screen(state, d, "identify", None).await
}

async fn guest_screen(state: &AppState, d: &Device) -> AppResult<Screen> {
    let s = interrupt_screen(state, d, "guest", None).await?;
    Device::update(&state.db, d.id, &attrs(json!({ "screen_id": s.id }))).await?;
    Ok(s)
}

async fn refresh_screen(state: &AppState, d: &Device) -> AppResult<Screen> {
    interrupt_screen(state, d, "refresh", None).await
}

fn fmt(t: NaiveDateTime) -> String {
    t.format("%Y-%m-%d %H:%M:%S%.3f").to_string()
}

/// `Screens::Positioner`: pick the next screen on the device's playlist and remember it on the device.
async fn position(state: &AppState, device_id: i64, dir: Dir) -> AppResult<Result<Screen, String>> {
    let pool = &state.db;
    let Some(device) = Device::find(pool, device_id).await? else { return Ok(Err("Device not found.".into())) };
    if dir == Dir::None {
        return match device.screen_id {
            Some(id) => match Screen::find(pool, id).await? {
                Some(s) => Ok(Ok(s)),
                None => Ok(Err("Device has no associated screen.".into())),
            },
            None => Ok(Err("Device has no associated screen.".into())),
        };
    }
    let Some(playlist) = (match device.playlist_id {
        Some(id) => Playlist::find(pool, id).await?,
        None => None,
    }) else {
        return Ok(Err("Device has no associated playlist.".into()));
    };
    let mut tx = pool.begin().await?;
    let item = if playlist.manual() {
        playlist.current_item(&mut *tx).await?
    } else {
        let at = playlist.current_item_position(&mut tx).await?;
        let item = match dir {
            Dir::Forward => PlaylistItem::subsequent(&mut tx, playlist.id, at).await?,
            Dir::Backward => PlaylistItem::previous(&mut tx, playlist.id, at).await?,
            Dir::First => PlaylistItem::first(&mut *tx, playlist.id).await?,
            Dir::Last => PlaylistItem::last(&mut *tx, playlist.id).await?,
            Dir::None => None,
        };
        if let Some(i) = &item {
            Playlist::update_current_item(&mut *tx, playlist.id, Some(i.id)).await?;
        }
        item
    };
    let Some(item) = item else { return Ok(Err("Playlist is empty.".into())) };
    let Some(screen) = Screen::find(&mut *tx, item.screen_id).await? else { return Ok(Err("Playlist screen is missing.".into())) };
    Device::update(&mut *tx, device.id, &attrs(json!({ "screen_id": screen.id }))).await?;
    tx.commit().await?;
    Ok(Ok(screen))
}

async fn step(state: &AppState, device: &Device, dir: Dir) -> AppResult<Outcome> {
    Ok(position(state, device.id, dir).await?.map(|s| Shown::screen(&s)))
}

async fn sleep_pause_or_forward(state: &AppState, device: &Device, at: NaiveDateTime) -> AppResult<Outcome> {
    if device.asleep(at) {
        Ok(Ok(Shown::screen(&sleep_screen(state, device).await?)))
    } else if device.guested(at) || device.paused() {
        step(state, device, Dir::None).await
    } else {
        step(state, device, Dir::Forward).await
    }
}

async fn run_command(state: &AppState, device: &Device, command: &str, at: NaiveDateTime) -> AppResult<Outcome> {
    let device = Device::update(&state.db, device.id, &attrs(json!({ "commanded_at": fmt(at) }))).await?.ok_or_else(AppError::not_found)?;
    match command {
        "guest" if device.screen_duration_until(at) > 0 => Ok(Ok(Shown::screen(&guest_screen(state, &device).await?))),
        "guest" => step(state, &device, Dir::Forward).await,
        "identify" => Ok(Ok(Shown::screen(&identify_screen(state, &device).await?))),
        "pause" if device.paused() => {
            Device::update(&state.db, device.id, &attrs(json!({ "paused_at": null }))).await?;
            step(state, &device, Dir::Forward).await
        }
        "pause" => {
            Device::update(&state.db, device.id, &attrs(json!({ "paused_at": fmt(at) }))).await?;
            step(state, &device, Dir::None).await
        }
        "screen_first" | "restart_playlist" => step(state, &device, Dir::First).await,
        "screen_forward" => step(state, &device, Dir::Forward).await,
        "screen_backward" | "rewind" => step(state, &device, Dir::Backward).await,
        "screen_last" => step(state, &device, Dir::Last).await,
        "screen_refresh" => match position(state, device.id, Dir::Backward).await? {
            Err(m) => Ok(Err(m)),
            Ok(current) => {
                if let Some(ext) = current.extension_id {
                    state.jobs.enqueue(kind::EXTENSION_SCREEN, json!([ext, null, device.id])).await?;
                }
                Ok(Ok(Shown::screen(&refresh_screen(state, &device).await?)))
            }
        },
        "screen_wipe" => {
            Device::update(&state.db, device.id, &attrs(json!({ "command": "screen_forward" }))).await?;
            let faux = crate::render::faux::Faux::wiper();
            Ok(Ok(Shown { name_with_timestamp: Some(faux.name.clone()), name: Some(faux.name.clone()), path: Some(faux.image_uri()) }))
        }
        "sleep" => sleep_pause_or_forward(state, &device, at).await,
        other => Ok(Err(format!("Invalid device command: {other}. Please check your device's settings."))),
    }
}

/// `Screens::Interrupter.call(device, event:)`.
pub async fn interrupt(state: &AppState, device: &Device, event: Option<&str>) -> AppResult<Outcome> {
    let at = now();
    match event {
        Some(e) if BUTTONS.contains(&e) => {
            let command = device.command.clone();
            run_command(state, device, &command, at).await
        }
        Some(e) if COMMANDS.contains(&e) => run_command(state, device, e, at).await,
        _ => sleep_pause_or_forward(state, device, at).await,
    }
}
