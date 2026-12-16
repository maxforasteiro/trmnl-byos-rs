mod common;

use serde_json::json;
use trmnl_byos::{
    config::Config,
    db,
    models::{attrs, model::Model, screen::Screen},
    render::{self, RenderRequest, storage},
    state::AppState,
};

async fn setup() -> (AppState, tempfile::TempDir, Model) {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::for_test();
    cfg.public_root = dir.path().into();
    let pool = db::memory().await.unwrap();
    db::seed_embedded(&pool).await.unwrap();
    let model = Model::find_by(&pool, &attrs(json!({"mime_type": "image/png", "bit_depth": 1, "rotation": 0}))).await.unwrap().expect("1-bit png model");
    (AppState::new(pool, cfg), dir, model)
}

fn source_png(path: &std::path::Path) {
    image::RgbaImage::from_fn(100, 60, |x, _| {
        let v = (x * 255 / 99) as u8;
        image::Rgba([v, v, v, 255])
    })
    .save(path)
    .unwrap();
}

#[tokio::test]
async fn image_source_converts_stores_and_upserts() {
    let (state, dir, model) = setup().await;
    let src = dir.path().join("src.png");
    source_png(&src);
    let mut req = RenderRequest::image("pic", "Pic", src.to_str().unwrap(), false);
    req.model_id = Some(model.id);
    req.mode = Some("dither".into());
    let s = render::render_screen(&state, req.clone()).await.unwrap();
    assert_eq!((s.image_width(), s.image_height(), s.image_bit_depth()), (Some(model.width), Some(model.height), Some(1)));
    assert_eq!(s.image_mime_type(), Some("image/png"));
    let id = s.image_id().unwrap().to_owned();
    let bytes = storage::read(dir.path(), &id).unwrap();
    assert_eq!(s.image_size(), Some(bytes.len() as i64));
    assert_eq!(s.image_data["metadata"]["checksum"].as_str().unwrap().len(), 32);

    // upsert keys on (name, model_id): same row, new file, old file removed by delayed job
    let s2 = render::render_screen(&state, req).await.unwrap();
    assert_eq!(s2.id, s.id);
    assert_ne!(s2.image_id().unwrap(), id);
    assert_eq!(Screen::all(&state.db).await.unwrap().len(), 1);
    assert_eq!(state.jobs.count("ready").await.unwrap(), 1);

    assert!(render::delete_screen(&state, s.id).await.unwrap());
    assert!(storage::read(dir.path(), s2.image_id().unwrap()).is_err());
}

#[tokio::test]
async fn upload_validation_and_replace() {
    let (state, dir, model) = setup().await;
    let src = dir.path().join("u.png");
    source_png(&src);
    let png = std::fs::read(&src).unwrap();
    assert!(render::validate_upload(b"GIF89a", "a.png").is_err());
    assert!(render::validate_upload(&png, "a.bmp").is_err());
    let s = render::create_from_upload(&state, model.id, "up", "Up", &png, "up.png").await.unwrap();
    assert_eq!(s.image_filename(), Some("up.png"));
    assert!(render::create_from_upload(&state, model.id, "up", "Up", &png, "up.png").await.is_err());
    let s2 = render::store_upload(&state, s.id, &png, "new.png").await.unwrap();
    assert_ne!(s2.image_id(), s.image_id());
    assert_eq!(s2.image_filename(), Some("new.png"));
}

#[tokio::test]
async fn html_render_with_chrome_when_available() {
    if render::chromium::find_binary().is_none() {
        return;
    }
    let (state, dir, model) = setup().await;
    let mut req = RenderRequest::html("html", "Html", "<div style=\"background:black;width:100%;height:100%\">x</div>");
    req.model_id = Some(model.id);
    let s = render::render_screen(&state, req).await.unwrap();
    assert_eq!((s.image_width(), s.image_height()), (Some(model.width), Some(model.height)));
    let img = image::load_from_memory(&storage::read(dir.path(), s.image_id().unwrap()).unwrap()).unwrap().to_luma8();
    assert!(img.pixels().all(|p| p[0] == 0 || p[0] == 255));
}

#[tokio::test]
async fn interrupt_html_escapes_and_covers_kinds() {
    let (state, _d, model) = setup().await;
    let dev = trmnl_byos::models::device::Device::create(&state.db, &attrs(json!({"model_id": model.id, "label": "<b>x", "mac_address": "AA:BB:CC:DD:EE:FF", "api_key": "k"}))).await.unwrap();
    for k in render::generators::KINDS {
        let h = render::generators::interrupt_html(k, &dev, Some("m<")).unwrap();
        assert!(h.starts_with("<!DOCTYPE html>") && !h.contains("<b>x"));
    }
    assert!(render::generators::interrupt_html("nope", &dev, None).is_none());
}
