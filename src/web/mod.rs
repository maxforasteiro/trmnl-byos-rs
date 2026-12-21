//! Server-rendered HTML admin UI (docs/spec/web.md). HTML is built in Rust (`html.rs` helpers mirror the Ruby
//! shared partials); popover copy lives in `templates/popovers/**` (generated from the Ruby ERB by
//! `tools/gen_popovers.py`); assets in `static/` (built from `assets/` with `assets/build.sh`).

use std::path::PathBuf;

use axum::{
    Router,
    extract::DefaultBodyLimit,
    http::{HeaderName, HeaderValue, StatusCode, header},
    middleware,
    response::IntoResponse,
    routing::get,
};
use tower::Layer;
use tower_http::{services::ServeDir, set_header::SetResponseHeaderLayer};

use crate::state::AppState;

pub mod archive;
pub mod auth_pages;
pub mod ctx;
pub mod dashboard;
pub mod designs;
pub mod devices;
pub mod extensions;
pub mod firmware;
pub mod firmware_catalogue;
pub mod html;
pub mod layout;
pub mod models;
pub mod page;
pub mod playlists;
pub mod playlists_mashup;
mod popovers_data;
pub mod screens;
pub mod users;

fn static_root() -> PathBuf {
    std::env::var("ASSETS_ROOT").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/static")))
}

/// Hanami's default CSP with the Terminus additions (§1.6).
pub fn csp(allowed_uris: &[String]) -> String {
    let extra: String = std::iter::once("https://trmnl.com".to_owned()).chain(allowed_uris.iter().cloned()).collect::<Vec<_>>().join(" ");
    format!(
        "base-uri 'self'; child-src 'self' {extra}; connect-src 'self' {extra}; default-src 'none'; font-src 'self' {extra}; \
         form-action 'self'; frame-ancestors 'self'; frame-src 'self' {extra}; img-src 'self' https: data: {extra}; \
         manifest-src 'self'; media-src 'self' {extra}; object-src 'none'; script-src 'self' 'unsafe-eval' 'unsafe-inline' {extra}; \
         style-src 'self' 'unsafe-inline' https: {extra}"
    )
}

async fn not_found() -> impl IntoResponse {
    (StatusCode::NOT_FOUND, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], include_str!("../../public/404.html"))
}

async fn robots() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/plain")], include_str!("../../public/robots.txt"))
}

pub fn router(state: AppState) -> Router<AppState> {
    let cfg = state.config.clone();
    let hdr = |name: &'static str, v: String| SetResponseHeaderLayer::if_not_present(HeaderName::from_static(name), HeaderValue::from_str(&v).expect("header"));
    let inner: Router = Router::new()
        .merge(dashboard::router())
        .merge(auth_pages::router())
        .merge(devices::router())
        .merge(models::router())
        .merge(firmware::router())
        .merge(firmware_catalogue::router())
        .merge(users::router())
        .merge(designs::router())
        .merge(screens::router())
        .merge(playlists::router())
        .merge(extensions::router())
        .route("/robots.txt", get(robots))
        .nest_service("/assets", ServeDir::new(static_root()))
        .nest_service("/uploads", ServeDir::new(cfg.public_root.join("uploads")))
        .nest_service("/fonts", ServeDir::new(cfg.fonts_root.clone()))
        .fallback(not_found)
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
        .layer(hdr("content-security-policy", csp(&cfg.allowed_uris)))
        .layer(hdr("x-frame-options", "DENY".into()))
        .layer(hdr("x-content-type-options", "nosniff".into()))
        .layer(hdr("x-xss-protection", "1; mode=block".into()))
        .with_state(state.clone());
    // The CSRF/`_method` middleware must run before routing so the overridden method picks the handler.
    let guarded = middleware::from_fn_with_state(state, ctx::csrf).layer(inner);
    Router::new().fallback_service(guarded)
}
