//! Mashup playlist items: a layout (`full`, `1Lx1R`, ... `2x2`), one extension per slot, optional text scale.
//! The item's screen is rendered from the member extensions (`render::mashup`) and re-rendered when one refreshes.

use axum::{
    Router,
    extract::Path,
    routing::{get, post, put},
};
use serde_json::json;

use super::{
    ctx::{Ctx, Params, R, Web, WebErr},
    html::*,
    playlists::{find, find_item, html_response, item_html},
};
use crate::{
    models::{attrs, device::Device, extension::Extension, playlist::Playlist, playlist_item::PlaylistItem},
    render::mashup::{self, LAYOUTS, Mashup, TEXT_SCALE_LEVELS},
};

pub fn router() -> Router<crate::state::AppState> {
    Router::new()
        .route("/playlists/{pid}/mashups", post(create))
        .route("/playlists/{pid}/mashups/new", get(new))
        .route("/playlists/{pid}/mashups/{id}", put(update))
        .route("/playlists/{pid}/mashups/{id}/edit", get(edit))
}

/// Edit form for a mashup item (also used by the generic item edit route).
pub async fn edit_form(c: &Ctx, pl: &Playlist, item: &PlaylistItem) -> sqlx::Result<String> {
    let m = item.mashup.as_ref().and_then(|j| Mashup::from_value(&j.0));
    form(c, pl, Some(item), m.as_ref(), item.text_scale_level.as_deref(), None, "").await
}

