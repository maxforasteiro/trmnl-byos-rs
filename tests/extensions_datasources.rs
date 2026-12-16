mod common;

use axum::http::StatusCode;
use common::*;
use serde_json::{Value, json};
use trmnl_byos::models::{attrs, extension::Extension};

async fn hook(t: &TestApp, kind: &str) -> String {
    let e = Extension::create(t.pool(), &attrs(json!({ "name": "wh", "label": "WH", "kind": kind }))).await.unwrap();
    Extension::find(t.pool(), e.id).await.unwrap().unwrap().webhook_token.expect("trigger assigns token")
}

async fn post(t: &TestApp, token: &str, body: Value) -> (StatusCode, Value) {
    let r = t.json("POST", &format!("/api/webhooks/{token}"), None, body).await;
    (r.status(), body_json(r).await)
}

#[tokio::test]
async fn webhook_merge_flow() {
    let t = TestApp::new().await;
    let tok = hook(&t, "webhook").await;
    assert_eq!(tok.len(), 36);

    assert_eq!(post(&t, &tok, json!({"merge_variables": {"a": {"x": 1}, "l": [1, 2]}})).await.0, StatusCode::OK);
    post(&t, &tok, json!({"merge_variables": {"a": {"y": 2}, "l": [3]}, "merge_strategy": "deep_merge"})).await;
    let g = body_json(t.get(&format!("/api/webhooks/{tok}")).await).await;
    assert_eq!(g, json!({"merge_variables": {"a": {"x": 1, "y": 2}, "l": [3]}}));

    post(&t, &tok, json!({"merge_variables": {"l": [4, 5]}, "merge_strategy": "stream", "stream_limit": 2})).await;
    let g = body_json(t.get(&format!("/api/webhooks/{tok}")).await).await;
    assert_eq!(g["merge_variables"]["l"], json!([4, 5]));

    // replace by default
    post(&t, &tok, json!({"merge_variables": {"z": 1}})).await;
    assert_eq!(body_json(t.get(&format!("/api/webhooks/{tok}")).await).await, json!({"merge_variables": {"z": 1}}));
}

#[tokio::test]
async fn webhook_errors() {
    let t = TestApp::new().await;
    let tok = hook(&t, "webhook").await;
    assert_eq!(post(&t, &tok, json!({"x": 1})).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(post(&t, &tok, json!({"merge_variables": {}, "merge_strategy": "bogus"})).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(post(&t, &tok, json!({"merge_variables": {}, "stream_limit": 0})).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(post(&t, "nope", json!({})).await.0, StatusCode::NOT_FOUND);
    let big = "x".repeat(trmnl_byos::api::webhooks::MAX_PAYLOAD_BYTES + 10);
    let (s, b) = post(&t, &tok, json!({"merge_variables": {"big": big}})).await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(b["error"], "Data payload exceeds maximum allowed size");
    let poll = hook_poll(&t).await;
    assert_eq!(post(&t, &poll, json!({"merge_variables": {}})).await.0, StatusCode::BAD_REQUEST);
}

async fn hook_poll(t: &TestApp) -> String {
    let e = Extension::create(t.pool(), &attrs(json!({ "name": "p", "label": "P", "kind": "poll" }))).await.unwrap();
    Extension::find(t.pool(), e.id).await.unwrap().unwrap().webhook_token.unwrap()
}

#[tokio::test]
async fn post_body_liquid_and_idx_view() {
    use axum::{Router, body::Bytes, http::HeaderMap, routing::post};
    use trmnl_byos::{extensions::exchange, models::extension_exchange::ExtensionExchange};
    let echo = Router::new().route(
        "/echo",
        post(|h: HeaderMap, b: Bytes| async move {
            let ct = h.get("content-type").unwrap().to_str().unwrap().to_owned();
            ([("content-type", "application/json")], json!({"ct": ct, "body": String::from_utf8_lossy(&b)}).to_string())
        }),
    );
    let t = TestApp::new().await;
    let base = serve(echo).await;
    let e = Extension::create(t.pool(), &attrs(json!({ "name": "p", "label": "Cal", "kind": "poll" }))).await.unwrap();
    let mk = |headers: Value, body: Value| attrs(json!({ "extension_id": e.id, "verb": "post", "template": format!("{base}/echo {base}/nope"), "headers": headers, "body": body }));
    let json_ex = ExtensionExchange::create(t.pool(), &mk(json!({}), json!({"label": "{{ extension.label }}"}))).await.unwrap();
    let form_ex = ExtensionExchange::create(t.pool(), &mk(json!({"Content-Type": "application/x-www-form-urlencoded"}), json!({"q": "{{ extension.label }} x"}))).await.unwrap();
    exchange::refresh(&t.state, &json_ex).await.unwrap();
    exchange::refresh(&t.state, &form_ex).await.unwrap();
    let all = exchange::for_extension(&t.state, e.id).await.unwrap();
    assert_eq!(all[0].data["source_1"], json!({"ct": "application/json", "body": r#"{"label":"Cal"}"#}));
    assert_eq!(all[1].data["source_1"], json!({"ct": "application/x-www-form-urlencoded", "body": "q=Cal+x"}));
    let idx = exchange::idx_view(&all);
    assert_eq!(idx["IDX_0"]["ct"], "application/json");
    assert_eq!(idx["IDX_1"], json!({"error": "Failed to fetch data"}));
    assert_eq!(idx["IDX_3"], json!({"error": "Failed to fetch data"}));
}
