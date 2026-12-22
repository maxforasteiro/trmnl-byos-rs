mod api_support;
mod common;

use api_support::Env;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use common::*;
use serde_json::{Value, json};
use trmnl_byos::models::{attrs, device::Device, device_log::DeviceLog, extension::Extension, extension_exchange::ExtensionExchange, playlist::Playlist, screen::Screen};

const MAC: &str = "AA:BB:CC:DD:EE:01";

async fn call(t: &Env, uri: &str, headers: &[(&str, &str)]) -> axum::http::Response<Body> {
    let mut b = Request::get(uri);
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    t.send(b.body(Body::empty()).unwrap()).await
}

async fn setup_device(t: &Env) -> Value {
    let res = call(t, "/api/setup", &[("ID", MAC), ("Model", "og"), ("FW-Version", "1.2.3")]).await;
    assert_status(&res, StatusCode::OK);
    body_json(res).await
}

#[tokio::test]
async fn setup_creates_then_redacts() {
    let t = Env::new(true).await;
    let first = setup_device(&t).await;
    let keys: Vec<&str> = first.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["api_key", "image_url", "message", "status"]);
    assert_eq!(first["api_key"].as_str().unwrap().len(), 30);
    assert_eq!(first["message"], "Welcome to Terminus!");
    assert!(first["image_url"].as_str().unwrap().ends_with("/assets/setup.bmp"));

    let device = Device::find_by(t.pool(), &attrs(json!({ "mac_address": MAC }))).await.unwrap().unwrap();
    assert_eq!(device.label.as_deref().unwrap().len(), "Device ".len() + 5);
    assert_eq!(device.firmware_version.as_deref(), Some("1.2.3"));
    let playlist = Playlist::find(t.pool(), device.playlist_id.unwrap()).await.unwrap().unwrap();
    assert_eq!(playlist.name, format!("device_{}", device.id));
    let items = playlist.items(t.pool()).await.unwrap();
    assert_eq!(items.len(), 1);
    let screen = Screen::find(t.pool(), items[0].screen_id).await.unwrap().unwrap();
    assert_eq!(screen.kind, "welcome");

    let second = setup_device(&t).await;
    assert_eq!(second["api_key"], "");

    sqlx::query("UPDATE device SET firmware_reset = 1").execute(t.pool()).await.unwrap();
    let third = setup_device(&t).await;
    assert_eq!(third["api_key"].as_str().unwrap().len(), 30);
    let device = Device::find(t.pool(), device.id).await.unwrap().unwrap();
    assert!(!device.firmware_reset);
}

#[tokio::test]
async fn setup_rejects_bad_headers_and_unknown_model() {
    let t = Env::new(true).await;
    let res = call(&t, "/api/setup", &[("ID", "aa:bb"), ("FW-Version", "x")]).await;
    assert_status(&res, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(res.headers()["content-type"], "application/problem+json");
    let body = body_json(res).await;
    assert_eq!(body["type"], "/problem_details#device_setup");
    assert_eq!(body["detail"], "Invalid headers.");
    assert_eq!(body["instance"], "/api/setup");
    assert_eq!(body["errors"]["HTTP_ID"][0], "is in invalid format");
    assert_eq!(body["errors"]["HTTP_FW_VERSION"][0], "is in invalid format");

    // Unknown models map to byod_custom; an empty catalogue yields a failure problem.
    let empty = Env::new(false).await;
    let res = call(&empty, "/api/setup", &[("ID", MAC)]).await;
    assert_status(&res, StatusCode::NOT_FOUND);
    assert_eq!(body_json(res).await["type"], "/problem_details#device_setup");
}

#[tokio::test]
async fn display_requires_known_api_key() {
    let t = Env::new(true).await;
    for headers in [vec![], vec![("Access-Token", "nope")], vec![("Access-Token", "k"), ("RSSI", "abc")]] {
        let res = call(&t, "/api/display", &headers).await;
        assert_status(&res, StatusCode::NOT_FOUND);
        let body = body_json(res).await;
        assert_eq!(body["type"], "/problem_details#api_key");
        assert_eq!(body["detail"], "Invalid API key.");
        assert_eq!(body["instance"], "/api/display");
    }
}

async fn api_key(t: &Env) -> (String, i64) {
    let key = setup_device(t).await["api_key"].as_str().unwrap().to_owned();
    let d = Device::find_by(t.pool(), &attrs(json!({ "mac_address": MAC }))).await.unwrap().unwrap();
    (key, d.id)
}

#[tokio::test]
async fn display_syncs_device_and_shapes_response() {
    let t = Env::new(true).await;
    let (key, id) = api_key(&t).await;
    let res = call(&t, "/api/display", &[("Access-Token", &key), ("Percent-Charged", "88.5"), ("RSSI", "-60"), ("USB-Connected", "true"), ("FW-Version", "1.2.4"), ("Update-Source", "timer")]).await;
    assert_status(&res, StatusCode::OK);
    let body = body_json(res).await;
    let keys: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "filename",
            "image_url",
            "image_url_timeout",
            "refresh_rate",
            "firmware_version",
            "firmware_url",
            "update_firmware",
            "reset_firmware",
            "maximum_compatibility",
            "temperature_profile",
            "touchbar_mode",
            "action",
            "special_function",
            "playlist_image_names"
        ]
    );
    assert_eq!(body["refresh_rate"], 900);
    assert_eq!(body["firmware_version"], "1.2.4");
    assert_eq!(body["temperature_profile"], "default");
    assert_eq!(body["touchbar_mode"], "tap");
    assert_eq!(body["update_firmware"], false);
    assert_eq!(body["action"], "timer");
    assert!(body["playlist_image_names"].is_null());

    let d = Device::find(t.pool(), id).await.unwrap().unwrap();
    assert_eq!(d.battery_charge, 88.5);
    assert_eq!(d.wifi_signal, -60);
    assert!(d.charging);
    assert_eq!(d.wake_reason.as_deref(), Some("timer"));
    assert!(d.synced_at.is_some());
    assert!(d.screen_id.is_some());
}

