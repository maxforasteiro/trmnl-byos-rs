use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqliteConnection, SqlitePool, types::Json};

use super::{Attrs, Table, firmware_model::FirmwareModel};
use crate::crud;

/// `attachment_data` is a Shrine-style hash `{"id", "storage", "metadata": {filename,size,mime_type}}`
/// pointing at a `.bin` under the uploads dir. Deleting rows does NOT delete files: callers remove
/// `attachment_id()` files (see `delete_all`).
#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Firmware {
    pub id: i64,
    pub version: String,
    /// Custom-catalogue build name; `None` for official TRMNL firmware.
    pub target: Option<String>,
    pub attachment_data: Json<serde_json::Value>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

impl Table for Firmware {
    const TABLE: &'static str = "firmware";
    const COLUMNS: &'static [&'static str] = &["version", "target", "attachment_data", "created_at", "updated_at"];
}
crud!(Firmware);

/// Entry of `https://trmnl.com/api/firmware` (`data/firmware.json`).
#[derive(Debug, Clone, Deserialize)]
pub struct RemoteFirmware {
    pub model: String,
    pub label: Option<String>,
    pub chip_family: Option<String>,
    pub latest: String,
    pub url: String,
    #[serde(default)]
    pub versions: Vec<RemoteFirmwareVersion>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RemoteFirmwareVersion {
    pub version: String,
    pub url: String,
}

/// Sort key for `\d+.\d+.\d+` (unparsable parts count as 0).
pub fn version_key(v: &str) -> Vec<u64> {
    v.split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

impl Firmware {
    pub fn attachment_id(&self) -> Option<&str> {
        self.attachment_data.get("id")?.as_str()
    }

    /// All firmware, version descending (numeric), like Ruby's `string_to_array(version,'.')::int[] DESC`.
    pub async fn sorted(conn: &mut SqliteConnection) -> sqlx::Result<Vec<Self>> {
        let mut all = Self::all(conn).await?;
        all.sort_by_key(|a| std::cmp::Reverse(version_key(&a.version)));
        Ok(all)
    }

    pub async fn latest(conn: &mut SqliteConnection) -> sqlx::Result<Option<Self>> {
        Ok(Self::sorted(conn).await?.into_iter().find(|f| f.target.is_none()))
    }

    /// `with_model(name:, version:)`: firmware joined to models, filtered by `model.name` and/or `firmware.version`, version desc.
    pub async fn with_model(conn: &mut SqliteConnection, model_name: Option<&str>, version: Option<&str>) -> sqlx::Result<Vec<Self>> {
        let mut rows: Vec<Self> = sqlx::query_as(
            "SELECT DISTINCT f.* FROM firmware f JOIN firmware_model fm ON fm.firmware_id = f.id JOIN model m ON m.id = fm.model_id
             WHERE (?1 IS NULL OR m.name = ?1) AND (?2 IS NULL OR f.version = ?2)",
        )
        .bind(model_name)
        .bind(version)
        .fetch_all(conn)
        .await?;
        rows.sort_by_key(|a| std::cmp::Reverse(version_key(&a.version)));
        Ok(rows)
    }

    pub async fn model_ids(&self, conn: &mut SqliteConnection) -> sqlx::Result<Vec<i64>> {
        sqlx::query_scalar("SELECT model_id FROM firmware_model WHERE firmware_id = ? ORDER BY id").bind(self.id).fetch_all(conn).await
    }

    pub async fn create_with_models(pool: &SqlitePool, attrs: &Attrs, model_ids: &[i64]) -> sqlx::Result<Self> {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let fw = Self::create(&mut *tx, attrs).await?;
        FirmwareModel::create_all(&mut tx, fw.id, model_ids).await?;
        tx.commit().await?;
        Ok(fw)
    }

    pub async fn update_with_models(pool: &SqlitePool, id: i64, attrs: &Attrs, model_ids: &[i64]) -> sqlx::Result<Option<Self>> {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let Some(fw) = Self::update(&mut *tx, id, attrs).await? else { return Ok(None) };
        FirmwareModel::update_all(&mut tx, id, model_ids).await?;
        tx.commit().await?;
        Ok(Some(fw))
    }

    /// Delete every row; returns the stored-file ids the caller must remove from disk.
    pub async fn delete_all(conn: &mut SqliteConnection) -> sqlx::Result<Vec<String>> {
        let ids = Self::all(&mut *conn).await?.iter().filter_map(|f| f.attachment_id().map(str::to_owned)).collect();
        sqlx::query("DELETE FROM firmware").execute(conn).await?;
        Ok(ids)
    }
}
