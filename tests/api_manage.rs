mod api_support;
mod common;

use api_support::Env;
use axum::http::StatusCode;
use common::*;
use serde_json::{Value, json};
use trmnl_byos::{
    auth,
    models::{attrs, screen::Screen, user::User},
};

const PASSWORD: &str = "correct horse";

async fn token(t: &Env) -> String {
    let hash = auth::hash_password_with_cost(PASSWORD, 4).unwrap();
    User::register(t.pool(), &attrs(json!({ "email": "me@example.com" })), &hash).await.unwrap();
    let res = t.json("POST", "/api/login", None, json!({ "login": "me@example.com", "password": PASSWORD })).await;
    assert_status(&res, StatusCode::OK);
    body_json(res).await["access_token"].as_str().unwrap().to_owned()
}

async fn model_id(t: &Env) -> i64 {
    sqlx::query_scalar("SELECT id FROM model ORDER BY id LIMIT 1").fetch_one(t.pool()).await.unwrap()
}

fn keys(v: &Value) -> Vec<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

#[tokio::test]
async fn management_requires_a_token() {
    let t = Env::new(true).await;
    for (m, u) in [("GET", "/api/devices"), ("POST", "/api/models"), ("DELETE", "/api/screens/1"), ("GET", "/api/extensions/1/exchanges")] {
        let res = t.json(m, u, None, json!({})).await;
        assert_status(&res, StatusCode::UNAUTHORIZED);
        assert_eq!(body_json(res).await, json!({ "error": "Please login to continue" }));
    }
    let res = t.json("GET", "/api/devices", Some("Bearer garbage"), json!({})).await;
    assert_status(&res, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn login_refresh_and_throttle() {
    let t = Env::new(true).await;
    let hash = auth::hash_password_with_cost(PASSWORD, 4).unwrap();
    User::register(t.pool(), &attrs(json!({ "email": "me@example.com" })), &hash).await.unwrap();

    let res = t.json("POST", "/api/login", None, json!({ "login": "nobody@example.com", "password": "x" })).await;
    assert_status(&res, StatusCode::UNAUTHORIZED);
    assert_eq!(body_json(res).await["field-error"], json!(["login", "no matching login"]));
    let res = t.json("POST", "/api/login", None, json!({ "login": "me@example.com", "password": "bad" })).await;
    assert_eq!(body_json(res).await["field-error"], json!(["password", "invalid password"]));

    let res = t.json("POST", "/api/login", None, json!({ "login": " Me@Example.com ", "password": PASSWORD })).await;
    assert_status(&res, StatusCode::OK);
    let access_header = res.headers()["authorization"].to_str().unwrap().to_owned();
    let body = body_json(res).await;
    assert_eq!(body["success"], "You have been logged in.");
    assert_eq!(body["access_token"], access_header.as_str());
    let (access, refresh) = (body["access_token"].as_str().unwrap(), body["refresh_token"].as_str().unwrap().to_owned());
    assert_status(&t.json("GET", "/api/devices", Some(access), json!({})).await, StatusCode::OK);
    assert_status(&t.json("GET", "/api/devices", Some(&format!("Bearer {access}")), json!({})).await, StatusCode::OK);

    let res = t.json("POST", "/api/jwt", Some(access), json!({ "refresh_token": refresh })).await;
    assert_status(&res, StatusCode::OK);
    let renewed = body_json(res).await;
    assert_ne!(renewed["refresh_token"], refresh.as_str());
    assert_status(&t.json("GET", "/api/devices", Some(renewed["access_token"].as_str().unwrap()), json!({})).await, StatusCode::OK);
    // A refresh token is single use.
    assert_status(&t.json("POST", "/api/jwt", Some(access), json!({ "refresh_token": refresh })).await, StatusCode::BAD_REQUEST);
    assert_status(&t.json("POST", "/api/jwt", None, json!({ "refresh_token": "1_1_x" })).await, StatusCode::UNAUTHORIZED);

    // 5 per minute per login (2 attempts used above, "me@example.com" normalized).
    for _ in 0..3 {
        let res = t.json("POST", "/api/login", None, json!({ "login": "me@example.com", "password": "bad" })).await;
        assert_status(&res, StatusCode::UNAUTHORIZED);
    }
    let res = t.json("POST", "/api/login", None, json!({ "login": "me@example.com", "password": "bad" })).await;
    assert_status(&res, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn devices_crud() {
    let t = Env::new(true).await;
    let auth = token(&t).await;
    let mid = model_id(&t).await;

    let res = t.json("POST", "/api/devices", Some(&auth), json!({ "device": { "model_id": mid, "playlist_id": null, "label": "Kitchen", "mac_address": "AA:BB:CC:00:00:01" } })).await;
    assert_status(&res, StatusCode::OK);
    let d = body_json(res).await["data"].clone();
    assert_eq!(keys(&d)[..8], ["id", "model_id", "playlist_id", "screen_id", "label", "mac_address", "api_key", "firmware_profile"]);
    assert_eq!(&keys(&d)[35..], ["width", "height"]);
    assert_eq!(d["label"], "Kitchen");
    assert_eq!(d["api_key"].as_str().unwrap().len(), 30);
    assert!(d["playlist_id"].is_i64());
    assert_eq!(d["firmware_update"], false); // schema defaults missing booleans to false
    assert!(d["width"].is_i64());
    let id = d["id"].as_i64().unwrap();
    assert!(d["created_at"].as_str().unwrap().contains('T'));

    // Same MAC: existing device with a redacted key.
    let again = body_json(t.json("POST", "/api/devices", Some(&auth), json!({ "device": { "model_id": mid, "playlist_id": null, "mac_address": "AA:BB:CC:00:00:01" } })).await).await;
    assert_eq!(again["data"]["id"], id);
    assert_eq!(again["data"]["api_key"], "");

    let res = t.json("GET", "/api/devices", Some(&auth), json!({})).await;
    assert_eq!(body_json(res).await["data"].as_array().unwrap().len(), 1);
    let res = t.json("GET", &format!("/api/devices/{id}"), Some(&auth), json!({})).await;
    assert_eq!(body_json(res).await["data"]["label"], "Kitchen");

    // validation
    let res = t.json("POST", "/api/devices", Some(&auth), json!({ "device": { "label": "x", "mac_address": "nope" } })).await;
    assert_status(&res, StatusCode::UNPROCESSABLE_ENTITY);
    let b = body_json(res).await;
    assert_eq!(b["type"], "/problem_details#device_payload");
    assert_eq!(b["instance"], "/api/devices");
    assert_eq!(b["errors"]["device"]["model_id"][0], "is missing");
    assert_eq!(b["errors"]["device"]["playlist_id"][0], "is missing");
    assert_eq!(b["errors"]["device"]["mac_address"][0], "is in invalid format");
    let b = body_json(t.json("POST", "/api/devices", Some(&auth), json!({})).await).await;
    assert_eq!(b["errors"]["device"][0], "must be filled");
    let res = t.json("POST", "/api/devices", Some(&auth), json!({ "device": { "model_id": 99999, "playlist_id": null } })).await;
    assert_status(&res, StatusCode::NOT_FOUND);
    let b = body_json(res).await;
    assert_eq!(b["type"], "/problem_details#device_payload");
    assert_eq!(b["detail"], "Key (model_id)=(99999) is not present in table \"model\".");

    // patch + rules
    let res = t.json("PATCH", &format!("/api/devices/{id}"), Some(&auth), json!({ "device": { "sleep_start_at": "22:00" } })).await;
    assert_status(&res, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body_json(res).await["errors"]["device"]["sleep_start_at"][0], "must have corresponding stop time");
    let res = t.json("PATCH", &format!("/api/devices/{id}"), Some(&auth), json!({ "device": { "screen_id": 1 } })).await;
    assert_eq!(body_json(res).await["errors"]["device"]["screen_id"][0], "must only be used with the guest command");
    let res = t.json("PATCH", &format!("/api/devices/{id}"), Some(&auth), json!({ "device": { "label": "Den", "sleep_start_at": "22:00", "sleep_stop_at": "06:30:00", "refresh_rate": "600" } })).await;
    assert_status(&res, StatusCode::OK);
    let d = body_json(res).await["data"].clone();
    assert_eq!((d["label"].as_str(), d["sleep_start_at"].as_str(), d["sleep_stop_at"].as_str(), d["refresh_rate"].as_i64()), (Some("Den"), Some("22:00:00"), Some("06:30:00"), Some(600)));
    assert_status(&t.json("PATCH", "/api/devices/999", Some(&auth), json!({ "device": { "label": "x" } })).await, StatusCode::NOT_FOUND);

    // paused_at is cleared unless the device stays on `pause`
    sqlx::query("UPDATE device SET command = 'pause', paused_at = '2026-01-01 00:00:00' WHERE id = ?").bind(id).execute(t.pool()).await.unwrap();
    let d = body_json(t.json("PATCH", &format!("/api/devices/{id}"), Some(&auth), json!({ "device": { "label": "Den2" } })).await).await;
    assert!(d["data"]["paused_at"].is_string());
    let d = body_json(t.json("PATCH", &format!("/api/devices/{id}"), Some(&auth), json!({ "device": { "command": "screen_forward" } })).await).await;
    assert!(d["data"]["paused_at"].is_null());

    // guest override: PATCH starts the timed window (issue #132)
    assert!(body_json(t.json("PATCH", &format!("/api/devices/{id}"), Some(&auth), json!({ "device": { "label": "Den3" } })).await).await["data"]["commanded_at"].is_null());
    let res = t.json("PATCH", &format!("/api/devices/{id}"), Some(&auth), json!({ "device": { "command": "guest", "screen_duration": 600 } })).await;
    assert_status(&res, StatusCode::OK);
    assert!(body_json(res).await["data"]["commanded_at"].is_string());
    let dev = trmnl_byos::models::device::Device::find(t.pool(), id).await.unwrap().unwrap();
    assert!(dev.guested(trmnl_byos::models::now()));

    let res = t.json("DELETE", &format!("/api/devices/{id}"), Some(&auth), json!({})).await;
    assert_status(&res, StatusCode::OK);
    assert_eq!(body_json(res).await["data"]["id"], id);
    let welcome: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM screen WHERE kind = 'welcome'").fetch_one(t.pool()).await.unwrap();
    assert_eq!(welcome, 0);
    let res = t.json("DELETE", &format!("/api/devices/{id}"), Some(&auth), json!({})).await;
    assert_status(&res, StatusCode::NOT_FOUND);
    assert_eq!(body_json(res).await, json!({ "type": "about:blank", "title": "Not Found", "status": 404 }));
}

#[tokio::test]
async fn models_crud() {
    let t = Env::new(false).await;
    let auth = token(&t).await;
    let res = t.json("POST", "/api/models", Some(&auth), json!({ "model": { "name": "mine", "label": "Mine", "width": 800, "height": 480, "css": { "classes": {} } } })).await;
    assert_status(&res, StatusCode::OK);
    let m = body_json(res).await["data"].clone();
    assert_eq!(
        keys(&m),
        [
            "default_palette_id",
            "id",
            "name",
            "label",
            "description",
            "kind",
            "mime_type",
            "colors",
            "bit_depth",
            "rotation",
            "offset_x",
            "offset_y",
            "scale_factor",
            "css",
            "width",
            "height",
            "created_at",
            "updated_at"
        ]
    );
    assert_eq!(m["width"], 800);
    let id = m["id"].as_i64().unwrap();

    let res = t.json("POST", "/api/models", Some(&auth), json!({ "model": { "name": "mine", "label": "Dup" } })).await;
    assert_status(&res, StatusCode::CONFLICT);
    let b = body_json(res).await;
    assert_eq!(b["type"], "/problem_details#duplicate_value");
    assert_eq!(b["instance"], "/api/models");
    assert_eq!(b["detail"], "Name must be unique. Please use a value other than \"mine\".");

    let res = t.json("POST", "/api/models", Some(&auth), json!({ "model": { "label": "x" } })).await;
    assert_eq!(body_json(res).await["errors"]["model"]["name"][0], "is missing");
    let res = t.json("POST", "/api/models", Some(&auth), json!({ "model": { "name": "a", "label": "a", "width": "wide" } })).await;
    assert_eq!(body_json(res).await["errors"]["model"]["width"][0], "must be an integer");

    let res = t.json("PATCH", &format!("/api/models/{id}"), Some(&auth), json!({ "model": { "label": "Renamed", "scale_factor": 1.5 } })).await;
    let m = body_json(res).await["data"].clone();
    assert_eq!((m["label"].as_str(), m["scale_factor"].as_f64()), (Some("Renamed"), Some(1.5)));
    assert_status(&t.json("PATCH", "/api/models/999", Some(&auth), json!({ "model": { "label": "x" } })).await, StatusCode::NOT_FOUND);
    assert_eq!(body_json(t.json("GET", "/api/models", Some(&auth), json!({})).await).await["data"].as_array().unwrap().len(), 1);
    assert_status(&t.json("GET", &format!("/api/models/{id}"), Some(&auth), json!({})).await, StatusCode::OK);
    assert_status(&t.json("DELETE", &format!("/api/models/{id}"), Some(&auth), json!({})).await, StatusCode::OK);
    assert_status(&t.json("GET", &format!("/api/models/{id}"), Some(&auth), json!({})).await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn screens_and_playlists() {
    let t = Env::new(true).await;
    let auth = token(&t).await;
    let mid = model_id(&t).await;
    let a = Screen::create(t.pool(), &attrs(json!({ "model_id": mid, "name": "a", "label": "A" }))).await.unwrap();
    let b = Screen::create(t.pool(), &attrs(json!({ "model_id": mid, "name": "b", "label": "B" }))).await.unwrap();

    let res = t.json("GET", &format!("/api/screens/{}", a.id), Some(&auth), json!({})).await;
    let s = body_json(res).await["data"].clone();
    assert_eq!(keys(&s), ["id", "model_id", "label", "name", "created_at", "updated_at"]);
    assert_eq!(body_json(t.json("GET", "/api/screens", Some(&auth), json!({})).await).await["data"].as_array().unwrap().len(), 2);

    let res = t.json("POST", "/api/screens", Some(&auth), json!({ "screen": { "model_id": mid, "name": "a", "label": "x", "content": "<p>x</p>" } })).await;
    assert_status(&res, StatusCode::UNPROCESSABLE_ENTITY);
    let body = body_json(res).await;
    assert_eq!(body["type"], "/problem_details#screen_payload");
    assert_eq!(body["detail"], format!("Screen exists with name (\"a\") and model ID ({mid})."));
    let res = t.json("POST", "/api/screens", Some(&auth), json!({ "screen": { "model_id": mid, "name": "n", "label": "N" } })).await;
    assert_status(&res, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body_json(res).await["detail"].as_str().unwrap().starts_with("Invalid attributes for screen upsert"));
    let res = t.json("POST", "/api/screens", Some(&auth), json!({ "screen": { "label": "N" } })).await;
    assert_eq!(body_json(res).await["errors"]["screen"]["model_id"][0], "is missing");
    let res = t.json("PATCH", "/api/screens/999", Some(&auth), json!({ "screen": { "label": "x" } })).await;
    assert_eq!(body_json(res).await["detail"], "Unable to find screen: 999.");
    let res = t.json("PATCH", &format!("/api/screens/{}", b.id), Some(&auth), json!({ "screen": { "label": "Bee" } })).await;
    assert_eq!(body_json(res).await["data"]["label"], "Bee");

    // playlists
    let res = t.json("POST", "/api/playlists", Some(&auth), json!({ "playlist": { "name": "p", "label": "P", "items": [{ "screen_id": a.id }, { "screen_id": b.id }] } })).await;
    assert_status(&res, StatusCode::OK);
    let p = body_json(res).await["data"].clone();
    assert_eq!(keys(&p), ["id", "name", "label", "current_item_id", "mode", "created_at", "updated_at", "items"]);
    let items = p["items"].as_array().unwrap();
    assert_eq!((items.len(), items[0]["position"].as_i64(), items[1]["screen_id"].as_i64()), (2, Some(1), Some(b.id)));
    assert_eq!(keys(&items[0]), ["id", "screen_id", "position", "created_at", "updated_at"]);
    let pid = p["id"].as_i64().unwrap();

    let res = t.json("POST", "/api/playlists", Some(&auth), json!({ "playlist": { "name": "p", "label": "dup" } })).await;
    assert_status(&res, StatusCode::CONFLICT);
    let res = t.json("POST", "/api/playlists", Some(&auth), json!({ "playlist": { "name": "q", "items": [{}] } })).await;
    let e = body_json(res).await;
    assert_eq!(e["type"], "/problem_details#playlist_payload");
    assert_eq!(e["errors"]["playlist"]["label"][0], "is missing");

    let res = t.json("PATCH", &format!("/api/playlists/{pid}"), Some(&auth), json!({ "playlist": { "name": "p", "label": "P2", "mode": "manual", "items": [{ "screen_id": b.id }] } })).await;
    let p = body_json(res).await["data"].clone();
    assert_eq!((p["label"].as_str(), p["mode"].as_str(), p["items"].as_array().unwrap().len()), (Some("P2"), Some("manual"), 1));
    assert_status(&t.json("PATCH", "/api/playlists/999", Some(&auth), json!({ "playlist": { "name": "p", "label": "x" } })).await, StatusCode::NOT_FOUND);

    assert_status(&t.json("DELETE", &format!("/api/playlists/{pid}"), Some(&auth), json!({})).await, StatusCode::OK);
    assert_status(&t.json("DELETE", &format!("/api/playlists/{pid}"), Some(&auth), json!({})).await, StatusCode::NOT_FOUND);
    assert_status(&t.json("DELETE", &format!("/api/screens/{}", a.id), Some(&auth), json!({})).await, StatusCode::OK);
    assert_status(&t.json("GET", &format!("/api/screens/{}", a.id), Some(&auth), json!({})).await, StatusCode::NOT_FOUND);
}

async fn serve_bytes(body: &'static [u8]) -> String {
    let app = axum::Router::new().route("/fw.bin", axum::routing::get(move || async move { body }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}/fw.bin")
}

#[tokio::test]
async fn firmware_crud() {
    let t = Env::new(true).await;
    let auth = token(&t).await;
    let mid = model_id(&t).await;
    let uri = serve_bytes(b"firmware-bytes").await;

    let res = t.json("POST", "/api/firmware", Some(&auth), json!({ "firmware": { "version": "1.2.3", "uri": uri }, "model_ids": [mid] })).await;
    assert_status(&res, StatusCode::OK);
    let f = body_json(res).await["data"].clone();
    assert_eq!(keys(&f), ["id", "version", "created_at", "updated_at", "file_name", "mime_type", "size", "uri", "model_ids"]);
    assert_eq!((f["file_name"].as_str(), f["size"].as_i64(), f["model_ids"].clone()), (Some("1.2.3.bin"), Some(14), json!([mid])));
    let path = f["uri"].as_str().unwrap().to_owned();
    assert!(path.starts_with("/uploads/") && path.ends_with(".bin"));
    let stored = t.state.config.public_root.join(path.trim_start_matches('/'));
    assert_eq!(std::fs::read(stored).unwrap(), b"firmware-bytes");
    let id = f["id"].as_i64().unwrap();

    let res = t.json("POST", "/api/firmware", Some(&auth), json!({ "firmware": { "version": "x", "uri": "http://127.0.0.1:1/none" }, "model_ids": [] })).await;
    let e = body_json(res).await;
    assert_eq!(e["type"], "/problem_details#firmware_payload");
    assert_eq!(e["errors"]["firmware"]["version"][0], "is in invalid format");
    assert_eq!(e["errors"]["model_ids"][0], "must be filled");
    let res = t.json("POST", "/api/firmware", Some(&auth), json!({ "firmware": { "version": "2.0.0", "uri": "http://127.0.0.1:1/none" }, "model_ids": [mid] })).await;
    assert_status(&res, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body_json(res).await["detail"], "Invalid URI: http://127.0.0.1:1/none.");

    let res = t.json("PATCH", &format!("/api/firmware/{id}"), Some(&auth), json!({ "firmware": { "version": "1.3.0" }, "model_ids": [mid] })).await;
    assert_eq!(body_json(res).await["data"]["version"], "1.3.0");
    assert_eq!(body_json(t.json("GET", "/api/firmware", Some(&auth), json!({})).await).await["data"].as_array().unwrap().len(), 1);
    assert_status(&t.json("DELETE", &format!("/api/firmware/{id}"), Some(&auth), json!({})).await, StatusCode::OK);
    assert_status(&t.json("GET", &format!("/api/firmware/{id}"), Some(&auth), json!({})).await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn extensions_and_exchanges() {
    let t = Env::new(true).await;
    let auth = token(&t).await;
    let mid = model_id(&t).await;

    let res = t
        .json(
            "POST",
            "/api/extensions",
            Some(&auth),
            json!({ "extension": { "name": "weather", "label": "Weather", "kind": "poll", "tags": ["a"], "interval": 5, "unit": "minute" }, "model_ids": [mid] }),
        )
        .await;
    assert_status(&res, StatusCode::OK);
    let e = body_json(res).await["data"].clone();
    assert_eq!(
        keys(&e),
        [
            "id",
            "label",
            "name",
            "description",
            "kind",
            "mode",
            "tags",
            "static_body",
            "fields",
            "template",
            "data",
            "interval",
            "unit",
            "days",
            "last_day_of_month",
            "start_at",
            "created_at",
            "updated_at",
            "model_ids",
            "device_ids"
        ]
    );
    assert_eq!((e["model_ids"].clone(), e["device_ids"].clone(), e["tags"].clone()), (json!([mid]), json!([]), json!(["a"])));
    let id = e["id"].as_i64().unwrap();
    let sched: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM schedule WHERE name = 'extension-weather'").fetch_one(t.pool()).await.unwrap();
    assert_eq!(sched, 1);

    let res = t.json("POST", "/api/extensions", Some(&auth), json!({ "extension": { "name": "bad", "label": "Bad", "interval": 75, "unit": "minute" } })).await;
    assert_status(&res, StatusCode::UNPROCESSABLE_ENTITY);
    let b = body_json(res).await;
    assert_eq!(b["type"], "/problem_details#extension_payload");
    assert_eq!(b["errors"]["extension"]["interval"][0], "invalid schedule for minute 75.");
    assert_status(&t.json("POST", "/api/extensions", Some(&auth), json!({ "extension": { "name": "weather", "label": "Dup" } })).await, StatusCode::CONFLICT);

    // PATCH replaces associations (absent ids => none) and renames the schedule.
    let res = t.json("PATCH", &format!("/api/extensions/{id}"), Some(&auth), json!({ "extension": { "name": "forecast" } })).await;
    let e = body_json(res).await["data"].clone();
    assert_eq!((e["name"].as_str(), e["model_ids"].clone()), (Some("forecast"), json!([])));
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM schedule WHERE name LIKE 'extension-%'").fetch_all(t.pool()).await.unwrap();
    assert_eq!(names, ["extension-forecast"]);
    assert_status(&t.json("PATCH", "/api/extensions/999", Some(&auth), json!({ "extension": { "name": "z" } })).await, StatusCode::NOT_FOUND);

    // exchanges
    let base = format!("/api/extensions/{id}/exchanges");
    let res = t.json("POST", &base, Some(&auth), json!({ "exchange": { "template": "https://example.com/{{ id }}", "headers": { "A": "b" } } })).await;
    assert_status(&res, StatusCode::OK);
    let x = body_json(res).await["data"].clone();
    assert_eq!(keys(&x), ["id", "headers", "verb", "template", "body", "data", "errors", "refreshed_at", "created_at", "updated_at"]);
    assert_eq!((x["verb"].as_str(), x["headers"].clone()), (Some("get"), json!({ "A": "b" })));
    let xid = x["id"].as_i64().unwrap();
    let jobs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM job WHERE kind = 'exchange_refresh'").fetch_one(t.pool()).await.unwrap();
    assert_eq!(jobs, 1);

    let res = t.json("POST", &base, Some(&auth), json!({ "exchange": { "verb": "get" } })).await;
    let b = body_json(res).await;
    assert_eq!((b["type"].as_str(), b["instance"].as_str()), (Some("/problem_details#extension_exchange"), Some(base.as_str())));
    assert_eq!(b["errors"]["exchange"]["template"][0], "is missing");
    let res = t.json("POST", &base, Some(&auth), json!({ "exchange": { "template": "x", "verb": "teapot" } })).await;
    assert_eq!(body_json(res).await["type"], "/problem_details#invalid_enum");

    let res = t.json("PATCH", &format!("{base}/{xid}"), Some(&auth), json!({ "exchange": { "verb": "post" } })).await;
    assert_eq!(body_json(res).await["data"]["verb"], "post");
    assert_eq!(body_json(t.json("GET", &base, Some(&auth), json!({})).await).await["data"].as_array().unwrap().len(), 1);
    assert_status(&t.json("GET", &format!("/api/extensions/{id}/exchanges/999"), Some(&auth), json!({})).await, StatusCode::NOT_FOUND);
    assert_status(&t.json("DELETE", &format!("{base}/{xid}"), Some(&auth), json!({})).await, StatusCode::OK);
    assert_status(&t.json("DELETE", &format!("{base}/{xid}"), Some(&auth), json!({})).await, StatusCode::NOT_FOUND);

    assert_status(&t.json("DELETE", &format!("/api/extensions/{id}"), Some(&auth), json!({})).await, StatusCode::OK);
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM schedule WHERE name LIKE 'extension-%'").fetch_one(t.pool()).await.unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn guest_override_shows_screen_caps_refresh_then_resumes_playlist() {
    let t = Env::new(true).await;
    let auth = token(&t).await;
    let mid = model_id(&t).await;
    let d = body_json(t.json("POST", "/api/devices", Some(&auth), json!({ "device": { "model_id": mid, "playlist_id": null, "mac_address": "AA:BB:CC:00:00:02" } })).await).await["data"].clone();
    let (id, key) = (d["id"].as_i64().unwrap(), d["api_key"].as_str().unwrap().to_owned());
    let mut conn = t.pool().acquire().await.unwrap();
    let screen = Screen::upsert(&mut conn, mid, "override_132", &attrs(json!({ "label": "Override", "kind": "general" }))).await.unwrap();
    let other = Screen::upsert(&mut conn, mid, "other_132", &attrs(json!({ "label": "Other", "kind": "general" }))).await.unwrap();
    drop(conn);
    let display = || async {
        let req = axum::http::Request::get("/api/display").header("Access-Token", &key).body(axum::body::Body::empty()).unwrap();
        let res = t.send(req).await;
        assert_status(&res, StatusCode::OK);
        body_json(res).await
    };
    let playlist_id = d["playlist_id"].as_i64().unwrap();
    sqlx::query("INSERT INTO playlist_item (playlist_id, screen_id, \"position\") VALUES (?, ?, 99)").bind(playlist_id).bind(other.id).execute(t.pool()).await.unwrap();
    let cursor = || async { sqlx::query_scalar::<_, Option<i64>>("SELECT current_item_id FROM playlist WHERE id = ?").bind(playlist_id).fetch_one(t.pool()).await.unwrap() };
    let before = cursor().await;
    let shown = || async { trmnl_byos::models::device::Device::find(t.pool(), id).await.unwrap().unwrap().screen_id };

    let res = t.json("PATCH", &format!("/api/devices/{id}"), Some(&auth), json!({ "device": { "command": "guest", "screen_id": screen.id, "screen_duration": 60 } })).await;
    assert_status(&res, StatusCode::OK);
    sqlx::query("UPDATE device SET commanded_at = strftime('%Y-%m-%d %H:%M:%f','now','-30 seconds') WHERE id = ?").bind(id).execute(t.pool()).await.unwrap();
    for _ in 0..2 {
        let body = display().await;
        assert!(body["refresh_rate"].as_i64().unwrap() <= 30);
        assert_eq!(shown().await, Some(screen.id));
        assert_eq!(cursor().await, before);
    }

    sqlx::query("UPDATE device SET commanded_at = '2000-01-01 00:00:00' WHERE id = ?").bind(id).execute(t.pool()).await.unwrap();
    let body = display().await;
    assert!(body["refresh_rate"].as_i64().unwrap() > 60);
    assert_ne!(shown().await, Some(screen.id));
}
