use std::{os::unix::fs::PermissionsExt, time::Duration};

use axum::{
    body::Body,
    http::{Request, StatusCode},
    response::IntoResponse,
};
use http_body_util::BodyExt;
use tower::ServiceExt;
use trmnl_byos::{
    config::Config,
    render::{chromium, service},
};

const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

fn fake_chrome(dir: &std::path::Path) -> std::path::PathBuf {
    let p = dir.join("chrome");
    std::fs::write(&p, format!("#!/bin/sh\nfor a in \"$@\"; do case \"$a\" in --screenshot=*) echo {PNG_B64} | base64 -d > \"${{a#--screenshot=}}\";; esac; done\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

fn app(dir: &std::path::Path) -> axum::Router {
    service::router(service::Settings {
        bin: fake_chrome(dir),
        default_timeout: 5,
        concurrency: 2,
        block_private: false,
        queue_timeout: Duration::from_secs(5),
        total_timeout: Duration::from_secs(20),
    })
}

async fn post(app: axum::Router, body: String) -> (StatusCode, Vec<u8>) {
    let res = app.oneshot(Request::post("/screenshot").body(Body::from(body)).unwrap()).await.unwrap();
    (res.status(), res.into_body().collect().await.unwrap().to_bytes().to_vec())
}

#[tokio::test]
async fn rejects_bad_requests() {
    let d = tempfile::tempdir().unwrap();
    let cases = [
        "not json".to_string(),
        r#"{"viewport":{"width":0,"height":10},"html":"x"}"#.into(),
        r#"{"viewport":{"width":10,"height":4097},"html":"x"}"#.into(),
        r#"{"viewport":{"width":10,"height":10},"url":"file:///etc/passwd"}"#.into(),
        r#"{"viewport":{"width":10,"height":10}}"#.into(),
        r#"{"viewport":{"width":10,"height":10},"html":"x","url":"https://a.b"}"#.into(),
    ];
    for c in cases {
        assert_eq!(post(app(d.path()), c.clone()).await.0, StatusCode::BAD_REQUEST, "{c}");
    }
    for u in ["http://169.254.169.254/latest", "http://[fe80::1]/", "http://0.0.0.0/", "http://[::ffff:169.254.169.254]/"] {
        let (st, body) = post(app(d.path()), format!(r#"{{"viewport":{{"width":1,"height":1}},"url":"{u}"}}"#)).await;
        assert_eq!((st, body.as_slice()), (StatusCode::BAD_REQUEST, &b"invalid request"[..]), "{u}");
    }
    let big = format!(r#"{{"viewport":{{"width":1,"height":1}},"html":"{}"}}"#, "a".repeat(service::MAX_BODY));
    assert_eq!(post(app(d.path()), big).await.0, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn happy_path_and_up() {
    let d = tempfile::tempdir().unwrap();
    let (st, png) = post(app(d.path()), r#"{"viewport":{"width":10,"height":10},"html":"<p>x</p>"}"#.into()).await;
    assert_eq!((st, &png[..4]), (StatusCode::OK, &b"\x89PNG"[..]));
    let (st, _) = post(app(d.path()), r#"{"viewport":{"width":10,"height":10},"url":"http://203.0.113.1/"}"#.into()).await;
    assert_eq!(st, StatusCode::OK);
    let res = app(d.path()).oneshot(Request::get("/up").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn app_remote_client_talks_to_renderer() {
    let d = tempfile::tempdir().unwrap();
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let router = app(d.path());
    tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
    let mut cfg = Config::for_test();
    cfg.chrome_url = Some(format!("http://{addr}"));
    let png = chromium::screenshot(&cfg, "<p>hi</p>", 100, 50).await.unwrap();
    assert!(png.starts_with(b"\x89PNG"));
    let png = chromium::screenshot_url(&cfg, "http://203.0.113.1/", 100, 50).await.unwrap();
    assert!(png.starts_with(b"\x89PNG"));
    assert!(chromium::screenshot_url(&cfg, "file:///etc/passwd", 100, 50).await.is_err());
}

fn private_app(dir: &std::path::Path) -> axum::Router {
    service::router(service::Settings { bin: fake_chrome(dir), default_timeout: 5, concurrency: 2, block_private: true, queue_timeout: Duration::from_secs(5), total_timeout: Duration::from_secs(20) })
}

#[tokio::test]
async fn lan_allowed_by_default_blocked_when_private_blocking_on() {
    let d = tempfile::tempdir().unwrap();
    for u in ["http://127.0.0.1:1/", "http://192.168.1.5/", "http://10.0.0.1/", "http://100.64.0.1/", "http://[fd00::1]/", "http://localhost/"] {
        let b = format!(r#"{{"viewport":{{"width":1,"height":1}},"url":"{u}"}}"#);
        assert_eq!(post(app(d.path()), b.clone()).await.0, StatusCode::OK, "default {u}");
        assert_eq!(post(private_app(d.path()), b).await.0, StatusCode::BAD_REQUEST, "blocked {u}");
    }
    let b = r#"{"viewport":{"width":1,"height":1},"url":"http://localhost/"}"#.to_string();
    assert_eq!(post(app(d.path()), b).await.0, StatusCode::OK);
}

#[tokio::test]
async fn errors_are_generic() {
    let d = tempfile::tempdir().unwrap();
    let bin = d.path().join("broken");
    std::fs::write(&bin, "#!/bin/sh\necho secret-path-stderr >&2\n").unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let app = service::router(service::Settings { bin, default_timeout: 5, concurrency: 1, block_private: false, queue_timeout: Duration::from_secs(5), total_timeout: Duration::from_secs(20) });
    let (st, body) = post(app, r#"{"viewport":{"width":1,"height":1},"html":"x"}"#.into()).await;
    assert_eq!((st, body.as_slice()), (StatusCode::INTERNAL_SERVER_ERROR, &b"render failed"[..]));
    let (st, body) = post(app_dir(d.path()), "{".into()).await;
    assert_eq!((st, body.as_slice()), (StatusCode::BAD_REQUEST, &b"invalid request"[..]));
}

fn app_dir(d: &std::path::Path) -> axum::Router {
    app(d)
}

#[tokio::test]
async fn queue_wait_is_bounded() {
    let d = tempfile::tempdir().unwrap();
    let bin = d.path().join("slow");
    std::fs::write(&bin, "#!/bin/sh\nsleep 2\n").unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let app = service::router(service::Settings { bin, default_timeout: 5, concurrency: 1, block_private: false, queue_timeout: Duration::from_millis(200), total_timeout: Duration::from_secs(20) });
    let b = r#"{"viewport":{"width":1,"height":1},"html":"x"}"#.to_string();
    let first = tokio::spawn(post(app.clone(), b.clone()));
    tokio::time::sleep(Duration::from_millis(500)).await;
    let t = std::time::Instant::now();
    let (st, body) = post(app, b).await;
    assert!(t.elapsed() < Duration::from_millis(1500), "queued request hung");
    assert_eq!((st, body.as_slice()), (StatusCode::SERVICE_UNAVAILABLE, &b"busy"[..]));
    first.abort();
}

#[tokio::test]
async fn healthcheck_requires_2xx_and_ignores_redirects() {
    use axum::{Router, response::Redirect, routing::get};
    let r = Router::new().route("/ok", get(|| async { "ok" })).route("/redir", get(|| async { Redirect::temporary("/ok") })).route("/err", get(|| async { StatusCode::INTERNAL_SERVER_ERROR }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, r).await.unwrap() });
    assert!(service::healthcheck(&format!("http://{addr}/ok")).await);
    assert!(!service::healthcheck(&format!("http://{addr}/redir")).await);
    assert!(!service::healthcheck(&format!("http://{addr}/err")).await);
    assert!(!service::healthcheck("http://127.0.0.1:1/up").await);
}

#[test]
fn blocked_ip_classes() {
    let ip = |s: &str| s.parse::<std::net::IpAddr>().unwrap();
    assert!(service::blocked_ip(ip("169.254.169.254"), false) && service::blocked_ip(ip("fe80::1"), false) && service::blocked_ip(ip("::"), false));
    assert!(!service::blocked_ip(ip("10.0.0.1"), false) && !service::blocked_ip(ip("8.8.8.8"), true) && !service::blocked_ip(ip("100.128.0.1"), true));
    assert!(service::blocked_ip(ip("172.16.0.1"), true) && service::blocked_ip(ip("::1"), true) && service::blocked_ip(ip("fc00::1"), true));
}

#[tokio::test]
async fn render_past_deadline_is_504() {
    let d = tempfile::tempdir().unwrap();
    let bin = d.path().join("slow");
    std::fs::write(&bin, "#!/bin/sh\nsleep 5\n").unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let app = service::router(service::Settings { bin, default_timeout: 5, concurrency: 1, block_private: false, queue_timeout: Duration::from_secs(5), total_timeout: Duration::from_millis(300) });
    let t = std::time::Instant::now();
    let (st, body) = post(app, r#"{"viewport":{"width":1,"height":1},"html":"x"}"#.into()).await;
    assert_eq!((st, body.as_slice()), (StatusCode::GATEWAY_TIMEOUT, &b"render timed out"[..]));
    assert!(t.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn with_deadline_maps_expiry_to_504() {
    let at = tokio::time::Instant::now() + Duration::from_millis(100);
    let r = service::with_deadline(at, async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        StatusCode::OK.into_response()
    })
    .await;
    assert_eq!(r.status(), StatusCode::GATEWAY_TIMEOUT);
    let at = tokio::time::Instant::now() + Duration::from_secs(5);
    assert_eq!(service::with_deadline(at, async { StatusCode::OK.into_response() }).await.status(), StatusCode::OK);
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only probes existence of the pid.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Fake chrome that forks a background `sleep` in its process group and publishes the pid atomically (tmp + mv).
fn forky_chrome(d: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let (pidfile, bin) = (d.join("pid"), d.join("forky"));
    let script = format!("#!/bin/sh\nsleep 30 &\necho $! > {pf}.tmp\nmv {pf}.tmp {pf}\nsleep 30\n", pf = pidfile.display());
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    (bin, pidfile)
}

async fn wait_pid(pidfile: &std::path::Path) -> i32 {
    for _ in 0..200 {
        if let Some(pid) = std::fs::read_to_string(pidfile).ok().and_then(|s| s.trim().parse::<i32>().ok()) {
            return pid;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("fake chrome never wrote its pidfile");
}

async fn assert_dies(pid: i32) {
    for _ in 0..100 {
        if !alive(pid) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("grandchild still alive: {pid}");
}

#[tokio::test]
async fn timeout_kills_forked_grandchildren() {
    let d = tempfile::tempdir().unwrap();
    let (bin, pidfile) = forky_chrome(d.path());
    let run = tokio::spawn(async move { chromium::local(&bin, chromium::Target::Html("x"), 1, 1, 5, Duration::from_secs(6)).await });
    let pid = wait_pid(&pidfile).await;
    assert!(alive(pid) && !run.is_finished(), "grandchild must be running before the timeout fires");
    let t = std::time::Instant::now();
    let err = run.await.unwrap().unwrap_err();
    assert!(err.is::<chromium::ChromeTimeout>());
    assert!(t.elapsed() < Duration::from_secs(10), "local() waited for the leader instead of killing the group");
    assert_dies(pid).await;
}

#[tokio::test]
async fn cancelled_render_kills_forked_grandchildren() {
    let d = tempfile::tempdir().unwrap();
    let (bin, pidfile) = forky_chrome(d.path());
    let run = tokio::spawn(async move { chromium::local(&bin, chromium::Target::Html("x"), 1, 1, 5, Duration::from_secs(60)).await });
    let pid = wait_pid(&pidfile).await;
    assert!(alive(pid));
    run.abort();
    assert_dies(pid).await;
}

#[tokio::test]
async fn leader_exit_with_stderr_held_returns_promptly() {
    let d = tempfile::tempdir().unwrap();
    let bin = d.path().join("lingering");
    std::fs::write(&bin, "#!/bin/sh\nsleep 30 &\nexit 1\n").unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let t = std::time::Instant::now();
    let err = chromium::local(&bin, chromium::Target::Html("x"), 1, 1, 5, Duration::from_secs(20)).await.unwrap_err();
    assert!(!err.is::<chromium::ChromeTimeout>());
    assert!(t.elapsed() < Duration::from_secs(5), "local() hung on the stderr pipe");
}

#[test]
fn parse_flag_accepts_config_set_and_rejects_garbage() {
    for v in ["true", "TRUE", "1", "yes", "On", "t", " true "] {
        assert_eq!(service::parse_flag("K", Some(v), false), Ok(true), "{v}");
    }
    for v in ["false", "FALSE", "0", "no", "off", "f"] {
        assert_eq!(service::parse_flag("K", Some(v), true), Ok(false), "{v}");
    }
    assert_eq!(service::parse_flag("K", None, true), Ok(true));
    assert_eq!(service::parse_flag("K", Some(""), false), Ok(false));
    assert_eq!(service::parse_flag("K", Some("maybe"), false), Err("K must be a boolean".into()));
}
