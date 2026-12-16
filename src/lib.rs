pub mod api;
pub mod auth;
pub mod config;
pub mod db;
pub mod error;
pub mod extensions;
pub mod jobs;
pub mod models;
pub mod render;
pub mod state;
pub mod web;

use axum::{Router, routing::get};
use state::AppState;
use tower_http::{compression::CompressionLayer, trace::TraceLayer};

/// The full application: `/up` + api router + web router. `api::router()` mounts its routes under `/api` itself.
pub fn app(state: AppState) -> Router {
    Router::new()
        .route("/up", get(up))
        .merge(api::router())
        .merge(web::router(state.clone()))
        .layer(CompressionLayer::new().gzip(true))
        .layer(axum::middleware::from_fn_with_state(api::guard::Guard::new(&state.config), api::guard::middleware))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Ruby's health slice: green page, or red with 503 when the database is unreachable.
async fn up(axum::extract::State(state): axum::extract::State<AppState>) -> (axum::http::StatusCode, axum::response::Html<String>) {
    let (status, color) = match sqlx::query("SELECT 1").execute(&state.db).await {
        Ok(_) => (axum::http::StatusCode::OK, "green"),
        Err(_) => (axum::http::StatusCode::SERVICE_UNAVAILABLE, "red"),
    };
    let page = format!(
        r#"<!DOCTYPE html>

<html lang="en">
  <head>
    <meta name="viewport" content="width=device-width,initial-scale=1,shrink-to-fit=no">

    <title>Health | Terminus</title>

    <meta charset="utf-8">
    <meta name="description" content="A Hanamismith skeleton application.">
    <meta name="author" content="Hanamismith">
    <meta name="mobile-web-app-capable" content="yes">
    <meta name="apple-mobile-web-app-status-bar-style" content="black">

    <link title="Terminus: Favicon" rel="icon" href="https://trmnl.com/favicon.ico" sizes="32x32">
    <link title="Terminus: Apple Icon" rel="apple-touch-icon" href="https://trmnl.com/images/brand/icon--brand.png" type="image/png">
  </head>

  <body>
    <main style="background-color: {color}; height: 100vh;">
</main>
  </body>
</html>
"#
    );
    (status, axum::response::Html(page))
}
