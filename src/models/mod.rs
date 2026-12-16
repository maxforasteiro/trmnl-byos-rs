//! Data layer. One module per table: a `FromRow` struct, `impl Table`, `crud!`, plus the
//! repository extras from docs/spec/data.md §2.
//!
//! Conventions
//! - Queries are runtime-checked (no `query!` macros) so the build needs no database.
//! - Writes take `Attrs` (a JSON object keyed by column name). Keys are checked against
//!   `Table::COLUMNS`, so API/web layers can pass validated JSON straight through.
//! - Every fn is generic over an sqlx `Executor`: pass `&pool` or `&mut *tx`.
//! - `update` bumps `updated_at` for tables with `Table::TOUCH`.
//! - Timestamps are `NaiveDateTime` in UTC. Use `now()`.

use chrono::{NaiveDateTime, Utc};
use serde_json::Value;
use sqlx::{Executor, FromRow, QueryBuilder, Sqlite, sqlite::SqliteRow};

pub mod account;
pub mod device;
pub mod device_log;
pub mod device_sensor;
pub mod extension;
pub mod extension_device;
pub mod extension_exchange;
pub mod extension_model;
pub mod firmware;
pub mod firmware_model;
pub mod membership;
pub mod model;
pub mod model_palette;
pub mod palette;
pub mod playlist;
pub mod playlist_item;
pub mod screen;
pub mod screen_template;
pub mod user;
pub mod user_auth;
pub mod user_status;

pub type Attrs = serde_json::Map<String, Value>;

/// Build `Attrs` from a `json!({...})` value. Panics if it is not an object.
pub fn attrs(v: Value) -> Attrs {
    match v {
        Value::Object(m) => m,
        other => panic!("attrs() needs a JSON object, got {other}"),
    }
}

pub fn now() -> NaiveDateTime {
    Utc::now().naive_utc()
}

/// SQL expression for "now" in the stored timestamp format.
pub const SQL_NOW: &str = "strftime('%Y-%m-%d %H:%M:%f','now')";

pub trait Table: for<'r> FromRow<'r, SqliteRow> + Send + Unpin + 'static {
    /// Table name, quoted when reserved (`"\"user\""`).
    const TABLE: &'static str;
    /// Writable / filterable columns (everything except `id`).
    const COLUMNS: &'static [&'static str];
    /// ORDER BY for `all`.
    const ORDER: &'static str = "created_at ASC";
    /// ORDER BY for `find_by`/`where_`/`search`.
    const ORDER_WHERE: &'static str = "created_at ASC";
    /// Whether `update` sets `updated_at = now`.
    const TOUCH: bool = true;
}

fn check<T: Table>(key: &str) -> sqlx::Result<()> {
    if key == "id" || T::COLUMNS.contains(&key) { Ok(()) } else { Err(sqlx::Error::ColumnNotFound(format!("{}.{key}", T::TABLE))) }
}

pub fn push_value(qb: &mut QueryBuilder<'_, Sqlite>, v: &Value) {
    match v {
        Value::Null => qb.push_bind(Option::<String>::None),
        Value::Bool(b) => qb.push_bind(*b as i64),
        Value::Number(n) => match n.as_i64() {
            Some(i) => qb.push_bind(i),
            None => qb.push_bind(n.as_f64().unwrap_or_default()),
        },
        Value::String(s) => qb.push_bind(s.clone()),
        other => qb.push_bind(other.to_string()),
    };
}

fn push_where<T: Table>(qb: &mut QueryBuilder<'_, Sqlite>, filters: &Attrs) -> sqlx::Result<()> {
    for (i, (k, v)) in filters.iter().enumerate() {
        check::<T>(k)?;
        qb.push(if i == 0 { " WHERE " } else { " AND " }).push(format!("\"{k}\""));
        if v.is_null() {
            qb.push(" IS NULL");
        } else {
            qb.push(" = ");
            push_value(qb, v);
        }
    }
    Ok(())
}

fn push_insert<T: Table>(qb: &mut QueryBuilder<'_, Sqlite>, a: &Attrs) -> sqlx::Result<()> {
    if a.is_empty() {
        qb.push("DEFAULT VALUES");
        return Ok(());
    }
    qb.push("(");
    for (i, k) in a.keys().enumerate() {
        check::<T>(k)?;
        if i > 0 {
            qb.push(", ");
        }
        qb.push(format!("\"{k}\""));
    }
    qb.push(") VALUES (");
    for (i, v) in a.values().enumerate() {
        if i > 0 {
            qb.push(", ");
        }
        push_value(qb, v);
    }
    qb.push(")");
    Ok(())
}

pub async fn all<'c, T: Table, E: Executor<'c, Database = Sqlite>>(e: E) -> sqlx::Result<Vec<T>> {
    sqlx::query_as(&format!("SELECT * FROM {} ORDER BY {}", T::TABLE, T::ORDER)).fetch_all(e).await
}

pub async fn find<'c, T: Table, E: Executor<'c, Database = Sqlite>>(e: E, id: i64) -> sqlx::Result<Option<T>> {
    sqlx::query_as(&format!("SELECT * FROM {} WHERE id = ?", T::TABLE)).bind(id).fetch_optional(e).await
}