async fn two_screen_playlist(t: &Env, device_id: i64) -> (i64, i64) {
    let d = Device::find(t.pool(), device_id).await.unwrap().unwrap();
    let mut ids = Vec::new();
    for n in ["a", "b", "c"] {
        let s = Screen::create(t.pool(), &attrs(json!({ "model_id": d.model_id, "name": n, "label": n }))).await.unwrap();
        ids.push(s.id);
    }
    let p = Playlist::create_with_items(t.pool(), &attrs(json!({ "name": "p", "label": "p" })), &ids).await.unwrap();
    Device::update(t.pool(), device_id, &attrs(json!({ "playlist_id": p.id }))).await.unwrap();
    (ids[0], ids[2])
}

async fn current_screen(t: &Env, id: i64) -> i64 {
    Device::find(t.pool(), id).await.unwrap().unwrap().screen_id.unwrap()
}

#[tokio::test]
async fn display_forward_wraps_and_commands() {
    let t = Env::new(true).await;
    let (key, id) = api_key(&t).await;
    let (first, last) = two_screen_playlist(&t, id).await;
    let hit = |extra: &'static [(&'static str, &'static str)]| {
        let key = key.clone();
        let t = &t;
        async move {
            let mut h = vec![("Access-Token", key.as_str())];
            h.extend_from_slice(extra);
            body_json(call(t, "/api/display", &h).await).await
        }
    };
    let mut seen = Vec::new();
    for _ in 0..4 {
        hit(&[]).await;
        seen.push(current_screen(&t, id).await);
    }
    // Starts with no current item (position 1 => next is 2nd), then wraps.
    assert_eq!(seen[0], seen[3]);
    assert_ne!(seen[0], seen[1]);

    Device::update(t.pool(), id, &attrs(json!({ "command": "screen_first" }))).await.unwrap();
    let b = hit(&[("Update-Source", "button")]).await;
    assert_eq!(b["action"], "button");
    assert_eq!(current_screen(&t, id).await, first);

    hit(&[("Special-Function", "screen_last")]).await;
    assert_eq!(current_screen(&t, id).await, last);
    hit(&[("Special-Function", "screen_backward")]).await;
    assert_ne!(current_screen(&t, id).await, last);
    assert!(Device::find(t.pool(), id).await.unwrap().unwrap().commanded_at.is_some());

    // underscore `special_function` header: `true` runs the configured command, a name runs that command
    Device::update(t.pool(), id, &attrs(json!({ "command": "screen_first" }))).await.unwrap();
    let b = hit(&[("special_function", "true")]).await;
    assert_eq!(b["action"], "screen_first");
    assert!(b["special_function"].is_null());
    assert_eq!(current_screen(&t, id).await, first);
    let b = hit(&[("special_function", "screen_last")]).await;
    assert_eq!(b["action"], "screen_last");
    assert_eq!(current_screen(&t, id).await, last);

    // sleep command: special_function=true reports action "sleep"; ordinary refresh advertises it
    Device::update(t.pool(), id, &attrs(json!({ "command": "sleep" }))).await.unwrap();
    assert_eq!(hit(&[("special_function", "true")]).await["action"], "sleep");
    assert_eq!(hit(&[]).await["special_function"], "sleep");

    // screen_wipe resets the stored command; action must still report the configured one
    Device::update(t.pool(), id, &attrs(json!({ "command": "screen_wipe" }))).await.unwrap();
    assert_eq!(hit(&[("special_function", "true")]).await["action"], "screen_wipe");

    // pause toggles and stays on the screen
    Device::update(t.pool(), id, &attrs(json!({ "command": "pause" }))).await.unwrap();
    let before = current_screen(&t, id).await;
    hit(&[("Special-Function", "pause")]).await;
    assert!(Device::find(t.pool(), id).await.unwrap().unwrap().paused_at.is_some());
    hit(&[]).await;
    assert_eq!(current_screen(&t, id).await, before);
    hit(&[("Special-Function", "pause")]).await;
    assert!(Device::find(t.pool(), id).await.unwrap().unwrap().paused_at.is_none());
    assert_ne!(current_screen(&t, id).await, before);

    // wipe resets the command and serves the faux screen
    let w = hit(&[("Special-Function", "screen_wipe")]).await;
    assert_eq!(w["filename"], "screen_wiper.png");
    assert!(w["image_url"].as_str().unwrap().ends_with("/assets/screen_wiper.png"));
    assert_eq!(Device::find(t.pool(), id).await.unwrap().unwrap().command, "screen_forward");

    // identify creates a cached interrupt screen; unknown commands produce an error screen
    hit(&[("Special-Function", "identify")]).await;
    let kinds: Vec<String> = sqlx::query_scalar("SELECT kind FROM screen WHERE device_id = ?").bind(id).fetch_all(t.pool()).await.unwrap();
    assert!(kinds.contains(&"identify".to_owned()));
    Device::update(t.pool(), id, &attrs(json!({ "command": "bogus" }))).await.unwrap();
    hit(&[("Update-Source", "button")]).await;
    let kinds: Vec<String> = sqlx::query_scalar("SELECT kind FROM screen WHERE device_id = ?").bind(id).fetch_all(t.pool()).await.unwrap();
    assert!(kinds.contains(&"error".to_owned()));
}

