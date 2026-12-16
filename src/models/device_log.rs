use chrono::NaiveDateTime;
use serde::Serialize;
use sqlx::{Executor, FromRow, Sqlite};

use super::Table;
use crate::crud;

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct DeviceLog {
    pub id: i64,
    pub device_id: i64,
    pub external_id: i64,
    pub message: String,
    pub source_path: String,
    pub source_line: i64,
    pub retry: i64,
    pub wifi_signal: i64,
    /// no_shield|idle_status|no_ssid_avail|scan_completed|connected|connect_failed|connection_lost|disconnected
    pub wifi_status: String,
    pub refresh_rate: i64,
    pub sleep_duration: i64,
    pub firmware_version: String,
    pub command: String,
    /// powercycle|all|EXT0|EXT1|timer|touchpad|ulp|button|uart|wifi|cocpu|cocpu_trap_trig|bt (case-sensitive)
    pub wake_reason: String,
    pub battery_voltage: f64,
    pub free_heap_size: i64,
    pub max_alloc_size: i64,
    /// debug|info|warn|error|fatal|any
    pub level: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

impl Table for DeviceLog {
    const TABLE: &'static str = "device_log";
    const COLUMNS: &'static [&'static str] = &[
        "device_id",
        "external_id",
        "message",
        "source_path",
        "source_line",
        "retry",
        "wifi_signal",
        "wifi_status",
        "refresh_rate",
        "sleep_duration",
        "firmware_version",
        "command",
        "wake_reason",
        "battery_voltage",
        "free_heap_size",
        "max_alloc_size",
        "level",
        "created_at",
        "updated_at",
    ];
    const ORDER: &'static str = "created_at DESC";
    /// `where` is DESC in Ruby; its `search` is ASC (re-sort in the caller if needed).
    const ORDER_WHERE: &'static str = "created_at DESC";
}
crud!(DeviceLog);

impl DeviceLog {
    pub async fn delete_by_device<'c, E: Executor<'c, Database = Sqlite>>(e: E, device_id: i64, id: i64) -> sqlx::Result<bool> {
        Ok(sqlx::query("DELETE FROM device_log WHERE device_id = ? AND id = ?").bind(device_id).bind(id).execute(e).await?.rows_affected() > 0)
    }

    pub async fn delete_all_by_device<'c, E: Executor<'c, Database = Sqlite>>(e: E, device_id: i64) -> sqlx::Result<u64> {
        Ok(sqlx::query("DELETE FROM device_log WHERE device_id = ?").bind(device_id).execute(e).await?.rows_affected())
    }
}
