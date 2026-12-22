//! JSON API under `/api` (docs/spec/api.md). OWNED BY THE API AGENT.
//! Handlers return `AppResult<_>` (see `error`). Management routes take `auth::ApiUser`.
#![allow(clippy::result_large_err)] // AppError is big; boxing it is the foundation owner's call.

use axum::{
    Json, Router,
    body::Bytes,
    http::{HeaderMap, StatusCode, header},
    routing::{get, post},
};
use serde_json::{Value, json};

use crate::{
    error::{AppError, AppResult, Problem},
    state::AppState,
};

mod creator;
mod device;
mod devices;
mod extensions;
mod firmware;
pub mod guard;
mod interrupts;
pub(crate) mod jwt;
mod library;
pub(crate) mod plugins_native;
mod serialize;
mod validate;
pub mod webhooks;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/setup", get(device::setup))
        .route("/api/display", get(device::display))
        .route("/api/log", post(device::log))
        .route("/api/login", post(jwt::login))
        .route("/api/jwt", post(jwt::refresh))
        .route("/api/devices", get(devices::index).post(devices::create))
        .route("/api/devices/{id}", get(devices::show).patch(devices::update).delete(devices::delete))
        .route("/api/models", get(library::models_index).post(library::models_create))
        .route("/api/models/{id}", get(library::models_show).patch(library::models_update).delete(library::models_delete))
        .route("/api/screens", get(library::screens_index).post(library::screens_create))
        .route("/api/screens/{id}", get(library::screens_show).patch(library::screens_update).delete(library::screens_delete))
        .route("/api/playlists", get(library::playlists_index).post(library::playlists_create))
        .route("/api/playlists/{id}", get(library::playlists_show).patch(library::playlists_update).delete(library::playlists_delete))
        .route("/api/firmware", get(firmware::index).post(firmware::create))
        .route("/api/firmware/{id}", get(firmware::show).patch(firmware::update).delete(firmware::delete))
        .route("/api/webhooks/{token}", webhooks::route())
        .route("/api/webhooks/{token}/image", post(plugins_native::upload_image).layer(axum::extract::DefaultBodyLimit::max(webhooks::MAX_PAYLOAD_BYTES * 2)))
        .route("/api/display/{token}/alias", get(plugins_native::alias))
        .route("/api/current_screen", get(plugins_native::current_screen))
        .route("/api/extensions", get(extensions::index).post(extensions::create))
        .route("/api/extensions/{id}", get(extensions::show).patch(extensions::update).delete(extensions::delete))
        .route("/api/extensions/{extension_id}/exchanges", get(extensions::exchanges_index).post(extensions::exchanges_create))
        .route("/api/extensions/{extension_id}/exchanges/{id}", get(extensions::exchanges_show).patch(extensions::exchanges_update).delete(extensions::exchanges_delete))
}

/// `{"data": ...}` success wrapper.
pub(crate) fn data(v: Value) -> Json<Value> {
    Json(json!({ "data": v }))
}

/// Lenient JSON body: anything unparsable is an empty hash (so validation reports it).
pub(crate) fn body_value(b: &Bytes) -> Value {
    serde_json::from_slice(b).unwrap_or(Value::Null)
}

pub(crate) fn problem(status: StatusCode, anchor: &str, detail: &str, instance: &str) -> AppError {
    AppError::new(Problem::new(status).typed(anchor).detail(detail).instance(instance))
}

/// Non-numeric ids are plain 404s.
pub(crate) fn id(raw: &str) -> AppResult<i64> {
    raw.parse().map_err(|_| AppError::not_found())
}

pub(crate) fn upload_path(id: &str) -> String {
    format!("/uploads/{id}")
}

/// `API_URI`, else derived from the request's `Host` header. The header is client-controlled, so it must be a
/// syntactically plain `host[:port]`; when `ALLOWED_URIS` is set it must also name one of them (that URI is used,
/// first one as fallback).
pub(crate) fn base_url(state: &AppState, headers: &HeaderMap) -> String {
    if let Some(u) = &state.config.api_uri {
        return u.trim_end_matches('/').to_owned();
    }
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).filter(|h| !h.is_empty() && h.len() <= 255 && h.bytes().all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b)));
    let allowed = &state.config.allowed_uris;
    if !allowed.is_empty() {
        let authority = |u: &str| u.split_once("://").map_or(u, |(_, r)| r).split('/').next().unwrap_or_default().to_ascii_lowercase();
        let pick = host.and_then(|h| allowed.iter().find(|u| authority(u) == h.to_ascii_lowercase())).unwrap_or(&allowed[0]);
        return pick.trim_end_matches('/').to_owned();
    }
    format!("http://{}", host.unwrap_or("localhost"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn base_url_rejects_untrusted_hosts() {
        let pool = crate::db::memory().await.unwrap();
        let mut config = crate::config::Config::for_test();
        let url = |state: &AppState, host: &str| {
            let mut h = HeaderMap::new();
            h.insert(header::HOST, host.parse().unwrap());
            base_url(state, &h)
        };
        let state = AppState::new(pool.clone(), config.clone());
        assert_eq!(url(&state, "192.168.1.5:2300"), "http://192.168.1.5:2300");
        assert_eq!(url(&state, "evil.com/x?"), "http://localhost");
        assert_eq!(url(&state, "a@evil.com"), "http://localhost");
        config.allowed_uris = vec!["https://byos.example.com/".into(), "http://10.0.0.2:2300".into()];
        let state = AppState::new(pool, config);
        assert_eq!(url(&state, "10.0.0.2:2300"), "http://10.0.0.2:2300");
        assert_eq!(url(&state, "evil.com"), "https://byos.example.com");
    }
}
