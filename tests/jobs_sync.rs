mod common;

use axum::{Router, routing::get};
use common::*;
use serde_json::json;
use trmnl_byos::{
    jobs::sync,
    models::{attrs, device::Device, device_sensor::DeviceSensor, firmware::Firmware, model::Model, palette::Palette},
};

const PALETTES: &str = include_str!("../data/palettes.json");
const MODELS: &str = include_str!("../data/models.json");

fn catalogue() -> Router {
    Router::new().route("/palettes", get(|| async { PALETTES })).route("/models", get(|| async { MODELS }))
}

#[tokio::test]
async fn model_sync_fetches_palettes_then_models_and_keeps_user_models() {
    let t = TestApp::new().await;
    Model::create(t.pool(), &attrs(json!({ "name": "mine", "label": "Mine", "kind": "terminus", "width": 10, "height": 10 }))).await.unwrap();
    Model::create(t.pool(), &attrs(json!({ "name": "gone", "label": "Gone", "kind": "trmnl", "width": 10, "height": 10 }))).await.unwrap();
    let base = serve(catalogue()).await;
    sync::sync_models(&t.state, &base).await.unwrap();
    assert!(!Palette::all(t.pool()).await.unwrap().is_empty());
    let names: Vec<String> = Model::all(t.pool()).await.unwrap().into_iter().map(|m| m.name).collect();
    assert!(names.contains(&"mine".to_string()));
    assert!(!names.contains(&"gone".to_string()));
    assert!(names.len() > 2);
}

#[tokio::test]
async fn model_sync_error_keeps_models_when_palettes_fail() {
    let t = TestApp::seeded().await;
    let before = Model::all(t.pool()).await.unwrap().len();
    let base = serve(Router::new().route("/models", get(|| async { MODELS }))).await;
    assert!(sync::sync_models(&t.state, &base).await.is_err());
    assert_eq!(Model::all(t.pool()).await.unwrap().len(), before);
}

#[tokio::test]
async fn download_rules() {
    let t = TestApp::new().await;
    assert_eq!(sync::download(&t.state, "http://trmnl.com/x", &sync::FIRMWARE_HOSTS, false).await.unwrap_err(), "Invalid scheme (use HTTPS)");
    assert_eq!(sync::download(&t.state, "https://evil.test/x", &sync::FIRMWARE_HOSTS, false).await.unwrap_err(), "Blocked domain");
    assert_eq!(sync::download(&t.state, "https://trmnl.com.evil.test/x", &sync::FIRMWARE_HOSTS, false).await.unwrap_err(), "Blocked domain");
}

#[tokio::test]
async fn firmware_sync_skips_unknown_models_and_blocked_urls() {
    let dir = tempfile::tempdir().unwrap();
    let t = app_in(dir.path()).await;
    let feed = json!({ "data": [{ "model": "nope", "latest": "1.0.0", "url": "https://trmnl.com/a.bin", "versions": [] }] }).to_string();
    let base = serve(Router::new().route("/firmware", get(move || async move { feed }))).await;
    sync::sync_firmware(&t.state, &base, &sync::FIRMWARE_HOSTS, false).await.unwrap();
    assert!(Firmware::all(t.pool()).await.unwrap().is_empty());
}

#[tokio::test]
async fn firmware_sync_downloads_and_stores() {
    let dir = tempfile::tempdir().unwrap();
    let t = app_in(dir.path()).await;
    Model::create(t.pool(), &attrs(json!({ "name": "og", "label": "OG", "kind": "trmnl", "width": 800, "height": 480 }))).await.unwrap();
    let bin = serve(Router::new().route("/fw.bin", get(|| async { "BINARY" }))).await;
    let feed = json!({ "data": [{ "model": "og", "latest": "1.2.3", "url": format!("{bin}/fw.bin"), "versions": [] }] }).to_string();
    let base = serve(Router::new().route("/firmware", get(move || async move { feed }))).await;
    sync::sync_firmware(&t.state, &base, &sync::FIRMWARE_HOSTS, false).await.unwrap();
    assert!(Firmware::all(t.pool()).await.unwrap().is_empty(), "http + host not allow-listed is refused");
    sync::sync_firmware(&t.state, &base, &[], true).await.unwrap();
    let fw = Firmware::all(t.pool()).await.unwrap();
    assert_eq!(fw.len(), 1);
    assert_eq!(fw[0].version, "1.2.3");
    let id = fw[0].attachment_id().unwrap();
    assert_eq!(std::fs::read(dir.path().join("public/uploads").join(id)).unwrap(), b"BINARY");
    sync::sync_firmware(&t.state, &base, &[], true).await.unwrap();
    assert_eq!(Firmware::all(t.pool()).await.unwrap().len(), 1, "existing version is kept");
}

#[tokio::test]
async fn fonts_sync_prunes_unlisted_and_keeps_existing() {
    let dir = tempfile::tempdir().unwrap();
    let t = app_in(dir.path()).await;
    let root = dir.path().join("fonts");
    std::fs::create_dir_all(&root).unwrap();
    for n in sync::FONTS {
        std::fs::write(root.join(n), "f").unwrap();
    }
    std::fs::write(root.join("stale.ttf"), "x").unwrap();
    sync::sync_fonts(&t.state, &root, "https://trmnl.com/fonts", &["trmnl.com"], false).await.unwrap();
    assert!(!root.join("stale.ttf").exists());
    assert!(root.join("Inter.ttf").exists());
}

#[tokio::test]
async fn sensors_sync_inserts_once_per_device_and_validates() {
    let dir = tempfile::tempdir().unwrap();
    let t = app_in(dir.path()).await;
    sync::sync_sensors(&t.state).await.unwrap(); // absent file is a no-op
    let model = Model::create(t.pool(), &attrs(json!({ "name": "m", "label": "M", "width": 1, "height": 1 }))).await.unwrap();
    for i in 0..2 {
        Device::create(t.pool(), &attrs(json!({ "label": format!("d{i}"), "model_id": model.id, "mac_address": format!("AA:00:00:00:00:0{i}"), "api_key": format!("k{i}") }))).await.unwrap();
    }
    let file = json!({ "data": [
        { "make": "Bosch", "model": "BME", "kind": "temperature", "value": 21.5, "unit": "C", "created_at": 1_700_000_000 },
        { "make": "Bosch", "model": "BME", "kind": "bogus", "value": 1.0, "unit": "C", "created_at": 1_700_000_000 },
        { "make": "Bosch", "kind": "humidity", "value": 1.0, "unit": "%", "created_at": 1_700_000_000 }
    ] });
    std::fs::write(dir.path().join("sensors.json"), file.to_string()).unwrap();
    for _ in 0..3 {
        sync::sync_sensors(&t.state).await.unwrap();
    }
    let rows = DeviceSensor::all(t.pool()).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.source == "server" && r.kind == "temperature"));
}