#[tokio::test]
async fn display_sleep_window_and_refresh_rate() {
    let t = Env::new(true).await;
    let (key, id) = api_key(&t).await;
    Device::update(t.pool(), id, &attrs(json!({ "sleep_start_at": "00:00:00", "sleep_stop_at": "23:59:59" }))).await.unwrap();
    let body = body_json(call(&t, "/api/display", &[("Access-Token", &key)]).await).await;
    assert!(body["refresh_rate"].as_i64().unwrap() >= 1);
    assert_ne!(body["refresh_rate"], 900);
    let kinds: Vec<String> = sqlx::query_scalar("SELECT kind FROM screen WHERE device_id = ?").bind(id).fetch_all(t.pool()).await.unwrap();
    assert!(kinds.contains(&"sleep".to_owned()));
}

#[tokio::test]
async fn display_reports_firmware_update() {
    let t = Env::new(true).await;
    let (key, id) = api_key(&t).await;
    let d = Device::find(t.pool(), id).await.unwrap().unwrap();
    sqlx::query("INSERT INTO firmware (version, attachment_data) VALUES ('2.0.0', '{\"id\":\"abc.bin\",\"storage\":\"store\",\"metadata\":{}}')").execute(t.pool()).await.unwrap();
    sqlx::query("INSERT INTO firmware_model (firmware_id, model_id) SELECT id, ? FROM firmware").bind(d.model_id).execute(t.pool()).await.unwrap();
    let body = body_json(call(&t, "/api/display", &[("Access-Token", &key)]).await).await;
    assert_eq!(body["update_firmware"], true, "{body}");
    assert!(body["firmware_url"].as_str().unwrap().ends_with("/uploads/abc.bin"));
}

#[tokio::test]
async fn display_uses_firmware_target() {
    let t = Env::new(true).await;
    let (key, id) = api_key(&t).await;
    let d = Device::find(t.pool(), id).await.unwrap().unwrap();
    sqlx::query("INSERT INTO firmware (version, attachment_data) VALUES ('2.0.0', '{\"id\":\"off.bin\",\"storage\":\"store\",\"metadata\":{}}')").execute(t.pool()).await.unwrap();
    sqlx::query("INSERT INTO firmware_model (firmware_id, model_id) SELECT id, ? FROM firmware").bind(d.model_id).execute(t.pool()).await.unwrap();
    sqlx::query("INSERT INTO firmware (version, target, attachment_data) VALUES ('1.8.22', 'X', '{\"id\":\"cus.bin\",\"storage\":\"store\",\"metadata\":{}}')").execute(t.pool()).await.unwrap();
    let body = body_json(call(&t, "/api/display", &[("Access-Token", &key)]).await).await;
    assert!(body["firmware_url"].as_str().unwrap().ends_with("/uploads/off.bin"));
    sqlx::query("UPDATE device SET firmware_target = 'X'").execute(t.pool()).await.unwrap();
    let body = body_json(call(&t, "/api/display", &[("Access-Token", &key)]).await).await;
    assert!(body["firmware_url"].as_str().unwrap().ends_with("/uploads/cus.bin"));
    assert_eq!(body["update_firmware"], true, "{body}");
}

