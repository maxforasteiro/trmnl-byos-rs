use std::sync::LazyLock;

use chrono::NaiveDateTime;
use regex::Regex;
use serde::Serialize;
use sqlx::{FromRow, SqliteConnection, types::Json};

use super::{Attrs, Table, user_status};
use crate::crud;

/// Same pattern as the Postgres `valid_email` CHECK in Ruby.
static EMAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[^,;@ \r\n]+@[^,@; \r\n]+\.[^,@; \r\n]+$").unwrap());

pub fn valid_email(email: &str) -> bool {
    EMAIL.is_match(email)
}

/// Table is named `"user"` (quoted). `email` is case-insensitive (COLLATE NOCASE); unique only among
/// Unverified/Verified users. Users are never deleted: close them with `status_id = 3`.
#[derive(Debug, Clone, FromRow, Serialize)]
pub struct User {
    pub id: i64,
    pub status_id: i64,
    pub name: Option<String>,
    pub email: String,
    pub settings: Json<serde_json::Value>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

impl Table for User {
    const TABLE: &'static str = "\"user\"";
    const COLUMNS: &'static [&'static str] = &["status_id", "name", "email", "settings", "created_at", "updated_at"];
}
crud!(User);

impl User {
    pub fn verified(&self) -> bool {
        self.status_id == user_status::VERIFIED
    }

    /// Case-insensitive lookup of an active (not Closed) user by email.
    pub async fn find_active_by_email(conn: &mut SqliteConnection, email: &str) -> sqlx::Result<Option<Self>> {
        sqlx::query_as("SELECT * FROM \"user\" WHERE email = ? AND status_id IN (1, 2)").bind(email).fetch_optional(conn).await
    }

    /// `Users::Creator` + Rodauth registration rules, in one transaction: validates email, creates the user
    /// (first user ever => Verified, later ones Unverified unless `status_id` is given), stores the bcrypt hash,
    /// upserts account `default` and adds a membership. `password_hash` comes from `auth::hash_password`.
    pub async fn register(pool: &sqlx::SqlitePool, attrs: &Attrs, password_hash: &str) -> sqlx::Result<Self> {
        let email = attrs.get("email").and_then(|v| v.as_str()).unwrap_or_default();
        if !valid_email(email) {
            return Err(sqlx::Error::Protocol("CHECK constraint failed: valid_email".into()));
        }
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let first: bool = sqlx::query_scalar("SELECT NOT EXISTS (SELECT 1 FROM \"user\")").fetch_one(&mut *tx).await?;
        let mut a = attrs.clone();
        a.entry("status_id").or_insert((if first { user_status::VERIFIED } else { user_status::UNVERIFIED }).into());
        let user = Self::create(&mut *tx, &a).await?;
        sqlx::query("INSERT INTO user_password_hash (id, password_hash) VALUES (?, ?)").bind(user.id).bind(password_hash).execute(&mut *tx).await?;
        let account = super::account::Account::default_account(&mut tx).await?;
        super::membership::Membership::create(&mut *tx, &super::attrs(serde_json::json!({ "account_id": account.id, "user_id": user.id }))).await?;
        tx.commit().await?;
        Ok(user)
    }
}
