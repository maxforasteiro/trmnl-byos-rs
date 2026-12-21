mod common;

use axum::{Router, http::StatusCode, routing::get};
use common::*;
use serde_json::{Value, json};
use trmnl_byos::{
    extensions::{exchange, generate},
    jobs::{self, kind},
    models::{attrs, device::Device, extension::Extension, extension_exchange::ExtensionExchange, model::Model},
};

async fn mk_model(t: &TestApp) -> Model {
    Model::create(t.pool(), &attrs(json!({ "name": "og", "label": "OG", "width": 800, "height": 480, "css": { "variables": [["--screen-w", "800px"]] } }))).await.unwrap()
}

fn upstream() -> Router {
    Router::new()
        .route("/data", get(|| async { ([("content-type", "application/json")], r#"{"name":"Ada"}"#) }))
        .route("/csv", get(|| async { ([("content-type", "text/csv; charset=utf-8")], "a,b\n1,2\n") }))
        .route("/missing", get(|| async { (StatusCode::NOT_FOUND, [("content-type", "text/plain")], "nope") }))
        .route("/html", get(|| async { ([("content-type", "text/html")], "<p>") }))
}

async fn poll_ext(t: &TestApp, base: &str, template: &str, tpl: &str) -> (Extension, ExtensionExchange) {
    let e = Extension::create(t.pool(), &attrs(json!({ "name": "weather", "label": "Weather", "kind": "poll", "template": tpl }))).await.unwrap();
    let ex = ExtensionExchange::create(t.pool(), &attrs(json!({ "extension_id": e.id, "template": template.replace("BASE", base) }))).await.unwrap();
    (e, ex)
}

#[tokio::test]
async fn refresh_merges_data_and_rebuilds_errors() {
    let t = TestApp::new().await;
    let base = serve(upstream()).await;
    let (_, ex) = poll_ext(&t, &base, "BASE/data BASE/missing BASE/csv", "").await;
    exchange::refresh(&t.state, &ex).await.unwrap();
    let ex = ExtensionExchange::find(t.pool(), ex.id).await.unwrap().unwrap();
    assert_eq!(ex.data.0, json!({ "source_1": { "name": "Ada" }, "source_3": [{ "a": "1", "b": "2" }] }));
    assert_eq!(ex.errors["source_2"]["code"], 404);
    assert_eq!(ex.errors["source_2"]["body"], "nope");
    assert!(ex.refreshed_at.is_some());

    // stale data of a source is retained when it fails later; errors are rebuilt each time
    let a = attrs(json!({ "template": format!("{base}/missing") }));
    ExtensionExchange::update(t.pool(), ex.id, &a).await.unwrap();
    let ex = ExtensionExchange::find(t.pool(), ex.id).await.unwrap().unwrap();
    exchange::refresh(&t.state, &ex).await.unwrap();
    let ex = ExtensionExchange::find(t.pool(), ex.id).await.unwrap().unwrap();
    assert_eq!(ex.data["source_1"], json!({ "name": "Ada" }));
    assert_eq!(ex.errors.as_object().unwrap().keys().collect::<Vec<_>>(), ["source_1"]);
}

#[tokio::test]
async fn unknown_mime_and_unreachable_host_are_errors_not_failures() {
    let t = TestApp::new().await;
    let base = serve(upstream()).await;
    let (_, ex) = poll_ext(&t, &base, "BASE/html http://127.0.0.1:1/x", "").await;
    exchange::refresh(&t.state, &ex).await.unwrap();
    let ex = ExtensionExchange::find(t.pool(), ex.id).await.unwrap().unwrap();
    assert_eq!(ex.errors["source_1"]["body"], "Unknown MIME Type: text/html.");
    assert_eq!(ex.errors["source_2"]["body"], "Unable to connect");
}

#[tokio::test]
async fn poll_generation_renders_template_with_model_context() {
    let t = TestApp::new().await;
    let model = mk_model(&t).await;
    let base = serve(upstream()).await;
    let (e, _) = poll_ext(&t, &base, "BASE/data", "<div class=\"{{ extension.css_classes }}\">{{ source_1.name }} {{ extension.label }}</div>").await;
    let html = generate::build_html(&t.state, &e, Some(model.id), None).await.unwrap();
    assert!(html.contains("<div class=\"screen screen--og screen--1bit screen--landscape\">Ada Weather</div>"), "{html}");
    assert!(html.contains("--screen-w: 800px;"));
}

#[tokio::test]
async fn static_image_and_webhook_kinds() {
    let t = TestApp::new().await;
    let mk = |kind: &str, tpl: &str, extra: Value| {
        let mut a = attrs(json!({ "name": kind, "label": kind, "kind": kind, "template": tpl }));
        a.extend(extra.as_object().unwrap().clone());
        a
    };
    let s =
        Extension::create(t.pool(), &mk("static", "{{ source_1.x }}|{{ extension.values.city }}", json!({ "static_body": { "x": "hello" }, "fields": [{ "keyname": "city", "default": "Rome" }] })))
            .await
            .unwrap();
    assert_eq!(generate::generate(&t.state, &s, generate::context(&t.state, &s, None, None).await.unwrap()).await.unwrap(), "hello|Rome");
    let i = Extension::create(
        t.pool(),
        &mk("image", "{{ source_1.url }}|{{ extension.values.city }}", json!({ "data": { "values": { "city": "Oslo" } }, "fields": [{ "keyname": "city", "default": "Rome" }] })),
    )
    .await
    .unwrap();
    ExtensionExchange::create(t.pool(), &attrs(json!({ "extension_id": i.id, "template": "https://img.test/a.png" }))).await.unwrap();
    assert_eq!(generate::generate(&t.state, &i, generate::context(&t.state, &i, None, None).await.unwrap()).await.unwrap(), "https://img.test/a.png|Oslo");
    let w = Extension::create(t.pool(), &mk("webhook", "{{ extension.label }}", json!({}))).await.unwrap();
    assert_eq!(generate::generate(&t.state, &w, generate::context(&t.state, &w, None, None).await.unwrap()).await.unwrap(), "webhook");
    let bad = Extension::create(t.pool(), &mk("secure", "x", json!({}))).await.unwrap();
    let err = generate::generate(&t.state, &bad, json!({})).await.unwrap_err();
    assert!(err.downcast_ref::<generate::Permanent>().is_some());
}

#[tokio::test]
async fn batch_prefers_devices_over_models() {
    let t = TestApp::new().await;
    let model = mk_model(&t).await;
    let device = Device::create(t.pool(), &attrs(json!({ "label": "d", "model_id": model.id, "mac_address": "AA:00:00:00:00:01", "api_key": "k" }))).await.unwrap();
    let e = Extension::create_with_models(t.pool(), &attrs(json!({ "name": "x", "label": "X", "kind": "webhook" })), &[model.id]).await.unwrap();
    t.state.jobs.enqueue(kind::BATCH_EXTENSION, json!([e.id])).await.unwrap();
    assert!(jobs::queue::work_once(&t.state).await.unwrap());
    let args: Vec<String> = sqlx::query_scalar("SELECT args FROM job WHERE kind = 'extension_screen'").fetch_all(t.pool()).await.unwrap();
    assert_eq!(args, [json!([e.id, model.id]).to_string()]);

    sqlx::query("DELETE FROM job").execute(t.pool()).await.unwrap();
    Extension::update_with_devices(t.pool(), e.id, &attrs(json!({})), &[device.id]).await.unwrap();
    t.state.jobs.enqueue(kind::BATCH_EXTENSION, json!([e.id])).await.unwrap();
    jobs::queue::work_once(&t.state).await.unwrap();
    let args: Vec<String> = sqlx::query_scalar("SELECT args FROM job WHERE kind = 'extension_screen'").fetch_all(t.pool()).await.unwrap();
    assert_eq!(args, [json!([e.id, null, device.id]).to_string()]);
}

#[tokio::test]
async fn missing_records_are_logged_not_retried() {
    let t = TestApp::new().await;
    for (k, a) in [(kind::BATCH_EXTENSION, json!([99])), (kind::EXTENSION_SCREEN, json!([99, 1])), (kind::EXCHANGE_REFRESH, json!([99]))] {
        t.state.jobs.enqueue(k, a).await.unwrap();
        jobs::queue::work_once(&t.state).await.unwrap();
    }
    assert_eq!(t.state.jobs.count("ready").await.unwrap(), 0);
    assert_eq!(t.state.jobs.count("dead").await.unwrap(), 0);
}

#[tokio::test]
async fn attachment_delete_jobs_remove_files_and_reject_traversal() {
    let dir = tempfile::tempdir().unwrap();
    let t = app_in(dir.path()).await;
    let up = dir.path().join("public/uploads");
    std::fs::create_dir_all(up.join("cache")).unwrap();
    std::fs::write(up.join("0123456789abcdef0123456789abcdef.png"), "x").unwrap();
    std::fs::write(up.join("cache/fedcba9876543210fedcba9876543210.png"), "x").unwrap();
    t.state.jobs.enqueue(kind::STORE_DELETE, json!(["0123456789abcdef0123456789abcdef.png"])).await.unwrap();
    t.state.jobs.enqueue(kind::CACHE_DELETE, json!(["fedcba9876543210fedcba9876543210.png"])).await.unwrap();
    t.state.jobs.enqueue(kind::STORE_DELETE, json!(["00000000000000000000000000000000.png"])).await.unwrap();
    for _ in 0..3 {
        jobs::queue::work_once(&t.state).await.unwrap();
    }
    assert!(!up.join("0123456789abcdef0123456789abcdef.png").exists() && !up.join("cache/fedcba9876543210fedcba9876543210.png").exists());
    assert_eq!(t.state.jobs.count("ready").await.unwrap(), 0);

    t.state.jobs.enqueue(kind::STORE_DELETE, json!(["../outside"])).await.unwrap();
    jobs::queue::work_once(&t.state).await.unwrap();
    assert_eq!(t.state.jobs.count("ready").await.unwrap(), 1, "invalid id fails and is retried later");
}

#[tokio::test]
async fn screen_upsert_job_stores_image_source_and_ignores_invalid_attrs() {
    let dir = tempfile::tempdir().unwrap();
    let t = app_in(dir.path()).await;
    let model = mk_model(&t).await;
    let src = dir.path().join("in.png");
    image::RgbImage::from_pixel(8, 8, image::Rgb([255, 255, 255])).save(&src).unwrap();
    let attrs = json!({ "label": "Pic", "name": "pic", "uri": src.to_str().unwrap(), "preprocessed": true });
    t.state.jobs.enqueue(kind::SCREEN_UPSERT, json!([model.id, attrs])).await.unwrap();
    t.state.jobs.enqueue(kind::SCREEN_UPSERT, json!([model.id, { "label": "x" }])).await.unwrap();
    jobs::queue::work_once(&t.state).await.unwrap();
    jobs::queue::work_once(&t.state).await.unwrap();
    assert_eq!(t.state.jobs.count("ready").await.unwrap(), 0);
    let screens = trmnl_byos::models::screen::Screen::all(t.pool()).await.unwrap();
    assert_eq!(screens.len(), 1);
    assert_eq!(screens[0].name, "pic");
}

#[tokio::test]
async fn extension_screen_job_renders_when_chrome_is_available() {
    if trmnl_byos::render::chromium::find_binary().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let t = app_in(dir.path()).await;
    let model = mk_model(&t).await;
    let e = Extension::create(t.pool(), &attrs(json!({ "name": "w", "label": "W", "kind": "webhook", "template": "<p>hi</p>" }))).await.unwrap();
    t.state.jobs.enqueue(kind::EXTENSION_SCREEN, json!([e.id, model.id])).await.unwrap();
    jobs::queue::work_once(&t.state).await.unwrap();
    let screens = trmnl_byos::models::screen::Screen::all(t.pool()).await.unwrap();
    assert_eq!((screens.len(), screens[0].name.as_str()), (1, "extension-w"));
}

#[tokio::test]
async fn cache_headers_expiry_is_absolute_and_ignores_uncacheable_sources() {
    let t = TestApp::new().await;
    let json_with = |cc: &'static str, delay: u64| {
        get(move || async move {
            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            ([("content-type", "application/json"), ("cache-control", cc)], "{}")
        })
    };
    let router =
        Router::new().route("/a", json_with("max-age=1", 0)).route("/d", json_with("max-age=600", 0)).route("/b", json_with("no-store", 2500)).route("/c", json_with("no-cache, max-age=60", 0));
    let base = serve(router).await;
    let (_, ex) = poll_ext(&t, &base, "BASE/a BASE/b BASE/c BASE/d", "").await;
    let stored = || async { ExtensionExchange::find(t.pool(), ex.id).await.unwrap().unwrap().expires.0 };

    // Off by default: nothing stored.
    exchange::refresh(&t.state, &ex).await.unwrap();
    assert!(stored().await.is_empty());

    sqlx::query("UPDATE extension SET honor_cache_headers = 1").execute(t.pool()).await.unwrap();
    let start = trmnl_byos::models::now();
    exchange::refresh(&t.state, &ex).await.unwrap();
    // /b and /c are non-cacheable and dropped; /a (max-age=1) and /d (max-age=600, fetched after the 2.5s /b delay)
    // are both kept, each anchored at its own header time.
    let mut at: Vec<i64> = stored().await.iter().map(|e| (chrono::NaiveDateTime::parse_from_str(e, "%Y-%m-%d %H:%M:%S").unwrap() - start).num_seconds()).collect();
    at.sort();
    assert_eq!(at.len(), 2, "{at:?}");
    assert!((0..=2).contains(&at[0]) && (600..=604).contains(&at[1]), "{at:?}");
}