#[tokio::test]
async fn display_target_switch_at_same_version() {
    let t = Env::new(true).await;
    let (key, id) = api_key(&t).await;
    for (tg, fid) in [("A", "a.bin"), ("B", "b.bin")] {
        sqlx::query("INSERT INTO firmware (version, target, attachment_data) VALUES ('1.8.22', ?, ?)")
            .bind(tg)
            .bind(format!("{{\"id\":\"{fid}\",\"storage\":\"store\",\"metadata\":{{}}}}"))
            .execute(t.pool())
            .await
            .unwrap();
    }
    sqlx::query("UPDATE device SET firmware_version = '1.8.22', firmware_target = 'A'").execute(t.pool()).await.unwrap();
    let display = || async { body_json(call(&t, "/api/display", &[("Access-Token", &key)]).await).await };
    let current = || async { body_json(call(&t, "/api/current_screen", &[("Access-Token", &key)]).await).await };

    // current_screen reports the update but never consumes the offer
    assert_eq!(current().await["update_firmware"], true);
    assert_eq!(current().await["update_firmware"], true);
    let served: Option<i64> = sqlx::query_scalar("SELECT firmware_served_id FROM device").fetch_one(t.pool()).await.unwrap();
    assert_eq!(served, None);

    // lost responses: the offer repeats until the cap, then stops
    for n in 1..=3 {
        let b = display().await;
        assert_eq!(b["update_firmware"], true, "offer {n}: {b}");
        assert!(b["firmware_url"].as_str().unwrap().ends_with("/uploads/a.bin"));
    }
    assert_eq!(display().await["update_firmware"], false);
    assert_eq!(current().await["update_firmware"], false);

    // switching target restarts the window
    sqlx::query("UPDATE device SET firmware_target = 'B' WHERE id = ?").bind(id).execute(t.pool()).await.unwrap();
    let b = display().await;
    assert_eq!(b["update_firmware"], true);
    assert!(b["firmware_url"].as_str().unwrap().ends_with("/uploads/b.bin"));
    assert_eq!(display().await["update_firmware"], true);

    // exhausting B, then switching A -> B again re-offers (target change resets the window)
    for _ in 0..2 {
        display().await;
    }
    assert_eq!(display().await["update_firmware"], false);
    for tg in ["A", "B"] {
        sqlx::query("UPDATE device SET firmware_target = ? WHERE id = ?").bind(tg).bind(id).execute(t.pool()).await.unwrap();
        assert_eq!(display().await["update_firmware"], true, "after switching to {tg}");
    }

    // the 24h window also ends the retries
    sqlx::query("UPDATE device SET firmware_served_at = datetime('now', '-2 days')").execute(t.pool()).await.unwrap();
    assert_eq!(display().await["update_firmware"], false);

    // back to official firmware (target NULL) at the same version is offered, bounded, then settles
    sqlx::query("INSERT INTO firmware (version, attachment_data) VALUES ('1.8.22', '{\"id\":\"off.bin\",\"storage\":\"store\",\"metadata\":{}}')").execute(t.pool()).await.unwrap();
    sqlx::query("INSERT INTO firmware_model (firmware_id, model_id) SELECT f.id, d.model_id FROM firmware f, device d WHERE f.target IS NULL").execute(t.pool()).await.unwrap();
    sqlx::query("UPDATE device SET firmware_target = NULL WHERE id = ?").bind(id).execute(t.pool()).await.unwrap();
    for n in 1..=3 {
        let b = display().await;
        assert_eq!(b["update_firmware"], true, "official offer {n}: {b}");
        assert!(b["firmware_url"].as_str().unwrap().ends_with("/uploads/off.bin"));
    }
    assert_eq!(display().await["update_firmware"], false);
}

fn log_item(n: i64) -> Value {
    json!({
        "battery_voltage": 3.9, "created_at": 1_742_022_124, "firmware_version": "1.2.3", "free_heap_size": 1, "id": n, "level": "info",
        "max_alloc_size": 2, "message": "hi", "refresh_rate": 300, "retry": 1, "sleep_duration": 5, "source_line": 7, "source_path": "a.c",
        "special_function": "none", "wake_reason": "timer", "wifi_signal": -50, "wifi_status": "connected",
    })
}

