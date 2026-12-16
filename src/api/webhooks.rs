//! Public, uuid-scoped extension webhook (larapaper `PluginWebhookController`): `GET|POST /api/webhooks/{token}`.

use axum::{
    Json,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State},
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};

use crate::{
    jobs::kind,
    models::{attrs, extension::Extension},
    state::AppState,
};

/// Larapaper: Livewire payload limit (5 MiB) minus 512 bytes of headroom.
pub const MAX_PAYLOAD_BYTES: usize = 5 * 1024 * 1024 - 512;

pub fn route() -> axum::routing::MethodRouter<AppState> {
    any(handle).layer(DefaultBodyLimit::max(MAX_PAYLOAD_BYTES * 2))
}

fn err(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

fn is_assoc(v: &Value) -> bool {
    v.is_object()
}

/// `deep_merge`: objects merge recursively, everything else is replaced.
pub fn deep_merge(current: &Value, incoming: &Value) -> Value {
    let (Some(cur), Some(inc)) = (current.as_object(), incoming.as_object()) else { return incoming.clone() };
    let mut out = cur.clone();
    for (k, v) in inc {
        let merged = match out.get(k) {
            Some(c) if is_assoc(c) && is_assoc(v) => deep_merge(c, v),
            _ => v.clone(),
        };
        out.insert(k.clone(), merged);
    }
    Value::Object(out)
}

/// `stream`: incoming arrays are appended to the existing arrays, keeping the last `limit` entries.
pub fn stream_merge(current: &Value, incoming: &Value, limit: Option<usize>) -> Value {
    let Some(inc) = incoming.as_object() else { return incoming.clone() };
    let mut out = current.as_object().cloned().unwrap_or_default();
    for (k, v) in inc {
        let Some(new) = v.as_array() else {
            out.insert(k.clone(), v.clone());
            continue;
        };
        let mut all = out.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
        all.extend(new.iter().cloned());
        if let Some(l) = limit {
            all = all.split_off(all.len().saturating_sub(l));
        }
        out.insert(k.clone(), Value::Array(all));
    }
    Value::Object(out)
}

/// `Err` carries the larapaper validation message for an unknown strategy.
pub fn merge(current: &Value, incoming: &Value, strategy: Option<&str>, limit: Option<usize>) -> Result<Value, String> {
    match strategy {
        None | Some("") => Ok(incoming.clone()),
        Some("deep_merge") => Ok(deep_merge(current, incoming)),
        Some("stream") => Ok(stream_merge(current, incoming, limit)),
        Some(_) => Err("merge_strategy must be one of: deep_merge, stream".into()),
    }
}

/// Stored webhook payload of an extension (`data.merge_variables`).
pub fn payload(ext: &Extension) -> Value {
    ext.data.get("merge_variables").cloned().unwrap_or_else(|| json!({}))
}

async fn handle(State(state): State<AppState>, Path(token): Path<String>, method: Method, body: Bytes) -> Response {
    let Ok(Some(ext)) = sqlx::query_as::<_, Extension>("SELECT * FROM extension WHERE webhook_token = ?").bind(&token).fetch_optional(&state.db).await else {
        return err(StatusCode::NOT_FOUND, "Not found");
    };
    if ext.kind != "webhook" {
        return err(StatusCode::BAD_REQUEST, "Extension does not use webhook kind");
    }
    let current = payload(&ext);
    if method == Method::GET {
        return Json(json!({ "merge_variables": current })).into_response();
    }
    if method != Method::POST {
        return err(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let Some(incoming) = req.get("merge_variables") else { return err(StatusCode::BAD_REQUEST, "Request must contain merge_variables key") };
    let limit = match req.get("stream_limit") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_u64().filter(|n| *n >= 1) {
            Some(n) => Some(n as usize),
            None => return err(StatusCode::BAD_REQUEST, "stream_limit must be a positive integer"),
        },
    };
    let strategy = match req.get("merge_strategy") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.as_str()),
        Some(_) => return err(StatusCode::BAD_REQUEST, "merge_strategy must be one of: deep_merge, stream"),
    };
    let merged = match merge(&current, incoming, strategy, limit) {
        Ok(m) => m,
        Err(e) => return err(StatusCode::BAD_REQUEST, &e),
    };
    if serde_json::to_vec_pretty(&merged).map_or(0, |v| v.len()) > MAX_PAYLOAD_BYTES {
        return err(StatusCode::PAYLOAD_TOO_LARGE, "Data payload exceeds maximum allowed size");
    }
    let mut data = ext.data.0.as_object().cloned().unwrap_or_default();
    data.insert("merge_variables".into(), merged);
    if Extension::update(&state.db, ext.id, &attrs(json!({ "data": data }))).await.is_err() {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "Failed to store data");
    }
    if let Err(e) = state.jobs.enqueue(kind::BATCH_EXTENSION, json!([ext.id])).await {
        tracing::error!("webhook: enqueue extension {} failed: {e:#}", ext.id);
    }
    Json(json!({ "message": "Data updated successfully" })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_merge_recurses_objects_only() {
        let cur = json!({"a": {"x": 1, "y": [1]}, "b": 1});
        let inc = json!({"a": {"y": [2], "z": 3}, "c": 4});
        assert_eq!(deep_merge(&cur, &inc), json!({"a": {"x": 1, "y": [2], "z": 3}, "b": 1, "c": 4}));
        assert_eq!(deep_merge(&json!([1]), &json!({"a": 1})), json!({"a": 1}));
    }

    #[test]
    fn stream_appends_and_trims() {
        let cur = json!({"l": [1, 2], "k": "v"});
        assert_eq!(stream_merge(&cur, &json!({"l": [3, 4], "k": "w", "n": [9]}), Some(3)), json!({"l": [2, 3, 4], "k": "w", "n": [9]}));
        assert_eq!(stream_merge(&json!(null), &json!({"l": [1]}), None), json!({"l": [1]}));
    }

    #[test]
    fn replace_and_unknown() {
        assert_eq!(merge(&json!({"a": 1}), &json!({"b": 2}), None, None).unwrap(), json!({"b": 2}));
        assert!(merge(&json!({}), &json!({}), Some("nope"), None).is_err());
    }
}
