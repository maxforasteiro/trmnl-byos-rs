//! Page skeletons shared by the resource areas (docs/spec/web.md §3.4 index/form/show skeletons).

use std::collections::BTreeMap;

use axum::response::Response;

use super::{
    ctx::{Ctx, Params},
    html::*,
};

pub type Fields = BTreeMap<String, String>;

pub fn urlencode(s: &str) -> String {
    serde_urlencoded::to_string([("q", s)]).unwrap_or_default().trim_start_matches("q=").to_owned()
}

/// `<li id=ID class="bit-card CLASS">…</li>`
pub fn card(id: i64, class: &str, inner: &str) -> String {
    format!(r#"<li id="{id}" class="bit-card {class}">{inner}</li>"#)
}

pub struct Index<'a> {
    pub class: &'a str,
    pub title: &'a str,
    pub actions: String,
    pub cards: Vec<String>,
    pub empty: &'a str,
    pub tips: &'a [&'a str],
    pub popovers: String,
}

pub fn index_page(i: Index) -> String {
    let gallery = if i.cards.is_empty() {
        format!(r#"<div class="bit-gallery">{}</div>"#, empty(i.empty))
    } else {
        format!(r#"<ul class="bit-gallery">{}</ul>"#, i.cards.concat())
    };
    format!(
        r#"<section class="bit-page {}">{}{}{gallery}{}</section>"#,
        i.class,
        index_header(i.title, &i.actions),
        i.popovers,
        tooltips(i.tips)
    )
}

/// Respond with an index page, pushing `?query=` for htmx searches.
pub fn index_response(c: Ctx, p: &Params, path: &str, title: &str, body: String) -> Response {
    let q = p.query();
    let c = if c.search_source() && !q.is_empty() { c.push_url(&format!("{path}?query={}", urlencode(q))) } else { c };
    c.page(title, body)
}

/// `bit-page` wrapper for show/edit/new pages: breadcrumbs + `.bit-body` + tooltips.
pub fn body_page(class: &str, crumbs: &[(&str, Option<&str>)], inner: &str, tips: &[&str]) -> String {
    format!(r#"<section class="bit-page {class}">{}<div class="bit-body">{inner}</div>{}</section>"#, breadcrumbs(crumbs, None), tooltips(tips))
}

/// One labelled form control row.
pub fn field(errors: &Errors, key: &str, id: &str, label: &str, popover: Option<&str>, control: &str) -> String {
    form_field(key, errors, &(label_for(id, label, popover) + control))
}

pub fn field_checkbox(errors: &Errors, key: &str, id: &str, label: &str, popover: Option<&str>, checked: bool, name: &str) -> String {
    form_field(key, errors, &(label_for(id, label, popover) + &checkbox_switch(id, name, checked)))
}

/// Value of a re-rendered field: submitted (when present) else the record value.
pub fn val<'a>(fields: &'a Fields, key: &str, default: &'a str) -> &'a str {
    fields.get(key).map(String::as_str).unwrap_or(default)
}

pub fn fields_of(p: &Params, scope: &str) -> Fields {
    p.scope(scope)
}

pub fn bool_param(f: &Fields, key: &str) -> bool {
    matches!(f.get(key).map(String::as_str), Some("1" | "true" | "on"))
}

/// Validation helpers (dry-validation messages).
pub fn require(errors: &mut Errors, f: &Fields, key: &str) -> Option<String> {
    match f.get(key).map(|v| v.trim()).filter(|v| !v.is_empty()) {
        Some(v) => Some(v.to_owned()),
        None => {
            add_error(errors, key, "must be filled");
            None
        }
    }
}

pub fn require_int(errors: &mut Errors, f: &Fields, key: &str) -> Option<i64> {
    let v = require(errors, f, key)?;
    match v.parse::<i64>() {
        Ok(i) => Some(i),
        Err(_) => {
            add_error(errors, key, "must be an integer");
            None
        }
    }
}

/// `Select...`-prefixed options + selected id.
pub fn id_select(id: &str, name: &str, options: Vec<(i64, String)>, selected: &str) -> String {
    select(id, name, &options_from(options), selected, "")
}

pub fn pretty_json(v: &serde_json::Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

/// Text -> JSON object for `css`/`data`-style fields; `Err(msg)` when not a JSON object.
pub fn json_object(text: &str) -> Result<serde_json::Value, &'static str> {
    if text.trim().is_empty() {
        return Ok(serde_json::json!({}));
    }
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(v) if v.is_object() => Ok(v),
        _ => Err("must be a JSON object"),
    }
}

/// CodeMirror-backed textarea (`data-language` json|liquid).
pub fn editor(id: &str, name: &str, language: &str, value: &str, read_only: bool) -> String {
    let mode = if read_only { r#" data-mode="read""# } else { "" };
    format!(r#"<textarea id="{id}" name="{name}" class="bit-editor" data-language="{language}"{mode}>{}</textarea>"#, esc(value))
}

/// Labelled `<input>` row; ids are `<scope>_<key>`, names `<scope>[<key>]`, popover target = key.
#[allow(clippy::too_many_arguments)]
pub fn input_row(errors: &Errors, fields: &Fields, scope: &str, key: &str, label: &str, kind: &str, default: &str, extra: &str) -> String {
    let id = format!("{scope}_{key}");
    let v = val(fields, key, default);
    let control = format!(r#"<input type="{kind}" id="{id}" name="{scope}[{key}]" value="{}" class="value" {extra}>"#, esc(v));
    field(errors, key, &id, label, Some(key), &control)
}

/// Import popover (multipart zip upload). `extra` is rendered before the file input.
pub fn import_popover(c: &Ctx, path: &str, scope: &str, message: &str, extra: &str, cancel: &str) -> String {
    let form = format!(
        r#"<form action="{p}" method="post" enctype="multipart/form-data" class="bit-form">{}<p>{}</p>{extra}<input type="file" id="{scope}_attachment" name="{scope}[attachment]" class="value" accept="application/zip"><div class="form-actions"><input type="submit" value="Submit" class="bit-button-accept" hx-post="{p}" hx-encoding="multipart/form-data" hx-trigger="click" hx-target=".site-body" hx-select=".site-body" hx-disable="this">{}</div></form>"#,
        c.csrf_field(),
        esc(message),
        cancel_link(cancel),
        p = esc(path)
    );
    popover_content("import", "Import", &form)
}

/// Map the failing column of a UNIQUE violation to `{col: ["must be unique"]}`.
pub fn unique_errors(err: &sqlx::Error) -> Option<Errors> {
    let sqlx::Error::Database(d) = err else { return None };
    let rest = d.message().strip_prefix("UNIQUE constraint failed: ")?;
    let cols: Vec<&str> = rest.split(',').filter_map(|c| c.trim().rsplit('.').next()).collect();
    let col = cols.iter().find(|c| !c.ends_with("_id")).or(cols.first())?;
    Some(errors_one(col, "must be unique"))
}

/// Stored image URL of a screen, or the blank placeholder.
pub fn screen_uri(s: &crate::models::screen::Screen) -> String {
    s.image_id().map(|i| format!("/uploads/{i}")).unwrap_or_else(|| asset("blank.svg"))
}

/// Thumbnail + popover for a stored screen, falling back to the model's dimensions.
pub fn screen_thumb_for(s: &crate::models::screen::Screen, model_w: i64, model_h: i64) -> String {
    screen_thumb(s.id, &s.label, &screen_uri(s), s.image_width().unwrap_or(model_w), s.image_height().unwrap_or(model_h))
}
