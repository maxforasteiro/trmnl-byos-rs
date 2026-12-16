//! `/api/models`, `/api/screens`, `/api/playlists` management CRUD (docs/spec/api.md §3.2-3.4).

use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
};
use serde_json::{Map, Value, json};

use super::{
    body_value, data, id, serialize,
    validate::{self, F, Ty, f, nest},
};
use crate::{
    auth::ApiUser,
    error::{AppError, AppResult, Problem},
    jobs::kind,
    models::{Attrs, attrs, model::Model, playlist::Playlist, playlist_item::PlaylistItem, screen::Screen},
    state::AppState,
};

type Out = AppResult<Json<Value>>;

fn invalid(anchor: &str, instance: &str, errors: Value) -> AppError {
    AppError::validation(anchor, instance, errors)
}

/// Unwrap `{root: {...}}` and validate; errors nest under `root`.
fn parse(body: &Bytes, root: &str, anchor: &str, instance: &str, fields: &[F]) -> AppResult<Attrs> {
    let body = body_value(body);
    let inner = validate::root(&body, root).map_err(|e| invalid(anchor, instance, e))?;
    validate::check(inner, fields).map_err(|e| invalid(anchor, instance, nest(root, e)))
}

// ---- models ----------------------------------------------------------------------------------------------

const MODELS: &str = "/api/models";

fn model_fields(create: bool) -> Vec<F> {
    use Ty::*;
    let (name, label) = if create { (f("name", Str).req().filled(), f("label", Str).req().filled()) } else { (f("name", Str).filled(), f("label", Str).filled()) };
    vec![
        name,
        label,
        f("default_palette_id", Int).null(),
        f("description", Str).null(),
        f("mime_type", Str),
        f("bit_depth", Int),
        f("colors", Int),
        f("scale_factor", Float),
        f("rotation", Int),
        f("offset_x", Int),
        f("offset_y", Int),
        f("css", Obj).null(),
        f("width", Int),
        f("height", Int),
    ]
}

pub async fn models_index(_: ApiUser, State(state): State<AppState>) -> Out {
    Ok(data(Value::Array(Model::all(&state.db).await?.iter().map(serialize::model).collect())))
}

pub async fn models_show(_: ApiUser, State(state): State<AppState>, Path(raw): Path<String>) -> Out {
    let m = Model::find(&state.db, id(&raw)?).await?.ok_or_else(AppError::not_found)?;
    Ok(data(serialize::model(&m)))
}

pub async fn models_create(_: ApiUser, State(state): State<AppState>, body: Bytes) -> Out {
    let mut a = parse(&body, "model", "model_payload", MODELS, &model_fields(true))?;
    if a.get("css").is_some_and(Value::is_null) {
        a.remove("css");
    }
    let m = Model::create(&state.db, &a).await.map_err(|e| AppError::from_db(e, Some(&a)).instance(MODELS))?;
    Ok(data(serialize::model(&m)))
}

pub async fn models_update(_: ApiUser, State(state): State<AppState>, Path(raw): Path<String>, body: Bytes) -> Out {
    let mid = id(&raw)?;
    let mut a = parse(&body, "model", "model_payload", MODELS, &model_fields(false))?;
    if a.get("css").is_some_and(Value::is_null) {
        a.remove("css");
    }
    let m = Model::update(&state.db, mid, &a).await.map_err(|e| AppError::from_db(e, Some(&a)).instance(MODELS))?;
    Ok(data(serialize::model(&m.ok_or_else(AppError::not_found)?)))
}

pub async fn models_delete(_: ApiUser, State(state): State<AppState>, Path(raw): Path<String>) -> Out {
    let mid = id(&raw)?;
    let m = Model::find(&state.db, mid).await?.ok_or_else(AppError::not_found)?;
    Model::delete(&state.db, mid).await?;
    Ok(data(serialize::model(&m)))
}

// ---- screens ---------------------------------------------------------------------------------------------

const SCREENS: &str = "/api/screens";

fn screen_fields(create: bool) -> Vec<F> {
    use Ty::*;
    let (model_id, name, label) = if create {
        (f("model_id", Int).req(), f("name", Str).req().filled(), f("label", Str).req().filled())
    } else {
        (f("model_id", Int), f("name", Str).filled(), f("label", Str).filled())
    };
    let mut v = vec![model_id, name, label, f("mode", Str), f("content", Str), f("uri", Str), f("preprocessed", Bool)];
    if create {
        v.insert(0, f("playlist_id", Int));
    }
    v
}

