//! Extensions admin (docs/spec/web.md §14): CRUD, clone, export/import, build, preview, sources/sensors.
//! Exchanges and the gallery live in `extensions/`.

use std::collections::BTreeMap;

use axum::{
    Router,
    extract::{Path, Query},
    http::{HeaderValue, StatusCode, header},
    response::{Html, IntoResponse},
    routing::{get, post},
};
use chrono::{NaiveDate, NaiveDateTime};
use serde_json::{Value, json};

use super::{
    archive,
    ctx::{Ctx, Params, R, Web, WebErr, db_flash, id},
    html::*,
    page::*,
};
use crate::{
    extensions::{exchange, generate, recipes},
    jobs::{kind, scheduler},
    models::{Attrs, attrs, device::Device, extension::Extension, extension_device::ExtensionDevice, extension_exchange::ExtensionExchange, extension_model::ExtensionModel, model::Model},
    state::AppState,
};

mod catalog;
mod exchanges;
mod gallery;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/extensions", get(index).post(create))
        .route("/extensions/new", get(new))
        .route("/extensions/import", post(import))
        .route("/extensions/recipes", post(install_recipes))
        .route("/extensions/gallery", get(gallery::index).post(gallery::import))
        .route("/extensions/gallery/{id}", get(gallery::show))
        .route("/extensions/catalog", get(catalog::index).post(catalog::install))
        .route("/extensions/{id}/catalog_update", post(catalog::update))
        .route("/extensions/{id}/edit", get(edit))
        .route("/extensions/{id}", axum::routing::put(update).delete(delete))
        .route("/extensions/{id}/build", post(build))
        .route("/extensions/{id}/clone/new", get(clone_form))
        .route("/extensions/{id}/clone", post(clone))
        .route("/extensions/{id}/export", get(export))
        .route("/extensions/{id}/preview", get(preview))
        .route("/extensions/{eid}/sources", get(sources))
        .route("/extensions/{eid}/sensors", get(sensors))
        .route("/extensions/{eid}/exchanges", get(exchanges::index).post(exchanges::create))
        .route("/extensions/{eid}/exchanges/new", get(exchanges::new))
        .route("/extensions/{eid}/exchanges/{id}/edit", get(exchanges::edit))
        .route("/extensions/{eid}/exchanges/{id}", axum::routing::put(exchanges::update).delete(exchanges::delete))
}

const TIPS: &[&str] = &["Info", "New", "Import", "Search", "Clear", "Edit", "Clone", "Download", "Delete"];
/// Per-size mashup templates (blank = fall back to `template`; `template_shared` is prepended to every size).
const MASHUP_TEMPLATES: [(&str, &str); 4] = [
    ("template_shared", "Shared (mashup)"),
    ("template_half_horizontal", "Half horizontal (mashup)"),
    ("template_half_vertical", "Half vertical (mashup)"),
    ("template_quadrant", "Quadrant (mashup)"),
];

const DEFAULT_TEMPLATE: &str = "<div class=\"{{ extension.css_classes }}\">\n  <div class=\"view view--full\">\n    <div class=\"layout layout--col\">\n    </div>\n  </div>\n</div>\n";
const DAYS: [(&str, &str); 7] = [("M", "monday"), ("T", "tuesday"), ("W", "wednesday"), ("T", "thursday"), ("F", "friday"), ("S", "saturday"), ("S", "sunday")];

pub(super) async fn find(c: &Ctx, id_s: &str) -> Result<Extension, WebErr> {
    Extension::find(&c.state.db, id(id_s)?).await?.ok_or_else(WebErr::not_found)
}

async fn index_body(c: &Ctx, query: &str) -> sqlx::Result<String> {
    let list = if query.is_empty() { Extension::all(&c.state.db).await? } else { Extension::search(&c.state.db, "label", query).await? };
    let cards = list
        .iter()
        .map(|e| {
            let inner = format!(
                r#"<h2 class="label">{}</h2><span>{}</span><div class="actions">{}{}{}{}</div>"#,
                esc(&e.label),
                esc(&e.kind),
                action_plain(&format!("/extensions/{}/edit", e.id), "edit", "edit", "Edit"),
                action_clone(&format!("/extensions/{}/clone/new", e.id)),
                action_download(&format!("/extensions/{}/export", e.id), &format!("extension-{}.zip", e.name)),
                action_delete(c.csrf(), &format!("/extensions/{}", e.id), "extension"),
            );
            card(e.id, "extension", &inner)
        })
        .collect();
    let gallery = format!(
        r#"<a class="bit-button-accept" href="/extensions/catalog">Catalog</a><a class="bit-button-accept" href="/extensions/gallery">Gallery</a><form action="/extensions/recipes" method="post" class="bit-form">{}<button type="submit" class="bit-button-accept">Built-in recipes</button></form>"#,
        c.csrf_field()
    );
    let import = popover_trigger(Some("import"), "import", "upload", 25, 25);
    let form = format!(
        r#"<form action="/extensions/import" method="post" enctype="multipart/form-data" class="bit-form" hx-post="/extensions/import" hx-encoding="multipart/form-data" hx-trigger="change" hx-target=".site-body" hx-select=".site-body">{}<p>Please attach a zip file to import a previously exported extension into your collection.</p><input type="file" id="extension_attachment" name="extension[attachment]" class="value" accept="application/zip"></form>"#,
        c.csrf_field()
    );
    Ok(index_page(Index {
        class: "page-extensions",
        title: "Extensions",
        actions: search_gallery("/extensions", query) + &gallery + &import + &action_new("/extensions/new"),
        cards,
        empty: "No extensions found.",
        tips: TIPS,
        popovers: popover_content("import", "Import", &form) + &popover("extensions/index", "overview"),
    }))
}

async fn index(w: Web, p: Params) -> R {
    let body = index_body(&w, p.query()).await?;
    Ok(index_response(w.0, &p, "/extensions", "Extensions", body))
}

