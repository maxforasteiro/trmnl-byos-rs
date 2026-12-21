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
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn concurrent_read_then_write_txs_do_not_hit_busy() {
        let path = std::env::temp_dir().join(format!("busy-{}.db", std::process::id()));
        let pool = connect(&format!("sqlite://{}?mode=rwc", path.display())).await.unwrap();
        sqlx::query("CREATE TABLE t (id INTEGER PRIMARY KEY, n INTEGER)").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO t (id, n) VALUES (1, 0)").execute(&pool).await.unwrap();
        let tasks: Vec<_> = (0..64)
            .map(|_| {
                let pool = pool.clone();
                tokio::spawn(async move {
                    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
                    let n: i64 = sqlx::query_scalar("SELECT n FROM t WHERE id = 1").fetch_one(&mut *tx).await?;
                    sqlx::query("UPDATE t SET n = ? WHERE id = 1").bind(n + 1).execute(&mut *tx).await?;
                    tx.commit().await
                })
            })
            .collect();
        for t in tasks {
            t.await.unwrap().unwrap();
        }
        let n: i64 = sqlx::query_scalar("SELECT n FROM t").fetch_one(&pool).await.unwrap();
        assert_eq!(n, 64);
        let _ = std::fs::remove_file(&path);
    }
}
