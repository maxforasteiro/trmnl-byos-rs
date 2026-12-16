//! Extension exchanges (docs/spec/web.md §14 Exchanges).

use axum::extract::Path;
use serde_json::{Value, json};

use super::find as find_extension;
use crate::{
    extensions::{exchange, generate},
    jobs::kind,
    models::{Attrs, extension::Extension, extension_exchange::ExtensionExchange},
    web::{
        ctx::{Ctx, Params, R, Web, WebErr, id},
        html::*,
        page::*,
    },
};

async fn find_exchange(c: &Ctx, ext: &Extension, id_s: &str) -> Result<ExtensionExchange, WebErr> {
    ExtensionExchange::find(&c.state.db, id(id_s)?).await?.filter(|e| e.extension_id == ext.id).ok_or_else(WebErr::not_found)
}

fn trim50(s: &str) -> String {
    if s.chars().count() > 50 { format!("{}...", s.chars().take(47).collect::<String>()) } else { s.to_owned() }
}

fn is_blank(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Array(a) => a.is_empty(),
        Value::Object(m) => m.is_empty(),
        _ => false,
    }
}

fn status_pill(ex: &ExtensionExchange) -> String {
    if is_blank(&ex.errors.0) { pill("bit-pill-active", "Success") } else { pill("bit-pill-alert", "Failure") }
}

async fn requests(c: &Ctx, ext: &Extension, ex: &ExtensionExchange) -> Vec<String> {
    let Ok(ctx) = generate::context(&c.state, ext, None, None).await else { return vec![] };
    exchange::build_requests(ex, &ctx).map(|r| r.into_iter().map(|q| q.uri).collect()).unwrap_or_default()
}

