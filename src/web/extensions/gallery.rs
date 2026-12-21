//! TRMNL recipe gallery (docs/spec/web.md §14 Gallery).

use std::time::Duration;

use axum::extract::Path;

use serde_json::Value;

use crate::{
    extensions::catalog,
    jobs::scheduler,
    models::{extension::Extension, extension_exchange::ExtensionExchange},
    web::{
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
    bio: String,
}

const SORTS: [(&str, &str); 3] = [("newest", "Newest"), ("popularity", "Popularity"), ("oldest", "Oldest")];

fn sort_of(p: &Params) -> &'static str {
    SORTS.iter().map(|s| s.0).find(|s| p.get("sort") == Some(s)).unwrap_or("newest")
}

fn recipe(r: &Value) -> Recipe {
    let n = |k: &str| r.get(k).and_then(Value::as_i64).or_else(|| r.get("stats").and_then(|s| s.get(k)).and_then(Value::as_i64)).unwrap_or(0);
    let s = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
    Recipe {
        id: r.get("id").and_then(Value::as_i64).unwrap_or(0),
        name: s("name"),
        screenshot: s("screenshot_url"),
        installs: n("installs"),
        forks: n("forks"),
        bio: ammonia::clean(r.pointer("/author_bio/description").and_then(Value::as_str).unwrap_or_default()),
    }
}

const API_ERROR: &str = "Unable to process TRMNL API.";

fn client(c: &Ctx) -> Option<reqwest::Client> {
    reqwest::Client::builder().timeout(Duration::from_secs(c.state.config.http_timeout_read.max(1))).build().ok()
}

async fn load(c: &Ctx, query: &str, sort: &str, page: Option<i64>) -> Result<(Vec<Recipe>, bool), String> {
    let base = c.state.config.trmnl_api_uri.trim_end_matches('/');
    let mut url = format!("{base}/recipes.json?search={}&sort-by={sort}", urlencode(query));
    if let Some(p) = page {
        url.push_str(&format!("&page={p}"));
    }
    let res = client(c).ok_or(API_ERROR)?.get(&url).send().await.map_err(|_| API_ERROR)?;
    let json: Value = res.error_for_status().map_err(|_| API_ERROR)?.json().await.map_err(|_| API_ERROR)?;
    let items = json.get("data").unwrap_or(&json).as_array().cloned().unwrap_or_default();
    let more = json.get("next_page_url").is_some_and(Value::is_string) || json.pointer("/meta/more").and_then(Value::as_bool).unwrap_or(false);
    Ok((items.iter().map(recipe).collect(), more))
}

/// Single recipe: `/recipes/{id}.json`, falling back to `?search=<id>` (larapaper `previewRecipe`).
async fn load_one(c: &Ctx, id: i64) -> Option<Recipe> {
    let base = c.state.config.trmnl_api_uri.trim_end_matches('/');
    let cl = client(c)?;
    let get = |url: String| {
        let cl = cl.clone();
        async move { cl.get(url).send().await.ok()?.error_for_status().ok()?.json::<Value>().await.ok() }
    };
    if let Some(j) = get(format!("{base}/recipes/{id}.json")).await {
        return Some(recipe(j.get("data").unwrap_or(&j)));
    }
    let j = get(format!("{base}/recipes.json?search={id}")).await?;
    j.get("data")?.as_array()?.iter().find(|r| r.get("id").and_then(Value::as_i64) == Some(id)).map(recipe)
}