fn screen_failure(detail: String) -> AppError {
    AppError::new(Problem::new(StatusCode::UNPROCESSABLE_ENTITY).typed("screen_payload").detail(detail).instance(SCREENS))
}

/// `Screens::Upserter`: store the screen row and hand the rendering to the render job.
async fn upsert(state: &AppState, a: &Attrs) -> AppResult<Screen> {
    let has = |k: &str| a.get(k).is_some_and(|v| !v.is_null());
    if !has("content") && !has("uri") {
        let shown: Map<String, Value> = a.iter().filter(|(k, _)| !matches!(k.as_str(), "playlist_id")).map(|(k, v)| (k.clone(), v.clone())).collect();
        return Err(screen_failure(format!("Invalid attributes for screen upsert: {}.", Value::Object(shown))));
    }
    let model_id = a["model_id"].as_i64().unwrap_or_default();
    let name = a["name"].as_str().unwrap_or_default();
    let mut conn = state.db.acquire().await?;
    let row = attrs(json!({ "label": a["label"] }));
    let screen = Screen::upsert(&mut conn, model_id, name, &row).await.map_err(|e| AppError::from_db(e, Some(a)).instance(SCREENS))?;
    drop(conn);
    let mut job = Map::new();
    job.insert("screen_id".into(), screen.id.into());
    for k in ["model_id", "name", "label", "mode", "content", "uri", "preprocessed"] {
        if let Some(v) = a.get(k) {
            job.insert(k.into(), v.clone());
        }
    }
    job.insert("kind".into(), "general".into());
    state.jobs.enqueue(kind::SCREEN_UPSERT, json!([job])).await?;
    Ok(screen)
}

pub async fn screens_index(_: ApiUser, State(state): State<AppState>) -> Out {
    Ok(data(Value::Array(Screen::all(&state.db).await?.iter().map(serialize::screen).collect())))
}

pub async fn screens_show(_: ApiUser, State(state): State<AppState>, Path(raw): Path<String>) -> Out {
    let s = Screen::find(&state.db, id(&raw)?).await?.ok_or_else(AppError::not_found)?;
    Ok(data(serialize::screen(&s)))
}

pub async fn screens_create(_: ApiUser, State(state): State<AppState>, body: Bytes) -> Out {
    let a = parse(&body, "screen", "screen_payload", SCREENS, &screen_fields(true))?;
    let (model_id, name) = (a["model_id"].as_i64().unwrap_or_default(), a["name"].as_str().unwrap_or_default());
    if Screen::find_by(&state.db, &attrs(json!({ "model_id": model_id, "name": name }))).await?.is_some() {
        return Err(screen_failure(format!("Screen exists with name (\"{name}\") and model ID ({model_id}).")));
    }
    let screen = upsert(&state, &a).await?;
    if let Some(pid) = a.get("playlist_id").and_then(Value::as_i64) {
        PlaylistItem::create_with_position(&state.db, pid, 1, &attrs(json!({ "screen_id": screen.id })))
            .await
            .map_err(|e| AppError::from_db(e, Some(&a)).instance(SCREENS))?;
    }
    Ok(data(serialize::screen(&screen)))
}

pub async fn screens_update(_: ApiUser, State(state): State<AppState>, Path(raw): Path<String>, body: Bytes) -> Out {
    let sid = id(&raw)?;
    let a = parse(&body, "screen", "screen_payload", SCREENS, &screen_fields(false))?;
    let Some(existing) = Screen::find(&state.db, sid).await? else { return Err(screen_failure(format!("Unable to find screen: {sid}."))) };
    let mut merged = attrs(json!({ "model_id": existing.model_id, "name": existing.name, "label": existing.label }));
    merged.extend(a);
    let has = |k: &str| merged.get(k).is_some_and(|v| !v.is_null());
    if has("content") || has("uri") {
        return Ok(data(serialize::screen(&upsert(&state, &merged).await?)));
    }
    // Metadata-only change (deviation: Ruby fails with "Invalid attributes for screen upsert").
    let changes = attrs(json!({ "model_id": merged["model_id"], "name": merged["name"], "label": merged["label"] }));
    let s = Screen::update(&state.db, sid, &changes).await.map_err(|e| AppError::from_db(e, Some(&changes)).instance(SCREENS))?;
    Ok(data(serialize::screen(&s.ok_or_else(AppError::not_found)?)))
}