// ---- form ----

fn record_fields(e: &Extension) -> Fields {
    let mut f = Fields::new();
    for (k, v) in [
        ("label", e.label.clone()),
        ("name", e.name.clone()),
        ("description", e.description.clone().unwrap_or_default()),
        ("mode", e.mode.clone()),
        ("kind", e.kind.clone()),
        ("tags", e.tags.0.join(" ")),
        ("static_body", pretty_json(&e.static_body.0)),
        ("fields", pretty_json(&e.fields.0)),
        ("data", pretty_json(&e.data.0)),
        ("template", e.template.clone().unwrap_or_default()),
        ("template_half_horizontal", e.template_half_horizontal.clone().unwrap_or_default()),
        ("template_half_vertical", e.template_half_vertical.clone().unwrap_or_default()),
        ("template_quadrant", e.template_quadrant.clone().unwrap_or_default()),
        ("template_shared", e.template_shared.clone().unwrap_or_default()),
        ("interval", e.interval.to_string()),
        ("unit", e.unit.clone()),
        ("last_day_of_month", if e.last_day_of_month { "1" } else { "0" }.into()),
        ("honor_cache_headers", if e.honor_cache_headers { "1" } else { "0" }.into()),
        ("start_at", e.start_at.format("%Y-%m-%dT%H:%M:%S").to_string()),
        ("days", e.days.0.join(",")),
        ("url", e.data.get("url").and_then(Value::as_str).unwrap_or_default().to_owned()),
        ("alias", if e.data.get("alias").and_then(Value::as_bool) == Some(true) { "1" } else { "0" }.into()),
    ] {
        f.insert(k.into(), v);
    }
    f
}

fn default_fields() -> Fields {
    let today = chrono::Utc::now().date_naive().and_hms_opt(0, 0, 0).unwrap_or_default();
    let mut f = Fields::new();
    for (k, v) in [
        ("mode", "text".to_owned()),
        ("kind", "poll".into()),
        ("interval", "1".into()),
        ("unit", "none".into()),
        ("start_at", today.format("%Y-%m-%dT%H:%M:%S").to_string()),
        ("template", DEFAULT_TEMPLATE.into()),
        ("tags", String::new()),
        ("days", String::new()),
    ] {
        f.insert(k.into(), v);
    }
    f
}

/// Submitted `extension[...]` fields plus the `days[]` checkboxes (comma joined).
fn submitted(p: &Params) -> Fields {
    let mut f = fields_of(p, "extension");
    f.insert("days".into(), p.list("extension", "days").join(","));
    f
}

fn js_array(items: &[String]) -> String {
    format!("[{}]", items.iter().map(|t| format!("'{}'", t.replace('\\', "\\\\").replace('\'', "\\'"))).collect::<Vec<_>>().join(", "))
}

struct FormCtx<'a> {
    errors: &'a Errors,
    f: &'a Fields,
    ext: Option<&'a Extension>,
    models: &'a [Model],
    devices: &'a [Device],
    model_ids: &'a [i64],
    device_ids: &'a [i64],
    requests: &'a [(i64, Vec<String>)],
    api_uri: &'a str,
}

