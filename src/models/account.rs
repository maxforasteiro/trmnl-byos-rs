use chrono::NaiveDateTime;
use serde::Serialize;
use sqlx::{FromRow, SqliteConnection, types::Json};

use super::{Attrs, Table, attrs};
use crate::crud;

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Account {
    pub id: i64,
    pub name: String,
    pub label: String,
    pub settings: Json<serde_json::Value>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

impl Table for Account {
    const TABLE: &'static str = "account";
    const COLUMNS: &'static [&'static str] = &["name", "label", "settings", "created_at", "updated_at"];
}
crud!(Account);

impl Account {
    /// `INSERT .. ON CONFLICT(name) DO NOTHING` then find by name. `extra` carries e.g. `label`.
    pub async fn find_or_create(conn: &mut SqliteConnection, name: &str, extra: &Attrs) -> sqlx::Result<Self> {
        super::find_or_create::<Self>(conn, name, extra).await
    }

    /// The account every user joins by default: `{name: "default", label: "Default"}`.
    pub async fn default_account(conn: &mut SqliteConnection) -> sqlx::Result<Self> {
        Self::find_or_create(conn, "default", &attrs(serde_json::json!({ "label": "Default" }))).await
    }
}
