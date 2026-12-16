mod web_support;

use axum::http::StatusCode;
use web_support::*;

const NEW: [(&str, &str); 12] = [
    ("model[label]", "Mine"),
    ("model[name]", "mine"),
    ("model[description]", "d"),
    ("model[mime_type]", "image/png"),
    ("model[colors]", "2"),
    ("model[bit_depth]", "1"),
    ("model[rotation]", "0"),
    ("model[offset_x]", "0"),
    ("model[offset_y]", "0"),
    ("model[scale_factor]", "1.5"),
    ("model[width]", "800"),
    ("model[height]", "480"),
];

#[tokio::test]
async fn models_crud_clone_export_import() {
    let mut b = Browser::logged_in().await;
    let r = b.get("/models").await;
    assert!(r.contains("TRMNL OG (2-bit)") && r.contains("bit-card model") && r.contains("popover-import"));
    assert!(b.get("/models/new").await.contains("New Model"));

    let mut bad = NEW.to_vec();
    bad[3] = ("model[mime_type]", "text/plain");
    bad.push(("model[css]", "[1]"));
    let r = b.post("/models", &bad).await;
    assert!(r.contains("must be an image") && r.contains("must be a JSON object"));

    let mut ok = NEW.to_vec();
    ok.push(("model[css]", r#"{"a":1}"#));
    let r = b.post("/models", &ok).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.headers.get("hx-push-url").unwrap(), "/models");
    assert!(r.contains("Mine") && r.contains("Terminus"));
    let r = b.post("/models", &ok).await;
    assert!(r.contains("must be unique"), "{}", r.body);

    let id: i64 = sqlx::query_scalar("SELECT id FROM model WHERE name='mine'").fetch_one(&b.state.db).await.unwrap();
    let r = b.get(&format!("/models/{id}")).await;
    assert!(r.contains("1.5") && r.contains("data-mode=\"read\"") && r.contains(">All<"));
    assert!(b.get(&format!("/models/{id}/edit")).await.contains("Edit Model"));
    let mut upd = NEW.to_vec();
    upd[0] = ("model[label]", "Mine 2");
    let r = b.put(&format!("/models/{id}"), &upd).await;
    assert!(r.contains("Mine 2"));

    let r = b.get(&format!("/models/{id}/clone/new")).await;
    assert!(r.contains("Mine 2 Clone") && r.contains("mine_clone"));
    let r = b.post(&format!("/models/{id}/clone"), &[("model[label]", "Mine 2"), ("model[name]", "mine_clone")]).await;
    assert!(r.contains("must be unique"));
    let r = b.post(&format!("/models/{id}/clone"), &[("model[label]", "Copy"), ("model[name]", "copy")]).await;
    assert_eq!(r.location(), "/models");

    let r = b.get(&format!("/models/{id}/export")).await;
    assert_eq!(r.headers.get("content-type").unwrap(), "application/zip");

    let mut b2 = Browser::logged_in().await;
    let bytes = trmnl_byos::web::archive::zip_files(&[("configuration.yml", b"version: 1.0.0\nlabel: Imp\nname: imp\nwidth: 10\nheight: 10\n")]).unwrap();
    let r = b2.multipart("POST", "/models/import", &[], &[("model[attachment]", "m.zip", "application/zip", &bytes)]).await;
    assert_eq!(r.location(), "/models");
    assert!(b2.get("/models").await.contains("Model imported!"));
    let bytes = trmnl_byos::web::archive::zip_files(&[("configuration.yml", b"label: Imp\nname: imp\n")]).unwrap();
    b2.multipart("POST", "/models/import", &[], &[("model[attachment]", "m.zip", "application/zip", &bytes)]).await;
    assert!(b2.get("/models").await.contains("Import version is missing."));

    let r = b.delete(&format!("/models/{id}")).await;
    assert_eq!((r.status, r.body.as_str()), (StatusCode::OK, ""));
    assert_eq!(b.get(&format!("/models/{id}")).await.status, StatusCode::NOT_FOUND);
    assert!(b.get("/models?query=copy").await.contains("Copy"));
}
