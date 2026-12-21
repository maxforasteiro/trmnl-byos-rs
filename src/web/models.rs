//! Models admin (docs/spec/web.md §8): CRUD, clone, export/import zip.

use axum::{
    Router,
    extract::Path,
    http::{StatusCode, header},
    response::IntoResponse,
    routing::{get, post},
};
use serde_json::{Value, json};

use super::{
    archive,
    ctx::{Ctx, Params, R, Web, WebErr, db_flash, id},
    html::*,
    page::*,
};
use crate::{
    models::{Attrs, attrs, model::Model, model_palette::ModelPalette, palette::Palette},
    state::AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/models", get(index).post(create))
        .route("/models/new", get(new))
        .route("/models/import", post(import))
        .route("/models/{id}", get(show).put(update).delete(delete))
        .route("/models/{id}/edit", get(edit))
        .route("/models/{id}/clone/new", get(clone_form))
        .route("/models/{id}/clone", post(clone))
        .route("/models/{id}/export", get(export))
}

const TIPS: &[&str] = &["Info", "New", "Import", "Search", "Clear", "View", "Edit", "Clone", "Download", "Delete"];
const INT_FIELDS: &[&str] = &["colors", "bit_depth", "rotation", "offset_x", "offset_y", "width", "height"];

fn kind_label(kind: &str) -> String {
    match kind {
        "trmnl" | "byod" => kind.to_uppercase(),
        k => capitalize(k),
    }
}

async fn find(c: &Ctx, id_s: &str) -> Result<Model, WebErr> {
    Model::find(&c.state.db, id(id_s)?).await?.ok_or_else(WebErr::not_found)
}

async fn index_body(c: &Ctx, query: &str) -> sqlx::Result<String> {
    let models = if query.is_empty() { Model::all(&c.state.db).await? } else { Model::search(&c.state.db, "label", query).await? };
    let cards = models
        .iter()
        .map(|m| {
            let inner = format!(
                r#"<h2 class="label">{}</h2><span>{}</span><span>{}x{}</span><div class="actions">{}{}{}{}{}</div>"#,
                esc(&m.label),
                esc(&kind_label(&m.kind)),
                m.width,
                m.height,
                action_view(&format!("/models/{}", m.id)),
                action_edit(&format!("/models/{}/edit", m.id)),
                action_clone(&format!("/models/{}/clone/new", m.id)),
                action_download(&format!("/models/{}/export", m.id), &format!("model-{}.zip", m.name)),
                action_delete(c.csrf(), &format!("/models/{}", m.id), "model"),
            );
            card(m.id, "model", &inner)
        })
        .collect();
    let import = popover_trigger(Some("import"), "import", "upload", 25, 25);
    Ok(index_page(Index {
        class: "page-models",
        title: "Models",
        actions: search_gallery("/models", query) + &import + &action_new("/models/new"),
        cards,
        empty: "No models found.",
        tips: TIPS,
        popovers: import_popover(c, "/models/import", "model", "Please attach a zip file to import a previously exported model into your collection.", "", "/models")
            + &popover("models/index", "overview"),
    }))
}

async fn index(w: Web, p: Params) -> R {
    let body = index_body(&w, p.query()).await?;
    Ok(index_response(w.0, &p, "/models", "Models", body))
}

async fn show_body(c: &Ctx, m: &Model) -> sqlx::Result<String> {
    let mut conn = c.state.db.acquire().await?;
    let palettes = m.palettes(&mut conn).await?;
    let default = m.default_palette(&mut conn).await?;
    let allowed = if palettes.is_empty() { "All".to_owned() } else { esc(&sentence(&palettes.iter().map(|p| p.label.clone()).collect::<Vec<_>>())) };
    let rows = dl_row("Name", Some("name"), &esc(&m.name))
        + &dl_row("Description", Some("description"), &esc(m.description.as_deref().unwrap_or_default()))
        + &dl_row("Kind", Some("kind"), &esc(&kind_label(&m.kind)))
        + &dl_row("MIME Type", Some("mime_type"), &esc(&m.mime_type))
        + &dl_row("Colors", Some("colors"), &m.colors.to_string())
        + &dl_row("Bit Depth", Some("bit_depth"), &m.bit_depth.to_string())
        + &dl_row("Rotation", Some("rotation"), &m.rotation.to_string())
        + &dl_row("X Offset", Some("offset_x"), &m.offset_x.to_string())
        + &dl_row("Y Offset", Some("offset_y"), &m.offset_y.to_string())
        + &dl_row("Scale Factor", Some("scale_factor"), &m.scale_factor.to_string())
        + &dl_row("Width", Some("width"), &m.width.to_string())
        + &dl_row("Height", Some("height"), &m.height.to_string())
        + &dl_row("Default Palette", Some("default_palette"), &esc(&default.map(|p| p.label).unwrap_or_else(|| "None".into())))
        + &dl_row("Allowed Palettes", Some("allowed_palettes"), &allowed)
        + &dl_row("CSS", Some("css"), &editor("css", "css", "json", &pretty_json(&m.css.0), true))
        + &dl_row("Created", None, &human_at(Some(m.created_at)))
        + &dl_row("Updated", None, &human_at(Some(m.updated_at)));
    let inner = format!(
        r#"<div class="bit-card model"><h2 class="label">{}</h2><div class="actions">{}</div>{}</div>{}"#,
        esc(&m.label),
        action_edit(&format!("/models/{}/edit", m.id)),
        dl(&rows),
        all_popovers("models")
    );
    Ok(body_page("page-models", &[("Models", Some("/models")), (&m.label, None)], &inner, &["Edit", "Info"]))
}

