//! JSON API under `/api` (docs/spec/api.md). OWNED BY THE API AGENT.
//! Handlers return `AppResult<_>` (see `error`). Management routes take `auth::ApiUser`.
//! Mount your routes here; submodules (`devices.rs`, `display.rs`, ...) are yours to add.

use axum::Router;

use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
}
