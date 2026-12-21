//! Devices admin (docs/spec/web.md §7).

use axum::{
    Router,
    extract::Path,
    routing::{delete as delete_route, get, post},
};
use chrono::{NaiveTime, Utc};
use serde_json::{Value, json};

use super::{
    ctx::{Ctx, Params, R, Web, WebErr, db_flash, id},
    html::*,
    page::*,
};
use crate::{
    models::{
        Attrs, attrs,
        device::{Device, random_alphanumeric, random_mac},
        model::Model,
        playlist::Playlist,
        screen::Screen,
    },
    render,
    state::AppState,
};

mod import;
mod logs;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/devices", get(index).post(create))
        .route("/devices/new", get(new))
        .route("/devices/{id}", get(show).put(update).delete(delete))
        .route("/devices/{id}/edit", get(edit))
        .route("/devices/{device_id}/logs", get(logs::index))
        .route("/devices/{device_id}/logs/{id}", get(logs::show).delete(logs::delete))
        .route("/bulk/devices/{device_id}/logs", delete_route(logs::delete_every))
        .route("/bulk/devices/import", post(import::import))
}

const TIPS: &[&str] = &["Info", "New", "Bulk Import", "Search", "Clear", "View", "Edit", "Logs", "Delete"];

const COMMANDS: &[(&str, &str)] = &[
    ("Guest", "guest"),
    ("Identify", "identify"),
    ("Pause", "pause"),
    ("Previous Screen", "screen_backward"),
    ("First Screen", "screen_first"),
    ("Next Screen", "screen_forward"),
    ("Last Screen", "screen_last"),
    ("Screen Refresh", "screen_refresh"),
    ("Screen Wipe", "screen_wipe"),
    ("Sleep", "sleep"),
];

fn command_label(v: &str) -> String {
    COMMANDS.iter().find(|(_, c)| *c == v).map(|(l, _)| (*l).to_owned()).unwrap_or_else(|| v.to_owned())
}

pub(crate) async fn find(c: &Ctx, id_s: &str) -> Result<Device, WebErr> {
    Device::find(&c.state.db, id(id_s)?).await?.ok_or_else(WebErr::not_found)
}

fn label_of(d: &Device) -> String {
    d.label.clone().unwrap_or_default()
}

/// Current screen of a device (playlist's current item), else the faux setup screen.
async fn thumb(c: &Ctx, d: &Device, m: &Model) -> sqlx::Result<String> {
    let mut screen = None;
    if let Some(pid) = d.playlist_id
        && let Some(pl) = Playlist::find(&c.state.db, pid).await?
        && let Some(item) = pl.current_item(&c.state.db).await?
    {
        screen = Screen::find(&c.state.db, item.screen_id).await?;
    }
    Ok(match screen {
        Some(s) => screen_thumb_for(&s, m.width, m.height),
        None => screen_thumb(d.id, "Faux", &asset("setup.svg"), 800, 480),
    })
}

