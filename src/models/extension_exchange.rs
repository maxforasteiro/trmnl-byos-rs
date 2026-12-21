use chrono::NaiveDateTime;
use serde::Serialize;
use sqlx::{FromRow, types::Json};

use super::Table;
use crate::crud;

/// Poll definition + last response of an extension.
#[derive(Debug, Clone, FromRow, Serialize)]
pub struct ExtensionExchange {
    pub id: i64,
    pub extension_id: i64,
    pub headers: Json<serde_json::Value>,
    /// get | post
    pub verb: String,
    /// URI template
    pub template: String,
    pub body: Json<serde_json::Value>,
    /// Last response.
    pub data: Json<serde_json::Value>,
    pub errors: Json<serde_json::Value>,
    pub refreshed_at: Option<NaiveDateTime>,
    /// Per-source expiries (`%Y-%m-%d %H:%M:%S` UTC) from the last poll; only filled when the extension honors cache headers.
    pub expires: Json<Vec<String>>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

impl Table for ExtensionExchange {
    const TABLE: &'static str = "extension_exchange";
    const COLUMNS: &'static [&'static str] = &["extension_id", "headers", "verb", "template", "body", "data", "errors", "refreshed_at", "expires", "created_at", "updated_at"];
}
crud!(ExtensionExchange);
