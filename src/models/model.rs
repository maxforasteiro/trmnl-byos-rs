use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqliteConnection, types::Json};

use super::{Attrs, Table};
use crate::crud;

/// Device model (screen geometry, palette link). Deleting a model cascades to its devices and screens.
#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Model {
    pub id: i64,
    pub name: String,
    pub label: String,
    pub description: Option<String>,
    pub width: i64,
    pub height: i64,
    pub mime_type: String,
    pub colors: i64,
    pub bit_depth: i64,
    pub rotation: i64,
    pub offset_x: i64,
    pub offset_y: i64,
    /// Free text: terminus | trmnl | byod | kindle | tidbyt
    pub kind: String,
    pub scale_factor: f64,
    /// `{"classes": {device,size,density}, "variables": [[k, v], ...]}`
    pub css: Json<serde_json::Value>,
    pub default_palette_id: Option<i64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

impl Table for Model {
    const TABLE: &'static str = "model";
    const COLUMNS: &'static [&'static str] = &[
        "name", "label", "description", "width", "height", "mime_type", "colors", "bit_depth", "rotation", "offset_x", "offset_y", "kind",
        "scale_factor", "css", "default_palette_id", "created_at", "updated_at",
    ];
    const ORDER: &'static str = "label ASC";
}
crud!(Model);

/// Kinds owned by the trmnl.com catalogue (removed locally when they disappear remotely).
pub const SYNCED_KINDS: [&str; 4] = ["byod", "kindle", "tidbyt", "trmnl"];

/// One entry of `https://trmnl.com/api/models` (`data/models.json`). Unlisted remote fields are ignored.
#[derive(Debug, Clone, Deserialize)]
pub struct RemoteModel {
    pub name: String,
    pub label: String,
    pub description: Option<String>,
    #[serde(default)]
    pub width: i64,
    #[serde(default)]
    pub height: i64,
    #[serde(default = "default_colors")]
    pub colors: i64,
    #[serde(default = "default_one")]
    pub bit_depth: i64,
    #[serde(default = "default_scale")]
    pub scale_factor: f64,
    #[serde(default)]
    pub rotation: i64,
    #[serde(default = "default_mime")]
    pub mime_type: String,
    #[serde(default)]
    pub offset_x: i64,
    #[serde(default)]
    pub offset_y: i64,
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default)]
    pub palette_ids: Vec<String>,
    pub default_palette_id: Option<String>,
    pub css: Option<serde_json::Value>,
}

fn default_colors() -> i64 { 2 }
fn default_one() -> i64 { 1 }
fn default_scale() -> f64 { 1.0 }
fn default_mime() -> String { "image/png".into() }
fn default_kind() -> String { "terminus".into() }

impl Model {
    pub async fn find_or_create(conn: &mut SqliteConnection, name: &str, extra: &Attrs) -> sqlx::Result<Self> {
        super::find_or_create::<Self>(conn, name, extra).await
    }

    /// `delete_all(**where)`; devices/screens cascade.
    pub async fn delete_all(conn: &mut SqliteConnection, filters: &Attrs) -> sqlx::Result<u64> {
        Self::delete_where(conn, filters).await
    }

    /// Palettes linked through `model_palette`, ordered by label.
    pub async fn palettes(&self, conn: &mut SqliteConnection) -> sqlx::Result<Vec<super::palette::Palette>> {
        sqlx::query_as("SELECT p.* FROM palette p JOIN model_palette mp ON mp.palette_id = p.id WHERE mp.model_id = ? ORDER BY p.label")
            .bind(self.id)
            .fetch_all(conn)
            .await
    }

    pub async fn default_palette(&self, conn: &mut SqliteConnection) -> sqlx::Result<Option<super::palette::Palette>> {
        match self.default_palette_id {
            Some(id) => super::palette::Palette::find(conn, id).await,
            None => Ok(None),
        }
    }

    /// `[screen, screen--<name>, screen--<bit_depth>bit, screen--landscape|portrait]`
    pub fn css_classes(&self) -> Vec<String> {
        let orientation = if self.rotation != 0 { "portrait" } else { "landscape" };
        vec!["screen".into(), format!("screen--{}", self.name), format!("screen--{}bit", self.bit_depth), format!("screen--{orientation}")]
    }

    /// `["--screen-w: 1040px;", ...]` from `css.variables`.
    pub fn css_variables(&self) -> Vec<String> {
        self.css
            .get("variables")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter_map(|pair| Some(format!("{}: {};", pair.get(0)?.as_str()?, pair.get(1)?.as_str()?)))
            .collect()
    }

    /// Sync as Ruby `Synchronizers::Model` (palettes must be synced first), upsert key `name`:
    /// updates catalogue columns, adds missing `model_palette` links (never removes), sets
    /// `default_palette_id` only if currently NULL, then deletes local synced-kind models absent from `remote`
    /// (cascading to their devices/screens!). `terminus` models are untouched.
    pub async fn sync(conn: &mut SqliteConnection, remote: &[RemoteModel]) -> sqlx::Result<()> {
        for m in remote {
            let css = serde_json::to_string(m.css.as_ref().unwrap_or(&serde_json::json!({}))).unwrap();
            let id: i64 = sqlx::query_scalar(
                "INSERT INTO model (name, label, description, width, height, colors, bit_depth, scale_factor, rotation, mime_type, offset_x, offset_y, kind, css)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                 ON CONFLICT(name) DO UPDATE SET label = excluded.label, description = excluded.description, width = excluded.width,
                   height = excluded.height, colors = excluded.colors, bit_depth = excluded.bit_depth, scale_factor = excluded.scale_factor,
                   rotation = excluded.rotation, mime_type = excluded.mime_type, offset_x = excluded.offset_x, offset_y = excluded.offset_y,
                   kind = excluded.kind, css = excluded.css, updated_at = strftime('%Y-%m-%d %H:%M:%f','now')
                 RETURNING id",
            )
            .bind(&m.name)
            .bind(&m.label)
            .bind(&m.description)
            .bind(m.width)
            .bind(m.height)
            .bind(m.colors)
            .bind(m.bit_depth)
            .bind(m.scale_factor)
            .bind(m.rotation)
            .bind(&m.mime_type)
            .bind(m.offset_x)
            .bind(m.offset_y)
            .bind(&m.kind)
            .bind(css)
            .fetch_one(&mut *conn)
            .await?;
            for pname in &m.palette_ids {
                sqlx::query("INSERT INTO model_palette (model_id, palette_id) SELECT ?, id FROM palette WHERE name = ? ON CONFLICT(model_id, palette_id) DO NOTHING")
                    .bind(id)
                    .bind(pname)
                    .execute(&mut *conn)
                    .await?;
            }
            if let Some(d) = &m.default_palette_id {
                sqlx::query("UPDATE model SET default_palette_id = (SELECT id FROM palette WHERE name = ?) WHERE id = ? AND default_palette_id IS NULL")
                    .bind(d)
                    .bind(id)
                    .execute(&mut *conn)
                    .await?;
            }
        }
        let mut qb = sqlx::QueryBuilder::new("DELETE FROM model WHERE kind IN ('byod','kindle','tidbyt','trmnl')");
        if !remote.is_empty() {
            qb.push(" AND name NOT IN (");
            let mut sep = qb.separated(", ");
            for m in remote {
                sep.push_bind(&m.name);
            }
            qb.push(")");
        }
        qb.build().execute(&mut *conn).await?;
        Ok(())
    }
}
