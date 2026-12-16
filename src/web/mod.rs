//! Server-rendered HTML UI (docs/spec/web.md). OWNED BY THE WEB AGENT.
//! Templates (askama) live in `templates/`; static assets in `public/`. Routes take `auth::WebUser`.

use axum::Router;

use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
}
