//! Designs admin (screen templates) + SSE live preview (docs/spec/web.md §11).

use std::{convert::Infallible, time::Duration};

use axum::{
    Router,
    extract::{Path, State},
    http::{HeaderValue, StatusCode, header},
    response::{
        IntoResponse, Response,
        sse::{Event, Sse},
    },
    routing::{get, post},
};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio_stream::wrappers::IntervalStream;

use super::{
    archive,
    ctx::{Ctx, Params, R, Web, WebErr, db_flash, id},
    html::*,
    page::*,
};
use crate::{
    jobs::kind,
    models::{attrs, model::Model, screen::Screen, screen_template::ScreenTemplate},
    render::{self, RenderRequest},
    state::AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/designs", get(index).post(create))
        .route("/designs/new", get(new))
        .route("/designs/import", post(import))
        .route("/designs/{id}", get(show).put(update).delete(delete))
        .route("/designs/{id}/edit", get(edit))
        .route("/designs/{id}/clone/new", get(clone_form))
        .route("/designs/{id}/clone", post(clone))
        .route("/designs/{id}/export", get(export))
        .route("/preview/{id}", get(preview))
}

const TIPS: &[&str] = &["Info", "New", "Import", "Search", "Clear", "View", "Edit", "Clone", "Download", "Delete"];

fn mode_label(m: &str) -> &'static str {
    match m {
        "text" => "Text",
        "dither" => "Art",
        _ => "Unknown",
    }
}

async fn find(c: &Ctx, id_s: &str) -> Result<ScreenTemplate, WebErr> {
    ScreenTemplate::find(&c.state.db, id(id_s)?).await?.ok_or_else(WebErr::not_found)
}

