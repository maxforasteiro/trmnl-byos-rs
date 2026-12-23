//! `renderer` (serve) / `renderer healthcheck`. Env: CHROME_BIN (required unless probed), RENDERER_PORT (3000),
//! FERRUM_DEFAULT_TIMEOUT (60), RENDERER_CONCURRENCY (3),
//! RENDERER_BLOCK_PRIVATE_HOSTS (false).
use std::process::ExitCode;

use trmnl_byos::render::{chromium::find_binary, service};

/// Unset/empty gives `default`; an unparseable value is an error rather than a silent fallback.
fn env_num<T: std::str::FromStr>(k: &str, default: T) -> Result<T, String> {
    match std::env::var(k) {
        Ok(v) if !v.trim().is_empty() => v.trim().parse().map_err(|_| format!("{k} is invalid: {v:?}")),
        _ => Ok(default),
    }
}

fn settings(bin: std::path::PathBuf) -> Result<service::Settings, String> {
    Ok(service::Settings {
        bin,
        default_timeout: env_num("FERRUM_DEFAULT_TIMEOUT", 60)?,
        concurrency: env_num("RENDERER_CONCURRENCY", 3)?,
        block_private: service::parse_flag("RENDERER_BLOCK_PRIVATE_HOSTS", std::env::var("RENDERER_BLOCK_PRIVATE_HOSTS").ok().as_deref(), false)?,
        queue_timeout: service::QUEUE_TIMEOUT,
        total_timeout: service::TOTAL_TIMEOUT,
    })
}

#[tokio::main]
async fn main() -> ExitCode {
    let port: u16 = match env_num("RENDERER_PORT", 3000) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        let ok = service::healthcheck(&format!("http://127.0.0.1:{port}/up")).await;
        return if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let Some(bin) = find_binary() else {
        eprintln!("Chrome/Chromium not found (set CHROME_BIN)");
        return ExitCode::FAILURE;
    };
    let settings = match settings(bin) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let listener = match tokio::net::TcpListener::bind(("0.0.0.0", port)).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("bind 0.0.0.0:{port}: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!("renderer listening on 0.0.0.0:{port}");
    if let Err(e) = axum::serve(listener, service::router(settings)).await {
        eprintln!("{e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
