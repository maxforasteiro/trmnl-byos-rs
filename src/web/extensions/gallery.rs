//! TRMNL recipe gallery (docs/spec/web.md §14 Gallery).

use std::time::Duration;

use serde_json::{Value, json};

use crate::{
    jobs::scheduler,
    models::{Attrs, attrs, extension::Extension, extension_exchange::ExtensionExchange},
    web::{
        archive,
        ctx::{Ctx, Params, R, Web, db_flash},
        html::*,
        page::*,
    },
};

struct Recipe {
    id: i64,
    name: String,
    screenshot: String,
    installs: i64,
    forks: i64,
}

const API_ERROR: &str = "Unable to process TRMNL API.";

fn client(c: &Ctx) -> Option<reqwest::Client> {
    reqwest::Client::builder().timeout(Duration::from_secs(c.state.config.http_timeout_read.max(1))).build().ok()
}

async fn load(c: &Ctx, query: &str, page: Option<i64>) -> Result<(Vec<Recipe>, bool), String> {
    let base = c.state.config.trmnl_api_uri.trim_end_matches('/');
    let mut url = format!("{base}/recipes.json?search={}", urlencode(query));
    if let Some(p) = page {
        url.push_str(&format!("&page={p}"));
    }
    let res = client(c).ok_or(API_ERROR)?.get(&url).send().await.map_err(|_| API_ERROR)?;
    let json: Value = res.error_for_status().map_err(|_| API_ERROR)?.json().await.map_err(|_| API_ERROR)?;
    let items = json.get("data").unwrap_or(&json).as_array().cloned().unwrap_or_default();
    let n = |v: &Value, k: &str| v.get(k).and_then(Value::as_i64).or_else(|| v.get("stats").and_then(|s| s.get(k)).and_then(Value::as_i64)).unwrap_or(0);
    let recipes = items
        .iter()
        .map(|r| Recipe {
            id: r.get("id").and_then(Value::as_i64).unwrap_or(0),
            name: r.get("name").and_then(Value::as_str).unwrap_or_default().to_owned(),
            screenshot: r.get("screenshot_url").and_then(Value::as_str).unwrap_or_default().to_owned(),
            installs: n(r, "installs"),
            forks: n(r, "forks"),
        })
        .collect();
    let more = json.get("next_page_url").is_some_and(Value::is_string) || json.pointer("/meta/more").and_then(Value::as_bool).unwrap_or(false);
    Ok((recipes, more))
}

