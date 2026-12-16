//! SQLite-backed job queue + cron scheduler (docs/spec/jobs.md §1). No Redis.
//!
//! Ownership: `mod.rs`, `queue.rs`, `scheduler.rs` are foundation (stable API: `Queue::enqueue`,
//! `schedule::upsert/delete`, `start`). The jobs agent owns `handlers.rs` (what each `kind` does).

pub mod handlers;
pub mod queue;
pub mod scheduler;
pub mod sync;

pub use queue::{Job, Queue};

use tokio::task::JoinHandle;

use crate::state::AppState;

/// Job kinds (the `job.kind` column).
pub mod kind {
    pub const SYNC_MODEL: &str = "sync_model";
    pub const SYNC_FIRMWARE: &str = "sync_firmware";
    pub const SYNC_FONT: &str = "sync_font";
    pub const SYNC_SENSOR: &str = "sync_sensor";
    pub const BATCH_EXTENSION: &str = "batch_extension";
    pub const EXTENSION_SCREEN: &str = "extension_screen";
    pub const EXCHANGE_REFRESH: &str = "exchange_refresh";
    pub const SCREEN_UPSERT: &str = "screen_upsert";
    pub const STORE_DELETE: &str = "store_delete";
    pub const CACHE_DELETE: &str = "cache_delete";
}

/// Recover crashed jobs, run the Booter equivalent, then spawn the worker pool and the scheduler.
pub async fn start(state: AppState) -> anyhow::Result<Vec<JoinHandle<()>>> {
    state.jobs.recover().await?;
    scheduler::boot(&state).await?;
    let mut handles = queue::spawn_workers(state.clone(), queue::WORKERS);
    handles.push(scheduler::spawn(state));
    Ok(handles)
}
