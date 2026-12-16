//! Synchronizers (docs/spec/jobs.md §5): palettes, models, firmware, fonts, sensors.
//! Remote `base` URLs are parameters so tests can point them at a local server.

use std::path::Path;

use anyhow::{Context, Result};
use rand::Rng;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;

use crate::{
    extensions::fetch,
    models::{
        Attrs, attrs,
        firmware::{Firmware, RemoteFirmware},
        model::{Model, RemoteModel},
        palette::{Palette, RemotePalette},
    },
    state::AppState,
};

pub const API_BASE: &str = "https://trmnl.com/api";
pub const FONTS_BASE: &str = "https://trmnl.com/fonts";
pub const FIRMWARE_HOSTS: [&str; 2] = ["trmnl.com", "trmnl-fw.s3.us-east-2.amazonaws.com"];

/// Fonts to keep locally (`config/fonts.yml`).
pub const FONTS: [&str; 23] = [
    "BlockKie.ttf", "Inter-Italic.ttf", "Inter.ttf", "NicoClean-Regular.ttf", "NicoPups-Regular.ttf",
    "TRMNL12-Bold.ttf", "TRMNL12-Bold.woff", "TRMNL12-Bold.woff2", "TRMNL12-Regular.ttf", "TRMNL12-Regular.woff", "TRMNL12-Regular.woff2",
    "TRMNL16-Bold.ttf", "TRMNL16-Bold.woff", "TRMNL16-Bold.woff2", "TRMNL16-Regular.ttf", "TRMNL16-Regular.woff", "TRMNL16-Regular.woff2",
    "TRMNL21-Bold.ttf", "TRMNL21-Bold.woff", "TRMNL21-Bold.woff2", "TRMNL21-Regular.ttf", "TRMNL21-Regular.woff", "TRMNL21-Regular.woff2",
];

#[derive(Deserialize)]
struct Envelope<T> {
    data: Vec<T>,
}

async fn get_list<T: DeserializeOwned>(state: &AppState, url: &str) -> Result<Vec<T>> {
    let res = fetch::client(&state.config)?.get(url).send().await.with_context(|| format!("GET {url}"))?.error_for_status()?;
    Ok(res.json::<Envelope<T>>().await.with_context(|| format!("parsing {url}"))?.data)
}

/// Palettes, then (only on success) models. Errors retry the job (Ruby: HTTP errors escape).
pub async fn sync_models(state: &AppState, base: &str) -> Result<()> {
    let palettes: Vec<RemotePalette> = get_list(state, &format!("{base}/palettes")).await?;
    let mut tx = state.db.begin().await?;
    Palette::sync(&mut tx, &palettes).await?;
    tx.commit().await?;
    let models: Vec<RemoteModel> = get_list(state, &format!("{base}/models")).await?;
    let mut tx = state.db.begin().await?;
    Model::sync(&mut tx, &models).await?;
    tx.commit().await?;
    tracing::info!(palettes = palettes.len(), models = models.len(), "model synchronizer done");
    Ok(())
}

/// Ruby `Downloader` rules: https only (`allow_http` is for tests), exact host allow-list, no redirects, 2xx only.
pub async fn download(state: &AppState, url: &str, hosts: &[&str], allow_http: bool) -> Result<Vec<u8>, String> {
    let parsed = reqwest::Url::parse(url).map_err(|e| e.to_string())?;
    if parsed.scheme() != "https" && !(allow_http && parsed.scheme() == "http") {
        return Err("Invalid scheme (use HTTPS)".into());
    }
    if !hosts.is_empty() && !parsed.host_str().is_some_and(|h| hosts.contains(&h)) {
        return Err("Blocked domain".into());
    }
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(state.config.http_timeout_connect.max(1)))
        .read_timeout(std::time::Duration::from_secs(state.config.http_timeout_read.max(1)))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
    let res = client.get(parsed).send().await.map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        let status = res.status();
        return Err(format!("{status}: {}", res.text().await.unwrap_or_default()));
    }
    res.bytes().await.map(|b| b.to_vec()).map_err(|e| e.to_string())
}

/// Atomic write of `bytes` under `<public_root>/uploads/<hex32>.<ext>`; returns the id.
pub async fn store_file(state: &AppState, bytes: &[u8], ext: &str) -> Result<String> {
    let id = format!("{}.{ext}", hex::encode(rand::rng().random::<[u8; 16]>()));
    let dir = state.config.public_root.join("uploads");
    tokio::fs::create_dir_all(&dir).await?;
    let tmp = dir.join(format!(".{id}.tmp"));
    tokio::fs::write(&tmp, bytes).await?;
    tokio::fs::rename(&tmp, dir.join(&id)).await?;
    Ok(id)
}

