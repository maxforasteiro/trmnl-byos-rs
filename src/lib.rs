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

/// Probe URL for the local server, mirroring `Config`: `BIND` wins over `PORT` (default 2300); wildcard hosts map to loopback.
pub fn healthcheck_url(bind: Option<&str>, port: Option<&str>) -> String {
    fn set(v: Option<&str>) -> Option<&str> {
        v.map(str::trim).filter(|v| !v.is_empty())
    }
    let (host, port) = match set(bind).and_then(|b| b.rsplit_once(':')) {
        Some((h, p)) => (h.trim_start_matches('[').trim_end_matches(']'), p),
        None => ("0.0.0.0", set(port).unwrap_or("2300")),
    };
    let host = match host {
        "" | "0.0.0.0" => "127.0.0.1",
        "::" => "::1",
        h => h,
    };
    if host.contains(':') { format!("http://[{host}]:{port}/up") } else { format!("http://{host}:{port}/up") }
}

/// Container healthcheck: true if `GET url` answers 2xx within 3s.
pub async fn healthcheck(url: &str) -> bool {
    let Ok(client) = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).user_agent("trmnl-byos-healthcheck").timeout(std::time::Duration::from_secs(3)).build() else {
        return false;
    };
    client.get(url).send().await.is_ok_and(|r| r.status().is_success())
}

#[cfg(test)]
mod healthcheck_tests {
    use super::healthcheck;

    async fn serve(status: u16) -> String {
        serve_raw(format!("HTTP/1.1 {status} X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")).await
    }

    async fn serve_raw(resp: String) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            loop {
                let (mut s, _) = l.accept().await.unwrap();
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf).await;
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });
        format!("http://{addr}/up")
    }

    #[test]
    fn url_from_bind_and_port() {
        use super::healthcheck_url as u;
        assert_eq!(u(None, None), "http://127.0.0.1:2300/up");
        assert_eq!(u(None, Some("8080")), "http://127.0.0.1:8080/up");
        assert_eq!(u(Some("10.0.0.5:3000"), Some("8080")), "http://10.0.0.5:3000/up");
        assert_eq!(u(Some("[::]:3000"), None), "http://[::1]:3000/up");
        assert_eq!(u(Some("[::1]:3000"), None), "http://[::1]:3000/up");
        assert_eq!(u(Some("0.0.0.0:4000"), Some("8080")), "http://127.0.0.1:4000/up");
        assert_eq!(u(Some("  "), None), "http://127.0.0.1:2300/up");
    }

    #[tokio::test]
    async fn ok_on_2xx_only() {
        assert!(healthcheck(&serve(200).await).await);
        assert!(!healthcheck(&serve(500).await).await);
        assert!(!healthcheck("http://127.0.0.1:1/up").await);
    }

    #[tokio::test]
    async fn sends_user_agent() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/up", l.local_addr().unwrap());
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            loop {
                let (mut s, _) = l.accept().await.unwrap();
                let mut buf = [0u8; 2048];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_lowercase();
                let status = if req.lines().any(|l| l.strip_prefix("user-agent:").is_some_and(|v| !v.trim().is_empty())) { 200 } else { 403 };
                let _ = s.write_all(format!("HTTP/1.1 {status} X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").as_bytes()).await;
            }
        });
        assert!(healthcheck(&url).await);
    }

    #[tokio::test]
    async fn redirect_is_failure() {
        let ok = serve(200).await;
        let redir = serve_raw(format!("HTTP/1.1 302 Found\r\nlocation: {ok}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")).await;
        assert!(!healthcheck(&redir).await);
    }
}
