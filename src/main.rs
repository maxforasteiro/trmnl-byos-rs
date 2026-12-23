use anyhow::Result;
use trmnl_byos::{app, config::Config, db, jobs, state::AppState};

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,sqlx=warn".into())).init();

    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        let port = std::env::var("PORT").ok().filter(|p| !p.trim().is_empty()).unwrap_or_else(|| "2300".into());
        std::process::exit(if trmnl_byos::healthcheck(&format!("http://127.0.0.1:{port}/up")).await { 0 } else { 1 });
    }

    let config = Config::from_env()?;
    let pool = db::connect(&config.database_url).await?;
    db::migrate(&pool).await?;
    if config.model_synchronizer {
        db::seed_embedded(&pool).await?;
    }

    if config.seed_example_recipes {
        let n = trmnl_byos::extensions::recipes::seed(&pool).await?.len();
        if n > 0 {
            tracing::info!("seeded {n} built-in recipes");
        }
    }

    if config.vendor_local() {
        let dir = std::env::var("VENDOR_ROOT").map(Into::into).unwrap_or_else(|_| config.public_root.join("vendor"));
        trmnl_byos::render::vendor::enable(dir.clone());
        let fonts = config.fonts_root.clone();
        tokio::spawn(async move {
            if let Err(e) = trmnl_byos::render::vendor::ensure(&dir, &fonts).await {
                tracing::warn!("vendor assets not cached (remote URLs used): {e:#}");
            }
        });
    }

    let bind = config.bind.clone();
    if let [_, cmd, dir] = &std::env::args().collect::<Vec<_>>()[..]
        && cmd == "import"
    {
        let n = trmnl_byos::render::importer::import(&AppState::new(pool, config), std::path::Path::new(dir)).await?;
        println!("imported {n} screens");
        return Ok(());
    }
    if let [_, cmd] = &std::env::args().collect::<Vec<_>>()[..]
        && cmd == "seed-recipes"
    {
        println!("seeded {} built-in recipes", trmnl_byos::extensions::recipes::seed(&pool).await?.len());
        return Ok(());
    }
    let state = AppState::new(pool, config);
    let _workers = jobs::start(state.clone()).await?;

    let listener = tokio::net::TcpListener::bind(&bind).await?;
    tracing::info!("listening on {bind}");
    axum::serve(listener, app(state).into_make_service_with_connect_info::<std::net::SocketAddr>())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
