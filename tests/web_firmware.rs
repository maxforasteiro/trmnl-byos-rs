mod web_support;

use axum::http::StatusCode;
use web_support::*;

#[tokio::test]
async fn firmware_crud() {
    let mut b = Browser::logged_in().await;
    assert!(b.get("/firmware").await.contains("No firmware found."));
    assert!(b.get("/firmware/new").await.contains(r#"name="model_ids[]""#));
    let mid: i64 = sqlx::query_scalar("SELECT id FROM model ORDER BY label LIMIT 1").fetch_one(&b.state.db).await.unwrap();
    let mid_s = mid.to_string();

    let r = b.multipart("POST", "/firmware", &[("firmware[version]", "1.x")], &[]).await;
    assert!(r.contains("is in invalid format") && r.contains("must be filled"));

    let dir = b.state.config.public_root.clone();
    let r = b.multipart("POST", "/firmware", &[("firmware[version]", "1.2.3"), ("model_ids[]", &mid_s)], &[("firmware[attachment]", "x.bin", "application/octet-stream", b"BINARY")]).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.contains("1.2.3") && r.contains("6.0 B") && r.contains("1 model"), "{}", r.body);
    let _ = dir;
    let id: i64 = sqlx::query_scalar("SELECT id FROM firmware").fetch_one(&b.state.db).await.unwrap();
    let r = b.get(&format!("/firmware/{id}")).await;
    assert!(r.contains("<ul class=\"list\"><a href=\"/models/"));
    let file_id: String = sqlx::query_scalar("SELECT json_extract(attachment_data,'$.id') FROM firmware").fetch_one(&b.state.db).await.unwrap();
    assert!(b.get(&format!("/uploads/{file_id}")).await.body == "BINARY");

    let r = b.multipart("PUT", &format!("/firmware/{id}"), &[("firmware[version]", "1.2.4"), ("model_ids[]", &mid_s)], &[]).await;
    assert_eq!(r.location(), format!("/firmware/{id}"));
    assert!(b.get("/firmware?query=1.2.4").await.contains("1.2.4"));
    assert!(b.htmx_get("/firmware/new").await.body.starts_with("<title>New Firmware | Terminus</title>"));

    let r = b.delete(&format!("/firmware/{id}")).await;
    assert_eq!((r.status, r.body.as_str()), (StatusCode::OK, ""));
    assert_eq!(b.get(&format!("/uploads/{file_id}")).await.status, StatusCode::NOT_FOUND);
    let r = b.delete("/bulk/firmware").await;
    assert!(r.contains("No firmware found."));
}
