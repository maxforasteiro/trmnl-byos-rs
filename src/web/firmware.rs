//! Firmware admin (docs/spec/web.md §9).

use axum::{
    Router,
    extract::Path,
    routing::{delete as delete_route, get},
};
use serde_json::json;

use super::{
    ctx::{Ctx, Params, R, Web, WebErr, db_flash, id},
    html::*,
    page::*,
};
use crate::{
    models::{attrs, firmware::Firmware, model::Model},
    render::storage,
    state::AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/firmware", get(index).post(create))
        .route("/firmware/new", get(new))
        .route("/firmware/{id}", get(show).put(update).delete(delete))
        .route("/firmware/{id}/edit", get(edit))
        .route("/bulk/firmware", delete_route(delete_all_firmware))
}

const TIPS: &[&str] = &["Info", "New", "Search", "Clear", "View", "Edit", "Download", "Delete"];

fn filename(f: &Firmware) -> String {
    f.attachment_data.pointer("/metadata/filename").and_then(|v| v.as_str()).map(str::to_owned).unwrap_or_else(|| format!("{}.bin", f.version))
}

fn bytes_size(f: &Firmware) -> i64 {
    f.attachment_data.pointer("/metadata/size").and_then(|v| v.as_i64()).unwrap_or(0)
}

fn uri(f: &Firmware) -> String {
    format!("/uploads/{}", f.attachment_id().unwrap_or_default())
}

async fn find(c: &Ctx, id_s: &str) -> Result<Firmware, WebErr> {
    Firmware::find(&c.state.db, id(id_s)?).await?.ok_or_else(WebErr::not_found)
}

async fn linked_models(c: &Ctx, f: &Firmware) -> sqlx::Result<Vec<Model>> {
    let mut conn = c.state.db.acquire().await?;
    let ids = f.model_ids(&mut conn).await?;
    let mut out = vec![];
    for i in ids {
        if let Some(m) = Model::find(&mut *conn, i).await? {
            out.push(m);
        }
    }
    Ok(out)
}

