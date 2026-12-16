//! Ruby `Screens::Importer`: imports a directory of images with sidecar metadata into a playlist.
//!
//! Ruby uses the `metapath` gem (format not vendored); here each image `<stem>.<png|jpg|jpeg|bmp|gif|webp>` may have a
//! sidecar `<stem>.yml|.yaml|.json` (JSON is valid YAML) with:
//! `label`, `name` (default: stem), `position` (default: sorted order, 1-based), `model: {name}`, `playlist: {name, ...attrs}`, `screen: {mode}`.
//! The first record's `playlist` selects/creates the playlist (find-or-create by name); its items are replaced.
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use super::RenderRequest;
use crate::models::{attrs, model::Model, playlist::Playlist, playlist_item::PlaylistItem};
use crate::state::AppState;

const EXTS: [&str; 6] = ["png", "jpg", "jpeg", "bmp", "gif", "webp"];

struct Record {
    path: PathBuf,
    meta: Value,
    position: i64,
}

fn scan(root: &Path) -> Result<Vec<Record>> {
    let mut files = vec![];
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).with_context(|| format!("read {}", d.display()))? {
            let p = e?.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().and_then(|x| x.to_str()).is_some_and(|x| EXTS.contains(&x.to_lowercase().as_str())) {
                files.push(p);
            }
        }
    }
    files.sort();
    files
        .into_iter()
        .enumerate()
        .map(|(i, path)| {
            let meta = ["yml", "yaml", "json"]
                .iter()
                .map(|x| path.with_extension(x))
                .find(|p| p.is_file())
                .map(|p| serde_yaml::from_str::<Value>(&std::fs::read_to_string(&p)?).with_context(|| format!("parse {}", p.display())))
                .transpose()?
                .unwrap_or_else(|| json!({}));
            let position = meta["position"].as_i64().unwrap_or(i as i64 + 1);
            Ok(Record { path, meta, position })
        })
        .collect()
}

/// Returns the number of imported screens. Records with unknown models are skipped (logged), like Ruby's Failure.
pub async fn import(state: &AppState, root: &Path) -> Result<usize> {
    let mut records = scan(root)?;
    if records.is_empty() {
        bail!("no images found in {}", root.display());
    }
    records.sort_by_key(|r| r.position);
    let pl = records[0].meta["playlist"].as_object().cloned().context("first record has no `playlist`")?;
    let name = pl.get("name").and_then(Value::as_str).context("playlist has no name")?.to_owned();
    let mut extra = pl;
    extra.remove("name");
    extra.entry("label").or_insert_with(|| json!(name));
    let mut conn = state.db.acquire().await?;
    let playlist = Playlist::find_or_create(&mut conn, &name, &extra).await?;
    drop(conn);
    PlaylistItem::delete_all(&state.db, &attrs(json!({ "playlist_id": playlist.id }))).await?;

    let mut count = 0;
    for r in &records {
        let stem = r.path.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
        let Some(model_name) = r.meta["model"]["name"].as_str() else {
            tracing::error!("Unknown model: (none) for {}.", r.path.display());
            continue;
        };
        let Some(model) = Model::find_by(&state.db, &attrs(json!({ "name": model_name }))).await? else {
            tracing::error!("Unknown model: {model_name}.");
            continue;
        };
        let mut req = RenderRequest::image(r.meta["name"].as_str().unwrap_or(stem), r.meta["label"].as_str().unwrap_or(stem), r.path.to_string_lossy(), false);
        req.model_id = Some(model.id);
        req.mode = Some(r.meta["screen"]["mode"].as_str().unwrap_or("text").to_owned());
        match super::render_screen(state, req).await {
            Ok(screen) => {
                PlaylistItem::create_with_position(&state.db, playlist.id, 1, &attrs(json!({ "screen_id": screen.id }))).await?;
                tracing::info!("Upserted screen: {} ({}).", screen.label, screen.id);
                count += 1;
            }
            Err(e) => tracing::error!("{}: {e:#}", r.path.display()),
        }
    }
    let first = PlaylistItem::first(&state.db, playlist.id).await?;
    Playlist::update_current_item(&state.db, playlist.id, first.map(|i| i.id)).await?;
    Ok(count)
}
