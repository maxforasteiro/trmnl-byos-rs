//! HTML building helpers mirroring the Ruby shared partials (docs/spec/web.md §3.4–3.5).
//! Everything returns `String`; user data MUST go through `esc`.

use std::{collections::BTreeMap, fmt::Write};

use chrono::{NaiveDateTime, NaiveTime};

use super::popovers_data::POPOVERS;

pub type Errors = BTreeMap<String, Vec<String>>;

pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

pub fn asset(path: &str) -> String {
    format!("/assets/{path}")
}

pub fn snake(label: &str) -> String {
    label.trim().to_lowercase().replace(' ', "_")
}

/// `a`, `a and b`, `a, b, and c`.
pub fn sentence(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [init @ .., last] => format!("{}, and {last}", init.join(", ")),
    }
}

pub fn errors_one(key: &str, msg: &str) -> Errors {
    let mut e = Errors::new();
    e.entry(key.to_owned()).or_default().push(msg.to_owned());
    e
}

pub fn add_error(e: &mut Errors, key: &str, msg: &str) {
    e.entry(key.to_owned()).or_default().push(msg.to_owned());
}

/// `Detailer` format: `<prefix><key> <messages as sentence>, key2 msgs.`
pub fn detail(prefix: &str, errors: &Errors) -> String {
    let parts: Vec<String> = errors.iter().map(|(k, v)| format!("{k} {}", sentence(v))).collect();
    format!("{prefix}{}.", parts.join(", "))
}

// ---- value formatting (§3.5) ----

pub fn human_at(t: Option<NaiveDateTime>) -> String {
    t.map(|t| t.format("%B %d %Y at %I:%M %p").to_string()).unwrap_or_default()
}

pub fn human_time(t: Option<NaiveTime>) -> String {
    t.map(|t| t.format("%I:%M %p").to_string()).unwrap_or_default()
}

pub fn size(bytes: i64) -> String {
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < 4 {
        v /= 1024.0;
        unit += 1;
    }
    format!("{:?} {}", (v * 100.0).round() / 100.0, ["B", "KB", "MB", "GB", "TB"][unit])
}

pub fn pluralize(word: &str, suffix: &str, count: usize) -> String {
    if count == 1 { format!("{count} {word}") } else { format!("{count} {word}{suffix}") }
}

pub fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

