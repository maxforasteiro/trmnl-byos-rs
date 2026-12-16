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
use tower_http::trace::TraceLayer;

/// The full application: `/up` + api router + web router. `api::router()` mounts its routes under `/api` itself.
pub fn app(state: AppState) -> Router {
    Router::new()
        .route("/up", get(up))
        .merge(api::router())
        .merge(web::router(state.clone()))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn up() -> &'static str {
    "OK"
}
