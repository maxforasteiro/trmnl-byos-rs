//! `Screens::Interrupter`, `Screens::Positioner` and the interrupt screens (docs/spec/api.md §1.2, jobs.md §2).

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use chrono::NaiveDateTime;
use serde_json::json;

use super::upload_path;
use crate::{
    error::{AppError, AppResult},
    jobs::kind,
    models::{
        Attrs, attrs,
        device::Device,
        playlist::Playlist,
        playlist_item::{MAX_REFRESH_SECS, MIN_REFRESH_SECS, PlaylistItem},
        screen::Screen,
    },
    render,
    state::AppState,
};

/// What `/api/display` shows: a stored screen or a faux (non-DB) one.
pub struct Shown {
    /// The stored screen this was built from (`None` for faux screens).
    pub screen_id: Option<i64>,
    /// `Screen#image_name_with_timestamp` (or the faux name).
    pub name_with_timestamp: Option<String>,
    /// Plain filename (`error_3.png`), used for error screens.
    pub name: Option<String>,
    /// Path relative to the host, `/uploads/<id>` or an asset path.
    pub path: Option<String>,
    /// Per-item / cache-header override of the device refresh rate (seconds).
    pub refresh_rate: Option<i64>,
    /// The playlist item's own (clamped) rate before the cache-expiry cap, to recompute the cap after a refresh.
    pub item_rate: Option<i64>,
}

impl Shown {
    pub fn screen(s: &Screen) -> Self {
        Self {
            screen_id: Some(s.id),
            name_with_timestamp: s.image_name_with_timestamp(),
            name: s.image_filename().map(str::to_owned),
            path: s.image_id().map(upload_path),
            refresh_rate: None,
            item_rate: None,
        }
    }
}

pub type Outcome = Result<Shown, String>;

