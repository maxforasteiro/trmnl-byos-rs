//! Community recipe catalog (larapaper `catalog/index`): YAML catalog browse + install by zip.

use axum::extract::Path;
use serde_json::{Value, json};

use crate::{
    extensions::catalog::{self, Entry},
    models::{attrs, extension::Extension},
    web::{
        ctx::{Ctx, Params, R, Web},
        html::*,
        page::*,
    },
};

const WARNING: &str =
    "⚠️ Recipes in the community catalog come from third parties and are not reviewed. They may contain malicious code. Review the code in the linked repository before installing. ⚠️";

async fn entries(c: &Ctx) -> Result<Vec<Entry>, String> {
    catalog::load(&c.state.config.catalog_url, c.state.config.http_timeout_read).await
}

fn link(url: &Option<String>, label: &str) -> String {
    url.as_deref().filter(|u| u.starts_with("http")).map(|u| format!(r#" <a href="{}" rel="noopener noreferrer" target="_blank">{label}</a>"#, esc(u))).unwrap_or_default()
}

pub async fn index(w: Web, p: Params) -> R {
    let mut c = w.0;
    let query = p.query().to_owned();
    let needle = query.to_lowercase();
    let all = match entries(&c).await {
        Ok(v) => v,
        Err(m) => {
            c.flash_now_alert(m);
            vec![]
        }
    };
    let installed: std::collections::HashMap<String, i64> =
        sqlx::query_as::<_, (String, i64)>("SELECT catalog_id, MIN(id) FROM extension WHERE catalog_id IS NOT NULL GROUP BY catalog_id").fetch_all(&c.state.db).await?.into_iter().collect();
    let cards: String = all
        .iter()
        .filter(|e| needle.is_empty() || e.name.to_lowercase().contains(&needle) || e.author.to_lowercase().contains(&needle))
        .map(|e| {
            let thumb = match (e.screenshot_url.as_deref(), e.logo_url.as_deref()) {
                (Some(u), _) | (None, Some(u)) => screen_img(u),
                _ => String::new(),
            };
            let update = installed
                .get(&e.id)
                .map(|id| format!(r#"<form action="/extensions/{id}/catalog_update" method="post">{}<button type="submit" class="action bit-button">Update</button></form>"#, c.csrf_field()))
                .unwrap_or_default();
            let install = if e.zip_url.is_some() {
                format!(r#"<form action="/extensions/catalog" method="post">{}{}<button type="submit" class="action bit-button bit-tooltip-trigger" interestfor="tooltip-action-import">{}</button></form>"#, c.csrf_field(), hidden("id", &e.id), icon("plus", "Import", 25, 25))
            } else {
                String::new()
            };
            let inner = format!(
                r#"<h2 class="label">{}</h2>{thumb}<div class="info"><span>{}</span><span>{}</span></div><div class="bit-text-center">{}</div><div class="actions">{install}{update}{}{}{}</div>"#,
                esc(&e.name),
                esc(&e.author),
                esc(e.license.as_deref().unwrap_or("")),
                e.description,
                link(&e.repo_url, "Repository"),
                link(&e.github.as_ref().map(|g| if g.starts_with("http") { g.clone() } else { format!("https://github.com/{g}") }), "Author"),
                link(&e.learn_more_url, "Learn more"),
            );
            card_str(&e.id, &inner)
        })
        .collect();
    let gallery = if cards.is_empty() { format!(r#"<div class="bit-gallery">{}</div>"#, empty("No recipes found.")) } else { format!(r#"<ul class="bit-gallery">{cards}</ul>"#) };
    let head = format!(
        r#"<header class="bit-header"><ul class="bit-breadcrumbs"><li class="bit-breadcrumb"><a class="link" href="/extensions">Extensions</a></li><li class="bit-breadcrumb">Catalog</li></ul><div class="bit-actions">{}</div></header>"#,
        search_gallery("/extensions/catalog", &query)
    );
    let body = format!(r#"<section class="bit-page page-extensions">{head}<p class="bit-text-center">{WARNING}</p>{gallery}{}</section>"#, tooltips(&["Search", "Clear", "Import"]));
    let c = if c.htmx { c.push_url(&format!("/extensions/catalog?query={}", urlencode(&query))) } else { c };
    Ok(c.page("Catalog", body))
}

fn card_str(id: &str, inner: &str) -> String {
    format!(r#"<li id="catalog-{}" class="bit-card">{inner}</li>"#, esc(id))
}

pub async fn install(w: Web, p: Params) -> R {
    let c = w.0;
    let back = "/extensions/catalog";
    let all = match entries(&c).await {
        Ok(v) => v,
        Err(m) => return Ok(c.redirect_alert(back, m)),
    };
    let Some(e) = p.get("id").and_then(|id| all.iter().find(|e| e.id == id)) else { return Ok(c.redirect_alert(back, "Catalog entry not found.")) };
    let Some(url) = e.zip_url.as_deref() else { return Ok(c.redirect_alert(back, "Catalog entry has no download URL.")) };
    let result = match catalog::download(url, e.zip_entry_path.as_deref()).await {
        Ok(files) => match super::gallery::install_files(&c, &files).await {
            Ok(id) => sqlx::query("UPDATE extension SET catalog_id = ?, catalog_version = ? WHERE id = ?")
                .bind(&e.id)
                .bind(catalog::version(&files))
                .bind(id)
                .execute(&c.state.db)
                .await
                .map(|_| id)
                .map_err(|e| e.to_string()),
            Err(m) => Err(m),
        },
        Err(m) => Err(m),
    };
    match result {
        Ok(id) => Ok(c.redirect_notice(back, format!(r#"<a href="/extensions/{id}/edit">Extension imported!</a>"#))),
        Err(m) => Ok(c.redirect_alert(back, m)),
    }
}

/// Re-download the catalog recipe an extension was installed from and replace its template, fields, static body and
/// description. Name, label, kind, schedule, devices, exchanges and entered values are kept. The previous state is
/// saved to `extension_backup` first. Added/removed settings fields need a second, confirmed submit.
pub async fn update(w: Web, Path(id_s): Path<String>, p: Params) -> R {
    let c = w.0;
    let back = "/extensions/catalog";
    let Some(x) = Extension::find(&c.state.db, crate::web::ctx::id(&id_s)?).await? else { return Ok(c.redirect_alert(back, "Extension not found.")) };
    let Some(cid) = x.catalog_id.clone() else { return Ok(c.redirect_alert(back, "Extension was not installed from the catalog.")) };
    let all = match entries(&c).await {
        Ok(v) => v,
        Err(m) => return Ok(c.redirect_alert(back, m)),
    };
    let Some(url) = all.iter().find(|e| e.id == cid).and_then(|e| e.zip_url.clone().map(|u| (u, e.zip_entry_path.clone()))) else {
        return Ok(c.redirect_alert(back, "Catalog entry no longer available."));
    };
    let files = match catalog::download(&url.0, url.1.as_deref()).await {
        Ok(f) => f,
        Err(m) => return Ok(c.redirect_alert(back, m)),
    };
    let version = catalog::version(&files);
    if x.catalog_version.as_deref() == Some(&version) {
        return Ok(c.redirect_notice(back, "Extension is already up to date."));
    }
    let (new, _) = match catalog::transform(&files) {
        Ok(v) => v,
        Err(m) => return Ok(c.redirect_alert(back, m)),
    };
    let (old_keys, new_keys) = (catalog::field_keys(&x.fields), catalog::field_keys(new.get("fields").unwrap_or(&Value::Null)));
    if old_keys != new_keys && p.get("confirm").is_none() {
        let list = |a: &[String], b: &[String]| a.iter().filter(|k| !b.contains(k)).map(|k| esc(k)).collect::<Vec<_>>().join(", ");
        let form = format!(
            r#"<form action="/extensions/{}/catalog_update" method="post">{}{}<button type="submit" class="bit-button">Update anyway</button></form>"#,
            x.id,
            c.csrf_field(),
            hidden("confirm", "1")
        );
        let msg = format!("Settings fields changed. Added: {}. Removed: {}. Review them after updating. A backup is kept. {form}", list(&new_keys, &old_keys), list(&old_keys, &new_keys));
        return Ok(c.redirect_alert(back, msg));
    }
    // defaults for new keys, entered values kept
    let mut data = x.data.0.clone();
    if let (Some(obj), Some(defaults)) = (data.as_object_mut(), new.get("data").and_then(|d| d.get("values")).and_then(Value::as_object)) {
        let values = obj.entry("values").or_insert_with(|| json!({}));
        if let Some(values) = values.as_object_mut() {
            for (k, v) in defaults {
                values.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
    }
    let mut a = attrs(json!({ "data": data, "catalog_version": version }));
    for k in ["template", "fields", "static_body", "description"] {
        if let Some(v) = new.get(k) {
            a.insert(k.into(), v.clone());
        }
    }
    let result: sqlx::Result<()> = async {
        let mut tx = c.state.db.begin().await?;
        sqlx::query("INSERT INTO extension_backup (extension_id, catalog_version, snapshot) VALUES (?, ?, ?)")
            .bind(x.id)
            .bind(&x.catalog_version)
            .bind(serde_json::to_string(&x).unwrap_or_default())
            .execute(&mut *tx)
            .await?;
        Extension::update(&mut *tx, x.id, &a).await?;
        tx.commit().await
    }
    .await;
    match result {
        Ok(()) => Ok(c.redirect_notice(back, format!(r#"<a href="/extensions/{}/edit">Extension updated!</a>"#, x.id))),
        Err(e) => Ok(c.redirect_alert(back, e.to_string())),
    }
}