pub async fn screens_delete(_: ApiUser, State(state): State<AppState>, Path(raw): Path<String>) -> Out {
    let sid = id(&raw)?;
    let s = Screen::find(&state.db, sid).await?.ok_or_else(AppError::not_found)?;
    Screen::delete(&state.db, sid).await?;
    if let Some(image) = s.image_id() {
        state.jobs.enqueue(kind::STORE_DELETE, json!([image])).await?;
    }
    Ok(data(serialize::screen(&s)))
}

// ---- playlists -------------------------------------------------------------------------------------------

const PLAYLISTS: &str = "/api/playlists";

fn playlist_fields(create: bool) -> Vec<F> {
    use Ty::*;
    let mut v = vec![f("name", Str).req().filled(), f("label", Str).req().filled(), f("mode", Str), f("items", Arr)];
    if !create {
        v.insert(0, f("current_item_id", Int));
    }
    v
}

/// Returns (playlist attrs, screen ids when `items` was given).
fn parse_playlist(body: &Bytes, create: bool) -> AppResult<(Attrs, Option<Vec<i64>>)> {
    let mut a = parse(body, "playlist", "playlist_payload", PLAYLISTS, &playlist_fields(create))?;
    let Some(Value::Array(items)) = a.remove("items") else { return Ok((a, None)) };
    let mut ids = Vec::new();
    let mut errors = Map::new();
    for (i, item) in items.iter().enumerate() {
        match validate::check(item, &[f("screen_id", Ty::Int).req()]) {
            Ok(x) => ids.push(x["screen_id"].as_i64().unwrap_or_default()),
            Err(e) => {
                errors.insert(i.to_string(), Value::Object(e));
            }
        }
    }
    if !errors.is_empty() {
        return Err(invalid("playlist_payload", PLAYLISTS, json!({ "playlist": { "items": errors } })));
    }
    Ok((a, Some(ids)))
}

async fn playlist_view(state: &AppState, p: &Playlist) -> AppResult<Value> {
    let mut conn = state.db.acquire().await?;
    Ok(serialize::playlist(&mut conn, p).await?)
}

pub async fn playlists_index(_: ApiUser, State(state): State<AppState>) -> Out {
    let mut out = Vec::new();
    for p in Playlist::all(&state.db).await? {
        out.push(playlist_view(&state, &p).await?);
    }
    Ok(data(Value::Array(out)))
}

pub async fn playlists_show(_: ApiUser, State(state): State<AppState>, Path(raw): Path<String>) -> Out {
    let p = Playlist::find(&state.db, id(&raw)?).await?.ok_or_else(AppError::not_found)?;
    Ok(data(playlist_view(&state, &p).await?))
}

pub async fn playlists_create(_: ApiUser, State(state): State<AppState>, body: Bytes) -> Out {
    let (a, ids) = parse_playlist(&body, true)?;
    let p = Playlist::create_with_items(&state.db, &a, &ids.unwrap_or_default()).await.map_err(|e| AppError::from_db(e, Some(&a)).instance(PLAYLISTS))?;
    let p = Playlist::find(&state.db, p.id).await?.ok_or_else(AppError::not_found)?;
    Ok(data(playlist_view(&state, &p).await?))
}

pub async fn playlists_update(_: ApiUser, State(state): State<AppState>, Path(raw): Path<String>, body: Bytes) -> Out {
    let pid = id(&raw)?;
    let (a, ids) = parse_playlist(&body, false)?;
    let p = Playlist::update_with_items(&state.db, pid, &a, ids.as_deref()).await.map_err(|e| AppError::from_db(e, Some(&a)).instance(PLAYLISTS))?;
    let p = p.ok_or_else(AppError::not_found)?;
    let p = Playlist::find(&state.db, p.id).await?.ok_or_else(AppError::not_found)?;
    Ok(data(playlist_view(&state, &p).await?))
}

pub async fn playlists_delete(_: ApiUser, State(state): State<AppState>, Path(raw): Path<String>) -> Out {
    let pid = id(&raw)?;
    let p = Playlist::find(&state.db, pid).await?.ok_or_else(AppError::not_found)?;
    let out = playlist_view(&state, &p).await?;
    Playlist::delete(&state.db, pid).await?;
    Ok(data(out))
}
