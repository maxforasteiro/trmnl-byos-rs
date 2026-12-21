//! Playlists admin: playlists, items, mirror, slideshow (docs/spec/web.md §13).

use axum::{
    Router,
    extract::Path,
    routing::{get, post, put},
};
use serde_json::json;

use super::{
    ctx::{Ctx, Params, R, Web, WebErr, db_flash, id},
    html::*,
    page::*,
};
use crate::{
    models::{
        Attrs, attrs,
        device::Device,
        playlist::Playlist,
        playlist_item::{MAX_REFRESH_SECS, MIN_REFRESH_SECS, PlaylistItem},
        screen::Screen,
    },
    state::AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/playlists", get(index).post(create))
        .route("/playlists/new", get(new))
        .route("/playlists/reorder", post(reorder))
        .route("/playlists/{id}", get(show).put(update).delete(delete))
        .route("/playlists/{id}/edit", get(edit))
        .route("/playlists/{id}/clone/new", get(clone_form))
        .route("/playlists/{id}/clone", post(clone))
        .route("/playlists/{id}/mirror/edit", get(mirror_form))
        .route("/playlists/{id}/mirror", put(mirror))
        .route("/playlists/{pid}/items", get(items_index).post(item_create))
        .route("/playlists/{pid}/items/new", get(item_new))
        .route("/playlists/{pid}/items/{id}", get(item_show).put(item_update).delete(item_delete))
        .route("/playlists/{pid}/items/{id}/edit", get(item_edit))
        .merge(super::playlists_mashup::router())
        .route("/playlists/{pid}/screens", get(slideshow_current))
        .route("/playlists/{pid}/screens/{id}", get(slideshow))
}

const TIPS: &[&str] = &["Info", "New", "Search", "Clear", "View", "Edit", "Play", "Clone", "Mirror", "Delete"];

pub(super) async fn find(c: &Ctx, id_s: &str) -> Result<Playlist, WebErr> {
    Playlist::find(&c.state.db, id(id_s)?).await?.ok_or_else(WebErr::not_found)
}

pub(super) fn html_response(c: Ctx, body: String) -> axum::response::Response {
    c.respond(axum::response::Html(body))
}

async fn screen_thumb_html(c: &Ctx, s: &Screen) -> sqlx::Result<String> {
    let dims: Option<(i64, i64)> = sqlx::query_as("SELECT width, height FROM model WHERE id = ?").bind(s.model_id).fetch_optional(&c.state.db).await?;
    let (w, h) = dims.unwrap_or((800, 480));
    Ok(screen_thumb_for(s, w, h))
}

async fn current_thumb(c: &Ctx, pl: &Playlist) -> sqlx::Result<String> {
    if let Some(item) = pl.current_item(&c.state.db).await?
        && let Some(s) = Screen::find(&c.state.db, item.screen_id).await?
    {
        return screen_thumb_html(c, &s).await;
    }
    Ok(screen_thumb(-pl.id, "Faux", &asset("blank.svg"), 800, 480))
}

