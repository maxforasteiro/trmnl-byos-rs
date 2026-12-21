use chrono::NaiveDateTime;
use serde::Serialize;
use sqlx::{Executor, FromRow, QueryBuilder, Sqlite, types::Json};

use super::{Attrs, Table, push_value};
use crate::crud;

/// UNIQUE(playlist_id, position) is not deferrable: reorder by delete + recreate (see `Playlist::update_with_items`).
/// Scheduling columns (repeat_*, start/stop/hidden) are stored but not used by rotation.
#[derive(Debug, Clone, FromRow, Serialize)]
pub struct PlaylistItem {
    pub id: i64,
    pub playlist_id: i64,
    pub screen_id: i64,
    pub position: i64,
    pub repeat_interval: i64,
    /// none|minute|hour|day|week|month|year
    pub repeat_type: String,
    pub repeat_days: Json<Vec<i64>>,
    pub last_day_of_month: bool,
    pub start_at: Option<NaiveDateTime>,
    pub stop_at: Option<NaiveDateTime>,
    pub hidden_at: Option<NaiveDateTime>,
    /// `{"layout", "extension_ids", "name"}` for mashup items (see `render::mashup::Mashup`).
    pub mashup: Option<Json<serde_json::Value>>,
    /// small|regular|large|xlarge
    pub text_scale_level: Option<String>,
    /// Seconds this item stays on screen; falls back to the device refresh rate.
    pub refresh_rate: Option<i64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

/// Allowed per-item play duration / effective refresh override (seconds); protects device battery.
pub const MIN_REFRESH_SECS: i64 = 30;
pub const MAX_REFRESH_SECS: i64 = 86_400;

impl Table for PlaylistItem {
    const TABLE: &'static str = "playlist_item";
    const COLUMNS: &'static [&'static str] = &[
        "playlist_id",
        "screen_id",
        "position",
        "repeat_interval",
        "repeat_type",
        "repeat_days",
        "last_day_of_month",
        "start_at",
        "stop_at",
        "hidden_at",
        "mashup",
        "text_scale_level",
        "refresh_rate",
        "created_at",
        "updated_at",
    ];
    const ORDER: &'static str = "playlist_id ASC, \"position\" ASC";
    const ORDER_WHERE: &'static str = "playlist_id ASC, \"position\" ASC";
}
crud!(PlaylistItem);

impl PlaylistItem {
    /// `create_with_position(playlist_id:, offset: 1, **attrs)`: `position = COALESCE(MAX(position),0) + offset`,
    /// computed inside the INSERT so it is atomic.
    pub async fn create_with_position<'c, E: Executor<'c, Database = Sqlite>>(e: E, playlist_id: i64, offset: i64, attrs: &Attrs) -> sqlx::Result<Self> {
        let mut qb = QueryBuilder::new("INSERT INTO playlist_item (playlist_id, \"position\"");
        for k in attrs.keys().filter(|k| *k != "position" && *k != "playlist_id") {
            if !Self::COLUMNS.contains(&k.as_str()) {
                return Err(sqlx::Error::ColumnNotFound(k.clone()));
            }
            qb.push(format!(", \"{k}\""));
        }
        qb.push(") VALUES (").push_bind(playlist_id);
        qb.push(", (SELECT COALESCE(MAX(\"position\"), 0) + ").push_bind(offset);
        qb.push(" FROM playlist_item WHERE playlist_id = ").push_bind(playlist_id).push(")");
        for (k, v) in attrs.iter().filter(|(k, _)| *k != "position" && *k != "playlist_id") {
            let _ = k;
            qb.push(", ");
            push_value(&mut qb, v);
        }
        qb.push(") RETURNING *");
        qb.build_query_as::<Self>().fetch_one(e).await
    }

    pub async fn first<'c, E: Executor<'c, Database = Sqlite>>(e: E, playlist_id: i64) -> sqlx::Result<Option<Self>> {
        sqlx::query_as("SELECT * FROM playlist_item WHERE playlist_id = ? ORDER BY \"position\" ASC LIMIT 1").bind(playlist_id).fetch_optional(e).await
    }

    pub async fn last<'c, E: Executor<'c, Database = Sqlite>>(e: E, playlist_id: i64) -> sqlx::Result<Option<Self>> {
        sqlx::query_as("SELECT * FROM playlist_item WHERE playlist_id = ? ORDER BY \"position\" DESC LIMIT 1").bind(playlist_id).fetch_optional(e).await
    }

    /// Highest position `< position`, wrapping to the last item.
    pub async fn previous(conn: &mut sqlx::SqliteConnection, playlist_id: i64, position: i64) -> sqlx::Result<Option<Self>> {
        let prev = sqlx::query_as("SELECT * FROM playlist_item WHERE playlist_id = ? AND \"position\" < ? ORDER BY \"position\" DESC LIMIT 1")
            .bind(playlist_id)
            .bind(position)
            .fetch_optional(&mut *conn)
            .await?;
        match prev {
            Some(p) => Ok(Some(p)),
            None => Self::last(conn, playlist_id).await,
        }
    }

    /// Lowest position `> position`, wrapping to the first item.
    pub async fn subsequent(conn: &mut sqlx::SqliteConnection, playlist_id: i64, position: i64) -> sqlx::Result<Option<Self>> {
        let next = sqlx::query_as("SELECT * FROM playlist_item WHERE playlist_id = ? AND \"position\" > ? ORDER BY \"position\" ASC LIMIT 1")
            .bind(playlist_id)
            .bind(position)
            .fetch_optional(&mut *conn)
            .await?;
        match next {
            Some(n) => Ok(Some(n)),
            None => Self::first(conn, playlist_id).await,
        }
    }

    /// `delete_all(**where)`.
    pub async fn delete_all<'c, E: Executor<'c, Database = Sqlite>>(e: E, filters: &Attrs) -> sqlx::Result<u64> {
        Self::delete_where(e, filters).await
    }
}