fn fields_html(c: &FormCtx) -> String {
    let (e, f) = (c.errors, c.f);
    let v = |k: &str| val(f, k, "").to_owned();
    let input = |key: &str, label: &str| {
        let id = format!("extension_{key}");
        field(e, key, &id, label, Some(key), &text_input(&id, &format!("extension[{key}]"), &v(key), r#"autocomplete="off""#))
    };
    let kind = v("kind");
    let tags: Vec<String> = v("tags").split_whitespace().map(str::to_owned).collect();
    let tags_field = form_field_attrs(
        "tags",
        e,
        &format!(r#" x-data="{{tags: {}, nascence: '', index: 0}}""#, esc(&js_array(&tags))),
        &format!(
            r#"<input type="hidden" name="extension[tags]" id="extension_tags" x-bind:value="tags.join(' ')">{}<input id="tag" name="tag" class="value" placeholder="Type your tag and hit enter to create." x-model="nascence" x-on:keydown.enter.prevent="if (nascence.trim() !== '') {{ tags.push(nascence.trim()); nascence = '';}}"><div class="bit-pills"><template x-for="(tag, index) in tags" x-bind="index"><button type="button" class="bit-pill bit-pill-active" x-text="tag" x-on:click="tags.splice(index, 1)"></button></template></div>"#,
            label_for("tag", "Tags", Some("tags"))
        ),
    );
    let mode_opts = [("Text".to_owned(), "text".to_owned()), ("Art".to_owned(), "dither".to_owned())];
    let webhook_extra = match c.ext {
        Some(x) => format!(
            r#" Use <code>{}/api/extensions/{}</code> to make API PATCH requests. See the <a href="https://github.com/usetrmnl/terminus/blob/main/doc/api.adoc#extensions">Extensions API</a> for details."#,
            esc(c.api_uri),
            x.id
        ),
        None => String::new(),
    };
    let exchanges_block = match c.ext {
        None => "<p>💡 You'll be able to manage exchanges after this extension is created.</p>".to_owned(),
        Some(x) => {
            let items: String = c.requests.iter().flat_map(|(eid, reqs)| reqs.iter().map(move |r| format!(r#"<li><a href="/extensions/{}/exchanges/{eid}/edit">{}</a></li>"#, x.id, esc(r)))).collect();
            format!(r#"<a href="/extensions/{}/exchanges" x-show="kind === 'image' || kind === 'poll'">Exchanges</a><ul>{items}</ul>"#, x.id)
        }
    };
    let settings = format!(
        r#"<fieldset class="column" x-data="{{kind: '{kind}'}}"><legend class="legend">Settings</legend>{}{}{}{tags_field}{}<div class="bit-toggle-field"><h2 class="bit-toggle-label">Kind</h2>{}<p class="help" x-show="kind === 'image'">Render remote images.</p><p class="help" x-show="kind === 'poll'">Render remote data.</p><p class="help" x-show="kind === 'screenshot'">Render a web page. Set the URL below; optionally publish it at <code>/api/display/&lt;webhook token&gt;/alias</code>.</p><p class="help" x-show="kind === 'static'">Render local data. Use the static body field, below, to supply JSON data.</p><p class="help" x-show="kind === 'webhook'">Render <a href="https://docs.trmnl.com/go/private-plugins/webhooks">TRMNL Webhooks</a> -- which are only API requests -- so you can dynamically update your extension.{webhook_extra}</p></div><div x-show="kind === 'image' || kind === 'poll'">{exchanges_block}</div>{}</fieldset>"#,
        input("label", "Label"),
        input("name", "Name"),
        input("description", "Description"),
        field(e, "mode", "extension_mode", "Mode", Some("mode"), &select("extension_mode", "extension[mode]", &mode_opts, &v("mode"), "")),
        toggle_radios("extension[kind]", "kind", &[("Image", "image"), ("Poll", "poll"), ("Screenshot", "screenshot"), ("Static", "static"), ("Webhook", "webhook")]),
        form_field_attrs(
            "static_body",
            e,
            r#" x-show="kind === 'static'""#,
            &(label_for("extension_static_body", "Static Body", Some("static_body")) + &editor("extension_static_body", "extension[static_body]", "json", &v("static_body"), false))
        ) + &native_fields(e, &v("url"), v("alias") == "1"),
    );
    let units: Vec<(String, String)> = ["none", "minute", "hour", "day", "week", "month"].iter().map(|u| (capitalize(u), (*u).to_owned())).collect();
    let days: Vec<String> = v("days").split(',').filter(|d| !d.is_empty()).map(str::to_owned).collect();
    let schedule = format!(
        r#"<fieldset class="column" x-data="{{unit: '{}'}}"><legend class="legend">Schedule</legend>{}{}{}<div class="bit-toggle-field" x-show="unit === 'week'"><h2 class="bit-toggle-label">Days{}</h2>{}</div>{}{}</fieldset>"#,
        esc(&v("unit")),
        field(
            e,
            "start_at",
            "extension_start_at",
            "Start",
            Some("schedule_start"),
            &format!(r#"<input type="datetime-local" id="extension_start_at" name="extension[start_at]" value="{}" class="value">"#, esc(&v("start_at")))
        ),
        field(
            e,
            "interval",
            "extension_interval",
            "Interval",
            Some("schedule_interval"),
            &format!(r#"<input type="number" id="extension_interval" name="extension[interval]" value="{}" min="1" class="value">"#, esc(&v("interval")))
        ),
        field(e, "unit", "extension_unit", "Unit", Some("schedule_unit"), &select("extension_unit", "extension[unit]", &units, &v("unit"), r#"x-model="unit""#)),
        info_trigger("schedule_days", 15),
        toggle_checks("extension[days]", &DAYS, &days),
        form_field_attrs(
            "last_day_of_month",
            e,
            r#" x-show="unit === 'month'""#,
            &format!(
                "{}{}",
                checkbox_switch("extension_last_day_of_month", "extension[last_day_of_month]", bool_param(f, "last_day_of_month")),
                label_for("extension_last_day_of_month", "Last Day Of Month", Some("last_day_of_month"))
            )
        ),
        form_field_attrs(
            "honor_cache_headers",
            e,
            "",
            &format!(
                "{}{}",
                checkbox_switch("extension_honor_cache_headers", "extension[honor_cache_headers]", bool_param(f, "honor_cache_headers")),
                label_for("extension_honor_cache_headers", "Honor Cache Headers", None)
            )
        ),
    );
    let opts = |items: Vec<(i64, String)>, selected: &[i64]| -> String {
        items.into_iter().map(|(i, l)| format!(r#"<option value="{i}"{}>{}</option>"#, if selected.contains(&i) { " selected" } else { "" }, esc(&l))).collect()
    };
    let matrix = format!(
        r#"<fieldset class="column" x-data="{{matrix: 'models'}}"><legend class="legend">Build Matrix</legend><div class="bit-toggle-field">{}<p class="help" x-show="matrix === 'models'">Select the model(s) to render to.</p><p class="help" x-show="matrix === 'devices'">Select the device(s) to render to. Use when needing device specific information for your Liquid template such as battery, WiFi, connected sensors, and so forth. <em>Takes precedence over models.</em></p></div>{}{}</fieldset>"#,
        toggle_radios("matrix", "matrix", &[("Models", "models"), ("Devices", "devices")]),
        form_field_attrs(
            "models",
            e,
            r#" x-show="matrix === 'models'""#,
            &format!(
                r#"{}<select name="model_ids[]" id="extension_models" multiple="multiple" class="value">{}</select>"#,
                label_for("extension_models", "Models", Some("models")),
                opts(c.models.iter().map(|m| (m.id, m.label.clone())).collect(), c.model_ids)
            )
        ),
        form_field_attrs(
            "devices",
            e,
            r#" x-show="matrix === 'devices'""#,
            &format!(
                r#"{}<select name="device_ids[]" id="extension_devices" multiple="multiple" class="value">{}</select>"#,
                label_for("extension_devices", "Devices", Some("devices")),
                opts(c.devices.iter().map(|d| (d.id, d.label.clone().unwrap_or_default())).collect(), c.device_ids)
            )
        ),
    );
    let usage = include_str!("../../templates/extension_usage.html");
    let lazy = |name: &str, show: &str, path: &str, key: &str| match c.ext {
        Some(x) => {
            form_field_attrs(key, e, &format!(r#" x-show="input === '{show}'""#), &format!(r#"<pre hx-get="/extensions/{}/{path}" hx-trigger="load" hx-swap="outerHTML">Loading...</pre>"#, x.id))
                .replace("{name}", name)
        }
        None => String::new(),
    };
    let sized: String =
        MASHUP_TEMPLATES.iter().map(|(k, label)| field(e, k, &format!("extension_{k}"), label, None, &editor(&format!("extension_{k}"), &format!("extension[{k}]"), "liquid", &v(k), false))).collect();
    let input_col = format!(
        r#"<fieldset class="column" x-data="{{input: 'source'}}">{}<details class="mashup-templates"><summary>Mashup templates (sizes)</summary>{sized}</details><div class="bit-toggle-field">{}{usage}</div>{}{}{}{}</fieldset>"#,
        field(e, "template", "extension_template", "Template and Input", Some("template_and_input"), &editor("extension_template", "extension[template]", "liquid", &v("template"), false)),
        toggle_radios("input", "input", &[("Source", "source"), ("Sensors", "sensors"), ("Fields", "fields"), ("Data", "data")]),
        lazy("source", "source", "sources", "response"),
        lazy("sensors", "sensors", "sensors", "sensors"),
        form_field_attrs("fields", e, r#" x-show="input === 'fields'""#, &editor("extension_fields", "extension[fields]", "json", &v("fields"), false)),
        form_field_attrs("data", e, r#" x-show="input === 'data'""#, &editor("extension_data", "extension[data]", "json", &v("data"), false)),
    );
    format!(r#"<fieldset class="row"><fieldset class="column">{settings}{schedule}</fieldset>{matrix}</fieldset>{input_col}{}"#, all_popovers("extensions"))
}

async fn load_form_data(c: &Ctx, ext: Option<&Extension>) -> anyhow::Result<(Vec<Model>, Vec<Device>, Vec<i64>, Vec<i64>, Vec<(i64, Vec<String>)>)> {
    let models = Model::all(&c.state.db).await?;
    let devices = Device::all(&c.state.db).await?;
    let (mut mids, mut dids, mut requests) = (vec![], vec![], vec![]);
    if let Some(x) = ext {
        let mut conn = c.state.db.acquire().await?;
        mids = x.model_ids(&mut conn).await?;
        dids = x.device_ids(&mut conn).await?;
        drop(conn);
        requests = request_lists(c, x).await.unwrap_or_default();
    }
    Ok((models, devices, mids, dids, requests))
}

/// Rendered request URIs per exchange (empty when Liquid rendering fails).
async fn request_lists(c: &Ctx, x: &Extension) -> anyhow::Result<Vec<(i64, Vec<String>)>> {
    let ctx = generate::context(&c.state, x, None, None).await?;
    let list = exchange::for_extension(&c.state, x.id).await?;
    Ok(list.iter().map(|e| (e.id, exchange::build_requests(e, &ctx).map(|r| r.into_iter().map(|q| q.uri).collect()).unwrap_or_default())).collect())
}

#[derive(Clone, Copy)]
enum Mode {
    New,
    Edit,
    Clone(i64),
}

async fn form_page(c: &Ctx, mode: Mode, ext: Option<&Extension>, f: &Fields, ids: Option<(Vec<i64>, Vec<i64>)>, errors: &Errors) -> anyhow::Result<String> {
    let (models, devices, mut mids, mut dids, requests) = load_form_data(c, ext).await?;
    if let Some((m, d)) = ids {
        (mids, dids) = (m, d);
    }
    let fc = FormCtx {
        errors,
        f,
        ext: if matches!(mode, Mode::Edit) { ext } else { None },
        models: &models,
        devices: &devices,
        model_ids: &mids,
        device_ids: &dids,
        requests: &requests,
        api_uri: c.state.config.api_uri.as_deref().unwrap_or_default(),
    };
    let fields = fields_html(&fc);
    let inner = match mode {
        Mode::Edit => {
            let x = ext.ok_or_else(|| anyhow::anyhow!("extension required"))?;
            let model = models.iter().find(|m| mids.contains(&m.id)).or_else(|| models.iter().find(|m| m.name == "og_plus")).or(models.first());
            let dev = dids.first().map(|d| d.to_string()).unwrap_or_default();
            let (mid, w, h) = model
                .map(|m| {
                    let (vw, vh) = crate::render::mold::viewport(m.width, m.height, m.rotation);
                    (m.id, vw, vh)
                })
                .unwrap_or((0, 800, 480));
            let dims = |d: &Device| models.iter().find(|m| m.id == d.model_id).map_or((w, h), |m| crate::render::mold::viewport(m.width, m.height, m.rotation));
            let options: String = devices
                .iter()
                .map(|d| {
                    let (dw, dh) = dims(d);
                    let sel = if dev == d.id.to_string() { " selected" } else { "" };
                    format!(r#"<option value="{}" data-w="{dw}" data-h="{dh}"{sel}>{}</option>"#, d.id, esc(&d.label.clone().unwrap_or_else(|| format!("Device {}", d.id))))
                })
                .collect();
            let (iw, ih) = devices.iter().find(|d| dev == d.id.to_string()).map_or((w, h), dims);
            let src = if dev.is_empty() { format!("/extensions/{}/preview?model_id={mid}", x.id) } else { format!("/extensions/{}/preview?device_id={dev}", x.id) };
            let iframe = format!(
                r#"<div x-data="{{dev: '{dev}', w: {iw}, h: {ih}}}"><label for="preview_device">Preview device</label><select id="preview_device" x-model="dev" @change="w = $event.target.selectedOptions[0].dataset.w; h = $event.target.selectedOptions[0].dataset.h"><option value="" data-w="{w}" data-h="{h}">Model default</option>{options}</select><div class="bit-frame"><iframe title="Preview" :src="dev ? '/extensions/{eid}/preview?device_id=' + dev : '/extensions/{eid}/preview?model_id={mid}'" :width="w" :height="h" src="{src}" sandbox="allow-scripts" allow="{ALLOW}" referrerpolicy="no-referrer" loading="lazy" width="{iw}" height="{ih}"></iframe></div></div>"#,
                eid = x.id
            );
            let preview_pop = format!(
                r#"<dialog id="popover-preview" class="bit-popover-content" popover="auto"><button type="button" class="close" popovertarget="popover-preview" popovertargetaction="hide" aria-label="Close dialog"><span aria-hidden="true">&times;</span><span class="screen_reader">Close</span></button>{iframe}</dialog>"#
            );
            let build = build_button(c, x.id);
            format!(
                r#"<div class="extensions bit-card"><h1 class="label">Edit Extension</h1><div class="bit-actions">{trigger}{build}</div>{preview_pop}<form action="/extensions/{eid}" method="post" class="bit-form extension">{hidden}{fields}<div class="form-actions">{save}{cancel}</div></form></div>"#,
                trigger = popover_trigger_with("bit-button-accept", None, "preview", &format!("{}Preview", icon("eye", "Preview", 25, 25))),
                eid = x.id,
                hidden = c.form_fields(Some("put")),
                save = plain_save(),
                cancel = cancel_link("/extensions"),
            )
        }
        Mode::New => format!(
            r#"<div class="extensions"><form action="/extensions" method="post" class="bit-card bit-form extension"><h1 class="label">New Extension</h1>{}{fields}<div class="form-actions">{}{}</div></form></div>"#,
            c.csrf_field(),
            save_button("post", "/extensions"),
            cancel_link("/extensions")
        ),
        Mode::Clone(i) => format!(
            r#"<div class="extensions"><form action="/extensions/{i}/clone" method="post" class="bit-card bit-form extension"><h1 class="label">Clone Extension</h1>{}{fields}<div class="form-actions">{}{}</div></form></div>"#,
            c.csrf_field(),
            plain_save(),
            cancel_link("/extensions")
        ),
    };
    let crumbs: Vec<(String, Option<String>)> = match (mode, ext) {
        (Mode::Edit, Some(x)) => vec![("Extensions".into(), Some("/extensions".into())), (x.label.clone(), None), ("Edit".into(), None)],
        (Mode::Clone(_), _) => vec![("Extensions".into(), Some("/extensions".into())), ("Clone".into(), None)],
        _ => vec![("Extensions".into(), Some("/extensions".into())), ("New".into(), None)],
    };
    let refs: Vec<(&str, Option<&str>)> = crumbs.iter().map(|(a, b)| (a.as_str(), b.as_deref())).collect();
    Ok(body_page("page-extensions", &refs, &inner, &["Info"]))
}

const ALLOW: &str = "autoplay 'none'; bluetooth 'none'; camera 'none'; clipboard-read 'none'; clipboard-write 'none'; compute-pressure 'none'; cross-origin-isolated 'none'; display-capture 'none'; encrypted-media 'none'; fullscreen 'none'; gamepad 'none'; geolocation 'none'; hid 'none'; identity-credentials-get 'none'; idle-detection 'none'; local-fonts 'none'; local-network 'none'; loopback-network 'none'; microphone 'none'; midi 'none'; otp-credentials 'none'; payment 'none'; picture-in-picture 'none'; publickey-credentials-create 'none'; publickey-credentials-get 'none'; screen-wake-lock 'none'; serial 'none'; storage-access 'none'; summarizer 'none'; unload 'none'; translator 'none'; usb 'none'; web-share 'none'; window-management 'none'; xr-spatial-tracking 'none'; ";

fn build_button(c: &Ctx, id: i64) -> String {
    format!(
        r#"<form action="/extensions/{id}/build" method="post" hx-post="/extensions/{id}/build" hx-target="this" hx-swap="swap:1s" hx-on::before:request="this.innerHTML = &quot;&lt;button class='bit-button-accept' disabled&gt;Enqueuing...&lt;/button&gt;&quot;">{}<button type="submit" class="bit-button-accept">{} Build</button></form>"#,
        c.csrf_field(),
        icon("gear_and_hammer", "Build", 25, 25)
    )
}

async fn render_form(c: Ctx, mode: Mode, ext: Option<&Extension>, f: &Fields, ids: Option<(Vec<i64>, Vec<i64>)>, errors: &Errors, title: &str) -> R {
    let body = form_page(&c, mode, ext, f, ids, errors).await?;
    Ok(c.page(title, body))
}

async fn new(w: Web) -> R {
    render_form(w.0, Mode::New, None, &default_fields(), None, &Errors::new(), "New Extension").await
}

async fn edit(w: Web, Path(id_s): Path<String>) -> R {
    let x = find(&w, &id_s).await?;
    let title = format!("Edit {} Extension", x.label);
    render_form(w.0, Mode::Edit, Some(&x), &record_fields(&x), None, &Errors::new(), &title).await
}

async fn clone_form(w: Web, Path(id_s): Path<String>) -> R {
    let x = find(&w, &id_s).await?;
    let mut f = record_fields(&x);
    f.insert("label".into(), format!("{} Clone", x.label));
    f.insert("name".into(), format!("{}_clone", x.name));
    let ids = {
        let mut conn = w.state.db.acquire().await?;
        (x.model_ids(&mut conn).await?, x.device_ids(&mut conn).await?)
    };
    render_form(w.0, Mode::Clone(x.id), Some(&x), &f, Some(ids), &Errors::new(), "Clone Extension").await
}

// ---- parse / validate ----

fn valid_schedule(unit: &str, interval: i64) -> bool {
    match unit {
        "none" => true,
        "minute" => (0..=59).contains(&interval),
        "hour" => (0..=23).contains(&interval),
        "day" => (1..=31).contains(&interval),
        "week" => (0..=6).contains(&interval),
        "month" => (1..=12).contains(&interval),
        _ => false,
    }
}

fn parse_start(v: &str) -> Option<NaiveDateTime> {
    ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M:%S"].iter().find_map(|f| NaiveDateTime::parse_from_str(v.trim(), f).ok())
}

fn json_field(errors: &mut Errors, f: &Fields, key: &str, array_ok: bool) -> Option<Value> {
    let text = f.get(key).map(String::as_str).unwrap_or("").trim();
    if text.is_empty() {
        return Some(if array_ok { json!([]) } else { json!({}) });
    }
    match serde_json::from_str::<Value>(text) {
        Ok(v) if v.is_object() || (array_ok && v.is_array()) => Some(v),
        _ => {
            add_error(errors, key, "must be a JSON object");
            None
        }
    }
}

/// URL (screenshot kind) and public alias toggle, stored in `data.url` / `data.alias`.
fn native_fields(e: &Errors, url: &str, alias: bool) -> String {
    let url_field = form_field_attrs(
        "url",
        e,
        r#" x-show="kind === 'screenshot'""#,
        &(label_for("extension_url", "URL", Some("url")) + &text_input("extension_url", "extension[url]", url, r#"autocomplete="off" placeholder="https://example.com""#)),
    );
    let alias_field = format!(
        r#"<div class="bit-toggle-field" x-show="kind === 'screenshot' || kind === 'image'"><label class="label" for="extension_alias">Public alias</label><input type="hidden" name="extension[alias]" value="0"><input type="checkbox" id="extension_alias" name="extension[alias]" value="1"{}></div>"#,
        if alias { " checked" } else { "" }
    );
    url_field + &alias_field
}

fn parse(f: &Fields) -> Result<Attrs, Errors> {
    let mut e = Errors::new();
    let mut a = Attrs::new();
    for k in ["name", "label", "mode", "kind"] {
        if let Some(v) = require(&mut e, f, k) {
            a.insert(k.into(), v.into());
        }
    }
    a.insert("description".into(), f.get("description").map(|d| d.trim()).filter(|d| !d.is_empty()).map(Value::from).unwrap_or(Value::Null));
    a.insert("template".into(), f.get("template").filter(|t| !t.trim().is_empty()).map(|t| Value::from(t.clone())).unwrap_or(Value::Null));
    for (k, _) in MASHUP_TEMPLATES {
        a.insert(k.into(), f.get(k).filter(|t| !t.trim().is_empty()).map(|t| Value::from(t.clone())).unwrap_or(Value::Null));
    }
    let tags: Vec<&str> = f.get("tags").map(|t| t.split_whitespace().collect()).unwrap_or_default();
    a.insert("tags".into(), json!(tags));
    for (k, array_ok) in [("static_body", false), ("fields", true), ("data", false)] {
        if let Some(v) = json_field(&mut e, f, k, array_ok) {
            a.insert(k.into(), v);
        }
    }
    if let Some(d) = a.get_mut("data").and_then(Value::as_object_mut) {
        match f.get("url").map(|u| u.trim()).filter(|u| !u.is_empty()) {
            Some(u) => d.insert("url".into(), u.into()),
            None => d.remove("url"),
        };
        d.insert("alias".into(), (f.get("alias").map(String::as_str) == Some("1")).into());
        if let Some(m) = crate::api::plugins_native::validate(f.get("kind").map_or("", String::as_str), Some(&Value::Object(d.clone()))) {
            add_error(&mut e, "url", m);
        }
    }
    let unit = require(&mut e, f, "unit");
    let interval = require_int(&mut e, f, "interval");
    if let (Some(u), Some(i)) = (&unit, interval) {
        if valid_schedule(u, i) {
            a.insert("unit".into(), u.clone().into());
            a.insert("interval".into(), i.into());
        } else {
            add_error(&mut e, "interval", &format!("invalid schedule for {u} {i}."));
        }
    }
    a.insert("days".into(), json!(f.get("days").map(|d| d.split(',').filter(|s| !s.is_empty()).collect::<Vec<_>>()).unwrap_or_default()));
    a.insert("last_day_of_month".into(), bool_param(f, "last_day_of_month").into());
    a.insert("honor_cache_headers".into(), bool_param(f, "honor_cache_headers").into());
    match f.get("start_at").map(|v| v.trim()).filter(|v| !v.is_empty()) {
        None => add_error(&mut e, "start_at", "must be filled"),
        Some(v) => match parse_start(v) {
            Some(t) => {
                a.insert("start_at".into(), t.format("%Y-%m-%d %H:%M:%S").to_string().into());
            }
            None => add_error(&mut e, "start_at", "must be a date time"),
        },
    }
    if e.is_empty() { Ok(a) } else { Err(e) }
}

fn flash_errors(errors: &Errors) -> String {
    detail("Extension ", errors)
}

async fn create(w: Web, p: Params) -> R {
    let mut c = w.0;
    let f = submitted(&p);
    let (mids, dids) = (p.ids("model_ids"), p.ids("device_ids"));
    let a = match parse(&f) {
        Ok(a) => a,
        Err(errors) => return render_form(c, Mode::New, None, &f, Some((mids, dids)), &errors, "New Extension").await,
    };
    let result: sqlx::Result<Extension> = async {
        let mut tx = c.state.db.begin_with("BEGIN IMMEDIATE").await?;
        let ext = Extension::create(&mut *tx, &a).await?;
        ExtensionModel::create_all(&mut tx, ext.id, &mids).await?;
        ExtensionDevice::create_all(&mut tx, ext.id, &dids).await?;
        tx.commit().await?;
        Ok(ext)
    }
    .await;
    match result {
        Ok(ext) => {
            scheduler::sync_extension(&c.state.db, &ext, None).await?;
            let body = index_body(&c, "").await?;
            Ok(c.page("Extensions", body))
        }
        Err(e) => match db_flash(&e, &p) {
            Some(m) => {
                c.flash_now_alert(m);
                render_form(c, Mode::New, None, &f, Some((mids, dids)), &Errors::new(), "New Extension").await
            }
            None => Err(e.into()),
        },
    }
}

async fn update(w: Web, Path(id_s): Path<String>, p: Params) -> R {
    let mut c = w.0;
    let x = find(&c, &id_s).await?;
    let f = submitted(&p);
    let (mids, dids) = (p.ids("model_ids"), p.ids("device_ids"));
    let title = format!("Edit {} Extension", x.label);
    let a = match parse(&f) {
        Ok(a) => a,
        Err(errors) => {
            c.flash_now_alert(flash_errors(&errors));
            return render_form(c, Mode::Edit, Some(&x), &f, Some((mids, dids)), &errors, &title).await;
        }
    };
    let result: sqlx::Result<Extension> = async {
        let mut tx = c.state.db.begin_with("BEGIN IMMEDIATE").await?;
        let ext = Extension::update(&mut *tx, x.id, &a).await?.ok_or(sqlx::Error::RowNotFound)?;
        ExtensionModel::update_all(&mut tx, x.id, &mids).await?;
        ExtensionDevice::update_all(&mut tx, x.id, &dids).await?;
        tx.commit().await?;
        Ok(ext)
    }
    .await;
    match result {
        Ok(ext) => {
            scheduler::sync_extension(&c.state.db, &ext, Some(&x.schedule_name())).await?;
            Ok(c.redirect_notice(&format!("/extensions/{}/edit", x.id), "Changes saved."))
        }
        Err(e) => match db_flash(&e, &p) {
            Some(m) => {
                c.flash_now_alert(m);
                render_form(c, Mode::Edit, Some(&x), &f, Some((mids, dids)), &Errors::new(), &title).await
            }
            None => Err(e.into()),
        },
    }
}

async fn delete(w: Web, Path(id_s): Path<String>) -> R {
    let x = find(&w, &id_s).await?;
    Extension::delete(&w.state.db, x.id).await?;
    scheduler::delete(&w.state.db, &x.schedule_name()).await?;
    Ok(w.0.empty())
}

async fn clone(w: Web, Path(id_s): Path<String>, p: Params) -> R {
    let mut c = w.0;
    let orig = find(&c, &id_s).await?;
    let f = submitted(&p);
    let (mids, dids) = (p.ids("model_ids"), p.ids("device_ids"));
    let a = match parse(&f) {
        Ok(a) => a,
        Err(errors) => return render_form(c, Mode::Clone(orig.id), Some(&orig), &f, Some((mids, dids)), &errors, "Clone Extension").await,
    };
    let result: sqlx::Result<Extension> = async {
        let mut tx = c.state.db.begin_with("BEGIN IMMEDIATE").await?;
        let ext = Extension::create(&mut *tx, &a).await?;
        ExtensionModel::create_all(&mut tx, ext.id, &mids).await?;
        ExtensionDevice::create_all(&mut tx, ext.id, &dids).await?;
        for ex in ExtensionExchange::where_(&mut *tx, &attrs(json!({ "extension_id": orig.id }))).await? {
            ExtensionExchange::create(&mut *tx, &attrs(json!({ "extension_id": ext.id, "headers": ex.headers.0, "verb": ex.verb, "template": ex.template, "body": ex.body.0 }))).await?;
        }
        tx.commit().await?;
        Ok(ext)
    }
    .await;
    match result {
        Ok(ext) => {
            scheduler::sync_extension(&c.state.db, &ext, None).await?;
            Ok(c.redirect("/extensions"))
        }
        Err(e) => match unique_errors(&e) {
            Some(errors) => render_form(c, Mode::Clone(orig.id), Some(&orig), &f, Some((mids, dids)), &errors, "Clone Extension").await,
            None => {
                if let Some(m) = db_flash(&e, &p) {
                    c.flash_now_alert(m);
                    return render_form(c, Mode::Clone(orig.id), Some(&orig), &f, Some((mids, dids)), &Errors::new(), "Clone Extension").await;
                }
                Err(e.into())
            }
        },
    }
}

// ---- export / import ----

async fn export(w: Web, Path(id_s): Path<String>) -> R {
    use serde_yaml::{Mapping, Value as Y, to_value};
    let x = find(&w, &id_s).await?;
    let exchanges = ExtensionExchange::where_(&w.state.db, &attrs(json!({ "extension_id": x.id }))).await?;
    let mut m = Mapping::new();
    m.insert("version".into(), archive::version(&w.state.config).into());
    for (k, v) in [
        ("label", json!(x.label)),
        ("name", json!(x.name)),
        ("description", json!(x.description)),
        ("kind", json!(x.kind)),
        ("mode", json!(x.mode)),
        ("tags", json!(x.tags.0)),
        ("static_body", x.static_body.0.clone()),
        ("fields", x.fields.0.clone()),
        ("data", x.data.0.clone()),
        ("interval", json!(x.interval)),
        ("unit", json!(x.unit)),
        ("days", json!(x.days.0)),
        ("last_day_of_month", json!(x.last_day_of_month)),
        ("start_at", json!(x.start_at.format("%Y-%m-%d %H:%M:%S").to_string())),
        ("exchanges", json!(exchanges.iter().map(|e| json!({ "headers": e.headers.0, "verb": e.verb, "template": e.template, "body": e.body.0 })).collect::<Vec<_>>())),
    ] {
        m.insert(k.into(), to_value(&v).map_err(anyhow::Error::from)?);
    }
    let yaml = serde_yaml::to_string(&Y::Mapping(m)).map_err(anyhow::Error::from)?;
    let zip = archive::zip_files(&[("configuration.yml", yaml.as_bytes()), ("template.html.liquid", x.template.clone().unwrap_or_default().as_bytes())])?;
    Ok(w.0.respond(([(header::CONTENT_TYPE, "application/zip".to_owned()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"extension-{}.zip\"", x.name))], zip).into_response()))
}

async fn import_extension(c: &Ctx, p: &Params) -> Result<(), String> {
    let up = p.file("extension[attachment]").ok_or("Import attachment must be filled.")?;
    if up.data.len() > archive::MAX_IMPORT {
        return Err("Import attachment must be less than 500.0 KB.".into());
    }
    let files = archive::unzip(&up.data).map_err(|e| format!("Import {e}."))?;
    let get = |n: &str| files.iter().find(|(name, _)| name == n).map(|(_, b)| b.clone());
    let y: Value = get("configuration.yml").and_then(|b| serde_yaml::from_slice::<serde_yaml::Value>(&b).ok()).and_then(|y| serde_json::to_value(y).ok()).unwrap_or(Value::Null);
    let mut errors = Errors::new();
    match y.get("version").and_then(Value::as_str) {
        Some(v) if regex::Regex::new(r"^\d+\.\d+\.\d+$").unwrap().is_match(v) => {}
        Some(_) => add_error(&mut errors, "version", "is in invalid format"),
        None => add_error(&mut errors, "version", "is missing"),
    }
    for k in ["label", "name"] {
        if y.get(k).and_then(Value::as_str).is_none_or(str::is_empty) {
            add_error(&mut errors, k, "is missing");
        }
    }
    if !errors.is_empty() {
        return Err(detail("Import ", &errors));
    }
    let mut a = Attrs::new();
    for k in ["label", "name", "description", "kind", "mode", "tags", "static_body", "fields", "data", "interval", "unit", "days", "last_day_of_month", "start_at"] {
        if let Some(v) = y.get(k).filter(|v| !v.is_null()) {
            a.insert(k.into(), v.clone());
        }
    }
    if let Some(t) = get("template.html.liquid") {
        a.insert("template".into(), String::from_utf8_lossy(&t).into_owned().into());
    }
    let result: sqlx::Result<Extension> = async {
        let mut tx = c.state.db.begin_with("BEGIN IMMEDIATE").await?;
        let ext = Extension::create(&mut *tx, &a).await?;
        for ex in y.get("exchanges").and_then(Value::as_array).cloned().unwrap_or_default() {
            ExtensionExchange::create(&mut *tx, &attrs(json!({ "extension_id": ext.id, "headers": ex.get("headers").cloned().unwrap_or(json!({})), "verb": ex.get("verb").cloned().unwrap_or(json!("get")), "template": ex.get("template").cloned().unwrap_or(json!("")), "body": ex.get("body").cloned().unwrap_or(json!({})) }))).await?;
        }
        tx.commit().await?;
        Ok(ext)
    }
    .await;
    match result {
        Ok(ext) => scheduler::sync_extension(&c.state.db, &ext, None).await.map_err(|e| e.to_string()),
        Err(e) => Err(db_flash(&e, p).unwrap_or_else(|| format!("Import {e}."))),
    }
}

async fn import(w: Web, p: Params) -> R {
    let c = w.0;
    match import_extension(&c, &p).await {
        Ok(()) => Ok(c.redirect_notice("/extensions", "Extension imported!")),
        Err(m) => Ok(c.redirect_alert("/extensions", m)),
    }
}

async fn install_recipes(w: Web) -> R {
    let c = w.0;
    let created = recipes::seed(&c.state.db).await?;
    for ext in &created {
        scheduler::sync_extension(&c.state.db, ext, None).await?;
    }
    Ok(c.redirect_notice("/extensions", format!("Installed {} built-in recipes.", created.len())))
}

// ---- build / sources / sensors / preview ----

async fn build(w: Web, Path(id_s): Path<String>) -> R {
    let x = find(&w, &id_s).await?;
    w.state.jobs.enqueue(kind::BATCH_EXTENSION, json!([x.id])).await?;
    let body = build_button(&w, x.id);
    Ok(w.0.respond((StatusCode::ACCEPTED, Html(body))))
}

async fn sources(w: Web, Path(eid): Path<String>) -> R {
    let x = find(&w, &eid).await?;
    let list = exchange::for_extension(&w.state, x.id).await?;
    let body = editor("extension_sources", "", "json", &pretty_json(&Value::Object(exchange::coalesce(&list))), true);
    Ok(w.0.respond(Html(body)))
}

async fn sensors(w: Web, Path(eid): Path<String>) -> R {
    let x = find(&w, &eid).await?;
    let mut conn = w.state.db.acquire().await?;
    let dids = x.device_ids(&mut conn).await?;
    drop(conn);
    let mut rows = vec![];
    for d in dids {
        let found: Vec<crate::models::device_sensor::DeviceSensor> =
            sqlx::query_as("SELECT * FROM device_sensor WHERE device_id = ? ORDER BY created_at DESC LIMIT 20").bind(d).fetch_all(&w.state.db).await?;
        rows.extend(found.into_iter().map(|s| json!({ "device_id": s.device_id, "make": s.make, "model": s.model, "kind": s.kind, "value": s.value, "unit": s.unit, "source": s.source, "created_at": s.created_at.format("%Y-%m-%d %H:%M:%S UTC").to_string() })));
    }
    let body = editor("extension_sensors", "", "json", &pretty_json(&json!({ "sensors": rows })), true);
    Ok(w.0.respond(Html(body)))
}

async fn preview(w: Web, Path(id_s): Path<String>, Query(q): Query<BTreeMap<String, String>>) -> R {
    let x = find(&w, &id_s).await?;
    let parse = |k: &str| q.get(k).and_then(|v| v.parse::<i64>().ok());
    let body = match generate::build_html(&w.state, &x, parse("model_id"), parse("device_id")).await {
        Ok(h) => h,
        Err(e) => e.to_string(),
    };
    let mut res = Html(body).into_response();
    if let Ok(v) = HeaderValue::from_str(&format!("{}; sandbox allow-scripts", super::csp(&w.state.config.allowed_uris))) {
        res.headers_mut().insert(header::CONTENT_SECURITY_POLICY, v);
    }
    Ok(w.0.respond(res))
}

#[allow(dead_code)]
fn _unused(_: NaiveDate) {}