/// Download every remote firmware release not stored yet. Failures are logged and skipped (Ruby never raises here).
pub async fn sync_firmware(state: &AppState, base: &str, hosts: &[&str], allow_http: bool) -> Result<()> {
    let remote: Vec<RemoteFirmware> = get_list(state, &format!("{base}/firmware")).await?;
    for record in remote {
        let mut conn = state.db.acquire().await?;
        let Some(model) = Model::find_by(&mut *conn, &attrs(json!({ "name": record.model }))).await? else {
            tracing::warn!(model = %record.model, "firmware for unknown model skipped");
            continue;
        };
        if !Firmware::with_model(&mut conn, Some(&model.name), Some(&record.latest)).await?.is_empty() {
            continue;
        }
        drop(conn);
        let bytes = match download(state, &record.url, hosts, allow_http).await {
            Ok(b) => b,
            Err(e) => {
                tracing::error!(version = %record.latest, url = %record.url, "firmware download failed: {e}");
                continue;
            }
        };
        let id = store_file(state, &bytes, "bin").await?;
        let data = json!({ "id": id, "storage": "store",
            "metadata": { "filename": format!("{}.bin", record.latest), "size": bytes.len(), "mime_type": "application/octet-stream" } });
        let a: Attrs = attrs(json!({ "version": record.latest, "attachment_data": data }));
        if let Err(e) = Firmware::create_with_models(&state.db, &a, &[model.id]).await {
            tracing::error!(version = %record.latest, "firmware create failed: {e}");
            let _ = tokio::fs::remove_file(state.config.public_root.join("uploads").join(&id)).await;
        }
    }
    Ok(())
}

/// Remove unlisted files from `root`, download missing listed ones.
pub async fn sync_fonts(state: &AppState, root: &Path, base: &str, hosts: &[&str], allow_http: bool) -> Result<()> {
    tokio::fs::create_dir_all(root).await?;
    let mut dir = tokio::fs::read_dir(root).await?;
    while let Some(entry) = dir.next_entry().await? {
        if !FONTS.contains(&entry.file_name().to_string_lossy().as_ref()) && entry.file_type().await?.is_file() {
            tokio::fs::remove_file(entry.path()).await?;
        }
    }
    for name in FONTS {
        let path = root.join(name);
        if path.exists() {
            continue;
        }
        match download(state, &format!("{base}/{name}"), hosts, allow_http).await {
            Ok(bytes) => tokio::fs::write(&path, bytes).await?,
            Err(e) => tracing::error!(font = name, "font download failed: {e}"),
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct SensorFile {
    data: Vec<RawSensor>,
}

#[derive(Deserialize)]
struct RawSensor {
    make: Option<String>,
    model: Option<String>,
    kind: Option<String>,
    value: Option<f64>,
    unit: Option<String>,
    created_at: Option<i64>,
}

const SENSOR_KINDS: [&str; 4] = ["carbon_dioxide", "humidity", "pressure", "temperature"];

/// `sensors.json` -> `device_sensor` rows (`source = "server"`) for every device; duplicates are skipped.
pub async fn sync_sensors(state: &AppState) -> Result<()> {
    let text = match tokio::fs::read_to_string(&state.config.sensors_path).await {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            tracing::debug!(path = %state.config.sensors_path.display(), "no sensors file");
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };
    let file: SensorFile = match serde_json::from_str(&text) {
        Ok(f) => f,
        Err(e) => {
            tracing::error!("Unable to parse sensors file: {e}");
            return Ok(());
        }
    };
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM device").fetch_all(&state.db).await?;
    for s in file.data {
        let (Some(make), Some(model), Some(kind), Some(value), Some(unit), Some(at)) = (s.make, s.model, s.kind, s.value, s.unit, s.created_at) else {
            tracing::error!("Unable to validate sensor: missing attributes");
            continue;
        };
        let at = chrono::DateTime::from_timestamp(at, 0).map(|d| d.naive_utc().format("%Y-%m-%d %H:%M:%S").to_string());
        let valid = SENSOR_KINDS.contains(&kind.as_str()) && !make.is_empty() && !model.is_empty() && !unit.is_empty();
        let Some(at) = at.filter(|_| valid) else {
            tracing::error!(%kind, "Unable to validate sensor");
            continue;
        };
        for id in &ids {
            sqlx::query(
                "INSERT INTO device_sensor (device_id, make, model, kind, value, unit, source, created_at)
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, 'server', ?7
                 WHERE NOT EXISTS (SELECT 1 FROM device_sensor WHERE device_id = ?1 AND make = ?2 AND model = ?3 AND kind = ?4 AND created_at = ?7)",
            )
            .bind(id)
            .bind(&make)
            .bind(&model)
            .bind(&kind)
            .bind(value)
            .bind(&unit)
            .bind(&at)
            .execute(&state.db)
            .await?;
        }
    }
    Ok(())
}