async fn index_body(c: &Ctx, query: Option<&str>) -> sqlx::Result<String> {
    let list = match query {
        Some(q) => Firmware::search(&c.state.db, "version", q).await?,
        None => {
            let mut conn = c.state.db.acquire().await?;
            Firmware::sorted(&mut conn).await?
        }
    };
    let mut cards = vec![];
    for f in &list {
        let models = linked_models(c, f).await?;
        let first = match models.first() {
            Some(m) => format!(r#"<a href="/models/{}">{}</a>"#, m.id, esc(&m.label)),
            None => "Missing Model".into(),
        };
        let inner = format!(
            r#"<h2 class="label">{}</h2><span>{first}</span><span>{}</span><span>{}</span><div class="actions">{}{}{}{}</div>"#,
            esc(&f.version),
            pluralize("model", "s", models.len()),
            size(bytes_size(f)),
            action_view(&format!("/firmware/{}", f.id)),
            action_edit(&format!("/firmware/{}/edit", f.id)),
            action_download(&uri(f), &filename(f)),
            action_delete(c.csrf(), &format!("/firmware/{}", f.id), "firmware"),
        );
        cards.push(card(f.id, "firmware", &inner));
    }
    let actions =
        search_gallery("/firmware", query.unwrap_or("")) + &action_new("/firmware/new") + &delete_all(c.csrf(), "/bulk/firmware", "Are you sure you want to delete all firmware?", ".bit-gallery");
    Ok(index_page(Index { class: "", title: "Firmware", actions, cards, empty: "No firmware found.", tips: TIPS, popovers: popover("firmware/index", "overview") }))
}

async fn index(w: Web, p: Params) -> R {
    let q = p.get("query");
    let body = index_body(&w, q).await?;
    let mut c = w.0;
    if c.search_source() {
        c = c.push_url(&format!("/firmware?query={}", urlencode(q.unwrap_or(""))));
    }
    Ok(c.page("Firmware", body))
}

async fn show_body(c: &Ctx, f: &Firmware) -> sqlx::Result<String> {
    let models = linked_models(c, f).await?;
    let links: String = models.iter().map(|m| format!(r#"<a href="/models/{}">{}</a>"#, m.id, esc(&m.label))).collect();
    let rows = dl_row("Models", None, &format!(r#"<ul class="list">{links}</ul>"#))
        + &dl_row("Size", None, &size(bytes_size(f)))
        + &dl_row("Created", None, &human_at(Some(f.created_at)))
        + &dl_row("Updated", None, &human_at(Some(f.updated_at)));
    let inner = format!(
        r#"<div class="bit-card firmware"><h2 class="label">{}</h2><div class="actions">{}{}</div>{}</div>"#,
        esc(&f.version),
        action_edit(&format!("/firmware/{}/edit", f.id)),
        action_download(&uri(f), &filename(f)),
        dl(&rows)
    );
    Ok(body_page("", &[("Firmware", Some("/firmware")), (&f.version, None)], &inner, &["Edit", "Download", "Info"]))
}

async fn show(w: Web, Path(id_s): Path<String>) -> R {
    let f = find(&w, &id_s).await?;
    let body = show_body(&w, &f).await?;
    Ok(w.0.page(&format!("Firmware {}", f.version), body))
}

async fn form_body(c: &Ctx, current: Option<&Firmware>, f: &Fields, selected: &[i64], errors: &Errors) -> sqlx::Result<String> {
    let models = Model::all(&c.state.db).await?;
    let (title, action, method, cancel) = match current {
        Some(fw) => ("Edit Firmware", format!("/firmware/{}", fw.id), Some("put"), "/firmware"),
        None => ("New Firmware", "/firmware".into(), None, "/firmware"),
    };
    let current_file = current.map(|fw| format!(r#" <span class="bit-pill bit-pill-active">{}</span>"#, esc(&filename(fw)))).unwrap_or_default();
    let version = field(
        errors,
        "version",
        "firmware_version",
        "Version",
        Some("version"),
        &text_input("firmware_version", "firmware[version]", val(f, "version", current.map(|c| c.version.as_str()).unwrap_or("")), ""),
    );
    let attachment = field(
        errors,
        "attachment",
        "firmware_attachment",
        "Attachment",
        Some("attachment"),
        &format!(r#"{current_file}<input type="file" id="firmware_attachment" name="firmware[attachment]" class="value" accept="application/octet-stream">"#),
    );
    let opts: String = models.iter().map(|m| format!(r#"<option value="{}"{}>{}</option>"#, m.id, if selected.contains(&m.id) { " selected" } else { "" }, esc(&m.label))).collect();
    let models_field = form_field("model_ids", errors, &format!(r#"<select name="model_ids[]" id="firmware_models" multiple class="value">{opts}</select>"#));
    let form = format!(
        r#"<div class="firmwares"><form action="{action}" method="post" enctype="multipart/form-data" accept="application/octet-stream" class="bit-card bit-form"><h1 class="label">{title}</h1>{}<fieldset class="row"><fieldset class="column"><legend class="legend">Firmware</legend>{version}{attachment}</fieldset><fieldset class="column"><legend class="legend">Models</legend>{models_field}</fieldset></fieldset><div class="form-actions">{}{}</div></form></div>{}"#,
        c.form_fields(method),
        plain_save(),
        cancel_link(cancel),
        all_popovers("firmware")
    );
    let crumbs: Vec<(String, Option<String>)> = match current {
        Some(fw) => vec![("Firmware".into(), Some("/firmware".into())), (fw.version.clone(), Some(format!("/firmware/{}", fw.id))), ("Edit".into(), None)],
        None => vec![("Firmware".into(), Some("/firmware".into())), ("New".into(), None)],
    };
    let refs: Vec<(&str, Option<&str>)> = crumbs.iter().map(|(a, b)| (a.as_str(), b.as_deref())).collect();
    Ok(body_page("", &refs, &form, &["Info"]))
}

async fn new(w: Web) -> R {
    let body = form_body(&w, None, &Fields::new(), &[], &Errors::new()).await?;
    Ok(w.0.page("New Firmware", body))
}

async fn edit(w: Web, Path(id_s): Path<String>) -> R {
    let f = find(&w, &id_s).await?;
    let ids = {
        let mut conn = w.state.db.acquire().await?;
        f.model_ids(&mut conn).await?
    };
    let body = form_body(&w, Some(&f), &Fields::new(), &ids, &Errors::new()).await?;
    Ok(w.0.page(&format!("Edit Firmware {}", f.version), body))
}

fn validate(f: &Fields, p: &Params, need_file: bool) -> Errors {
    let mut e = Errors::new();
    match f.get("version").map(|v| v.trim()).filter(|v| !v.is_empty()) {
        None => add_error(&mut e, "version", "must be filled"),
        Some(v) if !regex::Regex::new(r"^\d+\.\d+\.\d+$").unwrap().is_match(v) => add_error(&mut e, "version", "is in invalid format"),
        _ => {}
    }
    if need_file && p.file("firmware[attachment]").is_none() {
        add_error(&mut e, "attachment", "must be filled");
    }
    if p.ids("model_ids").is_empty() {
        add_error(&mut e, "model_ids", "must be filled");
    }
    e
}

fn store(c: &Ctx, p: &Params, version: &str) -> anyhow::Result<Option<serde_json::Value>> {
    let Some(up) = p.file("firmware[attachment]") else { return Ok(None) };
    let id = storage::put(&c.state.config.public_root, &up.data, "bin")?;
    Ok(Some(json!({ "id": id, "storage": "store", "metadata": { "filename": format!("{version}.bin"), "size": up.data.len(), "mime_type": "application/octet-stream" } })))
}

async fn create(w: Web, p: Params) -> R {
    let mut c = w.0;
    let f = fields_of(&p, "firmware");
    let model_ids = p.ids("model_ids");
    let errors = validate(&f, &p, true);
    if !errors.is_empty() {
        let body = form_body(&c, None, &f, &model_ids, &errors).await?;
        return Ok(c.page("New Firmware", body));
    }
    let version = f["version"].trim().to_owned();
    let data = store(&c, &p, &version)?.unwrap_or_default();
    match Firmware::create_with_models(&c.state.db, &attrs(json!({ "version": version, "attachment_data": data })), &model_ids).await {
        Ok(_) => {
            let body = index_body(&c, None).await?;
            Ok(c.page("Firmware", body))
        }
        Err(e) => {
            if let Some(id) = data.get("id").and_then(|v| v.as_str()) {
                let _ = storage::delete(&c.state.config.public_root, id);
            }
            match db_flash(&e, &p) {
                Some(msg) => {
                    c.flash_now_alert(msg);
                    let body = form_body(&c, None, &f, &model_ids, &Errors::new()).await?;
                    Ok(c.page("New Firmware", body))
                }
                None => Err(e.into()),
            }
        }
    }
}

async fn update(w: Web, Path(id_s): Path<String>, p: Params) -> R {
    let mut c = w.0;
    let cur = find(&c, &id_s).await?;
    let f = fields_of(&p, "firmware");
    let model_ids = p.ids("model_ids");
    let errors = validate(&f, &p, false);
    if !errors.is_empty() {
        let body = form_body(&c, Some(&cur), &f, &model_ids, &errors).await?;
        return Ok(c.page(&format!("Edit Firmware {}", cur.version), body));
    }
    let version = f["version"].trim().to_owned();
    let mut a = attrs(json!({ "version": version }));
    let new_data = store(&c, &p, &version)?;
    if let Some(d) = &new_data {
        a.insert("attachment_data".into(), d.clone());
    }
    match Firmware::update_with_models(&c.state.db, cur.id, &a, &model_ids).await {
        Ok(_) => {
            if new_data.is_some()
                && let Some(old) = cur.attachment_id()
            {
                let _ = storage::delete(&c.state.config.public_root, old);
            }
            Ok(c.redirect(&format!("/firmware/{}", cur.id)))
        }
        Err(e) => {
            if let Some(id) = new_data.as_ref().and_then(|d| d.get("id")).and_then(|v| v.as_str()) {
                let _ = storage::delete(&c.state.config.public_root, id);
            }
            match db_flash(&e, &p) {
                Some(msg) => {
                    c.flash_now_alert(msg);
                    let body = form_body(&c, Some(&cur), &f, &model_ids, &Errors::new()).await?;
                    Ok(c.page(&format!("Edit Firmware {}", cur.version), body))
                }
                None => Err(e.into()),
            }
        }
    }
}

async fn delete(w: Web, Path(id_s): Path<String>) -> R {
    let f = find(&w, &id_s).await?;
    if let Some(fid) = f.attachment_id() {
        let _ = storage::delete(&w.state.config.public_root, fid);
    }
    Firmware::delete(&w.state.db, f.id).await?;
    Ok(w.0.empty())
}

async fn delete_all_firmware(w: Web) -> R {
    let ids = {
        let mut conn = w.state.db.acquire().await?;
        Firmware::delete_all(&mut conn).await?
    };
    for i in ids {
        let _ = storage::delete(&w.state.config.public_root, &i);
    }
    Ok(w.0.respond(axum::response::Html(empty("No firmware found."))))
}