#[tokio::test]
async fn log_stores_entries_and_validates() {
    let t = Env::new(true).await;
    let (key, id) = api_key(&t).await;
    let post = |key: &str, body: Value| {
        let req = Request::post("/api/log").header("content-type", "application/json").header("Access-Token", key).body(Body::from(body.to_string())).unwrap();
        t.send(req)
    };

    let res = post("bad", json!({ "logs": [log_item(1)] })).await;
    assert_status(&res, StatusCode::NOT_FOUND);
    assert_eq!(body_json(res).await["type"], "/problem_details#device_id");

    let res = post(&key, json!({ "logs": [log_item(1), log_item(2)] })).await;
    assert_status(&res, StatusCode::NO_CONTENT);
    assert_eq!(body_string(res).await, "");
    let rows = DeviceLog::where_(t.pool(), &attrs(json!({ "device_id": id }))).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().any(|r| r.external_id == 2 && r.command == "none" && r.created_at.and_utc().timestamp() == 1_742_022_124));

    let mut bad = log_item(3);
    bad.as_object_mut().unwrap().remove("message");
    bad["level"] = json!("loud");
    let res = post(&key, json!({ "logs": [bad] })).await;
    assert_status(&res, StatusCode::UNPROCESSABLE_ENTITY);
    let body = body_json(res).await;
    assert_eq!(body["type"], "/problem_details#log_payload");
    assert_eq!(body["errors"]["logs"]["0"]["message"][0], "is missing");
    assert_eq!(body["errors"]["logs"]["0"]["level"][0], "is in invalid format");

    assert_status(&post(&key, json!({ "logs": [] })).await, StatusCode::UNPROCESSABLE_ENTITY);
    assert_status(&post(&key, json!({})).await, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn guard_blocks_blank_user_agent_and_throttles_setup() {
    let t = Env::new(true).await;
    // Private/loopback clients are safelisted.
    assert_status(&call(&t, "/up", &[]).await, StatusCode::OK);
    // Public client without a User-Agent is blocked.
    let res = call(&t, "/up", &[("X-Forwarded-For", "8.8.8.8")]).await;
    assert_status(&res, StatusCode::FORBIDDEN);
    assert_eq!(body_string(res).await, "Forbidden\n");
    // The setup throttle is a wall-clock fixed window (180s): retry on a fresh IP if the burst straddled a boundary.
    let window = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() / 180;
    // Safelisted (private) clients are throttled on /api/setup as well.
    for prefix in ["8.8.4", "192.168.7"] {
        for attempt in 1..=5u8 {
            let ip = format!("{prefix}.{attempt}");
            let hdrs = |extra: &'static [(&'static str, &'static str)]| {
                let mut v = vec![("X-Forwarded-For", ip.as_str()), ("User-Agent", "ESP32"), ("ID", MAC)];
                v.extend_from_slice(extra);
                v
            };
            assert_status(&call(&t, "/up", &[("X-Forwarded-For", &ip), ("User-Agent", "ESP32")]).await, StatusCode::OK);
            let start = window();
            let mut codes = vec![];
            for _ in 0..10 {
                codes.push(call(&t, "/api/setup", &hdrs(&[("Model", "og")])).await.status());
            }
            let res = call(&t, "/api/setup", &hdrs(&[])).await;
            if window() != start {
                continue;
            }
            assert!(codes.iter().all(|c| *c == StatusCode::OK), "{codes:?}");
            assert_status(&res, StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(body_string(res).await, "Server Error");
            break;
        }
    }
    // Another IP is unaffected.
    assert_status(&call(&t, "/up", &[("X-Forwarded-For", "1.1.1.1"), ("User-Agent", "x")]).await, StatusCode::OK);
}

#[tokio::test]
async fn display_emits_fast_refresh_special_function() {
    let t = Env::new(true).await;
    let (key, id) = api_key(&t).await;
    let body = body_json(call(&t, "/api/display", &[("Access-Token", &key)]).await).await;
    assert!(body["special_function"].is_null());
    sqlx::query("UPDATE device SET fast_refresh = 1 WHERE id = ?").bind(id).execute(t.pool()).await.unwrap();
    let body = body_json(call(&t, "/api/display", &[("Access-Token", &key)]).await).await;
    assert_eq!(body["special_function"], "fast_refresh");
    // a configured double-click function wins over the fast_refresh hint
    sqlx::query("UPDATE device SET command = 'sleep' WHERE id = ?").bind(id).execute(t.pool()).await.unwrap();
    let body = body_json(call(&t, "/api/display", &[("Access-Token", &key)]).await).await;
    assert_eq!(body["special_function"], "sleep");
}

#[tokio::test]
async fn display_item_and_cache_header_refresh_overrides() {
    let t = Env::new(true).await;
    let (key, id) = api_key(&t).await;
    let (first, _) = two_screen_playlist(&t, id).await;
    let hit = || async { body_json(call(&t, "/api/display", &[("Access-Token", &key)]).await).await["refresh_rate"].as_i64().unwrap() };
    assert_eq!(hit().await, 900);

    sqlx::query("UPDATE playlist_item SET refresh_rate = 300").execute(t.pool()).await.unwrap();
    assert_eq!(hit().await, 300);

    // Extension data expiring in ~100s caps the rate only when the extension opts in.
    let ext = Extension::create(t.pool(), &attrs(json!({ "name": "e", "label": "E", "kind": "poll" }))).await.unwrap();
    sqlx::query("UPDATE screen SET extension_id = ?").bind(ext.id).execute(t.pool()).await.unwrap();
    let _ = first;
    sqlx::query("INSERT INTO extension_exchange (extension_id, verb, template, expires) VALUES (?, 'get', 'http://x', json_array(datetime('now', '+100 seconds')))")
        .bind(ext.id)
        .execute(t.pool())
        .await
        .unwrap();
    assert_eq!(hit().await, 300);
    sqlx::query("UPDATE extension SET honor_cache_headers = 1").execute(t.pool()).await.unwrap();
    let capped = hit().await;
    assert!((90..=100).contains(&capped), "{capped}");

    // max-age=1 style expiry is floored, never a 1s wake loop.
    sqlx::query("UPDATE extension_exchange SET expires = json_array(datetime('now', '+2 seconds'))").execute(t.pool()).await.unwrap();
    assert_eq!(hit().await, 30);
    sqlx::query("UPDATE playlist_item SET refresh_rate = 1").execute(t.pool()).await.unwrap();
    sqlx::query("UPDATE extension SET honor_cache_headers = 0").execute(t.pool()).await.unwrap();
    assert_eq!(hit().await, 30);
    sqlx::query("UPDATE playlist_item SET refresh_rate = 999999").execute(t.pool()).await.unwrap();
    assert_eq!(hit().await, 86400);
    sqlx::query("UPDATE playlist_item SET refresh_rate = 300").execute(t.pool()).await.unwrap();
    sqlx::query("UPDATE extension SET honor_cache_headers = 1").execute(t.pool()).await.unwrap();

    // An expired exchange must not hide another exchange's future expiry.
    sqlx::query("UPDATE extension_exchange SET expires = json_array(datetime('now', '-10 seconds'))").execute(t.pool()).await.unwrap();
    sqlx::query("INSERT INTO extension_exchange (extension_id, verb, template, expires) VALUES (?, 'get', 'http://y', json_array(datetime('now', '+120 seconds')))")
        .bind(ext.id)
        .execute(t.pool())
        .await
        .unwrap();
    let capped = hit().await;
    assert!((110..=120).contains(&capped), "{capped}");
    // Within one exchange too: an elapsed source must not mask a later valid one.
    sqlx::query("UPDATE extension_exchange SET expires = json_array(datetime('now', '-10 seconds'), datetime('now', '+80 seconds')) WHERE template = 'http://x'").execute(t.pool()).await.unwrap();
    sqlx::query("DELETE FROM extension_exchange WHERE template = 'http://y'").execute(t.pool()).await.unwrap();
    let capped = hit().await;
    assert!((70..=80).contains(&capped), "{capped}");

    // Expired data is ignored rather than refreshing in a loop.
    sqlx::query("UPDATE extension_exchange SET expires = json_array(datetime('now', '-10 seconds'))").execute(t.pool()).await.unwrap();
    assert_eq!(hit().await, 300);
    sqlx::query("UPDATE playlist_item SET refresh_rate = NULL").execute(t.pool()).await.unwrap();
    assert_eq!(hit().await, 900);

    // An active guest override wins over item and expiry overrides, and the request still advances normally after it.
    sqlx::query("UPDATE playlist_item SET refresh_rate = 300").execute(t.pool()).await.unwrap();
    sqlx::query("UPDATE extension_exchange SET expires = json_array(datetime('now', '+1000 seconds'))").execute(t.pool()).await.unwrap();
    sqlx::query("UPDATE device SET command = 'guest', screen_duration = 60, commanded_at = datetime('now') WHERE id = ?").bind(id).execute(t.pool()).await.unwrap();
    let guest = hit().await;
    assert!((55..=60).contains(&guest), "{guest}");
    sqlx::query("UPDATE device SET command = 'screen_forward' WHERE id = ?").bind(id).execute(t.pool()).await.unwrap();
    assert_eq!(hit().await, 300);
    sqlx::query("UPDATE playlist_item SET refresh_rate = NULL").execute(t.pool()).await.unwrap();

    // A device rate outside the override range is never altered, even with a far-future expiry present.
    Device::update(t.pool(), id, &attrs(json!({ "refresh_rate": 20 }))).await.unwrap();
    sqlx::query("UPDATE extension_exchange SET expires = json_array(datetime('now', '+1000 seconds'))").execute(t.pool()).await.unwrap();
    assert_eq!(hit().await, 20);
}

/// Fake browserless: counts renders, paints each a different grey, and delays by `delay_ms`.
async fn fake_chrome(delay_ms: u64, fail: bool) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    let router = axum::Router::new().route(
        "/screenshot",
        axum::routing::post(move |axum::Json(b): axum::Json<Value>| {
            let c = c.clone();
            async move {
                let ours = b["html"].as_str().unwrap_or_default().contains("<p>hi</p>") || b["url"].is_string();
                let n = if ours { c.fetch_add(1, Ordering::SeqCst) as u8 } else { 99 };
                tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                if fail {
                    return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, [("content-type", "text/plain")], b"boom".to_vec());
                }
                let (w, h) = (b["viewport"]["width"].as_u64().unwrap() as u32, b["viewport"]["height"].as_u64().unwrap() as u32);
                let mut png = std::io::Cursor::new(Vec::new());
                image::DynamicImage::ImageLuma8(image::GrayImage::from_pixel(w, h, image::Luma([n.wrapping_mul(40)]))).write_to(&mut png, image::ImageFormat::Png).unwrap();
                (axum::http::StatusCode::OK, [("content-type", "image/png")], png.into_inner())
            }
        }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
    (url, calls)
}

#[tokio::test]
async fn button_wake_serves_freshly_rendered_extension_screen() {
    use std::sync::atomic::Ordering;
    let (chrome, calls) = fake_chrome(0, false).await;
    let t = Env::with(true, &[("CHROME_URL", chrome)]).await;
    let (key, id) = api_key(&t).await;
    let (first, _) = two_screen_playlist(&t, id).await;
    let e = sqlx::query_scalar::<_, i64>("INSERT INTO extension (name, label, kind, template) VALUES ('x', 'x', 'webhook', '<p>hi</p>') RETURNING id").fetch_one(t.pool()).await.unwrap();
    sqlx::query("UPDATE screen SET extension_id = ?, name = 'extension-x' WHERE id = ?").bind(e).bind(first).execute(t.pool()).await.unwrap();
    sqlx::query("UPDATE playlist_item SET refresh_rate = 300").execute(t.pool()).await.unwrap();
    Device::update(t.pool(), id, &attrs(json!({ "command": "screen_first" }))).await.unwrap();
    let button = || async { body_json(call(&t, "/api/display", &[("Access-Token", &key), ("Update-Source", "button")]).await).await };

    let a = button().await;
    assert!(a["image_url"].is_string(), "the wake serves the new image, not the empty cached screen");
    assert_eq!(a["refresh_rate"], 300, "the item refresh rate survives the reload");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(current_screen(&t, id).await, first);
    let reloaded = Screen::find(t.pool(), first).await.unwrap().unwrap();
    assert_eq!(a["filename"].as_str(), reloaded.image_name_with_timestamp().as_deref());
    let b = button().await;
    assert_ne!(a["image_url"], b["image_url"], "each wake returns the new image");
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    // concurrent wakes share one render
    let (x, y) = tokio::join!(button(), button());
    assert_eq!(x["image_url"], y["image_url"]);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn button_wake_falls_back_to_cached_screen_on_timeout() {
    let (chrome, calls) = fake_chrome(8000, false).await;
    let t = Env::with(true, &[("CHROME_URL", chrome), ("MANUAL_REFRESH_TIMEOUT", "1".into())]).await;
    let (key, id) = api_key(&t).await;
    let (first, _) = two_screen_playlist(&t, id).await;
    let e = sqlx::query_scalar::<_, i64>("INSERT INTO extension (name, label, kind, template) VALUES ('x', 'x', 'webhook', '<p>hi</p>') RETURNING id").fetch_one(t.pool()).await.unwrap();
    sqlx::query("UPDATE screen SET extension_id = ?, name = 'extension-x' WHERE id = ?").bind(e).bind(first).execute(t.pool()).await.unwrap();
    Device::update(t.pool(), id, &attrs(json!({ "command": "screen_first" }))).await.unwrap();
    let cached = Screen::find(t.pool(), first).await.unwrap().unwrap().image_name_with_timestamp();
    let started = std::time::Instant::now();
    let r = body_json(call(&t, "/api/display", &[("Access-Token", &key), ("Update-Source", "button")]).await).await;
    assert!(started.elapsed() < std::time::Duration::from_millis(5000));
    assert_eq!(r["filename"].as_str(), cached.as_deref());
    // the detached render still reaches the renderer (the shared render semaphore may delay it)
    for _ in 0..300 {
        if calls.load(std::sync::atomic::Ordering::SeqCst) == 1 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("render never started");
}

#[tokio::test]
async fn failing_renders_are_shared_and_backed_off() {
    use std::sync::atomic::Ordering;
    let (chrome, calls) = fake_chrome(300, true).await;
    let t = Env::with(true, &[("CHROME_URL", chrome)]).await;
    let (key, id) = api_key(&t).await;
    let (first, _) = two_screen_playlist(&t, id).await;
    let e = sqlx::query_scalar::<_, i64>("INSERT INTO extension (name, label, kind, data) VALUES ('x', 'x', 'screenshot', '{\"url\":\"https://example.com/p\"}') RETURNING id")
        .fetch_one(t.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE screen SET extension_id = ?, name = 'extension-x' WHERE id = ?").bind(e).bind(first).execute(t.pool()).await.unwrap();
    Device::update(t.pool(), id, &attrs(json!({ "command": "screen_first" }))).await.unwrap();
    let button = || async { body_json(call(&t, "/api/display", &[("Access-Token", &key), ("Update-Source", "button")]).await).await };

    let all = tokio::join!(button(), button(), button(), button());
    assert_eq!(all.0["action"], "button");
    assert_eq!(calls.load(Ordering::SeqCst), 1, "concurrent failing wakes share one attempt");
    button().await;
    assert_eq!(calls.load(Ordering::SeqCst), 1, "backoff after a failure");
    assert!(t.state.refresh_gates.lock().unwrap().len() <= 1);
}

#[tokio::test]
async fn button_wake_returns_the_command_selected_screen_when_selection_changes() {
    let (chrome, _) = fake_chrome(600, false).await;
    let t = Env::with(true, &[("CHROME_URL", chrome)]).await;
    let (key, id) = api_key(&t).await;
    let (first, last) = two_screen_playlist(&t, id).await;
    let e = sqlx::query_scalar::<_, i64>("INSERT INTO extension (name, label, kind, template) VALUES ('x', 'x', 'webhook', '<p>hi</p>') RETURNING id").fetch_one(t.pool()).await.unwrap();
    sqlx::query("UPDATE screen SET extension_id = ?, name = 'extension-x' WHERE id = ?").bind(e).bind(first).execute(t.pool()).await.unwrap();
    Device::update(t.pool(), id, &attrs(json!({ "command": "screen_first" }))).await.unwrap();
    let wake = async { body_json(call(&t, "/api/display", &[("Access-Token", &key), ("Update-Source", "button")]).await).await };
    let other_wake = async {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        Device::update(t.pool(), id, &attrs(json!({ "screen_id": last }))).await.unwrap();
    };
    let (r, _) = tokio::join!(wake, other_wake);
    let fresh = Screen::find(t.pool(), first).await.unwrap().unwrap();
    assert!(r["image_url"].is_string());
    assert_eq!(r["filename"].as_str(), fresh.image_name_with_timestamp().as_deref());
}

#[tokio::test]
async fn button_wake_refreshes_screen_whose_model_differs_from_the_device() {
    let (chrome, _) = fake_chrome(0, false).await;
    let t = Env::with(true, &[("CHROME_URL", chrome)]).await;
    let (key, id) = api_key(&t).await;
    let (first, _) = two_screen_playlist(&t, id).await;
    let device_model = Device::find(t.pool(), id).await.unwrap().unwrap().model_id;
    let other: i64 = sqlx::query_scalar("SELECT id FROM model WHERE id != ? AND bit_depth IN (1, 2) ORDER BY width * height LIMIT 1").bind(device_model).fetch_one(t.pool()).await.unwrap();
    let e = sqlx::query_scalar::<_, i64>("INSERT INTO extension (name, label, kind, template) VALUES ('x', 'x', 'webhook', '<p>hi</p>') RETURNING id").fetch_one(t.pool()).await.unwrap();
    sqlx::query("UPDATE screen SET extension_id = ?, name = 'extension-x', model_id = ? WHERE id = ?").bind(e).bind(other).bind(first).execute(t.pool()).await.unwrap();
    Device::update(t.pool(), id, &attrs(json!({ "command": "screen_first" }))).await.unwrap();
    let r = body_json(call(&t, "/api/display", &[("Access-Token", &key), ("Update-Source", "button")]).await).await;
    let fresh = Screen::find(t.pool(), first).await.unwrap().unwrap();
    assert!(r["image_url"].is_string());
    assert_eq!(r["filename"].as_str(), fresh.image_name_with_timestamp().as_deref());
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM screen WHERE name = 'extension-x'").fetch_one(t.pool()).await.unwrap();
    assert_eq!(n, 1, "no stray screen under the device's model");
}

#[tokio::test]
async fn button_wake_in_guest_mode_keeps_the_guest_screen_and_skips_extension_refresh() {
    let (chrome, calls) = fake_chrome(0, false).await;
    let t = Env::with(true, &[("CHROME_URL", chrome)]).await;
    let (key, id) = api_key(&t).await;
    let (first, _) = two_screen_playlist(&t, id).await;
    let e = sqlx::query_scalar::<_, i64>("INSERT INTO extension (name, label, kind, template) VALUES ('x', 'x', 'webhook', '<p>hi</p>') RETURNING id").fetch_one(t.pool()).await.unwrap();
    sqlx::query("UPDATE screen SET extension_id = ?, name = 'extension-x' WHERE id = ?").bind(e).bind(first).execute(t.pool()).await.unwrap();
    Device::update(t.pool(), id, &attrs(json!({ "command": "guest", "screen_duration": 60 }))).await.unwrap();
    call(&t, "/api/display", &[("Access-Token", &key), ("Update-Source", "button")]).await;
    let guest = current_screen(&t, id).await;
    assert_ne!(guest, first);
    assert_eq!(Screen::find(t.pool(), guest).await.unwrap().unwrap().kind, "guest");
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0, "the guest screen is not re-rendered as an extension refresh");
}

#[tokio::test]
async fn button_wake_refresh_rate_follows_the_fresh_cache_headers() {
    let upstream = serve(axum::Router::new().route("/data", axum::routing::get(|| async { ([("content-type", "application/json"), ("cache-control", "max-age=120")], r#"{"a":1}"#) }))).await;
    let (chrome, _) = fake_chrome(0, false).await;
    let t = Env::with(true, &[("CHROME_URL", chrome)]).await;
    let (key, id) = api_key(&t).await;
    let (first, _) = two_screen_playlist(&t, id).await;
    let e = Extension::create(t.pool(), &attrs(json!({ "name": "x", "label": "x", "kind": "poll", "template": "<p>hi</p>", "honor_cache_headers": true }))).await.unwrap();
    ExtensionExchange::create(t.pool(), &attrs(json!({ "extension_id": e.id, "template": format!("{upstream}/data") }))).await.unwrap();
    // cached state: expires far in the future, so the pre-refresh cap would leave the device rate (900)
    sqlx::query("UPDATE extension_exchange SET expires = json_array(datetime('now', '+1000 seconds'))").execute(t.pool()).await.unwrap();
    sqlx::query("UPDATE screen SET extension_id = ?, name = 'extension-x' WHERE id = ?").bind(e.id).bind(first).execute(t.pool()).await.unwrap();
    Device::update(t.pool(), id, &attrs(json!({ "command": "screen_first" }))).await.unwrap();
    let r = body_json(call(&t, "/api/display", &[("Access-Token", &key), ("Update-Source", "button")]).await).await;
    let rate = r["refresh_rate"].as_i64().unwrap();
    assert!((100..=120).contains(&rate), "refresh_rate {rate} should follow the fresh max-age=120");
}