async fn show(w: Web, Path(id_s): Path<String>) -> R {
    let m = find(&w, &id_s).await?;
    let body = show_body(&w, &m).await?;
    Ok(w.0.page(&format!("{} Model", m.label), body))
}

fn defaults(m: Option<&Model>) -> Fields {
    let mut f = Fields::new();
    let set = |f: &mut Fields, k: &str, v: String| {
        f.insert(k.into(), v);
    };
    match m {
        Some(m) => {
            set(&mut f, "label", m.label.clone());
            set(&mut f, "name", m.name.clone());
            set(&mut f, "description", m.description.clone().unwrap_or_default());
            set(&mut f, "mime_type", m.mime_type.clone());
            set(&mut f, "colors", m.colors.to_string());
            set(&mut f, "bit_depth", m.bit_depth.to_string());
            set(&mut f, "rotation", m.rotation.to_string());
            set(&mut f, "offset_x", m.offset_x.to_string());
            set(&mut f, "offset_y", m.offset_y.to_string());
            set(&mut f, "scale_factor", m.scale_factor.to_string());
            set(&mut f, "width", m.width.to_string());
            set(&mut f, "height", m.height.to_string());
            set(&mut f, "default_palette_id", m.default_palette_id.map(|i| i.to_string()).unwrap_or_default());
            set(&mut f, "css", pretty_json(&m.css.0));
        }
        None => {
            for (k, v) in [
                ("mime_type", "image/png"),
                ("colors", "2"),
                ("bit_depth", "1"),
                ("rotation", "0"),
                ("offset_x", "0"),
                ("offset_y", "0"),
                ("scale_factor", "1"),
                ("width", "0"),
                ("height", "0"),
                ("css", ""),
            ] {
                set(&mut f, k, v.into());
            }
        }
    }
    f
}

#[derive(Clone, Copy)]
enum Mode {
    New,
    Edit(i64),
    Clone(i64),
}

