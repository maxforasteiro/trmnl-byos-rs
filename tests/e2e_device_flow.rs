//! End-to-end over a real TCP listener: admin login -> create playlist/device in the web UI -> device display + log
//! over the JSON API -> admin sees the log; then a brand new device runs setup -> display (Chromium needed for the
//! welcome screen, skipped when no Chrome is installed).
use std::collections::HashMap;

use serde_json::{Value, json};
use trmnl_byos::{
    auth,
    config::Config,
    db,
    models::{attrs, model::Model, user::User},
    render::{self, RenderRequest},
    state::AppState,
};

const PASSWORD: &str = "correct horse battery";

struct Client {
    base: String,
    http: reqwest::Client,
    cookies: HashMap<String, String>,
}

struct Res {
    status: u16,
    location: String,
    body: String,
}

impl Client {
    async fn send(&mut self, rb: reqwest::RequestBuilder) -> Res {
        let cookie = self.cookies.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
        let res = rb.header("cookie", cookie).send().await.unwrap();
        for v in res.headers().get_all("set-cookie") {
            let (pair, _) = v.to_str().unwrap().split_once(';').unwrap_or((v.to_str().unwrap(), ""));
            let (k, val) = pair.split_once('=').unwrap();
            if val.is_empty() {
                self.cookies.remove(k);
            } else {
                self.cookies.insert(k.into(), val.into());
            }
        }
        let status = res.status().as_u16();
        let location = res.headers().get("location").and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
        Res { status, location, body: res.text().await.unwrap() }
    }

    async fn get(&mut self, path: &str) -> Res {
        let rb = self.http.get(format!("{}{path}", self.base));
        self.send(rb).await
    }

    async fn csrf(&mut self, page: &str) -> String {
        let r = self.get(page).await;
        let i = r.body.find("name=\"_csrf_token\" value=\"").expect("csrf field") + 26;
        r.body[i..i + r.body[i..].find('"').unwrap()].to_owned()
    }

    async fn post(&mut self, path: &str, csrf: &str, fields: &[(&str, &str)]) -> Res {
        let mut f: Vec<(&str, &str)> = fields.to_vec();
        f.push(("_csrf_token", csrf));
        let rb = self.http.post(format!("{}{path}", self.base)).form(&f);
        self.send(rb).await
    }

