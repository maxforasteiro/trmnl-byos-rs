use chrono::NaiveDateTime;
use serde::Serialize;
use sqlx::FromRow;

use super::Table;
use crate::crud;

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Membership {
    pub id: i64,
    pub account_id: i64,
    pub user_id: i64,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

impl Table for Membership {
    const TABLE: &'static str = "membership";
    const COLUMNS: &'static [&'static str] = &["account_id", "user_id", "created_at", "updated_at"];
}
crud!(Membership);
