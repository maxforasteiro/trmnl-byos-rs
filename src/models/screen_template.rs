use chrono::NaiveDateTime;
use serde::Serialize;
use sqlx::FromRow;

use super::Table;
use crate::crud;

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct ScreenTemplate {
    pub id: i64,
    pub name: String,
    pub label: String,
    pub content: String,
    pub mode: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

impl Table for ScreenTemplate {
    const TABLE: &'static str = "screen_template";
    const COLUMNS: &'static [&'static str] = &["name", "label", "content", "mode", "created_at", "updated_at"];
    const ORDER: &'static str = "created_at DESC";
    /// Ruby has no timestamps plugin on this relation: update does NOT bump `updated_at`.
    const TOUCH: bool = false;
}
crud!(ScreenTemplate);
