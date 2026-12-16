use chrono::NaiveDateTime;
use serde::Serialize;
use sqlx::{FromRow, SqliteConnection, types::Json};

use super::{Attrs, Table};
use crate::crud;

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Screen {
    pub id: i64,
    pub model_id: i64,
    pub label: String,
    pub name: String,
    /// Shrine-style hash: `{"id": "<storage key>", "storage": "store", "metadata": {filename,size,mime_type,width,height,bit_depth,checksum}}`
    pub image_data: Json<serde_json::Value>,
    pub device_id: Option<i64>,
    /// general | welcome | error | guest | identify | refresh | sleep | ...
    pub kind: String,
    pub template_id: Option<i64>,
    pub extension_id: Option<i64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

impl Table for Screen {
    const TABLE: &'static str = "screen";
    const COLUMNS: &'static [&'static str] = &["model_id", "label", "name", "image_data", "device_id", "kind", "template_id", "extension_id", "created_at", "updated_at"];
    const ORDER: &'static str = "updated_at DESC";
}
crud!(Screen);

impl Screen {
    fn meta(&self, key: &str) -> Option<&serde_json::Value> {
        self.image_data.get("metadata")?.get(key)
    }

    pub fn image_id(&self) -> Option<&str> {
        self.image_data.get("id")?.as_str()
    }

    pub fn image_filename(&self) -> Option<&str> {
        self.meta("filename")?.as_str()
    }

    pub fn image_mime_type(&self) -> Option<&str> {
        self.meta("mime_type")?.as_str()
    }

    pub fn image_size(&self) -> Option<i64> {
        self.meta("size")?.as_i64()
    }

    pub fn image_width(&self) -> Option<i64> {
        self.meta("width")?.as_i64()
    }

    pub fn image_height(&self) -> Option<i64> {
        self.meta("height")?.as_i64()
    }

    pub fn image_bit_depth(&self) -> Option<i64> {
        self.meta("bit_depth")?.as_i64()
    }

    /// filename sans extension + `-<updated_at unix seconds>` (cache-busting device image name).
    pub fn image_name_with_timestamp(&self) -> Option<String> {
        let f = self.image_filename()?;
        let stem = f.rsplit_once('.').map_or(f, |(s, _)| s);
        Some(format!("{stem}-{}", self.updated_at.and_utc().timestamp()))
    }

    /// `upsert_with_image`, DB part: find by `(name, model_id)`; update it with `attrs` (typically new
    /// `image_data`) or create it. The caller stores the image file and deletes the replaced one.
    pub async fn upsert(conn: &mut SqliteConnection, model_id: i64, name: &str, attrs: &Attrs) -> sqlx::Result<Self> {
        let existing = Self::find_by(&mut *conn, &super::attrs(serde_json::json!({ "model_id": model_id, "name": name }))).await?;
        match existing {
            Some(s) => Self::update(&mut *conn, s.id, attrs).await?.ok_or(sqlx::Error::RowNotFound),
            None => {
                let mut a = attrs.clone();
                a.insert("model_id".into(), model_id.into());
                a.insert("name".into(), name.into());
                Self::create(&mut *conn, &a).await
            }
        }
    }
}
