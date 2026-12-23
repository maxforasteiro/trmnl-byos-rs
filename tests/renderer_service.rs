use std::os::unix::fs::PermissionsExt;

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use tower::ServiceExt;
use trmnl_byos::{
    config::Config,
    render::{chromium, service},
};

const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

fn fake_chrome(dir: &std::path::Path) -> std::path::PathBuf {
    let p = dir.join("chrome");
    std::fs::write(&p, format!("#!/bin/sh\nfor a in \"$@\"; do case \"$a\" in --screenshot=*) echo {PNG_B64} | base64 -d > \"${{a#--screenshot=}}\";; esac; done\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

fn app(dir: &std::path::Path) -> axum::Router {
    service::router(service::Settings { bin: fake_chrome(dir), default_timeout: 5, concurrency: 2 })
}

async fn post(app: axum::Router, body: String) -> (StatusCode, Vec<u8>) {
    let res = app.oneshot(Request::post("/screenshot").body(Body::from(body)).unwrap()).await.unwrap();
    (res.status(), res.into_body().collect().await.unwrap().to_bytes().to_vec())
}

#[tokio::test]
async fn rejects_bad_requests() {
    let d = tempfile::tempdir().unwrap();
    let cases = [
        "not json".to_string(),
        r#"{"viewport":{"width":0,"height":10},"html":"x"}"#.into(),
        r#"{"viewport":{"width":10,"height":4097},"html":"x"}"#.into(),
        r#"{"viewport":{"width":10,"height":10},"url":"file:///etc/passwd"}"#.into(),
        r#"{"viewport":{"width":10,"height":10}}"#.into(),
        r#"{"viewport":{"width":10,"height":10},"html":"x","url":"https://a.b"}"#.into(),
    ];
    for c in cases {
        assert_eq!(post(app(d.path()), c.clone()).await.0, StatusCode::BAD_REQUEST, "{c}");
    }
    let big = format!(r#"{{"viewport":{{"width":1,"height":1}},"html":"{}"}}"#, "a".repeat(service::MAX_BODY));
    assert_eq!(post(app(d.path()), big).await.0, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn happy_path_and_up() {
    let d = tempfile::tempdir().unwrap();
    let (st, png) = post(app(d.path()), r#"{"viewport":{"width":10,"height":10},"html":"<p>x</p>"}"#.into()).await;
    assert_eq!((st, &png[..4]), (StatusCode::OK, &b"\x89PNG"[..]));
    let (st, _) = post(app(d.path()), r#"{"viewport":{"width":10,"height":10},"url":"https://example.com"}"#.into()).await;
    assert_eq!(st, StatusCode::OK);
    let res = app(d.path()).oneshot(Request::get("/up").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn app_remote_client_talks_to_renderer() {
    let d = tempfile::tempdir().unwrap();
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let router = app(d.path());
    tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
    let mut cfg = Config::for_test();
    cfg.chrome_url = Some(format!("http://{addr}"));
    let png = chromium::screenshot(&cfg, "<p>hi</p>", 100, 50).await.unwrap();
    assert!(png.starts_with(b"\x89PNG"));
    let png = chromium::screenshot_url(&cfg, "https://example.com", 100, 50).await.unwrap();
    assert!(png.starts_with(b"\x89PNG"));
    assert!(chromium::screenshot_url(&cfg, "file:///etc/passwd", 100, 50).await.is_err());
}
