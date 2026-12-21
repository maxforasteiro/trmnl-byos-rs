mod web_support;

use axum::{Router, routing::get};
use serde_json::json;
use sha2::{Digest, Sha256};
use web_support::*;

async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

#[tokio::test]
async fn firmware_catalogue_browse_and_install() {
    let bin = b"CUSTOM-FIRMWARE".to_vec();
    let good = hex::encode(Sha256::digest(&bin));
    let bad = "0".repeat(64);
    let host = {
        let b = bin.clone();
        serve(Router::new().route("/a.bin", get(move || async move { b }))).await
    };
    let entry = |target: &str, tag: &str, url: &str, sha: &str| {
        json!({ "tag": tag, "targets": [{ "target": target, "status": "success", "files": [
            { "name": format!("{target}-full-flash.bin"), "sha256": good, "url": "http://ignored/x" },
            { "name": format!("{target}-application.bin"), "sha256": sha, "url": url }] }] })
    };
    let cat = json!([
        entry("Good", "v1.8.22", &format!("{host}/a.bin"), &good),
        entry("Bad", "v1.8.22", &format!("{host}/a.bin"), &bad),
        entry("Short", "v1.8.22", &format!("{host}/a.bin"), "abc"),
        entry("Ftp", "v1.8.22", "ftp://x/a.bin", &good),
    ]);
    let cat_url = serve(Router::new().route("/c.json", get(move || async move { axum::Json(cat) }))).await;

    let mut b = Browser::logged_in_with(|c| {
        c.firmware_catalogue_url = Some(format!("{cat_url}/c.json"));
        c.firmware_catalogue_allow_http = true;
    })
    .await;
    let r = b.get("/firmware/catalogue").await;
    assert!(r.contains("Good") && r.contains("Bad") && !r.contains("Short") && !r.contains("Ftp"), "{}", r.body);
    assert!(r.contains(r#"<option value="">All targets</option>"#) || r.contains(r#"<option value="" selected>All targets</option>"#), "{}", r.body);
    let r = b.get("/firmware/catalogue?target=Good").await;
    assert!(r.contains(r#"name="tag" value="v1.8.22""#) && !r.contains(r#"name="target" value="Bad""#));

    let r = b.post("/firmware/catalogue", &[("target", "Bad"), ("tag", "v1.8.22")]).await;
    assert_eq!(r.location(), "/firmware/catalogue");
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM firmware").fetch_one(&b.state.db).await.unwrap();
    assert_eq!(n, 0);

    let r = b.post("/firmware/catalogue", &[("target", "Good"), ("tag", "v1.8.22")]).await;
    assert_eq!(r.location(), "/firmware");
    let (v, t, id): (String, String, String) = sqlx::query_as("SELECT version, target, json_extract(attachment_data,'$.id') FROM firmware").fetch_one(&b.state.db).await.unwrap();
    assert_eq!((v.as_str(), t.as_str()), ("1.8.22", "Good"));
    assert_eq!(b.get(&format!("/uploads/{id}")).await.body, "CUSTOM-FIRMWARE");

    let r = b.post("/firmware/catalogue", &[("target", "Good"), ("tag", "v1.8.22")]).await;
    assert_eq!(r.location(), "/firmware/catalogue");
}

#[tokio::test]
async fn firmware_catalogue_disabled_and_https_only() {
    let mut b = Browser::logged_in().await;
    assert!(b.get("/firmware/catalogue").await.contains("No firmware catalogue configured"));
    let mut b = Browser::logged_in_with(|c| c.firmware_catalogue_url = Some("http://127.0.0.1:1/c.json".into())).await;
    assert!(b.get("/firmware/catalogue").await.contains("Invalid scheme"));
}

#[tokio::test]
async fn firmware_catalogue_host_allowlist_and_unique_index() {
    let bin = b"X".to_vec();
    let sha = hex::encode(Sha256::digest(&bin));
    let cat = json!([{ "tag": "v1.0.0", "targets": [{ "target": "T", "status": "success", "files": [{ "name": "T-application.bin", "sha256": sha, "url": "http://localhost:1/a.bin" }] }] }]);
    let url = serve(Router::new().route("/c.json", get(move || async move { axum::Json(cat) }))).await;
    // binary host (localhost) differs from the catalogue host (127.0.0.1)
    let mut b = Browser::logged_in_with(|c| {
        c.firmware_catalogue_url = Some(format!("{url}/c.json"));
        c.firmware_catalogue_allow_http = true;
    })
    .await;
    assert!(!b.get("/firmware/catalogue").await.contains(r#"name="target" value="T""#));
    let mut b = Browser::logged_in_with(|c| {
        c.firmware_catalogue_url = Some(format!("{url}/c.json"));
        c.firmware_catalogue_allow_http = true;
        c.firmware_catalogue_host_allowlist = vec!["LOCALHOST".into()];
    })
    .await;
    assert!(b.get("/firmware/catalogue").await.contains(r#"name="target" value="T""#));
    let ins = "INSERT INTO firmware (version, target) VALUES ('1.0.0', 'T')";
    sqlx::query(ins).execute(&b.state.db).await.unwrap();
    assert!(sqlx::query(ins).execute(&b.state.db).await.is_err());
}

#[tokio::test]
async fn firmware_catalogue_redirects_must_stay_on_allowed_hosts() {
    let bin = b"REDIR".to_vec();
    let sha = hex::encode(Sha256::digest(&bin));
    let target = serve(Router::new().route("/a.bin", get(move || async move { bin }))).await.replace("127.0.0.1", "localhost");
    let to = format!("{target}/a.bin");
    let origin = serve(Router::new().route("/r.bin", get(move || async move { axum::response::Redirect::temporary(&to) }))).await;
    let cat = json!([{ "tag": "v1.0.0", "targets": [{ "target": "R", "status": "success", "files": [{ "name": "R-application.bin", "sha256": sha, "url": format!("{origin}/r.bin") }] }] }]);
    let url = serve(Router::new().route("/c.json", get(move || async move { axum::Json(cat) }))).await;
    // catalogue and origin share the host 127.0.0.1; the redirect target (localhost) is not allowlisted
    let mut b = Browser::logged_in_with(|c| {
        c.firmware_catalogue_url = Some(format!("{url}/c.json"));
        c.firmware_catalogue_allow_http = true;
    })
    .await;
    let r = b.post("/firmware/catalogue", &[("target", "R"), ("tag", "v1.0.0")]).await;
    assert_eq!(r.location(), "/firmware/catalogue");
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM firmware").fetch_one(&b.state.db).await.unwrap(), 0);
    let mut b = Browser::logged_in_with(|c| {
        c.firmware_catalogue_url = Some(format!("{url}/c.json"));
        c.firmware_catalogue_allow_http = true;
        c.firmware_catalogue_host_allowlist = vec!["localhost".into()];
    })
    .await;
    let r = b.post("/firmware/catalogue", &[("target", "R"), ("tag", "v1.0.0")]).await;
    assert_eq!(r.location(), "/firmware");
}
