use chrono::{NaiveDateTime, Timelike};
use serde::Serialize;
use sqlx::{FromRow, SqliteConnection, SqlitePool, types::Json};

use super::{Attrs, Table, extension_device::ExtensionDevice, extension_model::ExtensionModel};
use crate::crud;

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Extension {
    pub id: i64,
    pub name: String,
    pub label: String,
    pub logo_data: Json<serde_json::Value>,
    pub description: Option<String>,
    /// image|poll|secure|static|webhook
    pub kind: String,
    pub tags: Json<Vec<String>>,
    pub static_body: Json<serde_json::Value>,
    /// Usually a JSON array of field defs; default `{}`. Tolerate both.
    pub fields: Json<serde_json::Value>,
    pub template: Option<String>,
    /// `{"values": {key: v}, ...}`
    pub data: Json<serde_json::Value>,
    pub interval: i64,
    /// none|minute|hour|day|week|month
    pub unit: String,
    /// sunday..saturday
    pub days: Json<Vec<String>>,
    pub last_day_of_month: bool,
    pub start_at: NaiveDateTime,
    pub mode: String,
    /// Public uuid of `/api/webhooks/{token}`; assigned by a DB trigger.
    pub webhook_token: Option<String>,
    /// Per-size markup for mashup slots; each falls back to `template`. `template_shared` is prepended to all sizes.
    pub template_half_horizontal: Option<String>,
    pub template_half_vertical: Option<String>,
    pub template_quadrant: Option<String>,
    pub template_shared: Option<String>,
    pub transform_language: Option<String>,
    pub transform_code: Option<String>,
    /// Community catalog entry this extension was installed from, and the content hash installed/updated last.
    pub catalog_id: Option<String>,
    pub catalog_version: Option<String>,
    /// Cap the refresh rate at the data source's `Cache-Control`/`Expires` lifetime.
    pub honor_cache_headers: bool,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

impl Table for Extension {
    const TABLE: &'static str = "extension";
    const COLUMNS: &'static [&'static str] = &[
        "name",
        "label",
        "logo_data",
        "description",
        "kind",
        "tags",
        "static_body",
        "fields",
        "template",
        "data",
        "interval",
        "unit",
        "days",
        "last_day_of_month",
        "start_at",
        "mode",
        "template_half_horizontal",
        "template_half_vertical",
        "template_quadrant",
        "template_shared",
        "transform_language",
        "transform_code",
        "catalog_id",
        "catalog_version",
        "honor_cache_headers",
        "created_at",
        "updated_at",
    ];
}
crud!(Extension);

const WEEKDAYS: [&str; 7] = ["sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday"];

impl Extension {
    pub fn screen_name(&self) -> String {
        format!("extension-{}", self.name)
    }

    pub fn screen_label(&self) -> String {
        format!("Extension {}", self.label)
    }

    /// Schedule key (`extension-<name>`), same as the Ruby sidekiq-scheduler entry name.
    pub fn schedule_name(&self) -> String {
        format!("extension-{}", self.name)
    }

    /// 5-field cron, port of Ruby `Extension#to_cron` + `Aspects::Croner`; `None` for unit `none`/unknown.
    /// Like Ruby, `*/N` is calendar-aligned. Week uses only `days` (interval ignored); empty days -> Sunday.
    pub fn to_cron(&self) -> Option<String> {
        let n = self.interval.max(1);
        let (m, h) = (self.start_at.minute(), self.start_at.hour());
        Some(match self.unit.as_str() {
            "minute" => format!("*/{n} * * * *"),
            "hour" => format!("{m} */{n} * * *"),
            "day" => format!("{m} {h} */{n} * *"),
            "week" => {
                let days: Vec<String> = self.days.iter().filter_map(|d| WEEKDAYS.iter().position(|w| w.eq_ignore_ascii_case(d))).map(|i| i.to_string()).collect();
                format!("{m} {h} * * {}", if days.is_empty() { "0".to_owned() } else { days.join(",") })
            }
            "month" if self.last_day_of_month => format!("{m} {h} L */{n} *"),
            "month" => format!("{m} {h} * */{n} *"),
            _ => return None,
        })
    }

    pub async fn device_ids(&self, conn: &mut SqliteConnection) -> sqlx::Result<Vec<i64>> {
        sqlx::query_scalar("SELECT device_id FROM extension_device WHERE extension_id = ? ORDER BY id").bind(self.id).fetch_all(conn).await
    }

    pub async fn model_ids(&self, conn: &mut SqliteConnection) -> sqlx::Result<Vec<i64>> {
        sqlx::query_scalar("SELECT model_id FROM extension_model WHERE extension_id = ? ORDER BY id").bind(self.id).fetch_all(conn).await
    }

    pub async fn create_with_devices(pool: &SqlitePool, attrs: &Attrs, device_ids: &[i64]) -> sqlx::Result<Self> {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let ext = Self::create(&mut *tx, attrs).await?;
        ExtensionDevice::create_all(&mut tx, ext.id, device_ids).await?;
        tx.commit().await?;
        Ok(ext)
    }

    pub async fn create_with_models(pool: &SqlitePool, attrs: &Attrs, model_ids: &[i64]) -> sqlx::Result<Self> {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let ext = Self::create(&mut *tx, attrs).await?;
        ExtensionModel::create_all(&mut tx, ext.id, model_ids).await?;
        tx.commit().await?;
        Ok(ext)
    }

    pub async fn update_with_devices(pool: &SqlitePool, id: i64, attrs: &Attrs, device_ids: &[i64]) -> sqlx::Result<Option<Self>> {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let Some(ext) = Self::update(&mut *tx, id, attrs).await? else { return Ok(None) };
        ExtensionDevice::update_all(&mut tx, id, device_ids).await?;
        tx.commit().await?;
        Ok(Some(ext))
    }

    pub async fn update_with_models(pool: &SqlitePool, id: i64, attrs: &Attrs, model_ids: &[i64]) -> sqlx::Result<Option<Self>> {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let Some(ext) = Self::update(&mut *tx, id, attrs).await? else { return Ok(None) };
        ExtensionModel::update_all(&mut tx, id, model_ids).await?;
        tx.commit().await?;
        Ok(Some(ext))
    }
}