/// First row matching all equality filters (`null` value => `IS NULL`). Ruby raised on >1 match; we take the first.
pub async fn find_by<'c, T: Table, E: Executor<'c, Database = Sqlite>>(e: E, filters: &Attrs) -> sqlx::Result<Option<T>> {
    let mut qb = QueryBuilder::new(format!("SELECT * FROM {}", T::TABLE));
    push_where::<T>(&mut qb, filters)?;
    qb.push(format!(" ORDER BY {} LIMIT 1", T::ORDER_WHERE));
    qb.build_query_as::<T>().fetch_optional(e).await
}

pub async fn where_<'c, T: Table, E: Executor<'c, Database = Sqlite>>(e: E, filters: &Attrs) -> sqlx::Result<Vec<T>> {
    let mut qb = QueryBuilder::new(format!("SELECT * FROM {}", T::TABLE));
    push_where::<T>(&mut qb, filters)?;
    qb.push(format!(" ORDER BY {}", T::ORDER_WHERE));
    qb.build_query_as::<T>().fetch_all(e).await
}

/// `key LIKE %value%` (ASCII case-insensitive, `%`/`_` escaped). `key` must be a known column.
pub async fn search<'c, T: Table, E: Executor<'c, Database = Sqlite>>(e: E, key: &str, value: &str) -> sqlx::Result<Vec<T>> {
    check::<T>(key)?;
    let pattern = format!("%{}%", value.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    sqlx::query_as(&format!("SELECT * FROM {} WHERE \"{key}\" LIKE ? ESCAPE '\\' ORDER BY {}", T::TABLE, T::ORDER_WHERE))
        .bind(pattern)
        .fetch_all(e)
        .await
}

pub async fn create<'c, T: Table, E: Executor<'c, Database = Sqlite>>(e: E, a: &Attrs) -> sqlx::Result<T> {
    let mut qb = QueryBuilder::new(format!("INSERT INTO {} ", T::TABLE));
    push_insert::<T>(&mut qb, a)?;
    qb.push(" RETURNING *");
    qb.build_query_as::<T>().fetch_one(e).await
}

/// Update by id, bumping `updated_at` when the table has it. `None` when the row is missing.
pub async fn update<'c, T: Table, E: Executor<'c, Database = Sqlite>>(e: E, id: i64, a: &Attrs) -> sqlx::Result<Option<T>> {
    let mut qb = QueryBuilder::new(format!("UPDATE {} SET ", T::TABLE));
    let mut n = 0;
    for (k, v) in a {
        check::<T>(k)?;
        if n > 0 {
            qb.push(", ");
        }
        qb.push(format!("\"{k}\" = "));
        push_value(&mut qb, v);
        n += 1;
    }
    if T::TOUCH && !a.contains_key("updated_at") {
        if n > 0 {
            qb.push(", ");
        }
        qb.push(format!("updated_at = {SQL_NOW}"));
        n += 1;
    }
    if n == 0 {
        return find(e, id).await;
    }
    qb.push(" WHERE id = ").push_bind(id).push(" RETURNING *");
    qb.build_query_as::<T>().fetch_optional(e).await
}

pub async fn delete<'c, T: Table, E: Executor<'c, Database = Sqlite>>(e: E, id: i64) -> sqlx::Result<bool> {
    Ok(sqlx::query(&format!("DELETE FROM {} WHERE id = ?", T::TABLE)).bind(id).execute(e).await?.rows_affected() > 0)
}

pub async fn delete_where<'c, T: Table, E: Executor<'c, Database = Sqlite>>(e: E, filters: &Attrs) -> sqlx::Result<u64> {
    let mut qb = QueryBuilder::new(format!("DELETE FROM {}", T::TABLE));
    push_where::<T>(&mut qb, filters)?;
    Ok(qb.build().execute(e).await?.rows_affected())
}

/// Generates the common repository fns as inherent methods:
/// `all find find_by where_ search create update delete delete_where`.
#[macro_export]
macro_rules! crud {
    ($t:ty) => {
        impl $t {
            pub async fn all<'c, E: ::sqlx::Executor<'c, Database = ::sqlx::Sqlite>>(e: E) -> ::sqlx::Result<Vec<Self>> {
                $crate::models::all::<Self, _>(e).await
            }
            pub async fn find<'c, E: ::sqlx::Executor<'c, Database = ::sqlx::Sqlite>>(e: E, id: i64) -> ::sqlx::Result<Option<Self>> {
                $crate::models::find::<Self, _>(e, id).await
            }
            pub async fn find_by<'c, E: ::sqlx::Executor<'c, Database = ::sqlx::Sqlite>>(e: E, f: &$crate::models::Attrs) -> ::sqlx::Result<Option<Self>> {
                $crate::models::find_by::<Self, _>(e, f).await
            }
            pub async fn where_<'c, E: ::sqlx::Executor<'c, Database = ::sqlx::Sqlite>>(e: E, f: &$crate::models::Attrs) -> ::sqlx::Result<Vec<Self>> {
                $crate::models::where_::<Self, _>(e, f).await
            }
            pub async fn search<'c, E: ::sqlx::Executor<'c, Database = ::sqlx::Sqlite>>(e: E, key: &str, value: &str) -> ::sqlx::Result<Vec<Self>> {
                $crate::models::search::<Self, _>(e, key, value).await
            }
            pub async fn create<'c, E: ::sqlx::Executor<'c, Database = ::sqlx::Sqlite>>(e: E, a: &$crate::models::Attrs) -> ::sqlx::Result<Self> {
                $crate::models::create::<Self, _>(e, a).await
            }
            pub async fn update<'c, E: ::sqlx::Executor<'c, Database = ::sqlx::Sqlite>>(e: E, id: i64, a: &$crate::models::Attrs) -> ::sqlx::Result<Option<Self>> {
                $crate::models::update::<Self, _>(e, id, a).await
            }
            pub async fn delete<'c, E: ::sqlx::Executor<'c, Database = ::sqlx::Sqlite>>(e: E, id: i64) -> ::sqlx::Result<bool> {
                $crate::models::delete::<Self, _>(e, id).await
            }
            pub async fn delete_where<'c, E: ::sqlx::Executor<'c, Database = ::sqlx::Sqlite>>(e: E, f: &$crate::models::Attrs) -> ::sqlx::Result<u64> {
                $crate::models::delete_where::<Self, _>(e, f).await
            }
        }
    };
}

/// `find_or_create(name, extra)`: `INSERT .. ON CONFLICT(name) DO NOTHING`, then find by name.
pub async fn find_or_create<T: Table>(conn: &mut sqlx::SqliteConnection, name: &str, extra: &Attrs) -> sqlx::Result<T> {
    let mut a = extra.clone();
    a.insert("name".into(), Value::String(name.to_owned()));
    let mut qb = QueryBuilder::new(format!("INSERT INTO {} ", T::TABLE));
    push_insert::<T>(&mut qb, &a)?;
    qb.push(" ON CONFLICT(name) DO NOTHING");
    qb.build().execute(&mut *conn).await?;
    find_by::<T, _>(&mut *conn, &attrs(serde_json::json!({ "name": name }))).await?.ok_or(sqlx::Error::RowNotFound)
}

/// Make the links of `owner_id` in a join table exactly `other_ids`:
/// delete links not in `other_ids`, insert the missing ones. Use inside a tx.
pub async fn sync_links(conn: &mut sqlx::SqliteConnection, table: &str, owner_col: &str, other_col: &str, owner_id: i64, other_ids: &[i64]) -> sqlx::Result<()> {
    let mut qb = QueryBuilder::new(format!("DELETE FROM {table} WHERE {owner_col} = "));
    qb.push_bind(owner_id);
    if !other_ids.is_empty() {
        qb.push(format!(" AND {other_col} NOT IN ("));
        let mut sep = qb.separated(", ");
        for id in other_ids {
            sep.push_bind(*id);
        }
        qb.push(")");
    }
    qb.build().execute(&mut *conn).await?;
    create_links(conn, table, owner_col, other_col, owner_id, other_ids).await
}

/// Insert links, skipping existing ones (`create_all`).
pub async fn create_links(conn: &mut sqlx::SqliteConnection, table: &str, owner_col: &str, other_col: &str, owner_id: i64, other_ids: &[i64]) -> sqlx::Result<()> {
    for id in other_ids {
        sqlx::query(&format!("INSERT INTO {table} ({owner_col}, {other_col}) VALUES (?, ?) ON CONFLICT({owner_col}, {other_col}) DO NOTHING"))
            .bind(owner_id)
            .bind(id)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// Define a join-table model with `create_all` / `update_all`.
macro_rules! join_model {
    ($(#[$m:meta])* $name:ident, $table:literal, $owner:ident, $other:ident) => {
        $(#[$m])*
        #[derive(Debug, Clone, sqlx::FromRow, serde::Serialize)]
        pub struct $name {
            pub id: i64,
            pub $owner: i64,
            pub $other: i64,
            pub created_at: chrono::NaiveDateTime,
            pub updated_at: chrono::NaiveDateTime,
        }
        impl $crate::models::Table for $name {
            const TABLE: &'static str = $table;
            const COLUMNS: &'static [&'static str] = &[stringify!($owner), stringify!($other), "created_at", "updated_at"];
        }
        $crate::crud!($name);
        impl $name {
            /// Insert links `owner_id` <-> each of `ids` (existing links are skipped).
            pub async fn create_all(conn: &mut sqlx::SqliteConnection, owner_id: i64, ids: &[i64]) -> sqlx::Result<()> {
                $crate::models::create_links(conn, $table, stringify!($owner), stringify!($other), owner_id, ids).await
            }
            /// Make the links of `owner_id` exactly `ids` (delete the rest, insert the missing).
            pub async fn update_all(conn: &mut sqlx::SqliteConnection, owner_id: i64, ids: &[i64]) -> sqlx::Result<()> {
                $crate::models::sync_links(conn, $table, stringify!($owner), stringify!($other), owner_id, ids).await
            }
        }
    };
}
pub(crate) use join_model;