fn measurements(d: &Device) -> String {
    let battery = if d.charging || d.battery_voltage >= 4.2 {
        r#"<meter min="0" max="100" value="100" class="battery"></meter> Charging"#.to_owned()
    } else {
        let pct = d.battery_percentage();
        format!(r#"<meter min="0" low="25" high="75" optimum="95" max="100" value="{pct}" class="battery"></meter> Battery ({pct:.0}%)"#)
    };
    let wifi = d.wifi_percentage();
    let band = if d.wifi_band == 0.0 { "WiFi".to_owned() } else { format!("{} GHz", d.wifi_band) };
    format!(
        r#"<div class="measurements"><label class="measurement">{battery}</label><label class="measurement"><meter min="0" low="25" high="75" optimum="95" max="100" value="{wifi}" class="signal"></meter> {band} ({wifi}%)</label></div>"#
    )
}

async fn index_body(c: &Ctx, query: &str) -> sqlx::Result<String> {
    let devices = if query.is_empty() { Device::all(&c.state.db).await? } else { Device::search(&c.state.db, "label", query).await? };
    let mut cards = vec![];
    for d in &devices {
        let Some(m) = Model::find(&c.state.db, d.model_id).await? else { continue };
        let inner = format!(
            r#"<h2 class="label">{}</h2>{}<span><a href="/models/{}">{}</a></span><span><a href="/firmware">{}</a></span>{}<div class="actions">{}{}{}{}</div>"#,
            esc(&label_of(d)),
            thumb(c, d, &m).await?,
            m.id,
            esc(&m.label),
            esc(d.firmware_version.as_deref().unwrap_or("None")),
            measurements(d),
            action_view(&format!("/devices/{}", d.id)),
            action_edit(&format!("/devices/{}/edit", d.id)),
            action_logs(&format!("/devices/{}/logs", d.id)),
            action_delete(c.csrf(), &format!("/devices/{}", d.id), "device"),
        );
        cards.push(card(d.id, "device", &inner));
    }
    let bulk = popover_trigger(Some("bulk_import"), "bulk_import", "bulk_upload", 25, 25);
    Ok(index_page(Index {
        class: "page-devices",
        title: "Devices",
        actions: search_gallery("/devices", query) + &bulk + &action_new("/devices/new"),
        cards,
        empty: "No devices found.",
        tips: TIPS,
        popovers: import::popover(c) + &popover("devices/index", "overview"),
    }))
}

async fn index(w: Web, p: Params) -> R {
    let body = index_body(&w, p.query()).await?;
    Ok(index_response(w.0, &p, "/devices", "Devices", body))
}

async fn show_body(c: &Ctx, d: &Device) -> sqlx::Result<String> {
    let m = Model::find(&c.state.db, d.model_id).await?.ok_or(sqlx::Error::RowNotFound)?;
    let now = Utc::now().naive_utc();
    let plist = match d.playlist_id {
        Some(pid) => match Playlist::find(&c.state.db, pid).await? {
            Some(p) => format!(r#"<a href="/playlists/{}">{}</a>"#, p.id, esc(&p.label)),
            None => String::new(),
        },
        None => String::new(),
    };
    let label = label_of(d);
    let rows = dl_row("Model", Some("model"), &format!(r#"<a href="/models/{}">{}</a>"#, m.id, esc(&m.label)))
        + &dl_row("Playlist", Some("playlist"), &plist)
        + &dl_row_class("MAC Address", Some("mac_address"), "value bit-secret", &esc(d.mac_address.as_deref().unwrap_or_default()))
        + &dl_row_class("API Key", Some("api_key"), "value bit-secret", &esc(d.api_key.as_deref().unwrap_or_default()))
        + &dl_row("Refresh Rate", Some("refresh_rate"), &d.refresh_rate_until_wake(now, None).to_string())
        + &dl_row("Image Timeout", Some("image_timeout"), &d.image_timeout.to_string())
        + &dl_row("Image Cached", Some("image_cached"), &boolean(d.image_cached))
        + &dl_row("Dimensions", None, &format!("{}x{}", m.width, m.height))
        + &dl_row("Firmware Version", None, &format!(r#"<a href="/firmware">{}</a>"#, esc(d.firmware_version.as_deref().unwrap_or("None"))))
        + &dl_row("Firmware Update", Some("firmware_update"), &boolean(d.firmware_update))
        + &dl_row("Firmware Reset", Some("firmware_reset"), &boolean(d.firmware_reset))
        + &dl_row("Firmware Profile", Some("firmware_profile"), &boolean(d.firmware_profile))
        + &dl_row("Panel Revision", Some("panel_revision"), &esc(d.panel_revision.as_deref().unwrap_or("None")))
        + &dl_row("Display Compatibility", Some("display_compatibility"), &boolean(d.display_compatibility))
        + &dl_row("Display Profile", Some("display_profile"), &capitalize(&d.display_profile))
        + &dl_row("Command", Some("command"), &esc(&command_label(&d.command)))
        + &dl_row("Screen Duration", Some("screen_duration"), &format!("{} seconds", d.screen_duration))
        + &dl_row("Touch Bar", Some("touch_bar"), &capitalize(&d.touch_bar))
        + &dl_row("Wake Reason", Some("wake_reason"), &esc(d.wake_reason.as_deref().unwrap_or("None")))
        + &dl_row("Wake Duration", Some("wake_duration"), &format!("{} seconds", d.wake_duration))
        + &dl_row("Sleep Start", Some("sleep_start"), &d.sleep_start_at.map(|t| t.format("%H:%M:%S").to_string()).unwrap_or_default())
        + &dl_row("Sleep Stop", Some("sleep_stop"), &human_time(d.sleep_stop_at))
        + &dl_row("Commanded", Some("commanded_at"), &human_at(d.commanded_at))
        + &dl_row("Paused", Some("paused_at"), &human_at(d.paused_at))
        + &dl_row("Synchronized", Some("synced_at"), &human_at(d.synced_at))
        + &dl_row("Setup", Some("setup_at"), &human_at(d.setup_at))
        + &dl_row("Created", None, &human_at(Some(d.created_at)))
        + &dl_row("Updated", None, &human_at(Some(d.updated_at)));
    let inner = format!(
        r#"<div class="bit-card device"><h2 class="label">{}</h2>{}{}<div class="actions">{}{}</div>{}</div>{}"#,
        esc(&label),
        thumb(c, d, &m).await?,
        measurements(d),
        action_edit(&format!("/devices/{}/edit", d.id)),
        action_logs(&format!("/devices/{}/logs", d.id)),
        dl(&rows),
        all_popovers("devices")
    );
    Ok(body_page("page-devices", &[("Devices", Some("/devices")), (&label, None)], &inner, &["Edit", "Logs", "Info"]))
}

async fn show(w: Web, Path(id_s): Path<String>) -> R {
    let d = find(&w, &id_s).await?;
    let body = show_body(&w, &d).await?;
    Ok(w.0.page(&format!("{} Device", label_of(&d)), body))
}

fn defaults_fields(model_id: Option<i64>) -> Fields {
    let mut f = Fields::new();
    for (k, v) in [
        ("label", format!("Device {}", random_alphanumeric(5))),
        ("mac_address", random_mac()),
        ("api_key", random_alphanumeric(30)),
        ("refresh_rate", "900".into()),
        ("image_timeout", "0".into()),
        ("firmware_update", "1".into()),
        ("fast_refresh", "0".into()),
        ("screen_duration", "0".into()),
        ("command", "screen_forward".into()),
        ("model_id", model_id.map(|i| i.to_string()).unwrap_or_default()),
    ] {
        f.insert(k.into(), v);
    }
    f
}

fn record_fields(d: &Device) -> Fields {
    let b = |v: bool| if v { "1" } else { "0" }.to_owned();
    let t = |v: Option<NaiveTime>| v.map(|t| t.format("%H:%M:%S").to_string()).unwrap_or_default();
    let mut f = Fields::new();
    for (k, v) in [
        ("label", label_of(d)),
        ("model_id", d.model_id.to_string()),
        ("playlist_id", d.playlist_id.map(|i| i.to_string()).unwrap_or_default()),
        ("mac_address", d.mac_address.clone().unwrap_or_default()),
        ("api_key", d.api_key.clone().unwrap_or_default()),
        ("refresh_rate", d.refresh_rate.to_string()),
        ("image_timeout", d.image_timeout.to_string()),
        ("firmware_update", b(d.firmware_update)),
        ("fast_refresh", b(d.fast_refresh)),
        ("firmware_reset", b(d.firmware_reset)),
        ("display_compatibility", b(d.display_compatibility)),
        ("display_profile", d.display_profile.clone()),
        ("command", d.command.clone()),
        ("screen_duration", d.screen_duration.to_string()),
        ("touch_bar", d.touch_bar.clone()),
        ("scale_level", d.scale_level.clone().unwrap_or_default()),
        ("firmware_target", d.firmware_target.clone().unwrap_or_default()),
        ("sleep_start_at", t(d.sleep_start_at)),
        ("sleep_stop_at", t(d.sleep_stop_at)),
    ] {
        f.insert(k.into(), v);
    }
    f
}

async fn form_body(c: &Ctx, d: Option<&Device>, f: &Fields, errors: &Errors) -> sqlx::Result<String> {
    let models = Model::all(&c.state.db).await?;
    let playlists = Playlist::all(&c.state.db).await?;
    let (title, action, method, save, cancel) = match d {
        Some(d) => ("Edit Device", format!("/devices/{}", d.id), Some("put"), save_button("put", &format!("/devices/{}", d.id)), cancel_htmx(&format!("/devices/{}", d.id))),
        None => ("New Device", "/devices".to_owned(), None, save_button("post", "/devices"), cancel_link("/devices")),
    };
    let bool_of = |k: &str| bool_param(f, k);
    let model_val = val(f, "model_id", "");
    let model_default = if model_val.is_empty() && d.is_none() { models.iter().find(|m| m.label == "TRMNL OG (2-bit)").map(|m| m.id.to_string()).unwrap_or_default() } else { model_val.to_owned() };
    let secret = |key: &str, label: &str| {
        let id = format!("device_{key}");
        field(errors, key, &id, label, Some(key), &secret_input(&id, &format!("device[{key}]"), val(f, key, "")))
    };
    let command_opts: Vec<(String, String)> =
        std::iter::once(("Next Screen".to_owned(), "screen_forward".to_owned())).chain(COMMANDS.iter().map(|(l, v)| ((*l).to_owned(), (*v).to_owned()))).collect();
    let sel = |key: &str, label: &str, opts: &[(&str, &str)]| {
        let id = format!("device_{key}");
        let o: Vec<(String, String)> = opts.iter().map(|(l, v)| ((*l).to_owned(), (*v).to_owned())).collect();
        field(errors, key, &id, label, Some(key), &select(&id, &format!("device[{key}]"), &o, val(f, key, ""), ""))
    };
    let scale_opts: Vec<(String, String)> =
        std::iter::once(("Default".to_owned(), String::new())).chain(crate::render::mashup::SCALE_LEVELS.iter().map(|s| (capitalize(s), (*s).to_owned()))).collect();
    let fieldset = format!(
        r#"<fieldset class="column">{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}{}</fieldset>"#,
        field(errors, "label", "device_label", "Label", None, &text_input("device_label", "device[label]", val(f, "label", ""), r#"autocomplete="off""#)),
        field(
            errors,
            "model_id",
            "device_model_id",
            "Model",
            Some("model"),
            &id_select("device_model_id", "device[model_id]", models.iter().map(|m| (m.id, m.label.clone())).collect(), &model_default)
        ),
        field(
            errors,
            "playlist_id",
            "device_playlist_id",
            "Playlist",
            Some("playlist"),
            &id_select("device_playlist_id", "device[playlist_id]", playlists.iter().map(|p| (p.id, p.label.clone())).collect(), val(f, "playlist_id", ""))
        ),
        secret("mac_address", "MAC Address"),
        secret("api_key", "API Key"),
        input_row(errors, f, "device", "refresh_rate", "Refresh Rate", "number", "", r#"min="20""#),
        input_row(errors, f, "device", "image_timeout", "Image Timeout", "number", "", r#"min="0""#),
        field_checkbox(errors, "firmware_update", "device_firmware_update", "Firmware Update", Some("firmware_update"), bool_of("firmware_update"), "device[firmware_update]"),
        field_checkbox(errors, "fast_refresh", "device_fast_refresh", "Fast refresh hint (custom firmware only)", None, bool_of("fast_refresh"), "device[fast_refresh]"),
        field_checkbox(errors, "firmware_reset", "device_firmware_reset", "Firmware Reset", Some("firmware_reset"), bool_of("firmware_reset"), "device[firmware_reset]"),
        field_checkbox(
            errors,
            "display_compatibility",
            "device_display_compatibility",
            "Display Compatibility",
            Some("display_compatibility"),
            bool_of("display_compatibility"),
            "device[display_compatibility]"
        ),
        sel("display_profile", "Display Profile", &[("Default", "default"), ("A", "a"), ("B", "b")]),
        field(errors, "command", "device_command", "Command", Some("command"), &select("device_command", "device[command]", &command_opts, val(f, "command", "screen_forward"), "")),
        input_row(errors, f, "device", "screen_duration", "Screen Duration", "number", "", r#"min="0""#),
        sel("touch_bar", "Touch Bar", &[("Tap", "tap"), ("Swipe", "swipe")]),
        field(errors, "firmware_target", "device_firmware_target", "Firmware Target", None, &text_input("device_firmware_target", "device[firmware_target]", val(f, "firmware_target", ""), "")),
        field(errors, "scale_level", "device_scale_level", "Scale Level", None, &select("device_scale_level", "device[scale_level]", &scale_opts, val(f, "scale_level", ""), "")),
        input_row(errors, f, "device", "sleep_start_at", "Sleep Start", "time", "", ""),
        input_row(errors, f, "device", "sleep_stop_at", "Sleep Stop", "time", "", ""),
    );
    let head = match d {
        Some(d) => {
            let m = models.iter().find(|m| m.id == d.model_id);
            let (w, h) = m.map(|m| (m.width, m.height)).unwrap_or((800, 480));
            let _ = (w, h);
            format!(
                "{}{}",
                match m {
                    Some(m) => thumb(c, d, m).await?,
                    None => String::new(),
                },
                measurements(d)
            )
        }
        None => String::new(),
    };
    let form = format!(
        r#"<div class="bit-card device"><h1 class="label">{title}</h1>{head}<form action="{action}" method="post" class="bit-form">{}{fieldset}<div class="form-actions">{save}{cancel}</div></form></div>{}"#,
        c.form_fields(method),
        all_popovers("devices")
    );
    let crumbs: Vec<(String, Option<String>)> = match d {
        Some(d) => vec![("Devices".into(), Some("/devices".into())), (label_of(d), Some(format!("/devices/{}", d.id))), ("Edit".into(), None)],
        None => vec![("Devices".into(), Some("/devices".into())), ("New".into(), None)],
    };
    let refs: Vec<(&str, Option<&str>)> = crumbs.iter().map(|(a, b)| (a.as_str(), b.as_deref())).collect();
    Ok(body_page("page-devices", &refs, &form, &["Info"]))
}

async fn new(w: Web) -> R {
    let models = Model::all(&w.state.db).await?;
    let mid = models.iter().find(|m| m.label == "TRMNL OG (2-bit)").map(|m| m.id);
    let body = form_body(&w, None, &defaults_fields(mid), &Errors::new()).await?;
    Ok(w.0.page("New Device", body))
}

async fn edit(w: Web, Path(id_s): Path<String>) -> R {
    let d = find(&w, &id_s).await?;
    let body = form_body(&w, Some(&d), &record_fields(&d), &Errors::new()).await?;
    Ok(w.0.page(&format!("Edit {} Device", label_of(&d)), body))
}

fn mac_ok(v: &str) -> bool {
    regex::Regex::new(r"^[0-9A-F]{2}(:[0-9A-F]{2}){5}$").unwrap().is_match(v)
}

fn parse_time(v: &str) -> Option<String> {
    ["%H:%M:%S", "%H:%M"].iter().find_map(|f| NaiveTime::parse_from_str(v.trim(), f).ok()).map(|t| t.format("%H:%M:%S").to_string())
}

/// `Contracts::Devices::Create/Update`. Booleans are only written when present in `f`.
pub(crate) fn validate(f: &Fields) -> Result<Attrs, Errors> {
    let mut e = Errors::new();
    let mut a = Attrs::new();
    if let Some(v) = require_int(&mut e, f, "model_id") {
        a.insert("model_id".into(), v.into());
    }
    match f.get("playlist_id").map(|v| v.trim()).filter(|v| !v.is_empty()) {
        None => {
            a.insert("playlist_id".into(), Value::Null);
        }
        Some(v) => match v.parse::<i64>() {
            Ok(i) => {
                a.insert("playlist_id".into(), i.into());
            }
            Err(_) => add_error(&mut e, "playlist_id", "must be an integer"),
        },
    }
    for k in ["label", "api_key"] {
        if let Some(v) = require(&mut e, f, k) {
            a.insert(k.into(), v.into());
        }
    }
    if let Some(v) = require(&mut e, f, "mac_address") {
        if mac_ok(&v) {
            a.insert("mac_address".into(), v.into());
        } else {
            add_error(&mut e, "mac_address", "must consists of six capitalized hexadecimal segments");
        }
    }
    if let Some(v) = require_int(&mut e, f, "refresh_rate") {
        if v > 0 {
            a.insert("refresh_rate".into(), v.into());
        } else {
            add_error(&mut e, "refresh_rate", "must be greater than 0");
        }
    }
    for k in ["image_timeout", "screen_duration"] {
        if let Some(v) = require_int(&mut e, f, k) {
            if v >= 0 {
                a.insert(k.into(), v.into());
            } else {
                add_error(&mut e, k, "must be greater than or equal to 0");
            }
        }
    }
    for k in ["firmware_update", "fast_refresh", "firmware_reset", "display_compatibility"] {
        if f.contains_key(k) {
            a.insert(k.into(), bool_param(f, k).into());
        }
    }
    for k in ["display_profile", "command", "touch_bar"] {
        if let Some(v) = require(&mut e, f, k) {
            a.insert(k.into(), v.into());
        }
    }
    if let Some(v) = f.get("firmware_target") {
        let v = v.trim();
        if v.len() > 64 || !v.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
            add_error(&mut e, "firmware_target", "is invalid (letters, digits, . _ - only, max 64)");
        }
        a.insert("firmware_target".into(), if v.is_empty() { serde_json::Value::Null } else { v.into() });
    }
    if let Some(v) = f.get("scale_level") {
        let v = v.trim();
        if v.is_empty() || crate::render::mashup::SCALE_LEVELS.contains(&v) {
            a.insert("scale_level".into(), if v.is_empty() { serde_json::Value::Null } else { v.into() });
        } else {
            add_error(&mut e, "scale_level", "is not included in the list");
        }
    }
    let start = f.get("sleep_start_at").map(|v| v.trim()).filter(|v| !v.is_empty());
    let stop = f.get("sleep_stop_at").map(|v| v.trim()).filter(|v| !v.is_empty());
    for (k, v) in [("sleep_start_at", start), ("sleep_stop_at", stop)] {
        match v {
            Some(t) => match parse_time(t) {
                Some(t) => {
                    a.insert(k.into(), t.into());
                }
                None => add_error(&mut e, k, "must be a time"),
            },
            None => {
                a.insert(k.into(), Value::Null);
            }
        }
    }
    match (start, stop) {
        (Some(_), None) => {
            add_error(&mut e, "sleep_start_at", "must have corresponding stop time");
            add_error(&mut e, "sleep_stop_at", "must be filled");
        }
        (None, Some(_)) => {
            add_error(&mut e, "sleep_start_at", "must be filled");
            add_error(&mut e, "sleep_stop_at", "must have corresponding start time");
        }
        _ => {}
    }
    if e.is_empty() { Ok(a) } else { Err(e) }
}

/// `Aspects::Devices::Creator`: idempotent on MAC address; welcome screen + playlist for new devices.
pub(crate) async fn create_device(state: &AppState, mut a: Attrs) -> anyhow::Result<Device> {
    let mac = a.get("mac_address").and_then(Value::as_str).unwrap_or_default().to_owned();
    if let Some(existing) = Device::find_by(&state.db, &attrs(json!({ "mac_address": mac }))).await? {
        if a.get("firmware_reset").and_then(Value::as_bool).unwrap_or(false) {
            Device::update(&state.db, existing.id, &attrs(json!({ "firmware_reset": false }))).await?;
        }
        return Ok(existing);
    }
    let model_id = a.get("model_id").and_then(Value::as_i64).unwrap_or_default();
    let playlist_id = a.remove("playlist_id").and_then(|v| v.as_i64());
    let mut merged = Device::defaults(model_id);
    merged.extend(a);
    let device = Device::create(&state.db, &merged).await?;
    let screen = match render::render_interrupt(state, &device, "welcome", None).await {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(device = device.id, "welcome screen render failed: {e:#}");
            let sa = device.screen_attributes("welcome");
            let mut conn = state.db.acquire().await?;
            Screen::upsert(&mut conn, device.model_id, &format!("welcome_{}", device.id), &sa).await?
        }
    };
    let existing_playlist = match playlist_id {
        Some(pid) => Playlist::find(&state.db, pid).await?,
        None => None,
    };
    let pid = match existing_playlist {
        Some(p) => p.id,
        None => Playlist::create_with_items(&state.db, &attrs(json!({ "label": label_of(&device), "name": format!("device_{}", device.id) })), &[screen.id]).await?.id,
    };
    Device::update(&state.db, device.id, &attrs(json!({ "playlist_id": pid }))).await?;
    Ok(Device::find(&state.db, device.id).await?.unwrap_or(device))
}

async fn create(w: Web, p: Params) -> R {
    let mut c = w.0;
    let f = fields_of(&p, "device");
    match validate(&f) {
        Err(errors) => {
            let body = form_body(&c, None, &f, &errors).await?;
            Ok(c.page("New Device", body))
        }
        Ok(a) => match create_device(&c.state, a).await {
            Ok(_) => {
                let body = index_body(&c, "").await?;
                Ok(c.page("Devices", body))
            }
            Err(e) => match e.downcast_ref::<sqlx::Error>().and_then(|e| db_flash(e, &p)) {
                Some(msg) => {
                    c.flash_now_alert(msg);
                    let body = form_body(&c, None, &f, &Errors::new()).await?;
                    Ok(c.page("New Device", body))
                }
                None => Err(e.into()),
            },
        },
    }
}

async fn update(w: Web, Path(id_s): Path<String>, p: Params) -> R {
    let mut c = w.0;
    let d = find(&c, &id_s).await?;
    let f = fields_of(&p, "device");
    let mut a = match validate(&f) {
        Ok(a) => a,
        Err(errors) => {
            let body = form_body(&c, Some(&d), &f, &errors).await?;
            return Ok(c.page(&format!("Edit {} Device", label_of(&d)), body));
        }
    };
    let new_cmd = a.get("command").and_then(Value::as_str).unwrap_or_default();
    if !(d.command == "pause" && new_cmd == "pause") {
        a.insert("paused_at".into(), Value::Null);
    }
    match Device::update(&c.state.db, d.id, &a).await {
        Ok(_) => {
            let d = find(&c, &id_s).await?;
            let body = show_body(&c, &d).await?;
            Ok(c.page(&format!("{} Device", label_of(&d)), body))
        }
        Err(e) => match db_flash(&e, &p) {
            Some(msg) => {
                c.flash_now_alert(msg);
                let body = form_body(&c, Some(&d), &f, &Errors::new()).await?;
                Ok(c.page(&format!("Edit {} Device", label_of(&d)), body))
            }
            None => Err(e.into()),
        },
    }
}

async fn delete(w: Web, Path(id_s): Path<String>) -> R {
    let d = find(&w, &id_s).await?;
    for kind in ["error", "welcome"] {
        for s in Screen::where_(&w.state.db, &attrs(json!({ "device_id": d.id, "kind": kind }))).await? {
            if let Err(e) = render::delete_screen(&w.state, s.id).await {
                tracing::warn!(screen = s.id, "screen delete failed: {e:#}");
            }
        }
    }
    Device::delete(&w.state.db, d.id).await?;
    Ok(w.0.empty())
}
