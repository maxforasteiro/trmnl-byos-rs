//! Shared by tests/api_*.rs: a migrated in-memory app whose uploads go to a temp dir.
#![allow(dead_code)]

use crate::common::TestApp;
use trmnl_byos::{app, config::Config, db, state::AppState};

/// Test app writing uploads into a temp dir (rendering may produce real files when Chromium is installed).
pub struct Env {
    pub app: TestApp,
    _dir: tempfile::TempDir,
}

impl std::ops::Deref for Env {
    type Target = TestApp;
    fn deref(&self) -> &TestApp {
        &self.app
    }
}

impl Env {
    pub async fn new(seed: bool) -> Self {
        Self::with(seed, &[]).await
    }

    /// Like `new`, with extra config keys (e.g. `CHROME_URL`).
    pub async fn with(seed: bool, extra: &[(&str, String)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap().to_owned();
        let cfg = Config::from_lookup(|k| match k {
            "DATABASE_URL" => Some("sqlite::memory:".to_owned()),
            "PUBLIC_ROOT" => Some(root.clone()),
            k => extra.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone()),
        })
        .unwrap();
        let state = AppState::new(db::memory().await.unwrap(), cfg);
        if seed {
            db::seed_embedded(&state.db).await.unwrap();
        }
        Self { app: TestApp { router: app(state.clone()), state }, _dir: dir }
    }
}
