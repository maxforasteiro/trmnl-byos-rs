//! Cron scheduler. Schedules live in the `schedule` table (name PK). Missed ticks are not back-filled.
//! Cron expressions are evaluated in server-local time, like Ruby (`TZ` env controls it).

use std::{str::FromStr, time::Duration};

use anyhow::Result;
use chrono::{DateTime, Utc};
use croner::Cron;
use serde_json::{Value, json};
use sqlx::{FromRow, SqlitePool};
use tokio::task::JoinHandle;

use super::kind;
use crate::{models::extension::Extension, state::AppState};

#[derive(Debug, Clone, FromRow)]
pub struct Schedule {
    pub name: String,
    pub cron: String,
    pub kind: String,
    pub args: String,
    pub description: Option<String>,
}

/// Built-in recurring jobs in Booter order (index i => initial enqueue at +i*5 s).
pub const BUILTIN: [(&str, &str, &str); 4] = [
    ("synchronizer-model", "0 0 */1 * *", kind::SYNC_MODEL),
    ("synchronizer-firmware", "0 */6 * * *", kind::SYNC_FIRMWARE),
    ("synchronizer-font", "0 0 */1 * *", kind::SYNC_FONT),
    ("synchronizer-sensor", "0/1 * * * *", kind::SYNC_SENSOR),
];

/// Insert/replace a schedule; no-op if identical. An empty `cron` deletes it (Ruby `Schedule.upsert` with empty config).
/// Call from extension create/update/clone. `old_name` removes the previous entry on rename.
pub async fn upsert(pool: &SqlitePool, name: &str, cron: &str, kind: &str, args: &Value, old_name: Option<&str>) -> Result<()> {
    if let Some(old) = old_name.filter(|o| *o != name) {
        delete(pool, old).await?;
    }
    if cron.is_empty() {
        return delete(pool, name).await;
    }
    Cron::from_str(cron).map_err(|e| anyhow::anyhow!("invalid cron {cron:?}: {e}"))?;
    sqlx::query("INSERT INTO schedule (name, cron, kind, args) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(name) DO UPDATE SET cron = ?2, kind = ?3, args = ?4")
        .bind(name)
        .bind(cron)
        .bind(kind)
        .bind(args.to_string())
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn delete(pool: &SqlitePool, name: &str) -> Result<()> {
    sqlx::query("DELETE FROM schedule WHERE name = ?").bind(name).execute(pool).await?;
    Ok(())
}

/// Upsert (or remove, for unit `none`) the schedule of one extension.
pub async fn sync_extension(pool: &SqlitePool, ext: &Extension, old_name: Option<&str>) -> Result<()> {
    let old = old_name.map(|n| format!("extension-{n}"));
    upsert(pool, &ext.schedule_name(), &ext.to_cron().unwrap_or_default(), kind::BATCH_EXTENSION, &json!([ext.id]), old.as_deref()).await
}

/// Booter: enqueue each built-in job once (staggered 5 s), upsert built-in and extension schedules.
pub async fn boot(state: &AppState) -> Result<()> {
    for (i, (name, cron, kind)) in BUILTIN.iter().enumerate() {
        state.jobs.enqueue_in(kind, json!([]), Duration::from_secs(i as u64 * 5)).await?;
        upsert(&state.db, name, cron, kind, &json!([]), None).await?;
    }
    for ext in Extension::all(&state.db).await? {
        sync_extension(&state.db, &ext, None).await?;
    }
    Ok(())
}

/// Enqueue every schedule whose next occurrence after `from` is `<= to`. Returns how many fired.
pub async fn tick(state: &AppState, from: DateTime<Utc>, to: DateTime<Utc>) -> Result<usize> {
    let schedules: Vec<Schedule> = sqlx::query_as("SELECT * FROM schedule").fetch_all(&state.db).await?;
    let mut fired = 0;
    for s in schedules {
        let Ok(cron) = Cron::from_str(&s.cron) else {
            tracing::warn!(name = %s.name, cron = %s.cron, "invalid cron, skipping");
            continue;
        };
        if cron.find_next_occurrence(&from.with_timezone(&chrono::Local), false).is_ok_and(|next| next.with_timezone(&Utc) <= to) {
            state.jobs.enqueue(&s.kind, serde_json::from_str(&s.args).unwrap_or(json!([]))).await?;
            fired += 1;
        }
    }
    Ok(fired)
}

pub fn spawn(state: AppState) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut last = Utc::now();
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let now = Utc::now();
            if let Err(e) = tick(&state, last, now).await {
                tracing::error!(error = %e, "scheduler tick failed");
            }
            last = now;
        }
    })
}
