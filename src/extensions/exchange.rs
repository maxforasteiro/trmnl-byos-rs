//! Exchanges: request building, polling and merging (Ruby `Extensions::Exchanges::{RequestBuilder,Refresher,Coalescer}`).

use anyhow::{Context, Result};
use serde_json::{Map, Value, json};

use super::{fetch, generate, port};
use crate::{
    models::{Attrs, attrs, extension::Extension, extension_exchange::ExtensionExchange, now},
    state::AppState,
};

/// Render every string leaf through Liquid; non-strings pass through.
pub fn render_value(v: &Value, ctx: &Value) -> Result<Value> {
    Ok(match v {
        Value::String(s) => Value::String(port::render_template(s, ctx)?),
        Value::Array(a) => Value::Array(a.iter().map(|x| render_value(x, ctx)).collect::<Result<_>>()?),
        Value::Object(m) => Value::Object(m.iter().map(|(k, x)| Ok((k.clone(), render_value(x, ctx)?))).collect::<Result<Map<_, _>>>()?),
        other => other.clone(),
    })
}

/// One request per whitespace-separated URI of the rendered template.
pub fn build_requests(ex: &ExtensionExchange, ctx: &Value) -> Result<Vec<fetch::Request>> {
    let headers = match render_value(&ex.headers, ctx)? {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    let body = render_value(&ex.body, ctx)?;
    let template = port::render_template(&ex.template, ctx)?;
    Ok(template.split_whitespace().map(|uri| fetch::Request { uri: uri.to_owned(), verb: ex.verb.clone(), headers: headers.clone(), body: body.clone() }).collect())
}

/// Poll all URIs of an exchange and persist `data`/`errors`/`refreshed_at`.
pub async fn refresh(state: &AppState, ex: &ExtensionExchange) -> Result<()> {
    let ext = Extension::find(&state.db, ex.extension_id).await?.with_context(|| format!("extension {} not found", ex.extension_id))?;
    let ctx = generate::context(state, &ext, None, None).await?;
    let requests = build_requests(ex, &ctx)?;
    let client = fetch::client(&state.config)?;
    let mut data = ex.data.0.as_object().cloned().unwrap_or_default();
    let mut errors = Map::new();
    let mut expires: Vec<String> = Vec::new();
    for (i, req) in requests.iter().enumerate() {
        let key = format!("source_{}", i + 1);
        match fetch::fetch(&client, req).await {
            Ok((v, exp)) => {
                expires.extend(exp.map(|e| e.format("%Y-%m-%d %H:%M:%S").to_string()));
                data.insert(key, v);
            }
            Err(e) => {
                tracing::warn!(uri = %e.uri, code = ?e.code, "exchange fetch failed: {}", e.body);
                errors.insert(key, e.to_json());
            }
        }
    }
    if !ext.honor_cache_headers {
        expires.clear();
    }
    let a: Attrs = attrs(json!({ "data": data, "errors": errors, "refreshed_at": now().format("%Y-%m-%d %H:%M:%S").to_string(), "expires": expires }));
    ExtensionExchange::update(&state.db, ex.id, &a).await?;
    Ok(())
}

pub async fn for_extension(state: &AppState, extension_id: i64) -> sqlx::Result<Vec<ExtensionExchange>> {
    sqlx::query_as("SELECT * FROM extension_exchange WHERE extension_id = ? ORDER BY id").bind(extension_id).fetch_all(&state.db).await
}

fn first_number(s: &str) -> u64 {
    let digits: String = s.chars().skip_while(|c| !c.is_ascii_digit()).take_while(char::is_ascii_digit).collect();
    digits.parse().unwrap_or(0)
}

/// Renumber `source_N` keys across exchanges: ex1 `{source_1,source_2}` + ex2 `{source_1}` -> `source_1..3`.
pub fn coalesce(exchanges: &[ExtensionExchange]) -> Map<String, Value> {
    let mut out = Map::new();
    let mut index = 1;
    for ex in exchanges {
        let Some(m) = ex.data.0.as_object() else { continue };
        let mut entries: Vec<(&String, &Value)> = m.iter().collect();
        entries.sort_by_key(|(k, _)| first_number(k));
        for (key, value) in entries {
            let renumbered = match key.find(|c: char| c.is_ascii_digit()) {
                Some(start) => {
                    let end = key[start..].find(|c: char| !c.is_ascii_digit()).map_or(key.len(), |n| start + n);
                    format!("{}{}{}", &key[..start], index, &key[end..])
                }
                None => key.clone(),
            };
            out.insert(renumbered, value.clone());
            index += 1;
        }
    }
    out
}

/// larapaper `IDX_n` payload (0-based, across all exchanges): arrays are wrapped as `{"data": [...]}`, failed sources
/// become `{"error": "Failed to fetch data"}`. One source is unwrapped, several are returned as `{IDX_0, IDX_1, ...}`.
pub fn idx_view(exchanges: &[ExtensionExchange]) -> Value {
    let mut out = Map::new();
    for ex in exchanges {
        let (data, errors) = (ex.data.0.as_object().cloned().unwrap_or_default(), ex.errors.0.as_object().cloned().unwrap_or_default());
        let mut keys: Vec<&String> = data.keys().chain(errors.keys()).collect();
        keys.sort_by_key(|k| first_number(k));
        keys.dedup();
        for k in keys {
            let v = match (errors.get(k), data.get(k)) {
                (Some(_), _) | (None, None) => json!({ "error": "Failed to fetch data" }),
                (None, Some(Value::Array(a))) => json!({ "data": a }),
                (None, Some(v)) => v.clone(),
            };
            out.insert(format!("IDX_{}", out.len()), v);
        }
    }
    if out.len() == 1 { out.into_iter().next().map_or(Value::Null, |(_, v)| v) } else { Value::Object(out) }
}

fn pretty_json(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

/// `curl` command for an exchange (Ruby `Extensions::Curler`); empty body/headers are omitted.
pub fn curl(ex: &ExtensionExchange) -> String {
    let mut lines = vec![if ex.verb.eq_ignore_ascii_case("get") { format!("curl {}", ex.template) } else { format!("curl --request {} {}", ex.verb.to_uppercase(), ex.template) }];
    if let Some(h) = ex.headers.as_object() {
        lines.extend(h.iter().map(|(k, v)| format!("--header '{}: {}'", k.to_lowercase(), v.as_str().map_or_else(|| v.to_string(), str::to_owned))));
    }
    let empty = match &ex.body.0 {
        Value::Null => true,
        Value::Array(a) => a.is_empty(),
        Value::Object(m) => m.is_empty(),
        _ => false,
    };
    if !empty {
        lines.push(format!("--data $'{}'", pretty_json(&ex.body)));
    }
    lines.join(" \\\n     ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::types::Json;

    fn ex(data: Value) -> ExtensionExchange {
        let n = chrono::Utc::now().naive_utc();
        ExtensionExchange {
            id: 1,
            extension_id: 1,
            headers: Json(json!({"Accept": "application/json"})),
            verb: "post".into(),
            template: "https://x.test/a".into(),
            body: Json(json!({"a": 1})),
            data: Json(data),
            errors: Json(json!({})),
            refreshed_at: None,
            expires: Json(vec![]),
            created_at: n,
            updated_at: n,
        }
    }

    #[test]
    fn coalesce_renumbers_across_exchanges() {
        let out = coalesce(&[ex(json!({"source_1": "a", "source_2": "b"})), ex(json!({"source_1": "c"}))]);
        assert_eq!(Value::Object(out), json!({"source_1": "a", "source_2": "b", "source_3": "c"}));
    }

    #[test]
    fn idx_shape() {
        let mut bad = ex(json!({"source_1": "a"}));
        bad.errors = Json(json!({"source_2": {"code": 500}}));
        let v = idx_view(&[bad, ex(json!({"source_1": [1], "source_2": {"k": 1}}))]);
        assert_eq!(v, json!({"IDX_0": "a", "IDX_1": {"error": "Failed to fetch data"}, "IDX_2": {"data": [1]}, "IDX_3": {"k": 1}}));
        assert_eq!(idx_view(&[ex(json!({"source_1": [1]}))]), json!({"data": [1]}));
    }

    #[test]
    fn curl_shape() {
        assert_eq!(curl(&ex(json!({}))), "curl --request POST https://x.test/a \\\n     --header 'accept: application/json' \\\n     --data $'{\n  \"a\": 1\n}'");
    }

    #[test]
    fn requests_split_and_render() {
        let mut e = ex(json!({}));
        e.template = "https://x.test/{{ extension.label }} https://y.test".into();
        let r = build_requests(&e, &json!({"extension": {"label": "L"}})).unwrap();
        assert_eq!(r.iter().map(|r| r.uri.as_str()).collect::<Vec<_>>(), ["https://x.test/L", "https://y.test"]);
    }
}
