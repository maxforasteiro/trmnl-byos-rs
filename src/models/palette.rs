use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqliteConnection, types::Json};

use super::Table;
use crate::crud;

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Palette {
    pub id: i64,
    pub name: String,
    pub label: String,
    /// `trmnl` (synced from trmnl.com) | `terminus` (user made)
    pub kind: String,
    pub grays: i64,
    /// Hex strings.
    pub colors: Json<Vec<String>>,
    pub framework_class: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

impl Table for Palette {
    const TABLE: &'static str = "palette";
    const COLUMNS: &'static [&'static str] = &["name", "label", "kind", "grays", "colors", "framework_class", "created_at", "updated_at"];
    const ORDER: &'static str = "label ASC";
    const ORDER_WHERE: &'static str = "label ASC";
}
crud!(Palette);

/// One entry of `https://trmnl.com/api/palettes` (`data/palettes.json`).
#[derive(Debug, Clone, Deserialize)]
pub struct RemotePalette {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub grays: i64,
    #[serde(default)]
    pub colors: Vec<String>,
    pub framework_class: Option<String>,
}

impl Palette {
    /// Sync as Ruby `Synchronizers::Palette`: upsert by `name` with `kind = 'trmnl'`, delete local
    /// `trmnl` palettes absent from `remote`. `terminus` palettes are untouched.
    pub async fn sync(conn: &mut SqliteConnection, remote: &[RemotePalette]) -> sqlx::Result<()> {
        for p in remote {
            sqlx::query(
                "INSERT INTO palette (name, label, kind, grays, colors, framework_class) VALUES (?, ?, 'trmnl', ?, ?, ?)
                 ON CONFLICT(name) DO UPDATE SET label = excluded.label, kind = 'trmnl', grays = excluded.grays,
                   colors = excluded.colors, framework_class = excluded.framework_class, updated_at = strftime('%Y-%m-%d %H:%M:%f','now')",
            )
            .bind(&p.id)
            .bind(&p.name)
            .bind(p.grays)
            .bind(serde_json::to_string(&p.colors).unwrap())
            .bind(&p.framework_class)
            .execute(&mut *conn)
            .await?;
        }
        let mut qb = sqlx::QueryBuilder::new("DELETE FROM palette WHERE kind = 'trmnl'");
        if !remote.is_empty() {
            qb.push(" AND name NOT IN (");
            let mut sep = qb.separated(", ");
            for p in remote {
                sep.push_bind(&p.id);
            }
            qb.push(")");
        }
        qb.build().execute(&mut *conn).await?;
        Ok(())
    }
}