async fn index_body(c: &Ctx, query: &str) -> sqlx::Result<String> {
    let list = if query.is_empty() { Playlist::all(&c.state.db).await? } else { Playlist::search(&c.state.db, "label", query).await? };
    let mut cards = vec![];
    for pl in &list {
        let inner = format!(
            r#"<h2 class="label">{}</h2>{}<div class="bit-pill bit-pill-active">Current Screen</div><span>{}</span><div class="actions">{}{}{}{}{}{}</div>"#,
            esc(&pl.label),
            current_thumb(c, pl).await?,
            capitalize(&pl.mode),
            action_view(&format!("/playlists/{}", pl.id)),
            action_edit(&format!("/playlists/{}/edit", pl.id)),
            action_play(&format!("/playlists/{}/screens", pl.id)),
            action_clone(&format!("/playlists/{}/clone/new", pl.id)),
            action_mirror(&format!("/playlists/{}/mirror/edit", pl.id)),
            action_delete(c.csrf(), &format!("/playlists/{}", pl.id), "playlist"),
        );
        cards.push(card(pl.id, "playlist", &inner));
    }
    let tips: &[&str] = if cards.is_empty() { &[] } else { TIPS };
    let page = index_page(Index {
        class: "page-playlists",
        title: "Playlists",
        actions: search_gallery("/playlists", query) + &action_new("/playlists/new"),
        cards,
        empty: "No playlists found.",
        tips,
        popovers: popover("playlists/index", "overview"),
    });
    // The CSRF token is substituted JSON-escaped (hex today).
    Ok(page + &format!(r#"<script>{REORDER_JS}</script>"#).replace("__TOKEN__", &serde_json::to_string(c.csrf()).unwrap_or_default()))
}

/// Drag-and-drop reorder: POSTs the new id order to /playlists/reorder. Delegated on `document` (search swaps
/// only `.bit-gallery`); inert while a search query is active. Dragover swaps by DOM order (grid-safe, no geometry).
const REORDER_JS: &str = r#"(()=>{window.reorderToken=__TOKEN__;if(window.reorderDnd)return;window.reorderDnd=1;let d;
const li=e=>e.target.closest&&e.target.closest('.page-playlists .bit-gallery > li[id]');
const on=()=>!(document.getElementById('search')||{}).value;
document.addEventListener('mouseover',e=>{const l=li(e);if(l)l.draggable=on()});
document.addEventListener('dragstart',e=>{d=on()?li(e):null;if(d){e.dataTransfer.effectAllowed='move';e.dataTransfer.setData('text/plain',d.id)}});
document.addEventListener('dragover',e=>{const l=li(e);if(!d||!l)return;e.preventDefault();if(d===l||l.parentNode!==d.parentNode)return;l.parentNode.insertBefore(d,d.compareDocumentPosition(l)&4?l.nextSibling:l)});
document.addEventListener('dragend',()=>{if(!d)return;const g=d.parentNode;d=null;fetch('/playlists/reorder',{method:'POST',headers:{'X-CSRF-Token':window.reorderToken,'Content-Type':'application/x-www-form-urlencoded'},body:[...g.children].map(c=>'ids[]='+c.id).join('&')})})})();"#;

async fn reorder(w: Web, p: Params) -> R {
    let ids = p.ids("ids");
    if ids.len() > 500 || ids.iter().collect::<std::collections::HashSet<_>>().len() != ids.len() {
        return Err(WebErr::unprocessable());
    }
    Playlist::reorder(&w.state.db, &ids).await?;
    Ok(w.0.empty())
}

async fn index(w: Web, p: Params) -> R {
    let body = index_body(&w, p.query()).await?;
    Ok(index_response(w.0, &p, "/playlists", "Playlists", body))
}