const BUTTONS: [&str; 2] = ["button", "EXT0"];
const COMMANDS: [&str; 14] = [
    "guest",
    "identify",
    "pause",
    "screen_backward",
    "screen_first",
    "screen_forward",
    "screen_last",
    "screen_refresh",
    "screen_wipe",
    "sleep",
    "restart_playlist",
    "rewind",
    "send_to_me",
    "guest_mode",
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
async fn position(state: &AppState, device_id: i64, dir: Dir, at: NaiveDateTime) -> AppResult<Result<(Screen, Option<i64>, Option<i64>), String>> {
    let pool = &state.db;
    let Some(device) = Device::find(pool, device_id).await? else { return Ok(Err("Device not found.".into())) };
    if dir == Dir::None {
        return match device.screen_id {
            Some(id) => match Screen::find(pool, id).await? {
                Some(s) => Ok(Ok((s, None, None))),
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
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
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
    let item_rate = item_rate(&item);
    let rate = capped_rate(&mut tx, &device, &screen, item_rate, at).await?;
    tx.commit().await?;
    Ok(Ok((screen, rate, item_rate)))
}

/// Seconds until the earliest expiry strictly after `at`; elapsed ones are ignored so they cannot mask later valid ones.
fn seconds_to_next_expiry(expiries: &[String], at: NaiveDateTime) -> Option<i64> {
    let next = expiries.iter().filter_map(|e| NaiveDateTime::parse_from_str(e, "%Y-%m-%d %H:%M:%S").ok()).filter(|e| *e > at).min()?;
    Some((next - at).num_seconds())
}

fn item_rate(item: &PlaylistItem) -> Option<i64> {
    item.refresh_rate.filter(|r| *r > 0).map(|r| r.clamp(MIN_REFRESH_SECS, MAX_REFRESH_SECS))
}

/// Seconds to show `screen`: the item's own duration `rate` (else the device rate), capped at the remaining lifetime
/// of the extension's data when it honors cache headers. `None` keeps the device rate.
async fn capped_rate(conn: &mut sqlx::SqliteConnection, device: &Device, screen: &Screen, mut rate: Option<i64>, at: NaiveDateTime) -> AppResult<Option<i64>> {
    if let Some(ext) = screen.extension_id {
        let expiries: Vec<String> =
            sqlx::query_scalar("SELECT j.value FROM extension_exchange x JOIN extension e ON e.id = x.extension_id, json_each(x.expires) j WHERE e.id = ? AND e.honor_cache_headers = 1")
                .bind(ext)
                .fetch_all(&mut *conn)
                .await?;
        if let Some(left) = seconds_to_next_expiry(&expiries, at) {
            // Only overrides are range-limited; the cap never raises or alters the device's own rate.
            rate = Some(rate.unwrap_or(device.refresh_rate).min(left.clamp(MIN_REFRESH_SECS, MAX_REFRESH_SECS)));
        }
    }
    Ok(rate)
}

async fn step(state: &AppState, device: &Device, dir: Dir, at: NaiveDateTime) -> AppResult<Outcome> {
    Ok(position(state, device.id, dir, at).await?.map(|(s, refresh_rate, item_rate)| Shown { refresh_rate, item_rate, ..Shown::screen(&s) }))
}

async fn sleep_pause_or_forward(state: &AppState, device: &Device, at: NaiveDateTime) -> AppResult<Outcome> {
    if device.asleep(at) {
        Ok(Ok(Shown::screen(&sleep_screen(state, device).await?)))
    } else if device.guested(at) || device.paused() {
        step(state, device, Dir::None, at).await
    } else {
        step(state, device, Dir::Forward, at).await
    }
}

async fn run_command(state: &AppState, device: &Device, command: &str, at: NaiveDateTime) -> AppResult<Outcome> {
    let device = Device::update(&state.db, device.id, &attrs(json!({ "commanded_at": fmt(at) }))).await?.ok_or_else(AppError::not_found)?;
    match command {
        "guest" if device.screen_duration_until(at) > 0 => Ok(Ok(Shown::screen(&guest_screen(state, &device).await?))),
        "guest" => step(state, &device, Dir::Forward, at).await,
        "identify" => Ok(Ok(Shown::screen(&identify_screen(state, &device).await?))),
        "pause" if device.paused() => {
            Device::update(&state.db, device.id, &attrs(json!({ "paused_at": null }))).await?;
            step(state, &device, Dir::Forward, at).await
        }
        "pause" => {
            Device::update(&state.db, device.id, &attrs(json!({ "paused_at": fmt(at) }))).await?;
            step(state, &device, Dir::None, at).await
        }
        "screen_first" | "restart_playlist" => step(state, &device, Dir::First, at).await,
        "screen_forward" => step(state, &device, Dir::Forward, at).await,
        "screen_backward" | "rewind" => step(state, &device, Dir::Backward, at).await,
        "screen_last" => step(state, &device, Dir::Last, at).await,
        "screen_refresh" => match position(state, device.id, Dir::Backward, at).await? {
            Err(m) => Ok(Err(m)),
            Ok((current, _, _)) => {
                if let Some(ext) = current.extension_id {
                    state.jobs.enqueue(kind::EXTENSION_SCREEN, json!([ext, null, device.id])).await?;
                }
                Ok(Ok(Shown::screen(&refresh_screen(state, &device).await?)))
            }
        },
        "screen_wipe" => {
            Device::update(&state.db, device.id, &attrs(json!({ "command": "screen_forward" }))).await?;
            let faux = crate::render::faux::Faux::wiper();
            Ok(Ok(Shown { screen_id: None, name_with_timestamp: Some(faux.name.clone()), name: Some(faux.name.clone()), path: Some(faux.image_uri()), refresh_rate: None, item_rate: None }))
        }
        "sleep" => sleep_pause_or_forward(state, &device, at).await,
        other => Ok(Err(format!("Invalid device command: {other}. Please check your device's settings."))),
    }
}

type Gate = Arc<tokio::sync::Mutex<Option<(Instant, Option<String>)>>>;

/// After a failed render, wakes within this window reuse the failure instead of hitting the renderer again.
const FAILURE_BACKOFF: Duration = Duration::from_secs(5);

/// One gate per (extension, screen model, device): concurrent manual wakes share a single render attempt and its outcome.
/// Idle gates (no waiter, no recent failure) are pruned on lookup.
fn gate(state: &AppState, ext: i64, model: i64, device: i64) -> Gate {
    let mut gates = state.refresh_gates.lock().unwrap();
    gates.retain(|_, g| Arc::strong_count(g) > 1 || g.try_lock().map_or(true, |a| a.as_ref().is_some_and(|(t, e)| e.is_some() && t.elapsed() < FAILURE_BACKOFF)));
    gates.entry((ext, model, device)).or_default().clone()
}

/// Render the extension screen now, unless another wake's attempt finished after this one started (reuse its
/// outcome, errors included) or failed within `FAILURE_BACKOFF`. Runs detached so a timed-out wait never cancels
/// a render midway (it still lands for the next view).
async fn render_once(state: &AppState, ext: i64, model: i64, device: i64, wait: Duration) -> anyhow::Result<()> {
    let (started, gate, state) = (Instant::now(), gate(state, ext, model, device), state.clone());
    let task = tokio::spawn(async move {
        let mut last = gate.lock().await;
        if let Some((at, outcome)) = &*last
            && (*at >= started || (outcome.is_some() && at.elapsed() < FAILURE_BACKOFF))
        {
            return outcome.as_deref().map_or(Ok(()), |e| Err(anyhow::anyhow!("{e}")));
        }
        let result = crate::extensions::generate::upsert_screen(&state, ext, Some(model), Some(device)).await;
        *last = Some((Instant::now(), result.as_ref().err().map(|e| format!("{e:#}"))));
        result
    });
    tokio::time::timeout(wait, task).await??
}

/// Manual wake: re-render the command-selected extension screen and serve that same screen reloaded by id. Any
/// failure or timeout falls back to the cached screen already in `shown` (no DB transaction is held while rendering).
async fn freshen(state: &AppState, device: i64, shown: Outcome, at: NaiveDateTime) -> Outcome {
    let Ok(cached) = &shown else { return shown };
    let Some(screen_id) = cached.screen_id else { return shown };
    let result: anyhow::Result<Option<Shown>> = async {
        let Some(screen) = Screen::find(&state.db, screen_id).await? else { return Ok(None) };
        let Some(ext) = screen.extension_id else { return Ok(None) };
        render_once(state, ext, screen.model_id, device, Duration::from_secs(state.config.manual_refresh_timeout)).await?;
        let Some(fresh) = Screen::find(&state.db, screen_id).await? else { return Ok(None) };
        // The refresh may have changed the cache headers: recompute the cap from the fresh expiries.
        let mut conn = state.db.acquire().await?;
        let refresh_rate = match Device::find(&mut *conn, device).await? {
            Some(d) => capped_rate(&mut conn, &d, &fresh, cached.item_rate, at).await.unwrap_or(cached.refresh_rate),
            None => cached.refresh_rate,
        };
        Ok(Some(Shown { refresh_rate, item_rate: cached.item_rate, ..Shown::screen(&fresh) }))
    }
    .await;
    match result {
        Ok(Some(fresh)) => Ok(fresh),
        Ok(None) => shown,
        Err(e) => {
            tracing::warn!(error = %e, screen = screen_id, "manual refresh: fresh render unavailable; serving cached screen");
            shown
        }
    }
}

/// `Screens::Interrupter.call(device, event:)`.
pub async fn interrupt(state: &AppState, device: &Device, event: Option<&str>, at: NaiveDateTime) -> AppResult<Outcome> {
    match event {
        Some(e) if BUTTONS.contains(&e) => {
            let command = device.command.clone();
            let out = run_command(state, device, &command, at).await?;
            if command == "screen_refresh" {
                return Ok(out);
            }
            Ok(freshen(state, device.id, out, at).await)
        }
        Some(e) if COMMANDS.contains(&e) => run_command(state, device, e, at).await,
        _ => sleep_pause_or_forward(state, device, at).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_expiry_ignores_elapsed_and_sub_second_sources() {
        let at = NaiveDateTime::parse_from_str("2026-12-21 10:00:00.600", "%Y-%m-%d %H:%M:%S%.f").unwrap();
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(seconds_to_next_expiry(&v(&["2026-12-21 09:59:00", "2026-12-21 10:05:00"]), at), Some(299));
        // 10:00:01 is 0.4s ahead: still the earliest valid source (capped later by the floor), not masked by 10:05.
        assert_eq!(seconds_to_next_expiry(&v(&["2026-12-21 10:00:01", "2026-12-21 10:05:00"]), at), Some(0));
        assert_eq!(seconds_to_next_expiry(&v(&["2026-12-21 10:00:00", "bad"]), at), None);
        assert_eq!(seconds_to_next_expiry(&[], at), None);
    }
}
