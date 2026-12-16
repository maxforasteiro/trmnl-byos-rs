use std::sync::Arc;

use axum::extract::FromRef;
use axum_extra::extract::cookie::Key;
use sqlx::SqlitePool;

use crate::{config::Config, jobs::Queue};

/// Shared handler state. Cheap to clone. Add fields here only via the foundation owner (see docs/ARCHITECTURE.md).
#[derive(Clone)]
pub struct AppState {
    pub db: SqlitePool,
    pub config: Arc<Config>,
    pub jobs: Queue,
    /// Signs the web session cookie (derived from `APP_SECRET`).
    pub cookie_key: Key,
}

impl AppState {
    pub fn new(db: SqlitePool, config: Config) -> Self {
        let cookie_key = Key::from(config.app_secret.as_bytes());
        let jobs = Queue::new(db.clone());
        Self { db, config: Arc::new(config), jobs, cookie_key }
    }
}

impl FromRef<AppState> for Key {
    fn from_ref(s: &AppState) -> Self {
        s.cookie_key.clone()
    }
}