pub(super) async fn item_html(c: &Ctx, pl_id: i64, item: &PlaylistItem) -> sqlx::Result<String> {
    let thumb = match Screen::find(&c.state.db, item.screen_id).await? {
        Some(s) => screen_thumb_html(c, &s).await?,
        None => String::new(),
    };
    let edit = format!(
        r#"<a href="/playlists/{pl_id}/items/{0}/edit" class="action bit-tooltip-trigger" interestfor="tooltip-action-edit" hx-get="/playlists/{pl_id}/items/{0}/edit" hx-target="closest .item">{1}</a>"#,
        item.id,
        icon("edit", "Edit", 25, 25)
    );
    let del = Delete::new(c.csrf(), &format!("/playlists/{pl_id}/items/{}", item.id), "item").target("closest .item").render();
    Ok(format!(r#"<div class="item">{thumb}<div class="actions">{edit}{del}</div></div>"#))
}

async fn items_body(c: &Ctx, pl: &Playlist) -> sqlx::Result<String> {
    let mut items = String::new();
    for i in pl.items(&c.state.db).await? {
        items.push_str(&item_html(c, pl.id, &i).await?);
    }
    Ok(format!(
        r#"<div class="items"><h2 class="label">Items</h2>{items}<a href="/playlists/{0}/items/new" class="bit-button-accept" hx-get="/playlists/{0}/items/new" hx-trigger="click, keyup[ctrlKey&&key=='n'] from:body" hx-target="this" hx-swap="beforebegin">Add Item</a></div>"#,
        pl.id
    ))
}

async fn items_index(w: Web, Path(pid): Path<String>) -> R {
    let pl = find(&w, &pid).await?;
    let body = items_body(&w, &pl).await?;
    Ok(html_response(w.0, body))
}

async fn show_body(c: &Ctx, pl: &Playlist) -> sqlx::Result<String> {
    let rows = dl_row("Name", None, &esc(&pl.name))
        + &dl_row("Mode", None, &capitalize(&pl.mode))
        + &dl_row("Created", None, &human_at(Some(pl.created_at)))
        + &dl_row("Updated", None, &human_at(Some(pl.updated_at)));
    let mut items = String::new();
    for i in pl.items(&c.state.db).await? {
        let Some(s) = Screen::find(&c.state.db, i.screen_id).await? else { continue };
        let cur = if pl.current_item_id == Some(i.id) { r#"<div class="bit-pill bit-pill-active">Current Screen</div>"# } else { "" };
        items.push_str(&format!(r#"<div class="show_item">{}<div class="labels"><a href="/screens/{}">{}</a>{cur}</div></div>"#, screen_thumb_html(c, &s).await?, s.id, esc(&s.label)));
    }
    let inner = format!(
        r#"<div class="bit-card playlist"><h2 class="label">{}</h2><div class="actions">{}{}{}{}</div>{}<div class="show_items">{items}</div></div>"#,
        esc(&pl.label),
        action_edit(&format!("/playlists/{}/edit", pl.id)),
        action_play(&format!("/playlists/{}/screens", pl.id)),
        action_clone(&format!("/playlists/{}/clone/new", pl.id)),
        action_mirror(&format!("/playlists/{}/mirror/edit", pl.id)),
        dl(&rows)
    );
    Ok(body_page("page-playlists", &[("Playlists", Some("/playlists")), (&pl.label, None)], &inner, &["Edit", "Play", "Clone", "Mirror"]))
}

async fn show(w: Web, Path(id_s): Path<String>) -> R {
    let pl = find(&w, &id_s).await?;
    let body = show_body(&w, &pl).await?;
    Ok(w.0.page(&format!("{} Playlist", pl.label), body))
}

fn record_fields(pl: &Playlist) -> Fields {
    Fields::from([("label".into(), pl.label.clone()), ("name".into(), pl.name.clone()), ("mode".into(), pl.mode.clone())])
}

#[derive(Clone, Copy)]
enum Mode {
    New,
    Edit(i64),
    Clone(i64),
}

async fn form_body(c: &Ctx, mode: Mode, pl: Option<&Playlist>, f: &Fields, errors: &Errors) -> sqlx::Result<String> {
    let (title, action, method, save, cancel) = match mode {
        Mode::New => ("New Playlist", "/playlists".to_owned(), None, save_button("post", "/playlists"), cancel_link("/playlists")),
        Mode::Edit(i) => ("Edit Playlist", format!("/playlists/{i}"), Some("put"), save_button("put", &format!("/playlists/{i}")), cancel_htmx(&format!("/playlists/{i}"))),
        Mode::Clone(i) => ("Clone Playlist", format!("/playlists/{i}/clone"), None, plain_save().to_owned(), cancel_link("/playlists")),
    };
    let toggle = format!(
        r#"<div class="bit-toggle-field" x-data="{{mode: '{}'}}"><h2 class="bit-toggle-label">Mode</h2>{}<p class="help" x-show="mode === 'automatic'">Automatically advance screen via device and/or API.</p><p class="help" x-show="mode === 'manual'">Manually advance screen via slideshow, device, and/or API.</p></div>"#,
        esc(val(f, "mode", "automatic")),
        toggle_radios("playlist[mode]", "mode", &[("Automatic", "automatic"), ("Manual", "manual")]),
    );
    let fieldset = format!(
        r#"<fieldset class="column">{}{}{}</fieldset>"#,
        field(errors, "label", "playlist_label", "Label", None, &text_input("playlist_label", "playlist[label]", val(f, "label", ""), r#"autocomplete="off""#)),
        field(errors, "name", "playlist_name", "Name", None, &text_input("playlist_name", "playlist[name]", val(f, "name", ""), r#"autocomplete="off""#)),
        form_field("mode", errors, &toggle),
    );
    let card_class = if matches!(mode, Mode::Edit(_)) { "" } else { " bit-card playlist" };
    let form = format!(
        r#"<form action="{action}" method="post" class="bit-form{card_class}">{}<h1 class="label">{title}</h1>{fieldset}<div class="form-actions">{save}{cancel}</div></form>"#,
        c.form_fields(method)
    );
    let inner = match mode {
        Mode::Edit(i) => format!(r#"<div class="bit-card playlist">{form}<div hx-get="/playlists/{i}/items" hx-trigger="load">Loading items...</div></div>"#),
        _ => format!(r#"<div class="playlists">{form}</div>"#),
    };
    let crumbs: Vec<(String, Option<String>)> = match (mode, pl) {
        (Mode::Edit(_), Some(p)) => vec![("Playlists".into(), Some("/playlists".into())), (p.label.clone(), Some(format!("/playlists/{}", p.id))), ("Edit".into(), None)],
        (Mode::Clone(_), _) => vec![("Playlists".into(), Some("/playlists".into())), ("Clone".into(), None)],
        _ => vec![("Playlists".into(), Some("/playlists".into())), ("New".into(), None)],
    };
    let refs: Vec<(&str, Option<&str>)> = crumbs.iter().map(|(a, b)| (a.as_str(), b.as_deref())).collect();
    Ok(body_page("page-playlists", &refs, &inner, &["Info"]))
}

async fn new(w: Web) -> R {
    let f = Fields::from([("mode".into(), "automatic".into())]);
    let body = form_body(&w, Mode::New, None, &f, &Errors::new()).await?;
    Ok(w.0.page("New Playlist", body))
}

async fn edit(w: Web, Path(id_s): Path<String>) -> R {
    let pl = find(&w, &id_s).await?;
    let body = form_body(&w, Mode::Edit(pl.id), Some(&pl), &record_fields(&pl), &Errors::new()).await?;
    Ok(w.0.page(&format!("Edit {} Playlist", pl.label), body))
}

async fn clone_form(w: Web, Path(id_s): Path<String>) -> R {
    let pl = find(&w, &id_s).await?;
    let mut f = record_fields(&pl);
    f.insert("label".into(), format!("{} Clone", pl.label));
    f.insert("name".into(), format!("{}_clone", pl.name));
    let body = form_body(&w, Mode::Clone(pl.id), Some(&pl), &f, &Errors::new()).await?;
    Ok(w.0.page("Clone Playlist", body))
}

fn validate(f: &Fields) -> Result<Attrs, Errors> {
    let mut e = Errors::new();
    let label = require(&mut e, f, "label");
    let name = require(&mut e, f, "name");
    let mode = require(&mut e, f, "mode");
    match (label, name, mode) {
        (Some(l), Some(n), Some(m)) => Ok(attrs(json!({ "label": l, "name": n, "mode": m }))),
        _ => Err(e),
    }
}

async fn create(w: Web, p: Params) -> R {
    let mut c = w.0;
    let f = fields_of(&p, "playlist");
    let a = match validate(&f) {
        Ok(a) => a,
        Err(errors) => {
            let body = form_body(&c, Mode::New, None, &f, &errors).await?;
            return Ok(c.page("New Playlist", body));
        }
    };
    match Playlist::create(&c.state.db, &a).await {
        Ok(_) => {
            let body = index_body(&c, "").await?;
            Ok(c.page("Playlists", body))
        }
        Err(e) => match db_flash(&e, &p) {
            Some(m) => {
                c.flash_now_alert(m);
                let body = form_body(&c, Mode::New, None, &f, &Errors::new()).await?;
                Ok(c.page("New Playlist", body))
            }
            None => Err(e.into()),
        },
    }
}

async fn update(w: Web, Path(id_s): Path<String>, p: Params) -> R {
    let mut c = w.0;
    let pl = find(&c, &id_s).await?;
    let f = fields_of(&p, "playlist");
    let a = match validate(&f) {
        Ok(a) => a,
        Err(errors) => {
            let body = form_body(&c, Mode::Edit(pl.id), Some(&pl), &f, &errors).await?;
            return Ok(c.page(&format!("Edit {} Playlist", pl.label), body));
        }
    };
    match Playlist::update(&c.state.db, pl.id, &a).await {
        Ok(_) => {
            let pl = find(&c, &id_s).await?;
            let body = show_body(&c, &pl).await?;
            Ok(c.page(&format!("{} Playlist", pl.label), body))
        }
        Err(e) => match db_flash(&e, &p) {
            Some(m) => {
                c.flash_now_alert(m);
                let body = form_body(&c, Mode::Edit(pl.id), Some(&pl), &f, &Errors::new()).await?;
                Ok(c.page(&format!("Edit {} Playlist", pl.label), body))
            }
            None => Err(e.into()),
        },
    }
}

async fn delete(w: Web, Path(id_s): Path<String>) -> R {
    let pl = find(&w, &id_s).await?;
    Playlist::delete(&w.state.db, pl.id).await?;
    Ok(w.0.empty())
}

/// Own copy of a mashup item's screen (row + image file) so re-rendering one playlist never touches the other.
async fn dup_screen(state: &AppState, conn: &mut sqlx::SqliteConnection, written: &mut Vec<String>, screen_id: i64, playlist_id: i64, item_id: i64) -> sqlx::Result<i64> {
    let s = Screen::find(&mut *conn, screen_id).await?.ok_or(sqlx::Error::RowNotFound)?;
    let mut data = s.image_data.0.clone();
    if let Some(old) = s.image_id() {
        let root = &state.config.public_root;
        let ext = old.rsplit('.').next().unwrap_or("png");
        let new = crate::render::storage::read(root, old).and_then(|b| crate::render::storage::put(root, &b, ext)).map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
        written.push(new.clone());
        data["id"] = new.into();
    }
    let name = format!("mashup-{}-{playlist_id}-{item_id}", chrono::Utc::now().timestamp_millis());
    let a = attrs(
        json!({"model_id": s.model_id, "name": name, "label": s.label, "image_data": data, "device_id": s.device_id, "kind": s.kind, "template_id": s.template_id, "extension_id": s.extension_id}),
    );
    Ok(Screen::create(&mut *conn, &a).await?.id)
}

async fn clone(w: Web, Path(id_s): Path<String>, p: Params) -> R {
    let c = w.0;
    let pl = find(&c, &id_s).await?;
    let f = fields_of(&p, "playlist");
    let a = match validate(&f) {
        Ok(a) => a,
        Err(errors) => {
            let body = form_body(&c, Mode::Clone(pl.id), Some(&pl), &f, &errors).await?;
            return Ok(c.page("Clone Playlist", body));
        }
    };
    let mut written = Vec::new();
    let result: sqlx::Result<()> = async {
        let mut tx = c.state.db.begin_with("BEGIN IMMEDIATE").await?;
        let copy = Playlist::create(&mut *tx, &a).await?;
        let mut current = None;
        for item in pl.items(&mut *tx).await? {
            let mut a = attrs(serde_json::to_value(&item).expect("item serializes"));
            for k in ["id", "playlist_id", "position", "created_at", "updated_at"] {
                a.remove(k);
            }
            for k in ["start_at", "stop_at", "hidden_at"] {
                if let Some(serde_json::Value::String(v)) = a.get_mut(k) {
                    *v = v.replacen('T', " ", 1);
                }
            }
            if item.mashup.is_some() {
                let sid = dup_screen(&c.state, &mut tx, &mut written, item.screen_id, copy.id, item.id).await?;
                a.insert("screen_id".into(), sid.into());
            }
            let n = PlaylistItem::create_with_position(&mut *tx, copy.id, 1, &a).await?;
            if pl.current_item_id == Some(item.id) {
                current = Some(n.id);
            }
        }
        if current.is_some() {
            Playlist::update_current_item(&mut *tx, copy.id, current).await?;
        }
        tx.commit().await
    }
    .await;
    if result.is_err() {
        for id in &written {
            let _ = crate::render::storage::delete(&c.state.config.public_root, id);
        }
    }
    match result {
        Ok(()) => Ok(c.redirect("/playlists")),
        Err(e) => match unique_errors(&e) {
            Some(errors) => {
                let body = form_body(&c, Mode::Clone(pl.id), Some(&pl), &f, &errors).await?;
                Ok(c.page("Clone Playlist", body))
            }
            None => Err(e.into()),
        },
    }
}

// ---- items ----

async fn item_form(c: &Ctx, pl: &Playlist, item: Option<&PlaylistItem>) -> sqlx::Result<String> {
    let screens = Screen::all(&c.state.db).await?;
    let all: Vec<(String, String)> = screens.iter().map(|s| (s.label.clone(), s.id.to_string())).collect();
    let mut opts: Vec<(String, String)> = vec![];
    if item.is_none()
        && let Some(first) = all.first()
    {
        opts.push(first.clone());
    }
    opts.push(("Select...".into(), String::new()));
    opts.extend(all);
    let selected = item.map(|i| i.screen_id.to_string()).unwrap_or_default();
    let sel = select("playlist_item_screen_id", "playlist_item[screen_id]", &opts, &selected, "");
    let rate = item.and_then(|i| i.refresh_rate).map(|r| r.to_string()).unwrap_or_default();
    let sel = format!(
        r#"{sel}{}<input type="number" id="playlist_item_refresh_rate" name="playlist_item[refresh_rate]" value="{rate}" min="{MIN_REFRESH_SECS}" max="{MAX_REFRESH_SECS}" placeholder="Device refresh rate" class="value">"#,
        label_for("playlist_item_refresh_rate", "Play duration (seconds)", None)
    );
    let (action, method, save, cancel) = match item {
        Some(i) => (
            format!("/playlists/{}/items/{}", pl.id, i.id),
            Some("put"),
            format!(r#"<input type="submit" value="Save" class="bit-button-accept" hx-put="/playlists/{}/items/{}" hx-target="closest .bit-form" hx-disable="this">"#, pl.id, i.id),
            format!(r#"<button type="button" class="bit-button-decline" hx-get="/playlists/{}/items/{}" hx-target="closest .bit-form">Cancel</button>"#, pl.id, i.id),
        ),
        None => (
            format!("/playlists/{}/items", pl.id),
            None,
            format!(r#"<input type="submit" value="Save" class="bit-button-accept" hx-post="/playlists/{}/items" hx-target="closest .bit-form" hx-disable="this">"#, pl.id),
            r#"<button type="button" class="bit-button-decline" data-remove="true">Cancel</button>"#.to_owned(),
        ),
    };
    let mashup =
        if item.is_none() { format!(r#"<button type="button" class="bit-button" hx-get="/playlists/{}/mashups/new" hx-target="closest .bit-form">New mashup</button>"#, pl.id) } else { String::new() };
    Ok(format!(r#"<form class="bit-form" action="{action}" method="post">{}{sel}<div class="form-actions">{save}{cancel}{mashup}</div></form>"#, c.form_fields(method)))
}

/// Blank or non-positive means "use the device refresh rate"; other values are clamped to the allowed range.
fn item_rate(p: &Params) -> Option<i64> {
    p.int("playlist_item[refresh_rate]").filter(|r| *r > 0).map(|r| r.clamp(MIN_REFRESH_SECS, MAX_REFRESH_SECS))
}

async fn item_new(w: Web, Path(pid): Path<String>) -> R {
    let pl = find(&w, &pid).await?;
    let body = item_form(&w, &pl, None).await?;
    Ok(html_response(w.0, body))
}

pub(super) async fn find_item(c: &Ctx, pl: &Playlist, item_id: &str) -> Result<PlaylistItem, WebErr> {
    PlaylistItem::find(&c.state.db, id(item_id)?).await?.filter(|i| i.playlist_id == pl.id).ok_or_else(WebErr::not_found)
}

async fn item_show(w: Web, Path((pid, iid)): Path<(String, String)>) -> R {
    let pl = find(&w, &pid).await?;
    let item = find_item(&w, &pl, &iid).await?;
    let body = item_html(&w, pl.id, &item).await?;
    Ok(html_response(w.0, body))
}

async fn item_edit(w: Web, Path((pid, iid)): Path<(String, String)>) -> R {
    let pl = find(&w, &pid).await?;
    let item = find_item(&w, &pl, &iid).await?;
    let body = if item.mashup.is_some() { super::playlists_mashup::edit_form(&w, &pl, &item).await? } else { item_form(&w, &pl, Some(&item)).await? };
    Ok(html_response(w.0, body))
}

async fn item_create(w: Web, Path(pid): Path<String>, p: Params) -> R {
    let c = w.0;
    let pl = find(&c, &pid).await?;
    let Some(sid) = p.int("playlist_item[screen_id]") else {
        let body = item_form(&c, &pl, None).await?;
        return Ok(html_response(c, body));
    };
    let item = PlaylistItem::create_with_position(&c.state.db, pl.id, 1, &attrs(json!({ "screen_id": sid, "refresh_rate": item_rate(&p) }))).await?;
    Playlist::update_current_item(&c.state.db, pl.id, Some(item.id)).await?;
    let body = item_html(&c, pl.id, &item).await?;
    Ok(html_response(c, body))
}

async fn item_update(w: Web, Path((pid, iid)): Path<(String, String)>, p: Params) -> R {
    let c = w.0;
    let pl = find(&c, &pid).await?;
    let item = find_item(&c, &pl, &iid).await?;
    let item = match p.int("playlist_item[screen_id]") {
        Some(sid) => PlaylistItem::update(&c.state.db, item.id, &attrs(json!({ "screen_id": sid, "refresh_rate": item_rate(&p) }))).await?.unwrap_or(item),
        None => item,
    };
    let body = item_html(&c, pl.id, &item).await?;
    Ok(html_response(c, body))
}

async fn item_delete(w: Web, Path((pid, iid)): Path<(String, String)>) -> R {
    let pl = find(&w, &pid).await?;
    let item = find_item(&w, &pl, &iid).await?;
    PlaylistItem::delete(&w.state.db, item.id).await?;
    Ok(w.0.empty())
}

// ---- mirror ----

async fn mirror_form(w: Web, Path(id_s): Path<String>) -> R {
    let pl = find(&w, &id_s).await?;
    let devices = Device::all(&w.state.db).await?;
    let boxes: String = devices
        .iter()
        .map(|d| {
            format!(
                r#"<p class="form-field"><input type="checkbox" switch class="checkbox" name="mirror[device_ids][]" value="{0}" id="mirror-device-{0}"{1}><label class="key" for="device-{0}"><a href="/devices/{0}">{2}</a></label></p>"#,
                d.id,
                if d.playlist_id == Some(pl.id) { " checked" } else { "" },
                esc(d.label.as_deref().unwrap_or_default())
            )
        })
        .collect();
    let form = format!(
        r#"<form action="/playlists/{0}/mirror" method="post" class="bit-card bit-form playlist">{2}<h1 class="label">Mirror {1}</h1><p class="description">Check (or uncheck) the devices you'd like this playlist mirrored too.</p><fieldset class="column">{boxes}</fieldset><div class="form-actions">{3}{4}</div></form>"#,
        pl.id,
        esc(&pl.label),
        w.form_fields(Some("put")),
        save_button("put", &format!("/playlists/{}/mirror", pl.id)),
        cancel_link(&format!("/playlists/{}", pl.id)),
    );
    let body = body_page("page-playlists", &[("Playlists", Some("/playlists")), (&pl.label, Some(&format!("/playlists/{}", pl.id))), ("Mirror", None)], &form, &["Info"]);
    Ok(w.0.page(&format!("Mirror {} Playlist", pl.label), body))
}

async fn mirror(w: Web, Path(id_s): Path<String>, p: Params) -> R {
    let c = w.0;
    let pl = find(&c, &id_s).await?;
    let ids: Vec<i64> = p.list("mirror", "device_ids").iter().filter_map(|v| v.parse().ok()).collect();
    let mut tx = c.state.db.begin_with("BEGIN IMMEDIATE").await?;
    Device::mirror_playlist(&mut *tx, &ids, pl.id).await?;
    for d in Device::where_(&mut *tx, &attrs(json!({ "playlist_id": pl.id }))).await? {
        if !ids.contains(&d.id) {
            Device::update(&mut *tx, d.id, &attrs(json!({ "playlist_id": null }))).await?;
        }
    }
    tx.commit().await?;
    let body = show_body(&c, &pl).await?;
    Ok(c.push_url(&format!("/playlists/{}", pl.id)).page(&format!("{} Playlist", pl.label), body))
}

// ---- slideshow ----

async fn slideshow_current(w: Web, Path(pid): Path<String>) -> R {
    let pl = find(&w, &pid).await?;
    let current = pl.current_item(&w.state.db).await?.map(|i| i.screen_id);
    render_slideshow(w.0, pl, current, false).await
}

async fn slideshow(w: Web, Path((pid, sid)): Path<(String, String)>) -> R {
    let pl = find(&w, &pid).await?;
    let sid = id(&sid)?;
    render_slideshow(w.0, pl, Some(sid), true).await
}

fn nav_link(label: &str, url: &str, direction: &str, key: &str) -> String {
    format!(r#"<a class="action" data-direction="{direction}" href="{url}" hx-get="{url}" hx-trigger="click, keyup[event.code=='{key}'] from:body" hx-push-url="true">{label}</a>"#)
}

async fn render_slideshow(c: Ctx, pl: Playlist, screen_id: Option<i64>, touch: bool) -> R {
    let screens = pl.screens(&c.state.db).await?;
    let title = format!("{} Screens", pl.label);
    let crumbs = breadcrumbs(&[("Playlists", Some("/playlists")), (&pl.label, Some(&format!("/playlists/{}", pl.id))), ("Screens", None)], Some(&info_trigger("shortcuts", 20)));
    if screens.is_empty() {
        let body = format!(r#"<section class="bit-page page-playlists">{crumbs}<div class="playlists">{}</div></section>"#, empty("No screens found."));
        return Ok(c.page(&title, body));
    }
    let index = screen_id.and_then(|sid| screens.iter().position(|s| s.id == sid)).unwrap_or(0);
    let total = screens.len() - 1;
    let cur = &screens[index];
    if touch && pl.manual() {
        let item: Option<i64> =
            sqlx::query_scalar("SELECT id FROM playlist_item WHERE playlist_id = ? AND screen_id = ? ORDER BY position LIMIT 1").bind(pl.id).bind(cur.id).fetch_optional(&c.state.db).await?;
        if item.is_some() {
            Playlist::update_current_item(&c.state.db, pl.id, item).await?;
        }
    }
    let url = |i: usize| format!("/playlists/{}/screens/{}", pl.id, screens[i].id);
    let prev = if index == 0 { total } else { index - 1 };
    let next = if index == total { 0 } else { index + 1 };
    let dims: Option<(i64, i64)> = sqlx::query_as("SELECT width, height FROM model WHERE id = ?").bind(cur.model_id).fetch_optional(&c.state.db).await?;
    let (w, h) = dims.unwrap_or((800, 480));
    let status = format!("{} of {}", index + 1, total + 1);
    let actions = format!(
        r#"<div class="actions">{}<span class="bit-text-center">{status}</span>{}{}<button type="button" class="action" data-fullscreen-trigger interestfor="tooltip-action-fullscreen">{}</button>{}</div>"#,
        nav_link("Previous", &url(prev), "backward", "ArrowLeft"),
        nav_link("Next", &url(next), "forward", "ArrowRight"),
        nav_link("First", &url(0), "backward", "BracketLeft"),
        icon("fullscreen", "Fullscreen", 25, 25),
        nav_link("Last", &url(total), "forward", "BracketRight"),
    );
    let body = format!(
        r#"<section class="bit-page page-playlists">{crumbs}<section class="htmx-slide"><div class="container"><div class="viewport"><hx-partial hx-target=".slide" hx-swap="outerHTML transition:true"><img src="{}" alt="{}" class="slide" width="{}" height="{}"></hx-partial></div><hx-partial hx-target=".progress" hx-swap="outerHTML"><progress aria-label="{status}" class="progress" value="{index}" max="{total}"></progress></hx-partial><hx-partial hx-target=".actions" hx-swap="outerHTML">{actions}</hx-partial></div></section>{}{}</section>"#,
        esc(&screen_uri(cur)),
        esc(&cur.label),
        cur.image_width().unwrap_or(w),
        cur.image_height().unwrap_or(h),
        tooltips(&["Info", "Fullscreen"]),
        popover("playlists/screens/show", "shortcuts"),
    );
    Ok(c.page(&title, body))
}
