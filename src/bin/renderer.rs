//! `renderer` (serve) / `renderer healthcheck`. Env: CHROME_BIN (required unless probed), RENDERER_PORT (3000),
//! FERRUM_DEFAULT_TIMEOUT (60), RENDERER_CONCURRENCY (3),
//! RENDERER_BLOCK_PRIVATE_HOSTS (false).
use std::process::ExitCode;

use trmnl_byos::render::{chromium::find_binary, service};

fn env_num<T: std::str::FromStr>(k: &str, default: T) -> T {
    std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

#[tokio::main]
async fn main() -> ExitCode {
    let port: u16 = env_num("RENDERER_PORT", 3000);
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        let ok = service::healthcheck(&format!("http://127.0.0.1:{port}/up")).await;
        return if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let Some(bin) = find_binary() else {
        eprintln!("Chrome/Chromium not found (set CHROME_BIN)");
        return ExitCode::FAILURE;
    };
    let settings = service::Settings {
        bin,
        default_timeout: env_num("FERRUM_DEFAULT_TIMEOUT", 60),
        concurrency: env_num("RENDERER_CONCURRENCY", 3),
        block_private: env_num("RENDERER_BLOCK_PRIVATE_HOSTS", false),
        queue_timeout: service::QUEUE_TIMEOUT,
        total_timeout: service::TOTAL_TIMEOUT,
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
