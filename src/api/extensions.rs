//! `/api/extensions` and `/api/extensions/:id/exchanges` management CRUD (docs/spec/api.md §3.6-3.7).

use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
};
use serde_json::{Map, Value, json};

use super::{
    body_value, data, id, serialize,
    validate::{self, F, Ty, f, nest},
};
use crate::{
    auth::ApiUser,
    error::{AppError, AppResult},
    jobs::{kind, scheduler},
    models::{Attrs, attrs, extension::Extension, extension_device::ExtensionDevice, extension_exchange::ExtensionExchange, extension_model::ExtensionModel},
    state::AppState,
};

const INSTANCE: &str = "/api/extensions";

type Out = AppResult<Json<Value>>;

fn invalid(anchor: &str, instance: &str, errors: Value) -> AppError {
    AppError::validation(anchor, instance, errors)
}

fn fields(create: bool) -> Vec<F> {
    use Ty::*;
    let (name, label) = if create { (f("name", Str).req().filled(), f("label", Str).req().filled()) } else { (f("name", Str).filled(), f("label", Str).filled()) };
    vec![
        name,
        label,
        f("description", Str).null(),
        f("mode", Str),
        f("kind", Str),
        f("tags", Arr),
        f("static_body", Obj).null(),
        f("template", Str).null(),
        f("fields", Arr),
        f("data", Obj).null(),
        f("interval", Int),
        f("unit", Str),
        f("days", Arr),
        f("last_day_of_month", Bool),
        f("start_at", Str),
    ]
}

fn ids(body: &Value, key: &'static str, errors: &mut Map<String, Value>) -> Vec<i64> {
    let Some(items) = body.get(key) else { return Vec::new() };
    let Some(items) = items.as_array() else {
        errors.insert(key.into(), json!(["must be an array"]));
        return Vec::new();
    };
    let mut out = Vec::new();
    for (i, v) in items.iter().enumerate() {
        match validate::check(&json!({ key: v }), &[f(key, Ty::Int).req()]) {
            Ok(x) => out.push(x[key].as_i64().unwrap_or_default()),
            Err(_) => {
                errors.insert(key.into(), json!({ i.to_string(): ["must be an integer"] }));
            }
        }
    }
    out
}

/// (extension attrs, model ids, device ids)
fn parse(body: &Bytes, create: bool) -> AppResult<(Attrs, Vec<i64>, Vec<i64>)> {
    let body = body_value(body);
    let root = validate::root(&body, "extension").map_err(|e| invalid("extension_payload", INSTANCE, e))?;
    let mut errors = Map::new();
    let mut a = match validate::check(root, &fields(create)) {
        Ok(a) => a,
        Err(e) => {
            errors.insert("extension".into(), Value::Object(e));
            Attrs::new()
        }
    };
    let models = ids(&body, "model_ids", &mut errors);
    let devices = ids(&body, "device_ids", &mut errors);
    if let (Some(interval), Some(unit)) = (a.get("interval").and_then(Value::as_i64), a.get("unit").and_then(Value::as_str)) {
        let ok = match unit {
            "minute" => (0..=59).contains(&interval),
            "hour" => (0..=23).contains(&interval),
            "day" => (1..=31).contains(&interval),
            "week" => (0..=6).contains(&interval),
            "month" => (1..=12).contains(&interval),
            _ => true,
        };
        if !ok {
            errors.insert("extension".into(), json!({ "interval": [format!("invalid schedule for {unit} {interval}.")] }));
        }
    }
    if let Some(s) = a.get("start_at").and_then(Value::as_str) {
        match validate::timestamp(s) {
            Some(t) => {
                a.insert("start_at".into(), t.into());
            }
            None => {
                errors.insert("extension".into(), json!({ "start_at": ["must be a date time"] }));
            }
        }
    }
    if (create || a.contains_key("data"))
        && let Some(m) = super::plugins_native::validate(a.get("kind").and_then(Value::as_str).unwrap_or_default(), a.get("data"))
    {
        errors.insert("extension".into(), json!({ "data": [m] }));
    }
    if create {
        super::plugins_native::apply_defaults(&mut a);
    }
    if !errors.is_empty() {
        return Err(invalid("extension_payload", INSTANCE, Value::Object(errors)));
    }
    for k in ["static_body", "data"] {
        if a.get(k).is_some_and(Value::is_null) {
            a.remove(k);
        }
    }
    Ok((a, models, devices))
}

async fn view(state: &AppState, e: &Extension) -> AppResult<Value> {
    let mut conn = state.db.acquire().await?;
    Ok(serialize::extension(&mut conn, e).await?)
}

pub async fn index(_: ApiUser, State(state): State<AppState>) -> Out {
    let mut out = Vec::new();
    for e in Extension::all(&state.db).await? {
        out.push(view(&state, &e).await?);
    }
    Ok(data(Value::Array(out)))
}

pub async fn show(_: ApiUser, State(state): State<AppState>, Path(raw): Path<String>) -> Out {
    let e = Extension::find(&state.db, id(&raw)?).await?.ok_or_else(AppError::not_found)?;
    Ok(data(view(&state, &e).await?))
}

pub async fn create(_: ApiUser, State(state): State<AppState>, body: Bytes) -> Out {
    let (a, models, devices) = parse(&body, true)?;
    let map = |e| AppError::from_db(e, Some(&a)).instance(INSTANCE);
    let mut tx = state.db.begin_with("BEGIN IMMEDIATE").await.map_err(map)?;
    let e = Extension::create(&mut *tx, &a).await.map_err(map)?;
    ExtensionModel::create_all(&mut tx, e.id, &models).await.map_err(map)?;
    ExtensionDevice::create_all(&mut tx, e.id, &devices).await.map_err(map)?;
    tx.commit().await.map_err(map)?;
    scheduler::sync_extension(&state.db, &e, None).await?;
    Ok(data(view(&state, &e).await?))
}

