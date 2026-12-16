//! `/api/firmware` management CRUD (docs/spec/api.md §3.5).

use std::time::Duration;

use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
};
use serde_json::{Value, json};

use super::{
    body_value, data, id, serialize,
    validate::{self, F, SEMVER, Ty, f},
};
use crate::{
    auth::{ApiUser, random_token},
    error::{AppError, AppResult, Problem},
    jobs::kind,
    models::{attrs, firmware::Firmware, Attrs},
    state::AppState,
};

const INSTANCE: &str = "/api/firmware";

type Out = AppResult<Json<Value>>;

fn invalid(errors: Value) -> AppError {
    AppError::validation("firmware_payload", INSTANCE, errors)
}

fn fields(create: bool) -> Vec<F> {
    use Ty::*;
    if create {
        vec![f("version", Str).req().re(SEMVER), f("uri", Str).req().filled()]
    } else {
        vec![f("version", Str).re(SEMVER), f("uri", Str).filled()]
    }
}

/// (firmware attrs incl. optional `uri`, model ids)
fn parse(body: &Bytes, create: bool) -> AppResult<(Attrs, Vec<i64>)> {
    let body = body_value(body);
    let root = validate::root(&body, "firmware").map_err(invalid)?;
    let mut errors = serde_json::Map::new();
    let a = match validate::check(root, &fields(create)) {
        Ok(a) => Some(a),
        Err(e) => {
            errors.insert("firmware".into(), Value::Object(e));
            None
        }
    };
    let ids = match validate::check(&body, &[f("model_ids", Ty::Arr).req().filled()]) {
        Ok(m) => {
            let items = m["model_ids"].as_array().cloned().unwrap_or_default();
            let mut ids = Vec::new();
            for (i, v) in items.iter().enumerate() {
                match validate::check(&json!({ "model_ids": v }), &[f("model_ids", Ty::Int).req()]) {
                    Ok(x) => ids.push(x["model_ids"].as_i64().unwrap_or_default()),
                    Err(_) => {
                        errors.insert("model_ids".into(), json!({ i.to_string(): ["must be an integer"] }));
                    }
                }
            }
            ids
        }
        Err(e) => {
            errors.extend(e);
            Vec::new()
        }
    };
    match (a, errors.is_empty()) {
        (Some(a), true) => Ok((a, ids)),
        _ => Err(invalid(Value::Object(errors))),
    }
}

/// Download `uri` and store it as a new upload; returns the `attachment_data` JSON.
async fn download(state: &AppState, uri: &str, version: &str) -> AppResult<Value> {
    let bad = || AppError::new(Problem::new(StatusCode::UNPROCESSABLE_ENTITY).typed("firmware_payload").detail(format!("Invalid URI: {uri}.")).instance(INSTANCE));
    let cfg = &state.config;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(cfg.http_timeout_connect))
        .timeout(Duration::from_secs(cfg.http_timeout_read + cfg.http_timeout_write + 60))
        .build()
        .map_err(AppError::internal)?;
    let bytes = client.get(uri).send().await.and_then(|r| r.error_for_status()).map_err(|_| bad())?.bytes().await.map_err(|_| bad())?;
    let file_id = format!("{}.bin", random_token(16));
    let dir = cfg.public_root.join("uploads");
    tokio::fs::create_dir_all(&dir).await.map_err(AppError::internal)?;
    let tmp = dir.join(format!("{file_id}.tmp"));
    tokio::fs::write(&tmp, &bytes).await.map_err(AppError::internal)?;
    tokio::fs::rename(&tmp, dir.join(&file_id)).await.map_err(AppError::internal)?;
    Ok(json!({
        "id": file_id, "storage": "store",
        "metadata": { "filename": format!("{version}.bin"), "size": bytes.len(), "mime_type": "application/octet-stream" },
    }))
}

async fn view(state: &AppState, f: &Firmware) -> AppResult<Value> {
    let mut conn = state.db.acquire().await?;
    Ok(serialize::firmware(&mut conn, f).await?)
}

pub async fn index(_: ApiUser, State(state): State<AppState>) -> Out {
    let mut out = Vec::new();
    for f in Firmware::all(&state.db).await? {
        out.push(view(&state, &f).await?);
    }
    Ok(data(Value::Array(out)))
}

pub async fn show(_: ApiUser, State(state): State<AppState>, Path(raw): Path<String>) -> Out {
    let f = Firmware::find(&state.db, id(&raw)?).await?.ok_or_else(AppError::not_found)?;
    Ok(data(view(&state, &f).await?))
}

pub async fn create(_: ApiUser, State(state): State<AppState>, body: Bytes) -> Out {
    let (a, ids) = parse(&body, true)?;
    let (version, uri) = (a["version"].as_str().unwrap_or_default(), a["uri"].as_str().unwrap_or_default());
    let attachment = download(&state, uri, version).await?;
    let row = attrs(json!({ "version": version, "attachment_data": attachment }));
    match Firmware::create_with_models(&state.db, &row, &ids).await {
        Ok(f) => Ok(data(view(&state, &f).await?)),
        Err(e) => {
            state.jobs.enqueue(kind::STORE_DELETE, json!([attachment["id"]])).await?;
            Err(AppError::from_db(e, Some(&row)).instance(INSTANCE))
        }
    }
}

pub async fn update(_: ApiUser, State(state): State<AppState>, Path(raw): Path<String>, body: Bytes) -> Out {
    let fid = id(&raw)?;
    let current = Firmware::find(&state.db, fid).await?.ok_or_else(AppError::not_found)?;
    let (mut a, ids) = parse(&body, false)?;
    let uri = a.remove("uri").and_then(|v| v.as_str().map(str::to_owned));
    let version = a.get("version").and_then(Value::as_str).unwrap_or(&current.version).to_owned();
    let old = current.attachment_id().map(str::to_owned);
    if let Some(uri) = uri {
        a.insert("attachment_data".into(), download(&state, &uri, &version).await?);
    }
    let f = Firmware::update_with_models(&state.db, fid, &a, &ids).await.map_err(|e| AppError::from_db(e, Some(&a)).instance(INSTANCE))?;
    let f = f.ok_or_else(AppError::not_found)?;
    if a.contains_key("attachment_data")
        && let Some(old) = old
    {
        state.jobs.enqueue(kind::STORE_DELETE, json!([old])).await?;
    }
    Ok(data(view(&state, &f).await?))
}

pub async fn delete(_: ApiUser, State(state): State<AppState>, Path(raw): Path<String>) -> Out {
    let fid = id(&raw)?;
    let f = Firmware::find(&state.db, fid).await?.ok_or_else(AppError::not_found)?;
    let out = view(&state, &f).await?;
    Firmware::delete(&state.db, fid).await?;
    if let Some(file) = f.attachment_id() {
        state.jobs.enqueue(kind::STORE_DELETE, json!([file])).await?;
    }
    Ok(data(out))
}
