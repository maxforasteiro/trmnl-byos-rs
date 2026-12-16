use serde::Serialize;
use sqlx::{Executor, FromRow, Sqlite};

pub const UNVERIFIED: i64 = 1;
pub const VERIFIED: i64 = 2;
pub const CLOSED: i64 = 3;

/// Read-only lookup (seeded by the migration).
#[derive(Debug, Clone, FromRow, Serialize)]
pub struct UserStatus {
    pub id: i64,
    pub name: String,
}

impl UserStatus {
    pub async fn all<'c, E: Executor<'c, Database = Sqlite>>(e: E) -> sqlx::Result<Vec<Self>> {
        sqlx::query_as("SELECT id, name FROM user_status ORDER BY id").fetch_all(e).await
    }

    pub async fn find<'c, E: Executor<'c, Database = Sqlite>>(e: E, id: i64) -> sqlx::Result<Option<Self>> {
        sqlx::query_as("SELECT id, name FROM user_status WHERE id = ?").bind(id).fetch_optional(e).await
    }
}