pub async fn index(w: Web, Path(eid): Path<String>) -> R {
    let ext = find_extension(&w, &eid).await?;
    let list = exchange::for_extension(&w.state, ext.id).await?;
    let content = if list.is_empty() {
        format!(r#"<div class="bit-gallery">{}</div>"#, empty("No exchanges found."))
    } else {
        let mut rows = String::new();
        for ex in &list {
            let reqs: String = requests(&w, &ext, ex).await.iter().map(|r| format!("<li>{}</li>", esc(&trim50(r)))).collect();
            let curl_body = format!("<p>The following are the fully rendered <code>curl</code> requests:</p><pre>{}</pre>", esc(&exchange::curl(ex)));
            let curl = popover_trigger(Some("curl"), &format!("curl-{}", ex.id), "eye", 25, 25)
                + &format!(
                    r#"<dialog id="popover-curl-{0}" class="bit-popover-content bit-text-left" popover="auto"><button type="button" class="close" popovertarget="popover-curl-{0}" popovertargetaction="hide" aria-label="Close dialog"><span aria-hidden="true">&times;</span><span class="screen_reader">Close</span></button><h1 class="label">Curl</h1>{curl_body}</dialog>"#,
                    ex.id
                );
            rows.push_str(&format!(
                r#"<tr><td class="bit-text-left"><ul>{reqs}</ul></td><td>{}</td><td>{}</td><td class="bit-actions">{curl}{}{}</td></tr>"#,
                status_pill(ex),
                ex.refreshed_at.map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default(),
                action_edit(&format!("/extensions/{}/exchanges/{}/edit", ext.id, ex.id)),
                Delete::new(w.csrf(), &format!("/extensions/{}/exchanges/{}", ext.id, ex.id), "exchange").target("closest tr").render(),
            ));
        }
        format!(
            r#"<table id="records"><thead><tr><th scope="col">Requests</th><th scope="col">Status</th><th scope="col">Refreshed</th><th scope="col">Actions</th></tr></thead><tbody>{rows}</tbody></table>"#
        )
    };
    let body = format!(
        r#"<section class="bit-page">{}{content}{}</section>"#,
        breadcrumbs(
            &[("Extensions", Some("/extensions")), (&ext.label, Some(&format!("/extensions/{}/edit", ext.id))), ("Exchanges", None)],
            Some(&action_new(&format!("/extensions/{}/exchanges/new", ext.id)))
        ),
        tooltips(&["New", "Curl", "Edit", "Delete"])
    );
    Ok(w.0.page("Extensions Exchanges", body))
}

fn defaults(ex: Option<&ExtensionExchange>) -> Fields {
    match ex {
        Some(e) => Fields::from([
            ("headers".into(), pretty_json(&e.headers.0)),
            ("verb".into(), e.verb.clone()),
            ("template".into(), e.template.clone()),
            ("body".into(), pretty_json(&e.body.0)),
            ("data".into(), pretty_json(&e.data.0)),
            ("errors".into(), pretty_json(&e.errors.0)),
        ]),
        None => Fields::from([("verb".into(), "get".into())]),
    }
}

fn form_page(c: &Ctx, ext: &Extension, ex: Option<&ExtensionExchange>, f: &Fields, errors: &Errors) -> String {
    let v = |k: &str| val(f, k, "").to_owned();
    let (title, action, method) = match ex {
        Some(e) => ("Edit Exchange", format!("/extensions/{}/exchanges/{}", ext.id, e.id), Some("put")),
        None => ("New Exchange", format!("/extensions/{}/exchanges", ext.id), None),
    };
    let status = ex.map(status_pill).unwrap_or_default();
    let fields = format!(
        r#"{}<div class="bit-toggle-field" x-data="{{verb: '{}'}}"><h2 class="bit-toggle-label">Verb</h2>{}<p class="help" x-show="verb === 'get'">Make a HTTP GET exchange.</p><p class="help" x-show="verb === 'post'">Make a HTTP POST exchange.</p></div>{}{}<fieldset class="column" x-data="{{response: 'data'}}"><div class="bit-toggle-field">{}<p class="help" x-show="response === 'data'">The last successful response. Only updated when there are no errors.</p><p class="help" x-show="response === 'errors'">The errors (if any) associated with the last request.</p></div>{}{}</fieldset>{}"#,
        field(errors, "headers", "exchange_headers", "Headers", Some("headers"), &editor("exchange_headers", "exchange[headers]", "json", &v("headers"), false)),
        esc(&v("verb")),
        toggle_radios("exchange[verb]", "verb", &[("GET", "get"), ("POST", "post")]),
        field(errors, "template", "exchange_template", "Template", Some("template"), &editor("exchange_template", "exchange[template]", "liquid", &v("template"), false)),
        field(errors, "body", "exchange_body", "Body", Some("body"), &editor("exchange_body", "exchange[body]", "json", &v("body"), false)),
        toggle_radios("response", "response", &[("Data", "data"), ("Errors", "errors")]),
        form_field_attrs("data", errors, r#" x-show="response === 'data'""#, &editor("exchange_data", "exchange[data]", "json", &v("data"), true)),
        form_field_attrs("errors", errors, r#" x-show="response === 'errors'""#, &editor("exchange_errors", "", "json", &v("errors"), true)),
        all_popovers("extensions/exchanges"),
    );
    let form = format!(
        r#"<form action="{action}" method="post" class="bit-card bit-form"><h1 class="label">{title}</h1>{status}{}{fields}<div class="form-actions">{}{}</div></form>"#,
        c.form_fields(method),
        plain_save(),
        cancel_link(&format!("/extensions/{}/exchanges", ext.id)),
    );
    let ext_edit = format!("/extensions/{}/edit", ext.id);
    let idx = format!("/extensions/{}/exchanges", ext.id);
    body_page("", &[("Extensions", Some("/extensions")), (&ext.label, Some(&ext_edit)), ("Exchanges", Some(&idx)), (if ex.is_some() { "Edit" } else { "New" }, None)], &form, &["Info"])
}

pub async fn new(w: Web, Path(eid): Path<String>) -> R {
    let ext = find_extension(&w, &eid).await?;
    let body = form_page(&w, &ext, None, &defaults(None), &Errors::new());
    Ok(w.0.page("New Exchange", body))
}

pub async fn edit(w: Web, Path((eid, xid)): Path<(String, String)>) -> R {
    let ext = find_extension(&w, &eid).await?;
    let ex = find_exchange(&w, &ext, &xid).await?;
    let body = form_page(&w, &ext, Some(&ex), &defaults(Some(&ex)), &Errors::new());
    Ok(w.0.page("Edit Exchange", body))
}

fn parse(f: &Fields) -> Result<Attrs, Errors> {
    let mut e = Errors::new();
    let mut a = Attrs::new();
    for k in ["headers", "body"] {
        match json_object(f.get(k).map(String::as_str).unwrap_or("")) {
            Ok(v) => {
                a.insert(k.into(), v);
            }
            Err(m) => add_error(&mut e, k, m),
        }
    }
    if let Some(t) = require(&mut e, f, "template") {
        a.insert("template".into(), t.into());
    }
    a.insert("verb".into(), f.get("verb").map(|v| v.trim()).filter(|v| !v.is_empty()).unwrap_or("get").to_owned().into());
    if e.is_empty() { Ok(a) } else { Err(e) }
}

pub async fn create(w: Web, Path(eid): Path<String>, p: Params) -> R {
    let mut c = w.0;
    let ext = find_extension(&c, &eid).await?;
    let f = fields_of(&p, "exchange");
    match parse(&f) {
        Ok(mut a) => {
            a.insert("extension_id".into(), ext.id.into());
            let ex = ExtensionExchange::create(&c.state.db, &a).await?;
            c.state.jobs.enqueue(kind::EXCHANGE_REFRESH, json!([ex.id])).await?;
            Ok(c.redirect(&format!("/extensions/{}/exchanges", ext.id)))
        }
        Err(errors) => {
            c.flash_now_alert(detail("Exchange ", &errors));
            let body = form_page(&c, &ext, None, &f, &errors);
            Ok(c.page("New Exchange", body))
        }
    }
}

pub async fn update(w: Web, Path((eid, xid)): Path<(String, String)>, p: Params) -> R {
    let mut c = w.0;
    let ext = find_extension(&c, &eid).await?;
    let ex = find_exchange(&c, &ext, &xid).await?;
    let f = fields_of(&p, "exchange");
    match parse(&f) {
        Ok(a) => {
            ExtensionExchange::update(&c.state.db, ex.id, &a).await?;
            c.state.jobs.enqueue(kind::EXCHANGE_REFRESH, json!([ex.id])).await?;
            Ok(c.redirect(&format!("/extensions/{}/exchanges", ext.id)))
        }
        Err(errors) => {
            c.flash_now_alert(detail("Exchange ", &errors));
            let mut merged = defaults(Some(&ex));
            merged.extend(f);
            let body = form_page(&c, &ext, Some(&ex), &merged, &errors);
            Ok(c.page("Edit Exchange", body))
        }
    }
}

pub async fn delete(w: Web, Path((eid, xid)): Path<(String, String)>) -> R {
    let ext = find_extension(&w, &eid).await?;
    let ex = find_exchange(&w, &ext, &xid).await?;
    ExtensionExchange::delete(&w.state.db, ex.id).await?;
    Ok(w.0.empty())
}