pub async fn index(w: Web, p: Params) -> R {
    let mut c = w.0;
    let query = p.query().to_owned();
    let page = p.int("page");
    let (recipes, more) = match load(&c, &query, page).await {
        Ok(v) => v,
        Err(m) => {
            c.flash_now_alert(m);
            (vec![], false)
        }
    };
    let base = c.state.config.trmnl_api_uri.trim_end_matches('/').to_owned();
    let mut cards: String = recipes
        .iter()
        .map(|r| {
            let inner = format!(
                r#"<h2 class="label">{}</h2>{}<div class="info"><span>{}</span><span>{}</span></div><div class="actions"><form action="/extensions/gallery" method="post">{}{}<button type="submit" class="action bit-button bit-tooltip-trigger" interestfor="tooltip-action-import">{}</button></form><a href="{}/api/plugin_settings/{}/archive" class="action bit-tooltip-trigger" interestfor="tooltip-action-download" download="{}.zip">{}</a></div>"#,
                esc(&r.name),
                screen_thumb(r.id, &r.name, &r.screenshot, 800, 480),
                pluralize("connection", "s", r.installs.max(0) as usize),
                pluralize("fork", "s", r.forks.max(0) as usize),
                c.csrf_field(),
                hidden("id", &r.id.to_string()),
                icon("plus", "Import", 25, 25),
                esc(&base),
                r.id,
                esc(&r.name),
                icon("download", "Download", 25, 25),
            );
            card(r.id, "", &inner)
        })
        .collect();
    if more {
        let next = format!("/extensions/gallery?page={}&query={}", page.unwrap_or(1) + 1, urlencode(&query));
        cards.push_str(&format!(r#"<li class="bit-card" hx-get="{next}" hx-select=".bit-card" hx-trigger="revealed" hx-push-url="true">Loading...</li>"#));
    }
    let gallery = if recipes.is_empty() { format!(r#"<div class="bit-gallery">{}</div>"#, empty("No recipes found.")) } else { format!(r#"<ul class="bit-gallery">{cards}</ul>"#) };
    let head = format!(
        r#"<header class="bit-header"><ul class="bit-breadcrumbs"><li class="bit-breadcrumb"><a class="link" href="/extensions">Extensions</a></li><li class="bit-breadcrumb">Gallery{}</li></ul><div class="bit-actions">{}</div></header>"#,
        info_trigger("overview", 20),
        search_gallery("/extensions/gallery", &query)
    );
    let body = format!(
        r#"<section class="bit-page page-extensions">{head}<p class="bit-text-center">⚠️ Import support is experimental and might require manual adjustment on your part to make the imported extension work. ⚠️</p>{gallery}{}{}</section>"#,
        tooltips(&["Info", "Search", "Clear", "Import", "Download"]),
        popover("extensions/gallery/index", "overview"),
    );
    let path = format!("/extensions/gallery?query={}{}", urlencode(&query), page.map(|p| format!("&page={p}")).unwrap_or_default());
    let c = if c.htmx { c.push_url(&path) } else { c };
    Ok(c.page("Gallery", body))
}

/// Minimal Terminus transformation of a TRMNL plugin archive (`settings.yml` + liquid templates).
fn transform(files: &[(String, Vec<u8>)]) -> Result<(Attrs, Vec<Attrs>), String> {
    let get = |n: &str| files.iter().find(|(name, _)| name == n).map(|(_, b)| String::from_utf8_lossy(b).into_owned());
    let settings = get("settings.yml").ok_or("Import settings.yml is missing.")?;
    let y: Value = serde_yaml::from_str::<serde_yaml::Value>(&settings).ok().and_then(|y| serde_json::to_value(y).ok()).ok_or("Import settings.yml is invalid.")?;
    let name = y.get("name").and_then(Value::as_str).ok_or("Import name is missing.")?.to_owned();
    let slug: String = name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let kind = match y.get("strategy").and_then(Value::as_str).unwrap_or("polling") {
        "webhook" => "webhook",
        "static" => "static",
        _ => "poll",
    };
    let template = ["full.liquid", "full.html.liquid", "markup_full.liquid"].iter().find_map(|n| get(n)).unwrap_or_default();
    let mut values = serde_json::Map::new();
    for f in y.get("custom_fields").and_then(Value::as_array).into_iter().flatten() {
        if let (Some(k), Some(d)) = (f.get("keyname").and_then(Value::as_str), f.get("default")) {
            values.insert(k.into(), d.clone());
        }
    }
    let ext = attrs(json!({
        "name": slug, "label": name, "kind": kind, "template": template,
        "fields": y.get("custom_fields").cloned().unwrap_or(json!([])),
        "data": { "values": values },
        "static_body": y.get("static_data").and_then(Value::as_str).and_then(|s| serde_json::from_str::<Value>(s).ok()).unwrap_or(json!({})),
        "description": y.get("description").cloned().unwrap_or(Value::Null),
    }));
    let urls = y.get("polling_url").and_then(Value::as_str).unwrap_or_default().trim().replace(',', "\n");
    let exchanges = if kind == "poll" && !urls.is_empty() {
        let headers: serde_json::Map<String, Value> = y
            .get("polling_headers")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .split('&')
            .filter_map(|kv| kv.split_once('='))
            .map(|(k, v)| (k.to_owned(), Value::from(v)))
            .collect();
        vec![attrs(json!({ "template": urls, "verb": y.get("polling_verb").and_then(Value::as_str).unwrap_or("get").to_lowercase(), "headers": headers }))]
    } else {
        vec![]
    };
    Ok((ext, exchanges))
}

async fn import_recipe(c: &Ctx, id: i64) -> Result<i64, String> {
    const DOWNLOAD: &str = "Unable to download archive.";
    let url = format!("{}/api/plugin_settings/{id}/archive", c.state.config.trmnl_api_uri.trim_end_matches('/'));
    let res = client(c).ok_or(DOWNLOAD)?.get(&url).send().await.map_err(|_| DOWNLOAD)?;
    let bytes = res.error_for_status().map_err(|_| DOWNLOAD)?.bytes().await.map_err(|_| DOWNLOAD)?;
    let files = archive::unzip(&bytes).map_err(|e| format!("Import {e}."))?;
    let (a, exchanges) = transform(&files)?;
    let result: sqlx::Result<Extension> = async {
        let mut tx = c.state.db.begin().await?;
        let ext = Extension::create(&mut *tx, &a).await?;
        for mut e in exchanges {
            e.insert("extension_id".into(), ext.id.into());
            ExtensionExchange::create(&mut *tx, &e).await?;
        }
        tx.commit().await?;
        Ok(ext)
    }
    .await;
    match result {
        Ok(ext) => {
            scheduler::sync_extension(&c.state.db, &ext, None).await.map_err(|e| e.to_string())?;
            Ok(ext.id)
        }
        Err(e) => Err(db_flash(&e, &Params::default()).unwrap_or_else(|| format!("Import {e}."))),
    }
}

pub async fn import(w: Web, p: Params) -> R {
    let c = w.0;
    let Some(id) = p.int("id") else { return Ok(c.redirect_alert("/extensions/gallery", "Gallery id must be filled.")) };
    match import_recipe(&c, id).await {
        Ok(eid) => Ok(c.redirect_notice("/extensions/gallery", format!(r#"<a href="/extensions/{eid}/edit">Extension imported!</a>"#))),
        Err(m) => Ok(c.redirect_alert("/extensions/gallery", m)),
    }
}