pub(super) fn sort_links(path: &str, query: &str, sort: &str) -> String {
    let links: String =
        SORTS.iter().map(|(v, l)| format!(r#"<a class="{}" href="{path}?query={}&sort={v}">{l}</a>"#, if *v == sort { "bit-button-accept" } else { "bit-button" }, urlencode(query))).collect();
    format!(r#"<nav class="bit-sort">{links}</nav>"#)
}

pub async fn index(w: Web, p: Params) -> R {
    let mut c = w.0;
    let query = p.query().to_owned();
    let page = p.int("page");
    let sort = sort_of(&p);
    let (recipes, more) = match load(&c, &query, sort, page).await {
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
                r#"<h2 class="label">{}</h2>{}<div class="info"><span>{}</span><span>{}</span></div><div class="actions"><form action="/extensions/gallery" method="post">{}{}<button type="submit" class="action bit-button bit-tooltip-trigger" interestfor="tooltip-action-import">{}</button></form><a href="/extensions/gallery/{}" class="action bit-tooltip-trigger" interestfor="tooltip-action-preview">{}</a><a href="{}/api/plugin_settings/{}/archive" class="action bit-tooltip-trigger" interestfor="tooltip-action-download" download="{}.zip">{}</a></div>"#,
                esc(&r.name),
                screen_thumb(r.id, &r.name, &r.screenshot, 800, 480),
                pluralize("connection", "s", r.installs.max(0) as usize),
                pluralize("fork", "s", r.forks.max(0) as usize),
                c.csrf_field(),
                hidden("id", &r.id.to_string()),
                icon("plus", "Import", 25, 25),
                r.id,
                icon("eye", "Preview", 25, 25),
                esc(&base),
                r.id,
                esc(&r.name),
                icon("download", "Download", 25, 25),
            );
            card(r.id, "", &inner)
        })
        .collect();
    if more {
        let next = format!("/extensions/gallery?page={}&query={}&sort={sort}", page.unwrap_or(1) + 1, urlencode(&query));
        cards.push_str(&format!(r#"<li class="bit-card" hx-get="{next}" hx-select=".bit-card" hx-trigger="revealed" hx-push-url="true">Loading...</li>"#));
    }
    let gallery = if recipes.is_empty() { format!(r#"<div class="bit-gallery">{}</div>"#, empty("No recipes found.")) } else { format!(r#"<ul class="bit-gallery">{cards}</ul>"#) };
    let head = format!(
        r#"<header class="bit-header"><ul class="bit-breadcrumbs"><li class="bit-breadcrumb"><a class="link" href="/extensions">Extensions</a></li><li class="bit-breadcrumb">Gallery{}</li></ul><div class="bit-actions">{}</div></header>"#,
        info_trigger("overview", 20),
        sort_links("/extensions/gallery", &query, sort) + &search_gallery("/extensions/gallery", &query)
    );
    let body = format!(
        r#"<section class="bit-page page-extensions">{head}<p class="bit-text-center">⚠️ Import support is experimental and might require manual adjustment on your part to make the imported extension work. ⚠️</p>{gallery}{}{}</section>"#,
        tooltips(&["Info", "Search", "Clear", "Import", "Preview", "Download"]),
        popover("extensions/gallery/index", "overview"),
    );
    let path = format!("/extensions/gallery?query={}&sort={sort}{}", urlencode(&query), page.map(|p| format!("&page={p}")).unwrap_or_default());
    let c = if c.htmx { c.push_url(&path) } else { c };
    Ok(c.page("Gallery", body))
}

/// Create the extension (+ exchanges) from plugin files and schedule it. Shared with the community catalog.
pub(super) async fn install_files(c: &Ctx, files: &[(String, Vec<u8>)], source: Option<&str>) -> Result<i64, String> {
    let (mut a, exchanges) = catalog::transform(files)?;
    if let Some(id) = source {
        a.insert("catalog_id".into(), id.into());
        a.insert("catalog_version".into(), catalog::version(files).into());
    }
    let result: sqlx::Result<Extension> = async {
        let mut tx = c.state.db.begin_with("BEGIN IMMEDIATE").await?;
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

async fn import_recipe(c: &Ctx, id: i64) -> Result<i64, String> {
    let url = format!("{}/api/plugin_settings/{id}/archive", c.state.config.trmnl_api_uri.trim_end_matches('/'));
    install_files(c, &catalog::download(&url, None).await?, None).await
}

pub async fn import(w: Web, p: Params) -> R {
    let c = w.0;
    let Some(id) = p.int("id") else { return Ok(c.redirect_alert("/extensions/gallery", "Gallery id must be filled.")) };
    match import_recipe(&c, id).await {
        Ok(eid) => Ok(c.redirect_notice("/extensions/gallery", format!(r#"<a href="/extensions/{eid}/edit">Extension imported!</a>"#))),
        Err(m) => Ok(c.redirect_alert("/extensions/gallery", m)),
    }
}

pub async fn show(w: Web, Path(id): Path<String>) -> R {
    let c = w.0;
    let id = crate::web::ctx::id(&id)?;
    let Some(r) = load_one(&c, id).await else { return Ok(c.redirect_alert("/extensions/gallery", API_ERROR)) };
    let base = c.state.config.trmnl_api_uri.trim_end_matches('/').to_owned();
    let body = format!(
        r#"<section class="bit-page page-extensions"><header class="bit-header"><ul class="bit-breadcrumbs"><li class="bit-breadcrumb"><a class="link" href="/extensions">Extensions</a></li><li class="bit-breadcrumb"><a class="link" href="/extensions/gallery">Gallery</a></li><li class="bit-breadcrumb">{}</li></ul></header>{}<div class="bit-text-center">{}</div><p class="bit-text-center">{} · {}</p><form action="/extensions/gallery" method="post">{}{}<button type="submit" class="bit-button-accept">Import</button> <a class="bit-button" href="{base}/recipes/{}" rel="noopener noreferrer" target="_blank">Details</a></form></section>"#,
        esc(&r.name),
        screen_img(&r.screenshot),
        r.bio,
        pluralize("connection", "s", r.installs.max(0) as usize),
        pluralize("fork", "s", r.forks.max(0) as usize),
        c.csrf_field(),
        hidden("id", &r.id.to_string()),
        r.id,
    );
    Ok(c.page(&r.name, body))
}
