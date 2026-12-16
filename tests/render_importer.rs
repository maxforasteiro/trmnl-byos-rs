mod common;

use serde_json::json;
use trmnl_byos::{
    config::Config,
    db,
    models::{attrs, model::Model, playlist::Playlist, playlist_item::PlaylistItem},
    render::{faux::Faux, importer},
    state::AppState,
};

#[tokio::test]
async fn importer_builds_playlist_from_sidecars() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::for_test();
    cfg.public_root = dir.path().join("public");
    let pool = db::memory().await.unwrap();
    db::seed_embedded(&pool).await.unwrap();
    let model = Model::find_by(&pool, &attrs(json!({"mime_type": "image/png", "bit_depth": 1, "rotation": 0}))).await.unwrap().unwrap();
    let state = AppState::new(pool, cfg);

    let src = dir.path().join("in");
    std::fs::create_dir_all(&src).unwrap();
    for (n, label) in [("a", "A"), ("b", "B")] {
        image::RgbaImage::from_pixel(40, 30, image::Rgba([n.as_bytes()[0], 9, 9, 255])).save(src.join(format!("{n}.png"))).unwrap();
        std::fs::write(src.join(format!("{n}.yml")), format!("label: {label}\nmodel:\n  name: {}\nplaylist:\n  name: Imported\n", model.name)).unwrap();
    }
    std::fs::write(src.join("orphan.png"), std::fs::read(src.join("a.png")).unwrap()).unwrap(); // no sidecar -> skipped (unknown model)

    for _ in 0..2 {
        assert_eq!(importer::import(&state, &src).await.unwrap(), 2);
    }
    let pl = Playlist::find_by(&state.db, &attrs(json!({"name": "Imported"}))).await.unwrap().unwrap();
    let items = pl.items(&state.db).await.unwrap();
    assert_eq!(items.len(), 2, "re-import replaces items");
    assert_eq!(pl.current_item(&state.db).await.unwrap().map(|i| i.id), Some(items[0].id));
    assert_eq!(PlaylistItem::all(&state.db).await.unwrap().len(), 2);
}

#[test]
fn faux_wiper_asset_exists() {
    let f = Faux::wiper();
    assert_eq!(f.image_uri(), "/assets/screen_wiper.png");
    assert!(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("static").join(&f.uri).is_file());
}
