mod api_support;
mod common;

use api_support::Env;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use base64::Engine;
use common::*;
use serde_json::{Value, json};
use trmnl_byos::models::{attrs, extension::Extension};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

async fn ext(t: &Env, kind: &str, data: Value) -> (Extension, String) {
    let e = Extension::create(t.pool(), &attrs(json!({ "name": format!("n{kind}"), "label": format!("N{kind}"), "kind": kind, "data": data }))).await.unwrap();
    let tok = Extension::find(t.pool(), e.id).await.unwrap().unwrap().webhook_token.unwrap();
    (e, tok)
}

async fn upload(t: &Env, tok: &str, ct: &str, body: Vec<u8>) -> (StatusCode, Value) {
    let r = t.send(Request::post(format!("/api/webhooks/{tok}/image")).header("content-type", ct).body(Body::from(body)).unwrap()).await;
    (r.status(), body_json(r).await)
}

#[tokio::test]
async fn screenshot_kind_is_accepted_and_validated_over_api() {
    let t = Env::new(true).await;
    let (e, _) = ext(&t, "screenshot", json!({"url": "https://example.com"})).await;
    assert_eq!(e.kind, "screenshot");
    let bad = t.json("POST", "/api/extensions", None, json!({"extension": {"name": "s", "label": "S", "kind": "screenshot", "data": {"url": "file:///etc/passwd"}}})).await;
    assert!(bad.status().is_client_error());
}

#[tokio::test]
async fn image_upload_formats() {
    let t = Env::new(true).await;
    let (e, tok) = ext(&t, "image", json!({})).await;

    let (s, b) = upload(&t, &tok, "image/png", PNG.to_vec()).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["message"], "Image uploaded successfully");
    assert!(b["image_url"].as_str().unwrap().contains("/uploads/"));
    let first = Extension::find(t.pool(), e.id).await.unwrap().unwrap().data["uploaded_image"].as_str().unwrap().to_owned();

    let uri = format!("data:image/bmp;base64,{}", base64::engine::general_purpose::STANDARD.encode(b"BMxx"));
    let (s, _) = upload(&t, &tok, "application/json", json!({"image": uri}).to_string().into_bytes()).await;
    assert_eq!(s, StatusCode::OK);
    let second = Extension::find(t.pool(), e.id).await.unwrap().unwrap().data["uploaded_image"].as_str().unwrap().to_owned();
    assert_ne!(first, second);

    let (s, b) = upload(&t, &tok, "image/gif", b"GIF89a".to_vec()).await;
    assert_eq!((s, b["error"].as_str().unwrap()), (StatusCode::BAD_REQUEST, "Unsupported image format. Expected PNG or BMP."));
    assert_eq!(upload(&t, &tok, "application/json", b"{}".to_vec()).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(upload(&t, &tok, "application/json", json!({"image": "x"}).to_string().into_bytes()).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(upload(&t, "nope", "image/png", PNG.to_vec()).await.0, StatusCode::NOT_FOUND);
    let (_, other) = {
        let e = Extension::create(t.pool(), &attrs(json!({ "name": "w", "label": "W", "kind": "webhook" }))).await.unwrap();
        (e.id, Extension::find(t.pool(), e.id).await.unwrap().unwrap().webhook_token.unwrap())
    };
    assert_eq!(upload(&t, &other, "image/png", PNG.to_vec()).await.0, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn alias_guards() {
    let t = Env::new(true).await;
    let (_, off) = ext(&t, "image", json!({})).await;
    assert_status(&t.get(&format!("/api/display/{off}/alias")).await, StatusCode::FORBIDDEN);
    let (e, _) = ext(&t, "static", json!({"alias": true})).await;
    let tok = Extension::find(t.pool(), e.id).await.unwrap().unwrap().webhook_token.unwrap();
    let r = t.get(&format!("/api/display/{tok}/alias?device-model=nope")).await;
    assert_status(&r, StatusCode::NOT_FOUND);
    assert_eq!(body_json(r).await["message"], "Device model 'nope' not found");
}

#[tokio::test]
async fn current_screen() {
    let t = Env::new(true).await;
    assert_status(&t.get("/api/current_screen").await, StatusCode::NOT_FOUND);
    let setup = t.send(Request::get("/api/setup").header("ID", "AA:BB:CC:DD:EE:02").header("Model", "og").header("FW-Version", "1.2.3").body(Body::empty()).unwrap()).await;
    let key = body_json(setup).await["api_key"].as_str().unwrap().to_owned();
    let r = t.send(Request::get("/api/current_screen").header("Access-Token", key).body(Body::empty()).unwrap()).await;
    assert_status(&r, StatusCode::OK);
    let b = body_json(r).await;
    assert_eq!(b["status"], 200);
    assert!(b["image_url"].as_str().unwrap().ends_with("/assets/setup.bmp"));
    assert_eq!(b["special_function"], "sleep");
}
