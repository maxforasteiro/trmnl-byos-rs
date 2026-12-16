//! What each job kind does (docs/spec/jobs.md §1.1).
//! `Err` retries (25 attempts, exponential backoff); `Ok` swallows failures like Ruby's logged `Failure`s.

use serde_json::{Value, json};

use super::{Job, kind, sync};
use crate::{
    extensions::{
        exchange,
        generate::{self, Permanent},
        port,
    },
    models::{extension::Extension, extension_exchange::ExtensionExchange},
    state::AppState,
};

fn int(args: &Value, i: usize) -> Option<i64> {
    args.get(i).and_then(Value::as_i64)
}

pub async fn dispatch(state: &AppState, job: &Job) -> anyhow::Result<()> {
    let args: Value = serde_json::from_str(&job.args)?;
    match job.kind.as_str() {
        kind::SYNC_MODEL if state.config.model_synchronizer => sync::sync_models(state, sync::API_BASE).await,
        kind::SYNC_FIRMWARE if state.config.firmware_synchronizer => sync::sync_firmware(state, sync::API_BASE, &sync::FIRMWARE_HOSTS, false).await,
        kind::SYNC_FONT if state.config.font_synchronizer => sync::sync_fonts(state, &state.config.fonts_root, sync::FONTS_BASE, &sync::FIRMWARE_HOSTS[..1], false).await,
        kind::SYNC_MODEL | kind::SYNC_FIRMWARE | kind::SYNC_FONT => {
            tracing::warn!(kind = %job.kind, "synchronizer disabled");
            Ok(())
        }
        kind::SYNC_SENSOR => sync::sync_sensors(state).await,
        kind::BATCH_EXTENSION => batch_extension(state, int(&args, 0)).await,
        kind::EXTENSION_SCREEN => extension_screen(state, int(&args, 0), int(&args, 1), int(&args, 2)).await,
        kind::EXCHANGE_REFRESH => exchange_refresh(state, int(&args, 0)).await,
        kind::SCREEN_UPSERT => port::upsert_screen(state, int(&args, 0), args.get(1).unwrap_or(&Value::Null)).await,
        kind::STORE_DELETE | kind::CACHE_DELETE => {
            let id = args.get(0).and_then(Value::as_str).unwrap_or_default();
            port::delete_file(state, id, job.kind == kind::CACHE_DELETE).await
        }
        other => anyhow::bail!("unknown job kind {other}"),
    }
}

/// Fan out one `extension_screen` job per device, else per model (devices take precedence).
async fn batch_extension(state: &AppState, id: Option<i64>) -> anyhow::Result<()> {
    let Some(ext) = (match id {
        Some(id) => Extension::find(&state.db, id).await?,
        None => None,
    }) else {
        tracing::error!(?id, "extension not found");
        return Ok(());
    };
    let mut conn = state.db.acquire().await?;
    let devices = ext.device_ids(&mut conn).await?;
    let models = ext.model_ids(&mut conn).await?;
    drop(conn);
    if devices.is_empty() {
        for m in models {
            state.jobs.enqueue(kind::EXTENSION_SCREEN, json!([ext.id, m])).await?;
        }
    } else {
        for d in devices {
            state.jobs.enqueue(kind::EXTENSION_SCREEN, json!([ext.id, null, d])).await?;
        }
    }
    Ok(())
}

async fn extension_screen(state: &AppState, ext: Option<i64>, model: Option<i64>, device: Option<i64>) -> anyhow::Result<()> {
    let Some(ext) = ext else {
        tracing::error!("extension_screen without extension id");
        return Ok(());
    };
    match generate::upsert_screen(state, ext, model, device).await {
        Err(e) if e.downcast_ref::<Permanent>().is_some() => {
            tracing::error!("{e}");
            Ok(())
        }
        Ok(()) => crate::render::mashup::rerender_for_extension(state, ext).await,
        other => other,
    }
}

async fn exchange_refresh(state: &AppState, id: Option<i64>) -> anyhow::Result<()> {
    let ex = match id {
        Some(id) => ExtensionExchange::find(&state.db, id).await?,
        None => None,
    };
    match ex {
        Some(ex) => exchange::refresh(state, &ex).await,
        None => {
            tracing::error!(?id, "exchange not found");
            Ok(())
        }
    }
}