#[allow(clippy::type_complexity)]
async fn form_body(c: &Ctx, mode: Mode, model: Option<&Model>, f: &Fields, errors: &Errors) -> sqlx::Result<String> {
    let mut conn = c.state.db.acquire().await?;
    let palettes = match model {
        Some(m) => {
            let own = m.palettes(&mut conn).await?;
            if own.is_empty() { Palette::all(&mut *conn).await? } else { own }
        }
        None => Palette::all(&mut *conn).await?,
    };
    let (title, action, method, save, crumbs): (&str, String, Option<&str>, String, Vec<(String, Option<String>)>) = match mode {
        Mode::New => ("New Model", "/models".into(), None, save_button("post", "/models"), vec![("Models".into(), Some("/models".into())), ("New".into(), None)]),
        Mode::Edit(i) => (
            "Edit Model",
            format!("/models/{i}"),
            Some("put"),
            save_button("put", &format!("/models/{i}")),
            vec![("Models".into(), Some("/models".into())), (model.map(|m| m.label.clone()).unwrap_or_default(), Some(format!("/models/{i}"))), ("Edit".into(), None)],
        ),
        Mode::Clone(i) => ("Clone Model", format!("/models/{i}/clone"), None, plain_save().to_owned(), vec![("Models".into(), Some("/models".into())), ("Clone".into(), None)]),
    };
    let cancel = match mode {
        Mode::Edit(i) => cancel_htmx(&format!("/models/{i}")),
        _ => cancel_link("/models"),
    };
    let s = |key, label, kind| input_row(errors, f, "model", key, label, kind, "", r#"autocomplete="off""#);
    let n = |key, label| input_row(errors, f, "model", key, label, "number", "", r#"step="any""#);
    let pal = field(
        errors,
        "default_palette_id",
        "model_default_palette_id",
        "Default Palette",
        Some("default_palette"),
        &id_select("model_default_palette_id", "model[default_palette_id]", palettes.iter().map(|p| (p.id, p.label.clone())).collect(), val(f, "default_palette_id", "")),
    );
    let css = field(errors, "css", "model_css", "CSS", Some("css"), &editor("model_css", "model[css]", "json", val(f, "css", ""), false));
    let fieldset = format!(
        r#"<fieldset class="column">{}{}{}{}{}{}{}{}{}{}{}{}{pal}{css}</fieldset>"#,
        s("label", "Label", "text"),
        s("name", "Name", "text"),
        s("description", "Description", "text"),
        s("mime_type", "MIME Type", "text"),
        n("colors", "Colors"),
        n("bit_depth", "Bit Depth"),
        n("rotation", "Rotation"),
        n("offset_x", "X Offset"),
        n("offset_y", "Y Offset"),
        n("scale_factor", "Scale Factor"),
        n("width", "Width"),
        n("height", "Height"),
    );
    let form = format!(
        r#"<div class="models"><form action="{action}" method="post" class="bit-card bit-form model"><h1 class="label">{title}</h1>{}{fieldset}<div class="form-actions">{save}{cancel}</div></form></div>{}"#,
        c.form_fields(method),
        all_popovers("models")
    );
    let refs: Vec<(&str, Option<&str>)> = crumbs.iter().map(|(a, b)| (a.as_str(), b.as_deref())).collect();
    Ok(body_page("page-models", &refs, &form, &["Info"]))
}

async fn new(w: Web) -> R {
    let body = form_body(&w, Mode::New, None, &defaults(None), &Errors::new()).await?;
    Ok(w.0.page("New Model", body))
}

async fn edit(w: Web, Path(id_s): Path<String>) -> R {
    let m = find(&w, &id_s).await?;
    let body = form_body(&w, Mode::Edit(m.id), Some(&m), &defaults(Some(&m)), &Errors::new()).await?;
    Ok(w.0.page(&format!("Edit {} Model", m.label), body))
}

async fn clone_form(w: Web, Path(id_s): Path<String>) -> R {
    let m = find(&w, &id_s).await?;
    let mut f = defaults(Some(&m));
    f.insert("label".into(), format!("{} Clone", m.label));
    f.insert("name".into(), format!("{}_clone", m.name));
    let body = form_body(&w, Mode::Clone(m.id), Some(&m), &f, &Errors::new()).await?;
    Ok(w.0.page("Clone Model", body))
}

/// Contract `model`: returns the writable attrs or the errors.
fn parse(f: &Fields) -> Result<Attrs, Errors> {
    let mut e = Errors::new();
    let mut a = Attrs::new();
    for k in ["name", "label"] {
        if let Some(v) = require(&mut e, f, k) {
            a.insert(k.into(), v.into());
        }
    }
    if let Some(d) = f.get("description") {
        a.insert("description".into(), if d.trim().is_empty() { Value::Null } else { d.trim().into() });
    }
    if let Some(m) = f.get("mime_type") {
        let m = m.trim();
        if m.is_empty() {
            add_error(&mut e, "mime_type", "must be filled");
        } else if !m.starts_with("image/") {
            add_error(&mut e, "mime_type", "must be an image");
        } else {
            a.insert("mime_type".into(), m.into());
        }
    }
    for k in INT_FIELDS {
        if let Some(v) = f.get(*k) {
            match v.trim().parse::<i64>() {
                Ok(i) => {
                    a.insert((*k).into(), i.into());
                }
                Err(_) if v.trim().is_empty() => add_error(&mut e, k, "must be filled"),
                Err(_) => add_error(&mut e, k, "must be an integer"),
            }
        }
    }
    if let Some(v) = f.get("scale_factor") {
        match v.trim().parse::<f64>() {
            Ok(x) => {
                a.insert("scale_factor".into(), json!(x));
            }
            Err(_) if v.trim().is_empty() => add_error(&mut e, "scale_factor", "must be filled"),
            Err(_) => add_error(&mut e, "scale_factor", "must be a float"),
        }
    }
    if let Some(v) = f.get("default_palette_id") {
        match v.trim() {
            "" => {
                a.insert("default_palette_id".into(), Value::Null);
            }
            t => match t.parse::<i64>() {
                Ok(i) => {
                    a.insert("default_palette_id".into(), i.into());
                }
                Err(_) => add_error(&mut e, "default_palette_id", "must be an integer"),
            },
        }
    }
    if let Some(v) = f.get("css") {
        match json_object(v) {
            Ok(j) => {
                a.insert("css".into(), j);
            }
            Err(m) => add_error(&mut e, "css", m),
        }
    }
    if e.is_empty() { Ok(a) } else { Err(e) }
}

async fn create(w: Web, p: Params) -> R {
    let mut c = w.0;
    let f = fields_of(&p, "model");
    match parse(&f) {
        Err(errors) => {
            let body = form_body(&c, Mode::New, None, &f, &errors).await?;
            Ok(c.page("New Model", body))
        }
        Ok(mut a) => {
            a.entry("kind").or_insert("terminus".into());
            match Model::create(&c.state.db, &a).await {
                Ok(_) => {
                    let body = index_body(&c, "").await?;
                    Ok(c.push_url("/models").page("Models", body))
                }
                Err(e) => match db_flash(&e, &p) {
                    Some(msg) => {
                        c.flash_now_alert(msg);
                        let body = form_body(&c, Mode::New, None, &f, &Errors::new()).await?;
                        Ok(c.page("New Model", body))
                    }
                    None => Err(e.into()),
                },
            }
        }
    }
}

async fn update(w: Web, Path(id_s): Path<String>, p: Params) -> R {
    let mut c = w.0;
    let m = find(&c, &id_s).await?;
    let f = fields_of(&p, "model");
    let result = match parse(&f) {
        Err(errors) => Err(Some(errors)),
        Ok(a) => Model::update(&c.state.db, m.id, &a).await.map_err(|e| {
            db_flash(&e, &p).map(|msg| {
                c.flash_now_alert(msg);
                Errors::new()
            })
        }),
    };
    match result {
        Ok(_) => {
            let m = find(&c, &id_s).await?;
            let body = show_body(&c, &m).await?;
            Ok(c.page(&format!("{} Model", m.label), body))
        }
        Err(Some(errors)) => {
            let body = form_body(&c, Mode::Edit(m.id), Some(&m), &f, &errors).await?;
            Ok(c.page(&format!("Edit {} Model", m.label), body))
        }
        Err(None) => Err(WebErr::unprocessable()),
    }
}

async fn delete(w: Web, Path(id_s): Path<String>) -> R {
    let i = id(&id_s)?;
    match Model::delete(&w.state.db, i).await {
        Ok(_) => Ok(w.0.empty()),
        Err(_) => Ok(w.0.respond((StatusCode::CONFLICT, "Model is in use."))),
    }
}

async fn clone(w: Web, Path(id_s): Path<String>, p: Params) -> R {
    let mut c = w.0;
    let orig = find(&c, &id_s).await?;
    let f = fields_of(&p, "model");
    let o = &orig;
    let rendered = |c: Ctx, f: Fields, errors: Errors| async move {
        let body = form_body(&c, Mode::Clone(o.id), Some(o), &f, &errors).await?;
        Ok::<_, WebErr>(c.page("Clone Model", body))
    };
    let a = match parse(&f) {
        Ok(a) => a,
        Err(errors) => return rendered(c, f, errors).await,
    };
    let mut copy = attrs(json!({
        "name": orig.name, "label": orig.label, "description": orig.description, "width": orig.width, "height": orig.height,
        "mime_type": orig.mime_type, "colors": orig.colors, "bit_depth": orig.bit_depth, "rotation": orig.rotation,
        "offset_x": orig.offset_x, "offset_y": orig.offset_y, "scale_factor": orig.scale_factor, "css": orig.css.0,
        "default_palette_id": orig.default_palette_id,
    }));
    copy.extend(a);
    copy.insert("kind".into(), "terminus".into());
    match Model::create(&c.state.db, &copy).await {
        Ok(m) => {
            let mut conn = c.state.db.acquire().await?;
            let ids: Vec<i64> = orig.palettes(&mut conn).await?.iter().map(|p| p.id).collect();
            drop(conn);
            let mut tx = c.state.db.begin_with("BEGIN IMMEDIATE").await?;
            ModelPalette::create_all(&mut tx, m.id, &ids).await?;
            tx.commit().await?;
            Ok(c.redirect("/models"))
        }
        Err(e) => match unique_errors(&e) {
            Some(errors) => rendered(c, f, errors).await,
            None => {
                if let Some(msg) = db_flash(&e, &p) {
                    c.flash_now_alert(msg);
                    return rendered(c, f, Errors::new()).await;
                }
                Err(e.into())
            }
        },
    }
}

fn export_yaml(version: &str, m: &Model, default_palette: Option<String>) -> serde_yaml::Result<String> {
    use serde_yaml::{Mapping, Value as Y, to_value};
    let mut map = Mapping::new();
    map.insert("version".into(), version.into());
    for (k, v) in [
        ("label", to_value(&m.label)?),
        ("name", to_value(&m.name)?),
        ("description", to_value(&m.description)?),
        ("kind", to_value(&m.kind)?),
        ("mime_type", to_value(&m.mime_type)?),
        ("colors", to_value(m.colors)?),
        ("bit_depth", to_value(m.bit_depth)?),
        ("rotation", to_value(m.rotation)?),
        ("offset_x", to_value(m.offset_x)?),
        ("offset_y", to_value(m.offset_y)?),
        ("scale_factor", to_value(m.scale_factor)?),
        ("width", to_value(m.width)?),
        ("height", to_value(m.height)?),
        ("css", to_value(&m.css.0)?),
        ("default_palette_name", to_value(default_palette)?),
    ] {
        map.insert(k.into(), v);
    }
    serde_yaml::to_string(&Y::Mapping(map))
}

async fn export(w: Web, Path(id_s): Path<String>) -> R {
    let m = find(&w, &id_s).await?;
    let mut conn = w.state.db.acquire().await?;
    let dp = m.default_palette(&mut conn).await?.map(|p| p.name);
    drop(conn);
    let yaml = export_yaml(&archive::version(&w.state.config), &m, dp).map_err(anyhow::Error::from)?;
    let zip = archive::zip_files(&[("configuration.yml", yaml.as_bytes())])?;
    Ok(w.0.respond(([(header::CONTENT_TYPE, "application/zip".to_owned()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"model-{}.zip\"", m.name))], zip).into_response()))
}

async fn import_model(c: &Ctx, p: &Params) -> Result<(), String> {
    let up = p.file("model[attachment]").ok_or("Import attachment must be filled.")?;
    if up.data.len() > archive::MAX_IMPORT {
        return Err("Import attachment must be less than 500.0 KB.".into());
    }
    let files = archive::unzip(&up.data).map_err(|e| format!("Import {e}."))?;
    let (_, yml) = files.iter().find(|(n, _)| n == "configuration.yml").ok_or("Import configuration.yml is missing.")?;
    let y: serde_yaml::Value = serde_yaml::from_slice(yml).map_err(|e| format!("Import {e}."))?;
    let j: Value = serde_json::to_value(&y).map_err(|e| format!("Import {e}."))?;
    let mut errors = Errors::new();
    match j.get("version").and_then(Value::as_str) {
        Some(v) if regex::Regex::new(r"^\d+\.\d+\.\d+$").unwrap().is_match(v) => {}
        Some(_) => add_error(&mut errors, "version", "is in invalid format"),
        None => add_error(&mut errors, "version", "is missing"),
    }
    for k in ["label", "name"] {
        if j.get(k).and_then(Value::as_str).is_none_or(str::is_empty) {
            add_error(&mut errors, k, "is missing");
        }
    }
    if !errors.is_empty() {
        return Err(detail("Import ", &errors));
    }
    let mut a = Attrs::new();
    for k in ["label", "name", "description", "kind", "mime_type", "colors", "bit_depth", "rotation", "offset_x", "offset_y", "scale_factor", "width", "height", "css"] {
        if let Some(v) = j.get(k).filter(|v| !v.is_null()) {
            a.insert(k.into(), v.clone());
        }
    }
    if let Some(name) = j.get("default_palette_name").and_then(Value::as_str) {
        let pid: Option<i64> = sqlx::query_scalar("SELECT id FROM palette WHERE name = ?").bind(name).fetch_optional(&c.state.db).await.map_err(|e| e.to_string())?;
        if let Some(pid) = pid {
            a.insert("default_palette_id".into(), pid.into());
        }
    }
    Model::create(&c.state.db, &a).await.map(|_| ()).map_err(|e| db_flash(&e, p).unwrap_or_else(|| format!("Import {e}.")))
}

async fn import(w: Web, p: Params) -> R {
    let c = w.0;
    match import_model(&c, &p).await {
        Ok(()) => Ok(c.redirect_notice("/models", "Model imported!")),
        Err(msg) => Ok(c.redirect_alert("/models", msg)),
    }
}