pub fn boolean(b: bool) -> String {
    if b { r#"<span class="bit-text-green">true</span>"#.into() } else { r#"<span class="bit-text-red">false</span>"#.into() }
}

// ---- icons, tooltips, popovers ----

pub fn icon(name: &str, alt: &str, w: u32, h: u32) -> String {
    format!(r#"<img src="{}" alt="{}" class="icon" width="{w}" height="{h}">"#, asset(&format!("icons/{name}.svg")), esc(alt))
}

pub fn tooltip(label: &str) -> String {
    tooltip_id(label, &snake(label))
}

pub fn tooltip_id(label: &str, id: &str) -> String {
    format!(r#"<div id="tooltip-action-{id}" class="bit-tooltip-action" popover="hint">{}</div>"#, esc(label))
}

pub fn tooltips(labels: &[&str]) -> String {
    labels.iter().map(|l| tooltip(l)).collect()
}

/// `popover_trigger_button`: info-style icon button opening `popover-{target}`.
pub fn popover_trigger(tip: Option<&str>, target: &str, icon_name: &str, w: u32, h: u32) -> String {
    let interest = tip.map(|t| format!(r#" interestfor="tooltip-action-{t}""#)).unwrap_or_default();
    format!(
        r#"<button type="button" class="bit-popover-trigger"{interest} popovertarget="popover-{target}"><img src="{}" class="icon" width="{w}" height="{h}" loading="lazy"></button>"#,
        asset(&format!("icons/{icon_name}.svg"))
    )
}

/// Info trigger used next to titles and `dt` keys.
pub fn info_trigger(target: &str, size: u32) -> String {
    popover_trigger(Some("info"), target, "info", size, size)
}

/// Popover trigger with custom classes and inner content (screen thumbnail / text button).
pub fn popover_trigger_with(classes: &str, tip: Option<&str>, target: &str, inner: &str) -> String {
    let interest = tip.map(|t| format!(r#" interestfor="tooltip-action-{t}""#)).unwrap_or_default();
    format!(r#"<button type="button" class="{classes}"{interest} popovertarget="popover-{target}">{inner}</button>"#)
}

/// `popover_default_content`.
pub fn popover_content(name: &str, label: &str, body: &str) -> String {
    format!(
        r#"<dialog id="popover-{name}" class="bit-popover-content" popover="auto"><button type="button" class="close" popovertarget="popover-{name}" popovertargetaction="hide" aria-label="Close dialog"><span aria-hidden="true">&times;</span><span class="screen_reader">Close</span></button><h1 class="label">{}</h1>{body}</dialog>"#,
        esc(label)
    )
}

/// A popover whose copy lives in `templates/popovers/<stem>/<name>.html` (generated from the Ruby ERB).
/// `stem` is either the template (`devices/index`, `dashboard/popovers`) or an area (`devices` => `devices/shared/popovers`).
pub fn popover(stem: &str, name: &str) -> String {
    let shared = format!("{stem}/shared/popovers/{name}");
    match POPOVERS.iter().find(|(t, n, _, _)| (*t == stem && *n == name) || *t == shared) {
        Some((_, n, label, body)) => popover_content(n, label, body),
        None => String::new(),
    }
}

/// Several popovers of one stem at once.
pub fn popovers(stem: &str, names: &[&str]) -> String {
    names.iter().map(|n| popover(stem, n)).collect()
}

/// Every `<area>/shared/popovers/*` popover (what `_all.html.erb` renders).
pub fn all_popovers(area: &str) -> String {
    let prefix = format!("{area}/shared/popovers/");
    POPOVERS.iter().filter(|(t, _, _, _)| t.starts_with(&prefix)).map(|(_, n, l, b)| popover_content(n, l, b)).collect()
}

pub fn screen_popover(id: i64, label: &str, uri: &str, w: i64, h: i64) -> String {
    format!(
        r#"<dialog id="popover-screen-{id}" class="bit-popover-content bit-popover-screen" popover="auto"><figure><img src="{}" alt="{}" width="{w}" height="{h}" loading="lazy"><figcaption>{}</figcaption></figure></dialog>"#,
        esc(uri),
        esc(label),
        esc(label)
    )
}

pub fn screen_img(uri: &str) -> String {
    format!(r#"<img src="{}" alt="Screen" class="screen" width="250" height="150" loading="lazy">"#, esc(uri))
}

/// Thumbnail button (opens the screen popover) + the popover itself.
pub fn screen_thumb(id: i64, label: &str, uri: &str, w: i64, h: i64) -> String {
    popover_trigger_with("bit-popover-trigger", None, &format!("screen-{id}"), &screen_img(uri)) + &screen_popover(id, label, uri, w, h)
}

pub fn empty(message: &str) -> String {
    format!(
        r#"<div class="bit-empty"><span class="icon"><img src="{}" width="150" height="150"></span><p class="message">{}</p></div>"#,
        asset("icons/lotus_flower.svg"),
        esc(message)
    )
}

// ---- links / actions (§3.4 Actions) ----

fn htmx_link(path: &str, icon_name: &str, tip: &str, alt: &str) -> String {
    format!(
        r#"<a href="{p}" class="action bit-tooltip-trigger" interestfor="tooltip-action-{tip}" hx-get="{p}" hx-target="closest .bit-page" hx-push-url="true">{}</a>"#,
        icon(icon_name, alt, 25, 25),
        p = esc(path)
    )
}

pub fn action_view(path: &str) -> String {
    htmx_link(path, "eye", "view", "View")
}

pub fn action_edit(path: &str) -> String {
    htmx_link(path, "edit", "edit", "Edit")
}

/// Edit link that is a plain page load (extensions).
pub fn action_plain(path: &str, icon_name: &str, tip: &str, alt: &str) -> String {
    format!(r#"<a href="{}" class="action bit-tooltip-trigger" interestfor="tooltip-action-{tip}">{}</a>"#, esc(path), icon(icon_name, alt, 25, 25))
}

pub fn action_logs(path: &str) -> String {
    action_plain(path, "log", "logs", "Logs")
}

pub fn action_clone(path: &str) -> String {
    action_plain(path, "clone", "clone", "Clone")
}

pub fn action_play(path: &str) -> String {
    action_plain(path, "play", "play", "Play")
}

pub fn action_download(path: &str, name: &str) -> String {
    format!(
        r#"<a href="{}" class="action bit-tooltip-trigger" interestfor="tooltip-action-download" download="{}">{}</a>"#,
        esc(path),
        esc(name),
        icon("download", "Download", 25, 25)
    )
}

pub fn action_mirror(path: &str) -> String {
    htmx_link(path, "mirror", "mirror", "Mirror")
}

pub fn action_new(path: &str) -> String {
    format!(
        r#"<a href="{p}" class="bit-button-new bit-tooltip-trigger" interestfor="tooltip-action-new" hx-get="{p}" hx-trigger="click, keyup[ctrlKey&&key=='n'] from:body" hx-target="closest .bit-page" hx-push-url="true">{}</a>"#,
        icon("plus", "New", 25, 25),
        p = esc(path)
    )
}

pub fn hidden(name: &str, value: &str) -> String {
    format!(r#"<input type="hidden" name="{}" value="{}">"#, esc(name), esc(value))
}

pub struct Delete<'a> {
    pub csrf: &'a str,
    pub path: &'a str,
    pub subject: &'a str,
    pub target: &'a str,
    pub label: Option<&'a str>,
    pub class: &'a str,
    pub confirm: Option<String>,
    pub swap: &'a str,
}

impl<'a> Delete<'a> {
    pub fn new(csrf: &'a str, path: &'a str, subject: &'a str) -> Self {
        Self { csrf, path, subject, target: "closest .bit-card", label: None, class: "action bit-button-delete bit-tooltip-action-trigger", confirm: None, swap: "swap:0.3s" }
    }

    pub fn target(mut self, t: &'a str) -> Self {
        self.target = t;
        self
    }

    pub fn render(self) -> String {
        let confirm = self.confirm.unwrap_or_else(|| format!("Are you sure you want to delete this {}?", self.subject));
        let inner = match self.label {
            Some(l) => esc(l),
            None => icon("trash", "Delete", 25, 25),
        };
        format!(
            r#"<form action="{p}" method="post" hx-delete="{p}" hx-confirm="{}" hx-target="{}" hx-swap="{}">{}{}<button type="submit" class="{}" interestfor="tooltip-action-delete">{inner}</button></form>"#,
            esc(&confirm),
            self.target,
            self.swap,
            hidden("_method", "delete"),
            hidden("_csrf_token", self.csrf),
            self.class,
            p = esc(self.path)
        )
    }
}

pub fn action_delete(csrf: &str, path: &str, subject: &str) -> String {
    Delete::new(csrf, path, subject).render()
}

/// "Delete All" style button (bulk deletes).
pub fn delete_all(csrf: &str, path: &str, confirm: &str, target: &str) -> String {
    let mut d = Delete::new(csrf, path, "");
    d.label = Some("Delete All");
    d.class = "bit-button-delete";
    d.confirm = Some(confirm.to_owned());
    d.target = target;
    d.swap = "outerHTML";
    d.render()
}

/// Search box. `select`/`target` default to the gallery; logs use `.bit-container`.
pub fn search(path: &str, query: &str, select: &str, target: &str) -> String {
    let p = esc(path);
    format!(
        r#"<search><form action="{p}" method="get" class="bit-form"><div class="input-group"><input id="search" name="query" class="value value-cap" tabindex="1" value="{}" hx-get="{p}" hx-trigger="search, keyup delay:200ms changed" hx-select="{select}" hx-target="{target}" hx-push-url="true" hx-indicator=".bit-loader"><a href="{p}" class="action bit-tooltip-trigger" tabindex="2" interestfor="tooltip-action-clear">{}</a><button type="submit" class="action-end bit-tooltip-trigger" tabindex="3" interestfor="tooltip-action-search">{}</button></div></form><div class="bit-loader htmx-indicator"></div></search>"#,
        esc(query),
        icon("cancel", "Clear", 25, 25),
        icon("search", "Search", 25, 25)
    )
}

pub fn search_gallery(path: &str, query: &str) -> String {
    search(path, query, ".bit-gallery", "next .bit-gallery")
}

/// `(label, Some(href))` links then the current page's label.
pub fn breadcrumbs(items: &[(&str, Option<&str>)], actions: Option<&str>) -> String {
    let mut o = String::from(r#"<header class="bit-header"><ul class="bit-breadcrumbs">"#);
    for (label, href) in items {
        match href {
            Some(h) => write!(o, r#"<li class="bit-breadcrumb"><a class="link" href="{}">{}</a></li>"#, esc(h), esc(label)).unwrap(),
            None => write!(o, r#"<li class="bit-breadcrumb">{}</li>"#, esc(label)).unwrap(),
        }
    }
    o.push_str("</ul>");
    if let Some(a) = actions {
        write!(o, r#"<div class="bit-actions">{a}</div>"#).unwrap();
    }
    o.push_str("</header>");
    o
}

/// Index page header: title, info popover trigger, actions.
pub fn index_header(title: &str, actions: &str) -> String {
    format!(
        r#"<header class="bit-header"><h1 class="label">{}{}</h1><div class="bit-actions">{actions}</div></header>"#,
        esc(title),
        info_trigger("overview", 20)
    )
}

/// Form-field wrapper (`scope :form_field`).
pub fn form_field(key: &str, errors: &Errors, inner: &str) -> String {
    form_field_attrs(key, errors, "", inner)
}

pub fn form_field_attrs(key: &str, errors: &Errors, attrs: &str, inner: &str) -> String {
    match errors.get(key).filter(|v| !v.is_empty()) {
        Some(v) => format!(r#"<div class="form-field error"{attrs}>{inner}<em class="message">{}</em></div>"#, esc(&sentence(v))),
        None => format!(r#"<div class="form-field"{attrs}>{inner}</div>"#),
    }
}

pub fn label_for(id: &str, text: &str, popover_target: Option<&str>) -> String {
    let trig = popover_target.map(|t| info_trigger(t, 15)).unwrap_or_default();
    format!(r#"<label class="key" for="{id}">{}{trig}</label>"#, esc(text))
}

pub fn text_input(id: &str, name: &str, value: &str, extra: &str) -> String {
    format!(r#"<input type="text" id="{id}" name="{name}" value="{}" class="value" {extra}>"#, esc(value))
}

pub fn select(id: &str, name: &str, options: &[(String, String)], selected: &str, extra: &str) -> String {
    let mut o = format!(r#"<select id="{id}" name="{name}" class="value" {extra}>"#);
    let mut found = false;
    for (label, value) in options {
        let sel = if value == selected && !found {
            found = true;
            " selected"
        } else {
            ""
        };
        write!(o, r#"<option value="{}"{sel}>{}</option>"#, esc(value), esc(label)).unwrap();
    }
    o.push_str("</select>");
    o
}

/// `[["Select...", ""], ...]` prefix.
pub fn with_blank(mut opts: Vec<(String, String)>, blank: &str) -> Vec<(String, String)> {
    opts.insert(0, (blank.to_owned(), String::new()));
    opts
}

pub fn checkbox_switch(id: &str, name: &str, checked: bool) -> String {
    format!(
        r#"<input type="hidden" name="{name}" value="0"><input type="checkbox" id="{id}" name="{name}" value="1" class="checkbox" switch{}>"#,
        if checked { " checked" } else { "" }
    )
}

pub fn visibility_button() -> &'static str {
    r#"<button type="button" class="action-end" x-on:click="show = !show"><img src="/assets/icons/eye.svg" alt="Show" width="25" height="25" x-show="!show"><img src="/assets/icons/eye-disabled.svg" alt="Hide" width="25" height="25" x-show="show"></button>"#
}

/// Secret (password style) text input with eye toggle.
pub fn secret_input(id: &str, name: &str, value: &str) -> String {
    format!(
        r#"<div class="input-group" x-data="{{ show: false }}"><input id="{id}" name="{name}" value="{}" x-bind:type="show ? 'text' : 'password'" class="value value-cap" autocomplete="off">{}</div>"#,
        esc(value),
        visibility_button()
    )
}

pub fn toggle_radios(name: &str, model: &str, options: &[(&str, &str)]) -> String {
    let mut o = String::from(r#"<div class="bit-toggle-bar">"#);
    for (label, value) in options {
        write!(o, r#"<label class="bit-toggle-button"><input type="radio" name="{name}" value="{value}" class="bit-toggle-input" x-model="{model}"><span class="bit-toggle-text">{}</span></label>"#, esc(label)).unwrap();
    }
    o.push_str("</div>");
    o
}

pub fn toggle_checks(name: &str, options: &[(&str, &str)], checked: &[String]) -> String {
    let mut o = String::from(r#"<div class="bit-toggle-bar">"#);
    for (label, value) in options {
        let c = if checked.iter().any(|v| v == value) { " checked" } else { "" };
        write!(o, r#"<label class="bit-toggle-button"><input type="checkbox" name="{name}[]" value="{value}" class="bit-toggle-input"{c}><span class="bit-toggle-text">{}</span></label>"#, esc(label)).unwrap();
    }
    o.push_str("</div>");
    o
}

/// Definition-list row with optional popover trigger on the key.
pub fn dl_row(key: &str, popover_target: Option<&str>, value_html: &str) -> String {
    dl_row_class(key, popover_target, "value", value_html)
}

pub fn dl_row_class(key: &str, popover_target: Option<&str>, class: &str, value_html: &str) -> String {
    let trig = popover_target.map(|t| info_trigger(t, 15)).unwrap_or_default();
    format!(r#"<dt class="key">{}{trig}</dt><dd class="{class}">{value_html}</dd>"#, esc(key))
}

pub fn dl(rows: &str) -> String {
    format!(r#"<dl class="bit-definition-list">{rows}</dl>"#)
}

pub fn pill(class: &str, text: &str) -> String {
    format!(r#"<span class="bit-pill {class}">{}</span>"#, esc(text))
}

/// `Form` save button with htmx (post/put) + ctrl+s.
pub fn save_button(method: &str, path: &str) -> String {
    format!(
        r#"<input type="submit" value="Save" class="bit-button-accept" hx-{method}="{}" hx-trigger="click, keyup[ctrlKey&&key=='s'] from:body" hx-target="closest .bit-page" hx-disable="this" hx-push-url="true">"#,
        esc(path)
    )
}

pub fn plain_save() -> &'static str {
    r#"<input type="submit" value="Save" class="bit-button-accept">"#
}

pub fn cancel_link(path: &str) -> String {
    format!(r#"<a href="{}" class="bit-button-decline">Cancel</a>"#, esc(path))
}

/// Cancel that returns to the show page via htmx (edit forms).
pub fn cancel_htmx(path: &str) -> String {
    format!(
        r#"<a href="{p}" class="bit-button-decline" hx-get="{p}" hx-trigger="click" hx-target="closest .bit-page" hx-push-url="true">Cancel</a>"#,
        p = esc(path)
    )
}

/// `<title>` tag emitted at the top of htmx fragments (the full layout has its own).
pub fn page_title(text: &str) -> String {
    format!("<title>{} | Terminus</title>", esc(text))
}

/// `Select...`-prefixed `(label, id)` options from `(id, label)` records.
pub fn options_from<I: IntoIterator<Item = (i64, String)>>(items: I) -> Vec<(String, String)> {
    with_blank(items.into_iter().map(|(id, l)| (l, id.to_string())).collect(), "Select...")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatting() {
        assert_eq!(sentence(&["a".into(), "b".into(), "c".into()]), "a, b, and c");
        assert_eq!(size(512), "512.0 B");
        assert_eq!(size(1536), "1.5 KB");
        assert_eq!(pluralize("model", "s", 1), "1 model");
        assert_eq!(pluralize("model", "s", 3), "3 models");
        assert_eq!(esc("<a href=\"x\">&'"), "&lt;a href=&quot;x&quot;&gt;&amp;&#39;");
    }

    #[test]
    fn popover_lookup() {
        assert!(popover("devices", "api_key").contains("popover-api_key"));
        assert!(popover("devices/index", "overview").contains("popover-overview"));
        assert!(popover("devices", "nope").is_empty());
    }
}