async fn form(c: &Ctx, pl: &Playlist, item: Option<&PlaylistItem>, m: Option<&Mashup>, text_scale: Option<&str>, device_id: Option<i64>, error: &str) -> sqlx::Result<String> {
    let layout = m.map_or("1Lx1R", |m| m.layout.as_str());
    let counts: Vec<String> = LAYOUTS.iter().map(|(l, s)| format!("'{l}': {}", s.len())).collect();
    let radios: String = LAYOUTS
        .iter()
        .map(|(l, s)| {
            format!(r#"<label class="mashup-layout"><input type="radio" name="mashup[layout]" value="{l}" x-model="layout"{}> {l} ({})</label> "#, if *l == layout { " checked" } else { "" }, s.len())
        })
        .collect();
    let exts = Extension::all(&c.state.db).await?;
    let mut ext_opts = vec![("Select...".to_owned(), String::new())];
    ext_opts.extend(exts.iter().map(|e| (e.label.clone(), e.id.to_string())));
    let slots: String = (0..4)
        .map(|i| {
            let sel = m.and_then(|m| m.extension_ids.get(i)).map(i64::to_string).unwrap_or_default();
            format!(
                r#"<div x-show="slots[layout] > {i}">{}{}</div>"#,
                label_for(&format!("mashup_extension_{i}"), &format!("Slot {}", i + 1), None),
                select(&format!("mashup_extension_{i}"), "mashup[extension_ids][]", &ext_opts, &sel, "")
            )
        })
        .collect();
    let scale_opts: Vec<(String, String)> = std::iter::once(("Default".to_owned(), String::new())).chain(TEXT_SCALE_LEVELS.iter().map(|s| (capitalize(s), (*s).to_owned()))).collect();
    let scale = format!(
        "{}{}",
        label_for("mashup_text_scale_level", "Text scale", None),
        select("mashup_text_scale_level", "playlist_item[text_scale_level]", &scale_opts, text_scale.unwrap_or_default(), "")
    );
    let device = match item {
        Some(_) => String::new(),
        None => {
            let devices = Device::all(&c.state.db).await?;
            let opts: Vec<(String, String)> = devices.iter().map(|d| (d.label.clone().unwrap_or_else(|| format!("Device {}", d.id)), d.id.to_string())).collect();
            format!(
                "{}{}",
                label_for("mashup_device_id", "Device (screen size)", None),
                select("mashup_device_id", "mashup[device_id]", &opts, &device_id.map(|d| d.to_string()).unwrap_or_default(), "")
            )
        }
    };
    let name = format!("{}{}", label_for("mashup_name", "Name", None), text_input("mashup_name", "mashup[name]", m.map_or("", |m| m.name.as_str()), ""));
    let (action, method, save, cancel) = match item {
        Some(i) => (
            format!("/playlists/{}/mashups/{}", pl.id, i.id),
            Some("put"),
            format!(r#"<input type="submit" value="Save" class="bit-button-accept" hx-put="/playlists/{}/mashups/{}" hx-target="closest .bit-form" hx-disable="this">"#, pl.id, i.id),
            format!(r#"<button type="button" class="bit-button-decline" hx-get="/playlists/{}/items/{}" hx-target="closest .bit-form">Cancel</button>"#, pl.id, i.id),
        ),
        None => (
            format!("/playlists/{}/mashups", pl.id),
            None,
            format!(r#"<input type="submit" value="Save" class="bit-button-accept" hx-post="/playlists/{}/mashups" hx-target="closest .bit-form" hx-disable="this">"#, pl.id),
            r#"<button type="button" class="bit-button-decline" data-remove="true">Cancel</button>"#.to_owned(),
        ),
    };
    let err = if error.is_empty() { String::new() } else { format!(r#"<p class="error">{}</p>"#, esc(error)) };
    Ok(format!(
        r#"<form class="bit-form" action="{action}" method="post" x-data="{{layout: '{layout}', slots: {{{}}}}}">{}{err}<div class="layouts">{radios}</div>{slots}{name}{device}{scale}<div class="form-actions">{save}{cancel}</div></form>"#,
        counts.join(", "),
        c.form_fields(method)
    ))
}

async fn again(c: Ctx, pl: &Playlist, item: Option<&PlaylistItem>, m: Option<&Mashup>, scale: Option<&str>, device_id: Option<i64>, msg: &str) -> R {
    let body = form(&c, pl, item, m, scale, device_id, msg).await?;
    Ok(html_response(c, body))
}

async fn new(w: Web, Path(pid): Path<String>) -> R {
    let pl = find(&w, &pid).await?;
    let body = form(&w, &pl, None, None, None, None, "").await?;
    Ok(html_response(w.0, body))
}

async fn edit(w: Web, Path((pid, iid)): Path<(String, String)>) -> R {
    let pl = find(&w, &pid).await?;
    let item = find_item(&w, &pl, &iid).await?;
    if item.mashup.is_none() {
        return Err(WebErr::not_found());
    }
    let body = edit_form(&w, &pl, &item).await?;
    Ok(html_response(w.0, body))
}

/// `Mashup` + text scale from the form; `Err` is a user-facing message.
fn parse(p: &Params) -> Result<(Mashup, Option<String>), String> {
    let layout = p.filled("mashup[layout]").unwrap_or_default().to_owned();
    let n = mashup::slot_sizes(&layout).ok_or("Choose a layout.")?.len();
    let ids: Vec<Option<i64>> = p.list("mashup", "extension_ids").iter().take(n).map(|v| v.trim().parse().ok()).collect();
    if ids.len() != n || ids.iter().any(Option::is_none) {
        return Err(format!("Layout {layout} needs {n} extension(s)."));
    }
    let m = Mashup { layout, extension_ids: ids.into_iter().flatten().collect(), name: p.filled("mashup[name]").unwrap_or_default().to_owned() };
    let scale = p.filled("playlist_item[text_scale_level]").filter(|s| TEXT_SCALE_LEVELS.contains(s)).map(str::to_owned);
    Ok((m, scale))
}

async fn create(w: Web, Path(pid): Path<String>, p: Params) -> R {
    let c = w.0;
    let pl = find(&c, &pid).await?;
    let device_id = p.int("mashup[device_id]");
    let (m, scale) = match parse(&p) {
        Ok(v) => v,
        Err(e) => return again(c, &pl, None, None, None, device_id, &e).await,
    };
    let Some(device) = (match device_id {
        Some(d) => Device::find(&c.state.db, d).await?,
        None => None,
    }) else {
        return again(c, &pl, None, Some(&m), scale.as_deref(), None, "Choose a device.").await;
    };
    let name = format!("mashup-{}", chrono::Utc::now().timestamp_millis());
    let screen = match mashup::render_screen(&c.state, &m, scale.as_deref(), device.model_id, Some(device.id), &name, &m.label()).await {
        Ok(s) => s,
        Err(e) => return again(c, &pl, None, Some(&m), scale.as_deref(), device_id, &format!("Render failed: {e:#}")).await,
    };
    let item = PlaylistItem::create_with_position(&c.state.db, pl.id, 1, &attrs(json!({ "screen_id": screen.id, "mashup": mashup::to_value(&m), "text_scale_level": scale }))).await?;
    Playlist::update_current_item(&c.state.db, pl.id, Some(item.id)).await?;
    let body = item_html(&c, pl.id, &item).await?;
    Ok(html_response(c, body))
}

async fn update(w: Web, Path((pid, iid)): Path<(String, String)>, p: Params) -> R {
    let c = w.0;
    let pl = find(&c, &pid).await?;
    let item = find_item(&c, &pl, &iid).await?;
    if item.mashup.is_none() {
        return Err(WebErr::not_found());
    }
    let (m, scale) = match parse(&p) {
        Ok(v) => v,
        Err(e) => return again(c, &pl, Some(&item), None, item.text_scale_level.as_deref(), None, &e).await,
    };
    let item = PlaylistItem::update(&c.state.db, item.id, &attrs(json!({ "mashup": mashup::to_value(&m), "text_scale_level": scale }))).await?.unwrap_or(item);
    if let Err(e) = mashup::render_item(&c.state, &item).await {
        return again(c, &pl, Some(&item), Some(&m), scale.as_deref(), None, &format!("Render failed: {e:#}")).await;
    }
    let body = item_html(&c, pl.id, &item).await?;
    Ok(html_response(c, body))
}
