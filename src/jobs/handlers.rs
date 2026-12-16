//! What each job kind does. OWNED BY THE JOBS AGENT: replace the stubs; keep the `dispatch` signature.
//! Return `Err` to retry (25 attempts, exponential backoff); return `Ok` for swallowed failures (Ruby logs `Failure`s).

use serde_json::Value;

use super::{Job, kind};
use crate::state::AppState;

pub async fn dispatch(_state: &AppState, job: &Job) -> anyhow::Result<()> {
    let args: Value = serde_json::from_str(&job.args)?;
    match job.kind.as_str() {
        kind::SYNC_MODEL | kind::SYNC_FIRMWARE | kind::SYNC_FONT | kind::SYNC_SENSOR | kind::BATCH_EXTENSION | kind::EXTENSION_SCREEN
        | kind::EXCHANGE_REFRESH | kind::SCREEN_UPSERT | kind::STORE_DELETE | kind::CACHE_DELETE => {
            // TODO(jobs agent): implement.
            tracing::warn!(kind = %job.kind, %args, "job handler not implemented yet");
            Ok(())
        }
        other => anyhow::bail!("unknown job kind {other}"),
    }
}
