use chrono::NaiveDateTime;
use serde::Serialize;
use sqlx::{Executor, FromRow, Sqlite};

use super::{Attrs, Table};
use crate::crud;

/// No `updated_at`; Ruby has no update command.
#[derive(Debug, Clone, FromRow, Serialize)]
pub struct DeviceSensor {
    pub id: i64,
    pub device_id: i64,
    pub make: String,
    pub model: String,
    /// carbon_dioxide|humidity|pressure|temperature
    pub kind: String,
    pub value: f64,
    pub unit: String,
    /// device|server
    pub source: String,
    pub created_at: NaiveDateTime,
}

impl Table for DeviceSensor {
    const TABLE: &'static str = "device_sensor";
    const COLUMNS: &'static [&'static str] = &["device_id", "make", "model", "kind", "value", "unit", "source", "created_at"];
    const ORDER: &'static str = "created_at DESC";
    const ORDER_WHERE: &'static str = "created_at DESC";
    const TOUCH: bool = false;
}
crud!(DeviceSensor);

impl DeviceSensor {
    /// `limited_where(max = 25, **filters)`: newest first, capped.
    pub async fn limited_where<'c, E: Executor<'c, Database = Sqlite>>(e: E, max: i64, filters: &Attrs) -> sqlx::Result<Vec<Self>> {
        let mut qb = sqlx::QueryBuilder::new("SELECT * FROM device_sensor");
        for (i, (k, v)) in filters.iter().enumerate() {
            if !Self::COLUMNS.contains(&k.as_str()) {
                return Err(sqlx::Error::ColumnNotFound(k.clone()));
            }
            qb.push(if i == 0 { " WHERE " } else { " AND " }).push(format!("\"{k}\" = "));
            super::push_value(&mut qb, v);
        }
        qb.push(" ORDER BY created_at DESC LIMIT ").push_bind(max);
        qb.build_query_as::<Self>().fetch_all(e).await
    }
}
