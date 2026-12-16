//! Screens admin (docs/spec/web.md §12).

use axum::{Router, extract::Path, routing::get};
use serde_json::json;

use super::{
    ctx::{Ctx, Params, R, Web, WebErr, db_flash, id},
    html::*,
    page::*,
};
use crate::{
    models::{attrs, model::Model, screen::Screen},
    render,
    state::AppState,
};

pub fn router() -> Router<AppState> {
    Router::new().route("/screens", get(index).post(create)).route("/screens/new", get(new)).route("/screens/{id}", get(show).put(update).delete(delete)).route("/screens/{id}/edit", get(edit))
}

const TIPS: &[&str] = &["Info", "New", "Search", "Clear", "View", "Edit", "Download", "Delete"];
const MAX_IMAGE: usize = 512_000;

async fn find(c: &Ctx, id_s: &str) -> Result<Screen, WebErr> {
    Screen::find(&c.state.db, id(id_s)?).await?.ok_or_else(WebErr::not_found)
}

fn dimensions(s: &Screen) -> String {
    match (s.image_width(), s.image_height()) {
        (Some(w), Some(h)) => format!("{w}x{h}"),
        _ => "Unknown".into(),
    }
}

fn image_name(s: &Screen) -> String {
    s.image_filename().map(str::to_owned).unwrap_or_else(|| s.name.clone())
}

async fn model_of(c: &Ctx, s: &Screen) -> sqlx::Result<Model> {
    Model::find(&c.state.db, s.model_id).await?.ok_or(sqlx::Error::RowNotFound)
}

async fn index_body(c: &Ctx, query: &str) -> sqlx::Result<String> {
    let screens = if query.is_empty() { Screen::all(&c.state.db).await? } else { Screen::search(&c.state.db, "label", query).await? };
    let mut cards = vec![];
    for s in &screens {
        let m = model_of(c, s).await?;
        let inner = format!(
            r#"<h2 class="label">{}</h2>{}<span class="type"><a href="/models/{}">{}</a></span><span class="type">{}</span><div class="actions">{}{}{}{}</div>"#,
            esc(&s.label),
            screen_thumb_for(s, m.width, m.height),
            m.id,
            esc(&m.label),
            dimensions(s),
            action_view(&format!("/screens/{}", s.id)),
            action_edit(&format!("/screens/{}/edit", s.id)),
            action_download(&screen_uri(s), &image_name(s)),
            action_delete(c.csrf(), &format!("/screens/{}", s.id), "screen"),
        );
        cards.push(card(s.id, "screen", &inner));
    }
    Ok(index_page(Index {
        class: "page-screens",
        title: "Screens",
        actions: search_gallery("/screens", query) + &action_new("/screens/new"),
        cards,
        empty: "No screens found.",
        tips: TIPS,
        popovers: popover("screens/index", "overview"),
    }))
}

async fn index(w: Web, p: Params) -> R {
    let body = index_body(&w, p.query()).await?;
    Ok(index_response(w.0, &p, "/screens", "Screens", body))
}

