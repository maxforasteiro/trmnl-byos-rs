//! Community recipe catalog (larapaper `catalog/index`): YAML catalog browse + install by zip.

use crate::{
    extensions::catalog::{self, Entry},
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
    let cards: String = all
        .iter()
        .filter(|e| needle.is_empty() || e.name.to_lowercase().contains(&needle) || e.author.to_lowercase().contains(&needle))
        .map(|e| {
            let thumb = match (e.screenshot_url.as_deref(), e.logo_url.as_deref()) {
                (Some(u), _) | (None, Some(u)) => screen_img(u),
                _ => String::new(),
            };
            let install = if e.zip_url.is_some() {
                format!(r#"<form action="/extensions/catalog" method="post">{}{}<button type="submit" class="action bit-button bit-tooltip-trigger" interestfor="tooltip-action-import">{}</button></form>"#, c.csrf_field(), hidden("id", &e.id), icon("plus", "Import", 25, 25))
            } else {
                String::new()
            };
            let inner = format!(
                r#"<h2 class="label">{}</h2>{thumb}<div class="info"><span>{}</span><span>{}</span></div><div class="bit-text-center">{}</div><div class="actions">{install}{}{}{}</div>"#,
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
        Ok(files) => super::gallery::install_files(&c, &files).await,
        Err(m) => Err(m),
    };
    match result {
        Ok(id) => Ok(c.redirect_notice(back, format!(r#"<a href="/extensions/{id}/edit">Extension imported!</a>"#))),
        Err(m) => Ok(c.redirect_alert(back, m)),
    }
}