pub async fn update(_: ApiUser, State(state): State<AppState>, Path(raw): Path<String>, body: Bytes) -> Out {
    let eid = id(&raw)?;
    let before = Extension::find(&state.db, eid).await?.ok_or_else(AppError::not_found)?;
    let (a, models, devices) = parse(&body, false)?;
    let map = |e| AppError::from_db(e, Some(&a)).instance(INSTANCE);
    let mut tx = state.db.begin_with("BEGIN IMMEDIATE").await.map_err(map)?;
    let e = Extension::update(&mut *tx, eid, &a).await.map_err(map)?.ok_or_else(AppError::not_found)?;
    ExtensionModel::update_all(&mut tx, eid, &models).await.map_err(map)?;
    ExtensionDevice::update_all(&mut tx, eid, &devices).await.map_err(map)?;
    tx.commit().await.map_err(map)?;
    let old = (before.name != e.name).then_some(before.name.as_str());
    scheduler::sync_extension(&state.db, &e, old).await?;
    Ok(data(view(&state, &e).await?))
}

pub async fn delete(_: ApiUser, State(state): State<AppState>, Path(raw): Path<String>) -> Out {
    let eid = id(&raw)?;
    let e = Extension::find(&state.db, eid).await?.ok_or_else(AppError::not_found)?;
    let out = view(&state, &e).await?;
    Extension::delete(&state.db, eid).await?;
    scheduler::delete(&state.db, &e.schedule_name()).await?;
    Ok(data(out))
}

// ---- exchanges ------------------------------------------------------------------------------------------

fn exchange_instance(eid: i64, xid: Option<i64>) -> String {
    match xid {
        Some(x) => format!("/api/extensions/{eid}/exchanges/{x}"),
        None => format!("/api/extensions/{eid}/exchanges"),
    }
}

fn exchange_fields(create: bool) -> Vec<F> {
    use Ty::*;
    vec![f("headers", Obj).null(), f("verb", Str), if create { f("template", Str).req().filled() } else { f("template", Str).filled() }, f("body", Obj).null()]
}

fn parse_exchange(body: &Bytes, create: bool, instance: &str) -> AppResult<Attrs> {
    let body = body_value(body);
    let root = validate::root(&body, "exchange").map_err(|e| invalid("extension_exchange", instance, e))?;
    let mut a = validate::check(root, &exchange_fields(create)).map_err(|e| invalid("extension_exchange", instance, nest("exchange", e)))?;
    for k in ["headers", "body"] {
        if a.get(k).is_some_and(Value::is_null) {
            a.remove(k);
        }
    }
    Ok(a)
}

async fn require_extension(state: &AppState, eid: i64) -> AppResult<()> {
    Extension::find(&state.db, eid).await?.map(|_| ()).ok_or_else(AppError::not_found)
}

async fn find_exchange(state: &AppState, eid: i64, xid: i64) -> AppResult<ExtensionExchange> {
    ExtensionExchange::find_by(&state.db, &attrs(json!({ "extension_id": eid, "id": xid }))).await?.ok_or_else(AppError::not_found)
}

pub async fn exchanges_index(_: ApiUser, State(state): State<AppState>, Path(raw): Path<String>) -> Out {
    let eid = id(&raw)?;
    let rows = ExtensionExchange::where_(&state.db, &attrs(json!({ "extension_id": eid }))).await?;
    Ok(data(Value::Array(rows.iter().map(serialize::exchange).collect())))
}

pub async fn exchanges_show(_: ApiUser, State(state): State<AppState>, Path((raw_e, raw_x)): Path<(String, String)>) -> Out {
    Ok(data(serialize::exchange(&find_exchange(&state, id(&raw_e)?, id(&raw_x)?).await?)))
}

pub async fn exchanges_create(_: ApiUser, State(state): State<AppState>, Path(raw): Path<String>, body: Bytes) -> Out {
    let eid = id(&raw)?;
    let instance = exchange_instance(eid, None);
    let mut a = parse_exchange(&body, true, &instance)?;
    require_extension(&state, eid).await?;
    a.insert("extension_id".into(), eid.into());
    let x = ExtensionExchange::create(&state.db, &a).await.map_err(|e| AppError::from_db(e, Some(&a)).instance(&instance))?;
    state.jobs.enqueue(kind::EXCHANGE_REFRESH, json!([x.id])).await?;
    Ok(data(serialize::exchange(&x)))
}

pub async fn exchanges_update(_: ApiUser, State(state): State<AppState>, Path((raw_e, raw_x)): Path<(String, String)>, body: Bytes) -> Out {
    let (eid, xid) = (id(&raw_e)?, id(&raw_x)?);
    let instance = exchange_instance(eid, Some(xid));
    let a = parse_exchange(&body, false, &instance)?;
    find_exchange(&state, eid, xid).await?;
    let x = ExtensionExchange::update(&state.db, xid, &a).await.map_err(|e| AppError::from_db(e, Some(&a)).instance(&instance))?;
    let x = x.ok_or_else(AppError::not_found)?;
    state.jobs.enqueue(kind::EXCHANGE_REFRESH, json!([x.id])).await?;
    Ok(data(serialize::exchange(&x)))
}

pub async fn exchanges_delete(_: ApiUser, State(state): State<AppState>, Path((raw_e, raw_x)): Path<(String, String)>) -> Out {
    let x = find_exchange(&state, id(&raw_e)?, id(&raw_x)?).await?;
    ExtensionExchange::delete(&state.db, x.id).await?;
    Ok(data(serialize::exchange(&x)))
}
