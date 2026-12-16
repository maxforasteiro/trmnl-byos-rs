use std::{sync::Arc, time::Duration};

use anyhow::Result;
use chrono::Utc;
use rand::Rng;
use serde::Serialize;
use serde_json::Value;
use sqlx::{FromRow, SqlitePool};
use tokio::{sync::Notify, task::JoinHandle};

use crate::state::AppState;

pub const WORKERS: usize = 5;

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Job {
    pub id: i64,
    pub kind: String,
    /// JSON array (string).
    pub args: String,
    pub run_at: i64,
    pub attempts: i64,
    pub max_attempts: i64,
    pub state: String,
    pub locked_at: Option<i64>,
    pub last_error: Option<String>,
    pub created_at: i64,
}

#[derive(Clone)]
pub struct Queue {
    pool: SqlitePool,
    notify: Arc<Notify>,
}

fn unix() -> i64 {
    Utc::now().timestamp()
}

impl Queue {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool, notify: Arc::new(Notify::new()) }
    }

    /// Enqueue to run now.
    pub async fn enqueue(&self, kind: &str, args: Value) -> Result<i64> {
        self.enqueue_in(kind, args, Duration::ZERO).await
    }

    /// Enqueue to run after `delay` (Sidekiq `perform_in`). `args` must be a JSON array.
    pub async fn enqueue_in(&self, kind: &str, args: Value, delay: Duration) -> Result<i64> {
        anyhow::ensure!(args.is_array(), "job args must be a JSON array");
        let now = unix();
        let id = sqlx::query_scalar("INSERT INTO job (kind, args, run_at, created_at) VALUES (?, ?, ?, ?) RETURNING id")
            .bind(kind)
            .bind(args.to_string())
            .bind(now + delay.as_secs() as i64)
            .bind(now)
            .fetch_one(&self.pool)
            .await?;
        self.notify.notify_waiters();
        Ok(id)
    }

    /// Crash recovery: jobs left `running` become `ready` again.
    pub async fn recover(&self) -> Result<u64> {
        Ok(sqlx::query("UPDATE job SET state = 'ready' WHERE state = 'running'").execute(&self.pool).await?.rows_affected())
    }

    /// Atomically claim the next due job.
    pub async fn claim(&self) -> Result<Option<Job>> {
        let now = unix();
        Ok(sqlx::query_as(
            "UPDATE job SET state = 'running', locked_at = ?1, attempts = attempts + 1
             WHERE id = (SELECT id FROM job WHERE state = 'ready' AND run_at <= ?1 ORDER BY run_at, id LIMIT 1) RETURNING *",
        )
        .bind(now)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn complete(&self, id: i64) -> Result<()> {
        sqlx::query("DELETE FROM job WHERE id = ?").bind(id).execute(&self.pool).await?;
        Ok(())
    }

    /// Retry with Sidekiq backoff `15 + n^4 + rand(10*(n+1))` s, or mark `dead` after `max_attempts`.
    pub async fn fail(&self, job: &Job, error: &str) -> Result<()> {
        if job.attempts >= job.max_attempts {
            sqlx::query("UPDATE job SET state = 'dead', last_error = ? WHERE id = ?").bind(error).bind(job.id).execute(&self.pool).await?;
        } else {
            let n = job.attempts;
            let delay = 15 + n.pow(4) + rand::rng().random_range(0..10 * (n + 1));
            sqlx::query("UPDATE job SET state = 'ready', last_error = ?, run_at = ? WHERE id = ?").bind(error).bind(unix() + delay).bind(job.id).execute(&self.pool).await?;
        }
        Ok(())
    }

    pub async fn count(&self, state: &str) -> Result<i64> {
        Ok(sqlx::query_scalar("SELECT COUNT(*) FROM job WHERE state = ?").bind(state).fetch_one(&self.pool).await?)
    }

    /// Wait for new work, with a 1 s poll fallback for delayed jobs.
    async fn idle(&self) {
        let _ = tokio::time::timeout(Duration::from_secs(1), self.notify.notified()).await;
    }
}

/// Run one claimed job; a panic counts as a failure. Returns whether a job was processed.
pub async fn work_once(state: &AppState) -> Result<bool> {
    let Some(job) = state.jobs.claim().await? else { return Ok(false) };
    let (s, j) = (state.clone(), job.clone());
    let outcome = tokio::spawn(async move { super::handlers::dispatch(&s, &j).await }).await;
    match outcome {
        Ok(Ok(())) => state.jobs.complete(job.id).await?,
        Ok(Err(e)) => state.jobs.fail(&job, &format!("{e:#}")).await?,
        Err(join) => state.jobs.fail(&job, &format!("panic: {join}")).await?,
    }
    Ok(true)
}

pub fn spawn_workers(state: AppState, n: usize) -> Vec<JoinHandle<()>> {
    (0..n)
        .map(|_| {
            let state = state.clone();
            tokio::spawn(async move {
                loop {
                    match work_once(&state).await {
                        Ok(true) => {}
                        Ok(false) => state.jobs.idle().await,
                        Err(e) => {
                            tracing::error!(error = %e, "job worker error");
                            tokio::time::sleep(Duration::from_secs(1)).await;
                        }
                    }
                }
            })
        })
        .collect()
}
