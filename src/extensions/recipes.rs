//! Built-in recipes: larapaper's 8 example recipes as `extension` rows (docs/parity-larapaper.md §3.1).
//! Definitions live in `data/recipes/*.json`, embedded at build time. Seeding is idempotent by `name`.

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::SqlitePool;

use crate::models::{attrs, extension::Extension, extension_exchange::ExtensionExchange};

const RECIPES: [&str; 8] = [
    include_str!("../../data/recipes/train-oebb.json"),
    include_str!("../../data/recipes/weather-met-no.json"),
    include_str!("../../data/recipes/zen-quotes.json"),
    include_str!("../../data/recipes/day-in-history.json"),
    include_str!("../../data/recipes/home-assistant.json"),
    include_str!("../../data/recipes/sunrise-sunset.json"),
    include_str!("../../data/recipes/pollen-eu.json"),
    include_str!("../../data/recipes/holidays-ical.json"),
];

#[derive(Debug, Deserialize)]
pub struct Recipe {
    pub name: String,
    pub label: String,
    pub description: String,
    pub kind: String,
    pub interval: i64,
    pub unit: String,
    pub mode: String,
    pub tags: Vec<String>,
    pub fields: Value,
    pub template: String,
    pub exchanges: Vec<RecipeExchange>,
}

#[derive(Debug, Deserialize)]
pub struct RecipeExchange {
    pub verb: String,
    pub template: String,
    pub headers: Value,
}

pub fn all() -> Result<Vec<Recipe>> {
    RECIPES.iter().map(|s| serde_json::from_str(s).context("data/recipes/*.json")).collect()
}

/// Insert every missing recipe (by `name`, or a taken `label`); existing rows are never touched.
/// Returns the extensions created. Schedules are synced by the caller (the job booter does it at boot).
pub async fn seed(pool: &SqlitePool) -> Result<Vec<Extension>> {
    let mut created = vec![];
    for r in all()? {
        let taken: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM extension WHERE name = ? OR label = ?").bind(&r.name).bind(&r.label).fetch_one(pool).await?;
        if taken > 0 {
            continue;
        }
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let ext = Extension::create(
            &mut *tx,
            &attrs(json!({
                "name": r.name, "label": r.label, "description": r.description, "kind": r.kind, "interval": r.interval, "unit": r.unit,
                "mode": r.mode, "tags": r.tags, "fields": r.fields, "template": r.template,
            })),
        )
        .await?;
        for ex in &r.exchanges {
            ExtensionExchange::create(&mut *tx, &attrs(json!({ "extension_id": ext.id, "verb": ex.verb, "template": ex.template, "headers": ex.headers }))).await?;
        }
        tx.commit().await?;
        created.push(ext);
    }
    Ok(created)
}
