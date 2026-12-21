use chrono::NaiveDateTime;
use serde::Serialize;
use sqlx::{Executor, FromRow, Sqlite, SqliteConnection, SqlitePool};

use super::{Attrs, Table, playlist_item::PlaylistItem, screen::Screen};
use crate::crud;

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Playlist {
    pub id: i64,
    pub name: String,
    pub label: String,
    pub current_item_id: Option<i64>,
    /// automatic | manual
    pub mode: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

impl Table for Playlist {
    const TABLE: &'static str = "playlist";
    const COLUMNS: &'static [&'static str] = &["name", "label", "current_item_id", "mode", "created_at", "updated_at"];
    // New playlists have NULL position and sort last.
    const ORDER: &'static str = "position IS NULL, position ASC, created_at ASC";
    const ORDER_WHERE: &'static str = "position IS NULL, position ASC, created_at ASC";
}
crud!(Playlist);

impl Playlist {
    /// Set `position` to the 1-based rank of each existing id in `ids`; unknown ids are skipped.
    pub async fn reorder(pool: &SqlitePool, ids: &[i64]) -> sqlx::Result<()> {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let mut n = 0;
        for id in ids {
            if sqlx::query("UPDATE playlist SET position = ? WHERE id = ?").bind(n + 1).bind(id).execute(&mut *tx).await?.rows_affected() > 0 {
                n += 1;
            }
        }
        tx.commit().await
    }

    pub fn automatic(&self) -> bool {
        self.mode == "automatic"
    }

    pub fn manual(&self) -> bool {
        self.mode == "manual"
    }

    pub async fn find_or_create(conn: &mut SqliteConnection, name: &str, extra: &Attrs) -> sqlx::Result<Self> {
        super::find_or_create::<Self>(conn, name, extra).await
    }

    /// Items ordered by position.
    pub async fn items<'c, E: Executor<'c, Database = Sqlite>>(&self, e: E) -> sqlx::Result<Vec<PlaylistItem>> {
        sqlx::query_as("SELECT * FROM playlist_item WHERE playlist_id = ? ORDER BY \"position\" ASC").bind(self.id).fetch_all(e).await
    }

    /// Screens through the items, ordered by position.
    pub async fn screens<'c, E: Executor<'c, Database = Sqlite>>(&self, e: E) -> sqlx::Result<Vec<Screen>> {
        sqlx::query_as("SELECT s.* FROM screen s JOIN playlist_item pi ON pi.screen_id = s.id WHERE pi.playlist_id = ? ORDER BY pi.\"position\" ASC").bind(self.id).fetch_all(e).await
    }

    pub async fn current_item<'c, E: Executor<'c, Database = Sqlite>>(&self, e: E) -> sqlx::Result<Option<PlaylistItem>> {
        match self.current_item_id {
            Some(id) => PlaylistItem::find(e, id).await,
            None => Ok(None),
        }
    }

    /// Position of the current item, `1` when unset.
    pub async fn current_item_position(&self, conn: &mut SqliteConnection) -> sqlx::Result<i64> {
        Ok(self.current_item(conn).await?.map_or(1, |i| i.position))
    }

    /// Persist `current_item_id`.
    pub async fn update_current_item<'c, E: Executor<'c, Database = Sqlite>>(e: E, id: i64, item_id: Option<i64>) -> sqlx::Result<Option<Self>> {
        Self::update(e, id, &super::attrs(serde_json::json!({ "current_item_id": item_id }))).await
    }

    /// Transaction: create the playlist, items at positions 1..n, then `current_item_id` = first item (if any).
    pub async fn create_with_items(pool: &SqlitePool, attrs: &Attrs, screen_ids: &[i64]) -> sqlx::Result<Self> {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let mut playlist = Self::create(&mut *tx, attrs).await?;
        let mut first = None;
        for (i, sid) in screen_ids.iter().enumerate() {
            let item = PlaylistItem::create(&mut *tx, &super::attrs(serde_json::json!({ "playlist_id": playlist.id, "screen_id": sid, "position": i as i64 + 1 }))).await?;
            first.get_or_insert(item.id);
        }
        if let Some(id) = first {
            playlist = Self::update_current_item(&mut *tx, playlist.id, Some(id)).await?.ok_or(sqlx::Error::RowNotFound)?;
        }
        tx.commit().await?;
        Ok(playlist)
    }

    /// Transaction: update attrs; when `screen_ids` is `Some`, delete ALL items and recreate at 1..n.
    /// Quirk kept from Ruby: this nulls `current_item_id` (ON DELETE SET NULL) and does not reset it.
    pub async fn update_with_items(pool: &SqlitePool, id: i64, attrs: &Attrs, screen_ids: Option<&[i64]>) -> sqlx::Result<Option<Self>> {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let Some(_) = Self::update(&mut *tx, id, attrs).await? else { return Ok(None) };
        if let Some(ids) = screen_ids {
            sqlx::query("DELETE FROM playlist_item WHERE playlist_id = ?").bind(id).execute(&mut *tx).await?;
            for (i, sid) in ids.iter().enumerate() {
                PlaylistItem::create(&mut *tx, &super::attrs(serde_json::json!({ "playlist_id": id, "screen_id": sid, "position": i as i64 + 1 }))).await?;
            }
        }
        let playlist = Self::find(&mut *tx, id).await?;
        tx.commit().await?;
        Ok(playlist)
    }
}
