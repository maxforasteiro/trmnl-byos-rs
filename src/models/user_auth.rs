//! Rodauth-style side tables. The Rust auth layer (src/auth.rs) uses `user_password_hash` for credentials,
//! `user_active_session_key` for web sessions and `user_jwt_refresh_key` for API refresh tokens.
//! The remaining tables are kept for import-compatibility with Ruby databases.

use chrono::NaiveDateTime;
use serde::Serialize;
use sqlx::{Executor, FromRow, Sqlite, types::Json};

pub async fn set_password_hash<'c, E: Executor<'c, Database = Sqlite>>(e: E, user_id: i64, hash: &str) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO user_password_hash (id, password_hash) VALUES (?, ?) ON CONFLICT(id) DO UPDATE SET password_hash = excluded.password_hash")
        .bind(user_id)
        .bind(hash)
        .execute(e)
        .await?;
    Ok(())
}

pub async fn password_hash<'c, E: Executor<'c, Database = Sqlite>>(e: E, user_id: i64) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT password_hash FROM user_password_hash WHERE id = ?").bind(user_id).fetch_optional(e).await
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct ActiveSessionKey {
    pub user_id: i64,
    pub session_id: String,
    pub created_at: NaiveDateTime,
    pub last_use: NaiveDateTime,
}

impl ActiveSessionKey {
    pub async fn create<'c, E: Executor<'c, Database = Sqlite>>(e: E, user_id: i64, session_id: &str) -> sqlx::Result<Self> {
        sqlx::query_as("INSERT INTO user_active_session_key (user_id, session_id) VALUES (?, ?) RETURNING *").bind(user_id).bind(session_id).fetch_one(e).await
    }

    pub async fn find<'c, E: Executor<'c, Database = Sqlite>>(e: E, user_id: i64, session_id: &str) -> sqlx::Result<Option<Self>> {
        sqlx::query_as("SELECT * FROM user_active_session_key WHERE user_id = ? AND session_id = ?").bind(user_id).bind(session_id).fetch_optional(e).await
    }

    /// Sets `last_use = now` (inactivity timeout bookkeeping).
    pub async fn touch<'c, E: Executor<'c, Database = Sqlite>>(e: E, user_id: i64, session_id: &str) -> sqlx::Result<()> {
        sqlx::query(&format!("UPDATE user_active_session_key SET last_use = {} WHERE user_id = ? AND session_id = ?", super::SQL_NOW)).bind(user_id).bind(session_id).execute(e).await?;
        Ok(())
    }

    pub async fn delete<'c, E: Executor<'c, Database = Sqlite>>(e: E, user_id: i64, session_id: &str) -> sqlx::Result<bool> {
        Ok(sqlx::query("DELETE FROM user_active_session_key WHERE user_id = ? AND session_id = ?").bind(user_id).bind(session_id).execute(e).await?.rows_affected() > 0)
    }
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct AuthenticationAuditLog {
    pub id: i64,
    pub user_id: i64,
    pub at: NaiveDateTime,
    pub message: String,
    pub metadata: Option<Json<serde_json::Value>>,
}

impl AuthenticationAuditLog {
    pub async fn log<'c, E: Executor<'c, Database = Sqlite>>(e: E, user_id: i64, message: &str, metadata: Option<&serde_json::Value>) -> sqlx::Result<()> {
        sqlx::query("INSERT INTO user_authentication_audit_log (user_id, message, metadata) VALUES (?, ?, ?)")
            .bind(user_id)
            .bind(message)
            .bind(metadata.map(|m| m.to_string()))
            .execute(e)
            .await?;
        Ok(())
    }
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct JwtRefreshKey {
    pub id: i64,
    pub user_id: i64,
    pub key: String,
    pub deadline: NaiveDateTime,
}

impl JwtRefreshKey {
    /// Deadline defaults to +1 day in the schema; pass `deadline` for the 14-day refresh window.
    pub async fn create<'c, E: Executor<'c, Database = Sqlite>>(e: E, user_id: i64, key: &str, deadline: NaiveDateTime) -> sqlx::Result<Self> {
        sqlx::query_as("INSERT INTO user_jwt_refresh_key (user_id, \"key\", deadline) VALUES (?, ?, ?) RETURNING *").bind(user_id).bind(key).bind(deadline).fetch_one(e).await
    }

    pub async fn find<'c, E: Executor<'c, Database = Sqlite>>(e: E, id: i64, user_id: i64, key: &str) -> sqlx::Result<Option<Self>> {
        sqlx::query_as("SELECT * FROM user_jwt_refresh_key WHERE id = ? AND user_id = ? AND \"key\" = ?").bind(id).bind(user_id).bind(key).fetch_optional(e).await
    }

    pub async fn delete<'c, E: Executor<'c, Database = Sqlite>>(e: E, id: i64) -> sqlx::Result<bool> {
        Ok(sqlx::query("DELETE FROM user_jwt_refresh_key WHERE id = ?").bind(id).execute(e).await?.rows_affected() > 0)
    }

    pub async fn delete_expired<'c, E: Executor<'c, Database = Sqlite>>(e: E) -> sqlx::Result<u64> {
        Ok(sqlx::query(&format!("DELETE FROM user_jwt_refresh_key WHERE deadline < {}", super::SQL_NOW)).execute(e).await?.rows_affected())
    }
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct RecoveryCode {
    pub id: i64,
    pub code: String,
}

impl RecoveryCode {
    pub async fn create<'c, E: Executor<'c, Database = Sqlite>>(e: E, user_id: i64, code: &str) -> sqlx::Result<Self> {
        sqlx::query_as("INSERT INTO user_recovery_code (id, code) VALUES (?, ?) RETURNING *").bind(user_id).bind(code).fetch_one(e).await
    }

    pub async fn where_user<'c, E: Executor<'c, Database = Sqlite>>(e: E, user_id: i64) -> sqlx::Result<Vec<Self>> {
        sqlx::query_as("SELECT * FROM user_recovery_code WHERE id = ?").bind(user_id).fetch_all(e).await
    }
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct RememberKey {
    pub id: i64,
    pub key: String,
    pub deadline: NaiveDateTime,
}

impl RememberKey {
    pub async fn set<'c, E: Executor<'c, Database = Sqlite>>(e: E, user_id: i64, key: &str, deadline: NaiveDateTime) -> sqlx::Result<Self> {
        sqlx::query_as("INSERT INTO user_remember_key (id, \"key\", deadline) VALUES (?, ?, ?) ON CONFLICT(id) DO UPDATE SET \"key\" = excluded.\"key\", deadline = excluded.deadline RETURNING *")
            .bind(user_id)
            .bind(key)
            .bind(deadline)
            .fetch_one(e)
            .await
    }

    pub async fn find<'c, E: Executor<'c, Database = Sqlite>>(e: E, user_id: i64) -> sqlx::Result<Option<Self>> {
        sqlx::query_as("SELECT * FROM user_remember_key WHERE id = ?").bind(user_id).fetch_optional(e).await
    }

    pub async fn delete<'c, E: Executor<'c, Database = Sqlite>>(e: E, user_id: i64) -> sqlx::Result<bool> {
        Ok(sqlx::query("DELETE FROM user_remember_key WHERE id = ?").bind(user_id).execute(e).await?.rows_affected() > 0)
    }
}
