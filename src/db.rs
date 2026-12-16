//! SQLite pool, migrations and embedded seed data.

use std::str::FromStr;

use anyhow::{Context, Result};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};

use crate::models::{
    model::{Model, RemoteModel},
    palette::{Palette, RemotePalette},
};

static PALETTES: &str = include_str!("../data/palettes.json");
static MODELS: &str = include_str!("../data/models.json");
pub static FIRMWARE: &str = include_str!("../data/firmware.json");

#[derive(serde::Deserialize)]
struct Envelope<T> {
    data: Vec<T>,
}

/// Connect with FKs on, WAL (file DBs) and a busy timeout. `sqlite::memory:` gets a single connection.
pub async fn connect(url: &str) -> Result<SqlitePool> {
    let in_memory = url.contains(":memory:");
    let mut opts = SqliteConnectOptions::from_str(url).context("invalid DATABASE_URL")?.foreign_keys(true).busy_timeout(std::time::Duration::from_secs(5));
    if !in_memory {
        opts = opts.journal_mode(SqliteJournalMode::Wal).create_if_missing(true);
    }
    SqlitePoolOptions::new().max_connections(if in_memory { 1 } else { 8 }).connect_with(opts).await.context("connecting to database")
}

pub async fn migrate(pool: &SqlitePool) -> Result<()> {
    sqlx::migrate!("./migrations").run(pool).await.context("running migrations")
}

/// Offline-safe seed: upsert the embedded trmnl.com palettes and models snapshot (idempotent).
/// Firmware needs a download, so it is left to the firmware sync job.
pub async fn seed_embedded(pool: &SqlitePool) -> Result<()> {
    let palettes: Envelope<RemotePalette> = serde_json::from_str(PALETTES).context("data/palettes.json")?;
    let models: Envelope<RemoteModel> = serde_json::from_str(MODELS).context("data/models.json")?;
    let mut tx = pool.begin().await?;
    Palette::sync(&mut tx, &palettes.data).await?;
    Model::sync(&mut tx, &models.data).await?;
    tx.commit().await?;
    Ok(())
}

/// In-memory, migrated (and unseeded) pool for tests.
pub async fn memory() -> Result<SqlitePool> {
    let pool = connect("sqlite::memory:").await?;
    migrate(&pool).await?;
    Ok(pool)
}