    async fn api(&mut self, path: &str, headers: &[(&str, &str)]) -> (u16, Value) {
        let mut rb = self.http.get(format!("{}{path}", self.base));
        for (k, v) in headers {
            rb = rb.header(*k, *v);
        }
        let r = rb.send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
}

#[tokio::test]
async fn setup_display_log_and_admin_flow() {
    let dir = tempfile::tempdir().unwrap();
    let chrome = render::chromium::find_binary().is_some();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mut cfg = Config::for_test();
    cfg.public_root = dir.path().into();
    cfg.fonts_root = dir.path().join("fonts");
    cfg.api_uri = Some(base.clone());
    if !chrome {
        cfg.chrome_url = Some("http://127.0.0.1:1".into()); // renders fail fast
    }
    let pool = db::memory().await.unwrap();
    db::seed_embedded(&pool).await.unwrap();
    let state = AppState::new(pool, cfg);
    tokio::spawn(axum::serve(listener, trmnl_byos::app(state.clone()).into_make_service_with_connect_info::<std::net::SocketAddr>()).into_future());

    let model = Model::find_by(&state.db, &attrs(json!({"mime_type": "image/png", "bit_depth": 1, "rotation": 0}))).await.unwrap().unwrap();
    let hash = auth::hash_password_with_cost(PASSWORD, 4).unwrap();
    let u = User::register(&state.db, &attrs(json!({"email": "admin@example.com", "name": "Admin"})), &hash).await.unwrap();
    sqlx::query("UPDATE \"user\" SET status_id = 2 WHERE id = ?").bind(u.id).execute(&state.db).await.unwrap();

    // a screen with a real image (image pipeline needs no Chromium)
    let src = dir.path().join("src.png");
    image::RgbaImage::from_pixel(80, 48, image::Rgba([0, 0, 0, 255])).save(&src).unwrap();
    let mut req = RenderRequest::image("e2e", "E2E", src.to_str().unwrap(), false);
    req.model_id = Some(model.id);
    let screen = render::render_screen(&state, req).await.unwrap();

    let mut c = Client { base: base.clone(), http: reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap(), cookies: HashMap::new() };

    // web admin: unauthenticated redirect, wrong password, login
    assert_eq!(c.get("/devices").await.status, 302);
    let csrf = c.csrf("/login").await;
    assert_ne!(c.post("/login", &csrf, &[("login", "admin@example.com"), ("password", "wrong")]).await.status, 302);
    let csrf = c.csrf("/login").await;
    let r = c.post("/login", &csrf, &[("login", "admin@example.com"), ("password", PASSWORD)]).await;
    assert_eq!(r.status, 302, "{}", r.location);
    assert_eq!(c.get("/devices").await.status, 200);

    // create playlist + item + device through the UI
    let csrf = c.csrf("/playlists/new").await;
    let r = c.post("/playlists", &csrf, &[("playlist[label]", "Main"), ("playlist[name]", "main"), ("playlist[mode]", "automatic")]).await;
    assert!(r.status < 400, "{}", r.body);
    let pid: i64 = sqlx::query_scalar("SELECT id FROM playlist WHERE name = 'main'").fetch_one(&state.db).await.unwrap();
    let r = c.post(&format!("/playlists/{pid}/items"), &csrf, &[("playlist_item[screen_id]", &screen.id.to_string())]).await;
    assert!(r.status < 400, "{}", r.body);
    let (mid, pids) = (model.id.to_string(), pid.to_string());
    let r = c
        .post(
            "/devices",
            &csrf,
            &[
                ("device[label]", "Kitchen"),
                ("device[model_id]", &mid),
                ("device[playlist_id]", &pids),
                ("device[mac_address]", "AA:BB:CC:DD:EE:01"),
                ("device[api_key]", "E2EKEY"),
                ("device[refresh_rate]", "900"),
                ("device[image_timeout]", "0"),
                ("device[firmware_update]", "1"),
                ("device[firmware_reset]", "0"),
                ("device[display_compatibility]", "0"),
                ("device[display_profile]", "default"),
                ("device[command]", "screen_forward"),
                ("device[screen_duration]", "0"),
                ("device[touch_bar]", "tap"),
                ("device[sleep_start_at]", ""),
                ("device[sleep_stop_at]", ""),
            ],
        )
        .await;
    assert!(r.status < 400 && !r.body.contains("must be"), "{}", r.body);
    let did: i64 = sqlx::query_scalar("SELECT id FROM device WHERE api_key = 'E2EKEY'").fetch_one(&state.db).await.unwrap();

    // device: display -> image served over HTTP -> log -> admin sees it
    let (st, d) = c.api("/api/display", &[("Access-Token", "E2EKEY"), ("FW-Version", "1.2.3"), ("RSSI", "-55")]).await;
    assert_eq!(st, 200, "{d}");
    assert_eq!(d["refresh_rate"], 900);
    let url = d["image_url"].as_str().unwrap().to_owned();
    assert!(url.starts_with(&base), "{url}");
    let img = reqwest::get(&url).await.unwrap();
    assert_eq!(img.status(), 200);
    assert!(img.bytes().await.unwrap().starts_with(b"\x89PNG"));
    assert_eq!(c.api("/api/display", &[("Access-Token", "nope")]).await.0, 404);

    let log = json!({"logs": [{"battery_voltage": 3.9, "created_at": 1_742_022_124, "firmware_version": "1.2.3", "free_heap_size": 1, "id": 1, "level": "info",
        "max_alloc_size": 2, "message": "e2e-log-line", "refresh_rate": 300, "retry": 1, "sleep_duration": 5, "source_line": 7, "source_path": "a.c",
        "special_function": "none", "wake_reason": "timer", "wifi_signal": -50, "wifi_status": "connected"}]});
    let r = c.http.post(format!("{base}/api/log")).header("Access-Token", "E2EKEY").json(&log).send().await.unwrap();
    assert_eq!(r.status(), 204);
    assert!(c.get(&format!("/devices/{did}/logs")).await.body.contains("e2e-log-line"));
    assert!(c.get(&format!("/devices/{did}")).await.body.contains("Kitchen"));

    // brand-new device: setup -> display (welcome screen is HTML, so Chromium is required)
    let (st, s) = c.api("/api/setup", &[("ID", "AA:BB:CC:DD:EE:02"), ("Model", "og"), ("FW-Version", "1.2.3")]).await;
    assert_eq!(st, 200, "{s}");
    let key = s["api_key"].as_str().unwrap().to_owned();
    assert_eq!(key.len(), 30);
    if chrome {
        let (st, d) = c.api("/api/display", &[("Access-Token", &key)]).await;
        assert_eq!(st, 200, "{d}");
        let bytes = reqwest::get(d["image_url"].as_str().unwrap()).await.unwrap().bytes().await.unwrap();
        assert!(bytes.starts_with(b"\x89PNG") || bytes.starts_with(b"BM"));
    }
}