async fn linked(c: &Ctx, table: &str, id: Option<i64>, href: &str) -> sqlx::Result<String> {
    let Some(i) = id else { return Ok("None".into()) };
    let label: Option<String> = sqlx::query_scalar(&format!("SELECT label FROM {table} WHERE id = ?")).bind(i).fetch_optional(&c.state.db).await?;
    Ok(label.map(|l| format!(r#"<a href="{}">{}</a>"#, href.replace("{id}", &i.to_string()), esc(&l))).unwrap_or_else(|| "None".into()))
}

async fn show_body(c: &Ctx, s: &Screen) -> sqlx::Result<String> {
    let m = model_of(c, s).await?;
    let rows = dl_row("Name", Some("name"), &esc(&s.name))
        + &dl_row("Model", Some("model"), &format!(r#"<a href="/models/{}">{}</a>"#, m.id, esc(&m.label)))
        + &dl_row("Extension", Some("extension"), &linked(c, "extension", s.extension_id, "/extensions/{id}/edit").await?)
        + &dl_row("Design", Some("design"), &linked(c, "screen_template", s.template_id, "/designs/{id}").await?)
        + &dl_row("MIME Type", None, &esc(s.image_mime_type().unwrap_or_default()))
        + &dl_row("Dimensions", None, &dimensions(s))
        + &dl_row("Bit Depth", None, &s.image_bit_depth().map(|b| b.to_string()).unwrap_or_default())
        + &dl_row("Size", None, &s.image_size().map(size).unwrap_or_default())
        + &dl_row("Created", None, &human_at(Some(s.created_at)))
        + &dl_row("Updated", None, &human_at(Some(s.updated_at)));
    let inner = format!(
        r#"<div class="bit-card screen"><h2 class="label">{}</h2>{}<div class="actions">{}{}</div>{}</div>{}"#,
        esc(&s.label),
        screen_thumb_for(s, m.width, m.height),
        action_edit(&format!("/screens/{}/edit", s.id)),
        action_download(&screen_uri(s), &image_name(s)),
        dl(&rows),
        all_popovers("screens")
    );
    Ok(body_page("page-screens", &[("Screens", Some("/screens")), (&s.label, None)], &inner, &["Edit", "Download", "Info"]))
}

async fn show(w: Web, Path(id_s): Path<String>) -> R {
    let s = find(&w, &id_s).await?;
    let body = show_body(&w, &s).await?;
    Ok(w.0.page(&format!("{} Screen", s.label), body))
}

async fn form_body(c: &Ctx, s: Option<&Screen>, f: &Fields, errors: &Errors) -> sqlx::Result<String> {
    let models = Model::all(&c.state.db).await?;
    let (title, action, method, cancel) = match s {
        Some(s) => ("Edit Screen", format!("/screens/{}", s.id), Some("put"), format!("/screens/{}", s.id)),
        None => ("New Screen", "/screens".to_owned(), None, "/screens".to_owned()),
    };
    let current = s.map(|s| format!(r#" <span class="bit-pill bit-pill-active">{}</span>"#, esc(&image_name(s)))).unwrap_or_default();
    let model_default = s.map(|s| s.model_id.to_string()).unwrap_or_default();
    let fieldset = format!(
        r#"<fieldset class="column">{}{}{}{}</fieldset>"#,
        field(errors, "label", "screen_label", "Label", None, &text_input("screen_label", "screen[label]", val(f, "label", s.map(|s| s.label.as_str()).unwrap_or("")), r#"autocomplete="off""#)),
        field(errors, "name", "screen_name", "Name", Some("name"), &text_input("screen_name", "screen[name]", val(f, "name", s.map(|s| s.name.as_str()).unwrap_or("")), r#"autocomplete="off""#)),
        field(
            errors,
            "model_id",
            "screen_model_id",
            "Model",
            Some("model"),
            &id_select("screen_model_id", "screen[model_id]", models.iter().map(|m| (m.id, m.label.clone())).collect(), val(f, "model_id", &model_default))
        ),
        field(errors, "image", "screen_image", "Image", Some("image"), &format!(r#"<input type="file" id="screen_image" name="screen[image]" class="value">{current}"#)),
    );
    let thumb = match s {
        Some(s) => {
            let m = models.iter().find(|m| m.id == s.model_id);
            screen_thumb_for(s, m.map_or(800, |m| m.width), m.map_or(480, |m| m.height))
        }
        None => String::new(),
    };
    let form = format!(
        r#"<form action="{action}" method="post" enctype="multipart/form-data" accept="application/octet-stream" class="bit-card bit-form screen"><h1 class="label">{title}</h1>{thumb}{}{fieldset}<div class="form-actions">{}{}</div></form>{}"#,
        c.form_fields(method),
        plain_save(),
        cancel_link(&cancel),
        all_popovers("screens")
    );
    let crumbs: Vec<(String, Option<String>)> = match s {
        Some(s) => vec![("Screens".into(), Some("/screens".into())), (s.label.clone(), Some(format!("/screens/{}", s.id))), ("Edit".into(), None)],
        None => vec![("Screens".into(), Some("/screens".into())), ("New".into(), None)],
    };
    let refs: Vec<(&str, Option<&str>)> = crumbs.iter().map(|(a, b)| (a.as_str(), b.as_deref())).collect();
    Ok(body_page("page-screens", &refs, &form, &["Info"]))
}

async fn new(w: Web) -> R {
    let body = form_body(&w, None, &Fields::new(), &Errors::new()).await?;
    Ok(w.0.page("New Screen", body))
}

async fn edit(w: Web, Path(id_s): Path<String>) -> R {
    let s = find(&w, &id_s).await?;
    let body = form_body(&w, Some(&s), &Fields::new(), &Errors::new()).await?;
    Ok(w.0.page(&format!("Edit {} Screen", s.label), body))
}

fn validate(f: &Fields, p: &Params, need_image: bool) -> Result<(i64, String, String), Errors> {
    let mut e = Errors::new();
    let model_id = require_int(&mut e, f, "model_id");
    let label = require(&mut e, f, "label");
    let name = require(&mut e, f, "name");
    match p.file("screen[image]") {
        None if need_image => add_error(&mut e, "image", "must be filled"),
        Some(u) if u.data.len() > MAX_IMAGE => add_error(&mut e, "image", "must be less than 500.0 KB"),
        _ => {}
    }
    match (model_id, label, name) {
        (Some(m), Some(l), Some(n)) if e.is_empty() => Ok((m, l, n)),
        _ => Err(e),
    }
}

fn image_filename(name: &str, upload_name: &str) -> String {
    let ext = upload_name.rsplit_once('.').map(|(_, e)| format!(".{}", e.to_lowercase())).unwrap_or_default();
    format!("{name}{ext}")
}

/// Splits an upload/storage failure into form errors or a DB flash.
fn failure(err: anyhow::Error, p: &Params) -> Result<(Errors, Option<String>), WebErr> {
    if let Some(e) = err.downcast_ref::<sqlx::Error>() {
        return match db_flash(e, p) {
            Some(m) => Ok((Errors::new(), Some(m))),
            None => Err(WebErr::from(anyhow::anyhow!("{err:#}"))),
        };
    }
    Ok((errors_one("image", &err.to_string()), None))
}

async fn create(w: Web, p: Params) -> R {
    let mut c = w.0;
    let f = fields_of(&p, "screen");
    let (model_id, label, name) = match validate(&f, &p, true) {
        Ok(v) => v,
        Err(errors) => {
            let body = form_body(&c, None, &f, &errors).await?;
            return Ok(c.page("New Screen", body));
        }
    };
    let up = p.file("screen[image]").expect("validated");
    match render::create_from_upload(&c.state, model_id, &name, &label, &up.data, &image_filename(&name, &up.filename)).await {
        Ok(_) => {
            let body = index_body(&c, "").await?;
            Ok(c.full("Screens", body))
        }
        Err(e) => {
            let (errors, flash) = failure(e, &p)?;
            if let Some(m) = flash {
                c.flash_now_alert(m);
            }
            let body = form_body(&c, None, &f, &errors).await?;
            Ok(c.page("New Screen", body))
        }
    }
}

async fn update(w: Web, Path(id_s): Path<String>, p: Params) -> R {
    let mut c = w.0;
    let s = find(&c, &id_s).await?;
    let f = fields_of(&p, "screen");
    let (model_id, label, name) = match validate(&f, &p, false) {
        Ok(v) => v,
        Err(errors) => {
            let body = form_body(&c, Some(&s), &f, &errors).await?;
            return Ok(c.page(&format!("Edit {} Screen", s.label), body));
        }
    };
    let result: anyhow::Result<()> = async {
        Screen::update(&c.state.db, s.id, &attrs(json!({ "model_id": model_id, "label": label, "name": name }))).await?;
        if let Some(up) = p.file("screen[image]") {
            render::store_upload(&c.state, s.id, &up.data, &image_filename(&name, &up.filename)).await?;
        }
        Ok(())
    }
    .await;
    match result {
        Ok(()) => Ok(c.redirect(&format!("/screens/{}", s.id))),
        Err(e) => {
            let (errors, flash) = failure(e, &p)?;
            if let Some(m) = flash {
                c.flash_now_alert(m);
            }
            let body = form_body(&c, Some(&s), &f, &errors).await?;
            Ok(c.page(&format!("Edit {} Screen", s.label), body))
        }
    }
}

async fn delete(w: Web, Path(id_s): Path<String>) -> R {
    let s = find(&w, &id_s).await?;
    render::delete_screen(&w.state, s.id).await?;
    Ok(w.0.empty())
}