async fn index_body(c: &Ctx, query: &str) -> sqlx::Result<String> {
    let list = if query.is_empty() { ScreenTemplate::all(&c.state.db).await? } else { ScreenTemplate::search(&c.state.db, "label", query).await? };
    let cards = list
        .iter()
        .map(|d| {
            let inner = format!(
                r#"<h2 class="label">{}</h2><div class="actions">{}{}{}{}{}</div>"#,
                esc(&d.label),
                action_view(&format!("/designs/{}", d.id)),
                action_edit(&format!("/designs/{}/edit", d.id)),
                action_clone(&format!("/designs/{}/clone/new", d.id)),
                action_download(&format!("/designs/{}/export", d.id), &format!("design-{}.zip", d.name)),
                Delete::new(c.csrf(), &format!("/designs/{}", d.id), "design").target(".bit-page").render(),
            );
            card(d.id, "", &inner)
        })
        .collect();
    let import = popover_trigger(Some("import"), "import", "upload", 25, 25);
    let models = Model::all(&c.state.db).await?;
    let opts: String = models.iter().map(|m| format!(r#"<option value="{}">{}</option>"#, m.id, esc(&m.label))).collect();
    let select = format!(r#"<select id="model_id" name="model_id" class="value"><option value="">Select model...</option>{opts}</select>"#);
    Ok(index_page(Index {
        class: "",
        title: "Designs",
        actions: search_gallery("/designs", query) + &import + &action_new("/designs/new"),
        cards,
        empty: "No templates found.",
        tips: TIPS,
        popovers: import_popover(c, "/designs/import", "design", "Please attach a zip file to import a previously exported design into your collection.", &select, "/designs")
            + &popover("designs/index", "overview"),
    }))
}

async fn index(w: Web, p: Params) -> R {
    let body = index_body(&w, p.query()).await?;
    Ok(index_response(w.0, &p, "/designs", "Designs", body))
}

async fn show(w: Web, Path(id_s): Path<String>) -> R {
    let d = find(&w, &id_s).await?;
    let rows = dl_row("Label", Some("label"), &esc(&d.label))
        + &dl_row("Name", Some("name"), &esc(&d.name))
        + &dl_row("Mode", Some("mode"), mode_label(&d.mode))
        + &dl_row("Created", None, &human_at(Some(d.created_at)))
        + &dl_row("Updated", None, &human_at(Some(d.updated_at)));
    let inner = format!(
        r#"<div class="bit-card screen"><h2 class="label">{}</h2><div class="actions">{}</div>{}</div>{}"#,
        esc(&d.label),
        action_edit(&format!("/designs/{}/edit", d.id)),
        dl(&rows),
        all_popovers("designs")
    );
    let body = body_page("", &[("Designs", Some("/designs")), (&d.label, None)], &inner, &["Edit", "Info"]);
    Ok(w.0.page(&format!("{} Design", d.label), body))
}

fn design_fields(errors: &Errors, f: &Fields, d: Option<&ScreenTemplate>) -> String {
    let get = |k: &str, pick: fn(&ScreenTemplate) -> &str| val(f, k, d.map(pick).unwrap_or("")).to_owned();
    let mode_opts = [("Text".to_owned(), "text".to_owned()), ("Art".to_owned(), "dither".to_owned())];
    let content = get("content", |d| &d.content);
    format!(
        "{}{}{}{}",
        field(errors, "label", "design_label", "Label", Some("label"), &text_input("design_label", "design[label]", &get("label", |d| &d.label), r#"autocomplete="off""#)),
        field(errors, "name", "design_name", "Name", Some("name"), &text_input("design_name", "design[name]", &get("name", |d| &d.name), r#"autocomplete="off""#)),
        field(errors, "mode", "design_mode", "Mode", Some("mode"), &select("design_mode", "design[mode]", &mode_opts, &get("mode", |d| &d.mode), "")),
        field(errors, "content", "design_content", "Content", None, &editor("design_content", "design[content]", "liquid", &content, false)),
    )
}

async fn model_select(c: &Ctx, errors: &Errors, selected: &str) -> sqlx::Result<String> {
    let models = Model::all(&c.state.db).await?;
    Ok(field(errors, "model_id", "model_id", "Model", Some("model"), &id_select("model_id", "model_id", models.iter().map(|m| (m.id, m.label.clone())).collect(), selected)))
}

#[derive(Clone, Copy)]
enum Mode {
    New,
    Clone(i64),
}

async fn form_body(c: &Ctx, mode: Mode, f: &Fields, errors: &Errors) -> sqlx::Result<String> {
    let (title, action, crumb) = match mode {
        Mode::New => ("New Design", "/designs".to_owned(), "New"),
        Mode::Clone(i) => ("Clone Design", format!("/designs/{i}/clone"), "Clone"),
    };
    let form = format!(
        r#"<form action="{action}" method="post" class="bit-card bit-form"><h1 class="label">{title}</h1>{}{}{}<div class="form-actions">{}{}</div></form>{}"#,
        c.csrf_field(),
        design_fields(errors, f, None),
        model_select(c, errors, val(f, "model_id", "")).await?,
        plain_save(),
        cancel_link("/designs"),
        all_popovers("designs"),
    );
    Ok(body_page("", &[("Designs", Some("/designs")), (crumb, None)], &form, &["Info"]))
}

fn new_fields() -> Fields {
    Fields::from([("content".into(), include_str!("../../templates/design_welcome.html").to_owned()), ("mode".into(), "text".into())])
}

async fn new(w: Web) -> R {
    let body = form_body(&w, Mode::New, &new_fields(), &Errors::new()).await?;
    Ok(w.0.page("New Design", body))
}

async fn clone_form(w: Web, Path(id_s): Path<String>) -> R {
    let d = find(&w, &id_s).await?;
    let f = Fields::from([("label".into(), format!("{} Clone", d.label)), ("name".into(), format!("{}_clone", d.name)), ("mode".into(), d.mode.clone()), ("content".into(), d.content.clone())]);
    let body = form_body(&w, Mode::Clone(d.id), &f, &Errors::new()).await?;
    Ok(w.0.page("Clone Design", body))
}

fn validate(f: &Fields) -> Result<crate::models::Attrs, Errors> {
    let mut e = Errors::new();
    let vals: Vec<Option<String>> = ["label", "name", "mode", "content"].iter().map(|k| require(&mut e, f, k)).collect();
    match vals.as_slice() {
        [Some(l), Some(n), Some(m), Some(c)] => Ok(attrs(json!({ "label": l, "name": n, "mode": m, "content": c }))),
        _ => Err(e),
    }
}

/// Render the design's screen for a model; failures are logged only (needs Chromium).
async fn build_screen(state: &AppState, d: &ScreenTemplate, model_id: i64) {
    if let Err(e) = render::render_screen(state, RenderRequest::from_template(d, model_id)).await {
        tracing::warn!(design = d.id, "design screen render failed: {e:#}");
    }
}

async fn create(w: Web, p: Params) -> R {
    let mut c = w.0;
    let f = fields_of(&p, "design");
    let mut fields = f.clone();
    if let Some(m) = p.get("model_id") {
        fields.insert("model_id".into(), m.to_owned());
    }
    let mut errors = validate(&f).err().unwrap_or_default();
    let model_id = p.int("model_id");
    if model_id.is_none() {
        add_error(&mut errors, "model_id", "must be filled");
    }
    if !errors.is_empty() {
        let body = form_body(&c, Mode::New, &fields, &errors).await?;
        return Ok(c.full("New Design", body));
    }
    let model_id = model_id.unwrap_or_default();
    match ScreenTemplate::create(&c.state.db, &validate(&f).unwrap_or_default()).await {
        Ok(d) => {
            build_screen(&c.state, &d, model_id).await;
            Ok(c.redirect(&format!("/designs/{}/edit", d.id)))
        }
        Err(e) => match db_flash(&e, &p) {
            Some(m) => {
                c.flash_now_alert(m);
                let body = form_body(&c, Mode::New, &fields, &Errors::new()).await?;
                Ok(c.full("New Design", body))
            }
            None => Err(e.into()),
        },
    }
}

async fn clone(w: Web, Path(id_s): Path<String>, p: Params) -> R {
    let c = w.0;
    let orig = find(&c, &id_s).await?;
    let f = fields_of(&p, "design");
    let mut fields = f.clone();
    if let Some(m) = p.get("model_id") {
        fields.insert("model_id".into(), m.to_owned());
    }
    let mut errors = validate(&f).err().unwrap_or_default();
    let model_id = p.int("model_id");
    if model_id.is_none() {
        add_error(&mut errors, "model_id", "must be filled");
    }
    if !errors.is_empty() {
        let body = form_body(&c, Mode::Clone(orig.id), &fields, &errors).await?;
        return Ok(c.page("Clone Design", body));
    }
    match ScreenTemplate::create(&c.state.db, &validate(&f).unwrap_or_default()).await {
        Ok(d) => {
            build_screen(&c.state, &d, model_id.unwrap_or_default()).await;
            Ok(c.redirect("/designs"))
        }
        Err(e) => match unique_errors(&e) {
            Some(errors) => {
                let body = form_body(&c, Mode::Clone(orig.id), &fields, &errors).await?;
                Ok(c.page("Clone Design", body))
            }
            None => Err(e.into()),
        },
    }
}

async fn edit_body(c: &Ctx, d: &ScreenTemplate, f: &Fields, errors: &Errors) -> sqlx::Result<String> {
    let screens = Screen::where_(&c.state.db, &attrs(json!({ "template_id": d.id }))).await?;
    let current = screens.first().map(|s| s.id).unwrap_or(0);
    let opts: Vec<(String, String)> = screens.iter().map(|s| (s.label.clone(), s.id.to_string())).collect();
    let screen_field = field(errors, "screen_id", "screen_id", "Screen", Some("screen"), &select("screen_id", "screen_id", &opts, val(f, "screen_id", ""), ""));
    let loader = format!(r#"<img class="image" src="{}" alt="Loader" width="800" height="480">"#, asset("loader.svg"));
    let save = format!(
        r##"<input type="submit" value="Save" class="bit-button-accept" hx-put="/designs/{}" hx-trigger="click, keyup[ctrlKey&&key=='s'] from:body" hx-target="#form" hx-select="#form" hx-swap="outerHTML" hx-disable="this">"##,
        d.id
    );
    let inner = format!(
        r#"<figure class="device" hx-sse:connect="/preview/{current}" hx-on:preview="this.innerHTML = event.detail.data">{loader}</figure><form action="/designs/{}" method="post" id="form" class="bit-card bit-form">{}<h1 class="label">Edit Design</h1>{}{screen_field}<div class="form-actions">{save}{}</div></form>"#,
        d.id,
        c.form_fields(Some("put")),
        design_fields(errors, f, Some(d)),
        cancel_link("/designs"),
    );
    Ok(format!(
        r#"<section class="bit-page page-designs">{}<div class="bit-body">{inner}</div>{}{}</section>"#,
        breadcrumbs(&[("Designs", Some("/designs")), ("Edit", None)], None),
        tooltips(&["Info"]),
        all_popovers("designs")
    ))
}

async fn edit(w: Web, Path(id_s): Path<String>) -> R {
    let d = find(&w, &id_s).await?;
    let body = edit_body(&w, &d, &Fields::new(), &Errors::new()).await?;
    Ok(w.0.page(&format!("Edit {} Design", d.label), body))
}

async fn update(w: Web, Path(id_s): Path<String>, p: Params) -> R {
    let mut c = w.0;
    let d = find(&c, &id_s).await?;
    let mut f = fields_of(&p, "design");
    if let Some(s) = p.get("screen_id") {
        f.insert("screen_id".into(), s.to_owned());
    }
    let mut errors = validate(&f).err().unwrap_or_default();
    let screen = match p.int("screen_id") {
        Some(sid) => Screen::find(&c.state.db, sid).await?,
        None => {
            add_error(&mut errors, "screen_id", "must be filled");
            None
        }
    };
    if errors.is_empty() {
        let a = validate(&f).unwrap_or_default();
        match ScreenTemplate::update(&c.state.db, d.id, &a).await {
            Ok(_) => {
                if let Some(s) = screen {
                    let args = json!([s.model_id, { "label": a["label"], "name": a["name"], "content": a["content"], "template_id": d.id, "mode": a["mode"] }]);
                    c.state.jobs.enqueue(kind::SCREEN_UPSERT, args).await?;
                }
                let d = find(&c, &id_s).await?;
                let body = edit_body(&c, &d, &Fields::new(), &Errors::new()).await?;
                return Ok(c.page(&format!("Edit {} Design", d.label), body));
            }
            Err(e) => match db_flash(&e, &p) {
                Some(m) => c.flash_now_alert(m),
                None => return Err(e.into()),
            },
        }
    }
    let body = edit_body(&c, &d, &f, &errors).await?;
    Ok(c.page(&format!("Edit {} Design", d.label), body))
}

async fn delete(w: Web, Path(id_s): Path<String>) -> R {
    let d = find(&w, &id_s).await?;
    ScreenTemplate::delete(&w.state.db, d.id).await?;
    let body = index_body(&w, "").await?;
    Ok(w.0.page("Designs", body))
}

async fn export(w: Web, Path(id_s): Path<String>) -> R {
    let d = find(&w, &id_s).await?;
    let yaml = serde_yaml::to_string(&serde_yaml::Mapping::from_iter([
        ("version".into(), archive::version(&w.state.config).into()),
        ("name".into(), d.name.clone().into()),
        ("label".into(), d.label.clone().into()),
        ("mode".into(), d.mode.clone().into()),
    ]))
    .map_err(anyhow::Error::from)?;
    let zip = archive::zip_files(&[("configuration.yml", yaml.as_bytes()), ("index.html.liquid", d.content.as_bytes())])?;
    Ok(w.0.respond(([(header::CONTENT_TYPE, "application/zip".to_owned()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"design-{}.zip\"", d.name))], zip).into_response()))
}

async fn import_design(c: &Ctx, p: &Params) -> Result<(), String> {
    let up = p.file("design[attachment]").ok_or("Import attachment must be filled.")?;
    if up.data.len() > archive::MAX_IMPORT {
        return Err("Import attachment must be less than 500.0 KB.".into());
    }
    let files = archive::unzip(&up.data).map_err(|e| format!("Import {e}."))?;
    let find_file = |n: &str| files.iter().find(|(name, _)| name == n).map(|(_, b)| b.clone());
    let y: Value = find_file("configuration.yml").and_then(|b| serde_yaml::from_slice::<serde_yaml::Value>(&b).ok()).and_then(|y| serde_json::to_value(y).ok()).unwrap_or(Value::Null);
    let content = find_file("index.html.liquid").map(|b| String::from_utf8_lossy(&b).into_owned());
    let mut errors = Errors::new();
    match y.get("version").and_then(Value::as_str) {
        Some(v) if regex::Regex::new(r"^\d+\.\d+\.\d+$").unwrap().is_match(v) => {}
        Some(_) => add_error(&mut errors, "version", "is in invalid format"),
        None => add_error(&mut errors, "version", "is missing"),
    }
    for k in ["name", "label", "mode"] {
        if y.get(k).and_then(Value::as_str).is_none_or(str::is_empty) {
            add_error(&mut errors, k, "is missing");
        }
    }
    if content.is_none() {
        add_error(&mut errors, "content", "is missing");
    }
    if !errors.is_empty() {
        return Err(detail("Import ", &errors));
    }
    let a = attrs(json!({ "name": y["name"], "label": y["label"], "mode": y["mode"], "content": content }));
    let d = ScreenTemplate::create(&c.state.db, &a).await.map_err(|e| db_flash(&e, p).unwrap_or_else(|| format!("Import {e}.")))?;
    if let Some(model_id) = p.int("model_id") {
        build_screen(&c.state, &d, model_id).await;
    }
    Ok(())
}

async fn import(w: Web, p: Params) -> R {
    let c = w.0;
    match import_design(&c, &p).await {
        Ok(()) => Ok(c.redirect_notice("/designs", "Design imported!")),
        Err(m) => Ok(c.redirect_alert("/designs", m)),
    }
}

/// Live preview stream (authenticated: screen image URLs are otherwise unguessable).
async fn preview(
    _web: Web,
    State(state): State<AppState>,
    guard: Option<axum::Extension<crate::api::guard::Guard>>,
    ip: Option<axum::Extension<crate::api::guard::ClientIp>>,
    Path(id_s): Path<String>,
) -> Response {
    let sid: i64 = id_s.parse().unwrap_or(0);
    // Cap concurrent streams per client IP; the permit lives as long as the stream.
    let permit = match (guard, ip) {
        (Some(axum::Extension(g)), Some(axum::Extension(ip))) => match g.acquire_stream(ip.0) {
            Some(p) => Some(p),
            None => return (StatusCode::TOO_MANY_REQUESTS, "Too Many Requests").into_response(),
        },
        _ => None,
    };
    let stream = IntervalStream::new(tokio::time::interval(Duration::from_millis(500))).then(move |_| {
        let _permit = &permit;
        let state = state.clone();
        async move {
            let html = match Screen::find(&state.db, sid).await {
                Ok(Some(s)) => {
                    let (w, h) = (s.image_width().unwrap_or(800), s.image_height().unwrap_or(480));
                    format!(r#"<img class="image" src="{}" alt="Preview" width="{w}" height="{h}">"#, esc(&screen_uri(&s)))
                }
                _ => format!(r#"<img class="image" src="{}" alt="Loader" width="800" height="480">"#, asset("loader.svg")),
            };
            Ok::<_, Infallible>(Event::default().event("preview").data(html))
        }
    });
    let mut res = Sse::new(stream).into_response();
    res.headers_mut().insert("x-accel-buffering", HeaderValue::from_static("no"));
    res
}
