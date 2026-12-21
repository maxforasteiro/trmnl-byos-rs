use std::{collections::HashMap, sync::Arc, time::Instant};

use axum::extract::FromRef;
use axum_extra::extract::cookie::Key;
use sqlx::SqlitePool;

use crate::{config::Config, jobs::Queue};

/// Per (extension, model, device) state of the manual-refresh render: when the last attempt finished and its error, if any.
pub type RefreshGates = Arc<std::sync::Mutex<HashMap<(i64, i64, i64), Arc<tokio::sync::Mutex<Option<(Instant, Option<String>)>>>>>>;

/// Shared handler state. Cheap to clone. Add fields here only via the foundation owner (see docs/ARCHITECTURE.md).
#[derive(Clone)]
pub struct AppState {
    pub db: SqlitePool,
    pub config: Arc<Config>,
    pub jobs: Queue,
    /// Signs the web session cookie (derived from `APP_SECRET`).
    pub cookie_key: Key,
    pub refresh_gates: RefreshGates,
}

impl AppState {
    pub fn new(db: SqlitePool, config: Config) -> Self {
        let cookie_key = Key::from(config.app_secret.as_bytes());
        let jobs = Queue::new(db.clone());
        Self { db, config: Arc::new(config), jobs, cookie_key, refresh_gates: Default::default() }
    }
}

impl FromRef<AppState> for Key {
    fn from_ref(s: &AppState) -> Self {
        s.cookie_key.clone()
    }
}
