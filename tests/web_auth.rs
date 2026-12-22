mod web_support;

use axum::http::StatusCode;
use web_support::*;

#[tokio::test]
async fn gate_redirects_to_login_and_returns_after_login() {
    let mut b = Browser::new(true).await;
    b.create_user("admin@example.com", PASSWORD, 2).await;
    let r = b.get("/problem_details?x=1").await;
    assert_eq!(r.status, StatusCode::FOUND);
    assert_eq!(r.location(), "/login");
    let r = b.get("/login").await;
    assert!(r.contains("Please log in to continue."));
    assert!(r.contains(r#"id="login-form""#));
    let r = b.post("/login", &[("login", "ADMIN@example.com"), ("password", PASSWORD)]).await;
    assert_eq!(r.status, StatusCode::FOUND);
    assert_eq!(r.location(), "/problem_details?x=1");
    let r = b.get("/").await;
    assert!(r.contains("Dashboard"));
    assert!(r.contains("You have been logged in."));
    assert!(r.contains(r#"<a href="/devices" class="link">Devices</a>"#));
    // already logged in
    assert_eq!(b.get("/login").await.location(), "/");
}

#[tokio::test]
async fn login_errors() {
    let mut b = Browser::new(false).await;
    b.create_user("a@example.com", PASSWORD, 2).await;
    b.create_user("pending@example.com", PASSWORD, 1).await;
    b.get("/login").await;
    let r = b.post("/login", &[("login", "nobody@example.com"), ("password", "x")]).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert!(r.contains("no matching login") && r.contains("There was an error signing in."));
    let r = b.post("/login", &[("login", "a@example.com"), ("password", "wrong")]).await;
    assert!(r.contains("invalid password"));
    let r = b.post("/login", &[("login", "pending@example.com"), ("password", PASSWORD)]).await;
    assert_eq!(r.location(), "/login");
    assert!(b.get("/login").await.contains("requires verification"));
}

#[tokio::test]
async fn login_is_throttled() {
    let mut b = Browser::new(false).await;
    b.get("/login").await;
    for _ in 0..5 {
        assert_eq!(b.post("/login", &[("login", "throttle@example.com"), ("password", "x")]).await.status, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(b.post("/login", &[("login", "throttle@example.com"), ("password", "x")]).await.status, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn csrf_is_enforced() {
    let mut b = Browser::new(false).await;
    b.get("/login").await;
    let r = b.request("POST", "/login", &[], Some("application/x-www-form-urlencoded".into()), b"login=a&password=b".to_vec()).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = b.request("POST", "/login", &[], Some("application/x-www-form-urlencoded".into()), b"login=a&password=b&_csrf_token=nope".to_vec()).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn register_first_user_is_verified_then_unverified() {
    let mut b = Browser::new(false).await;
    b.get("/register").await;
    let r = b.post("/register", &[("name", "Max"), ("login", "bad"), ("password", "123")]).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(r.contains("invalid login, not a valid email address"));
    assert!(r.contains("minimum 6 characters"));
    assert!(r.contains("invalid setup code"));
    let r = b.post("/register", &[("name", "Max"), ("login", "max@example.com"), ("password", PASSWORD), ("setup_code", "wrong")]).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(r.contains("invalid setup code"));
    let code = b.state.config.setup_code.clone();
    let r = b.post("/register", &[("name", "Max"), ("login", "max@example.com"), ("password", PASSWORD), ("setup_code", &code)]).await;
    assert_eq!(r.location(), "/");
    assert!(b.get("/").await.contains("Your account has been created"));
    let r = b.get("/logout").await;
    assert!(r.contains(r#"value="Logout""#));
    let r = b.post("/logout", &[]).await;
    assert_eq!(r.location(), "/");
    assert_eq!(b.get("/").await.location(), "/login");

    let mut b2 = Browser::new(false).await;
    b2.create_user("first@example.com", PASSWORD, 2).await;
    assert!(!b2.get("/register").await.contains("setup_code"));
    let r = b2.post("/register", &[("name", "Two"), ("login", "two@example.com"), ("password", PASSWORD)]).await;
    assert_eq!(r.location(), "/login");
    let r = b2.post("/register", &[("name", "Two"), ("login", "two@example.com"), ("password", PASSWORD)]).await;
    assert!(r.contains("already an account with this login"));
}

#[tokio::test]
async fn password_change_revokes_other_sessions() {
    let mut b = Browser::logged_in().await;
    let mut other = b.sibling();
    other.login("admin@example.com", PASSWORD).await;
    assert_eq!(other.get("/").await.status, StatusCode::OK);
    let r = b.post("/me/password", &[("password", PASSWORD), ("new-password", "another fine password")]).await;
    assert_eq!(r.location(), "/");
    assert_eq!(b.get("/").await.status, StatusCode::OK);
    assert_eq!(other.get("/").await.location(), "/login");
}

#[tokio::test]
async fn dashboard_assets_and_headers() {
    let mut b = Browser::logged_in().await;
    let r = b.get("/").await;
    assert!(r.contains("IP Addresses") && r.contains("popover-ip_addresses"));
    assert!(r.headers.get("content-security-policy").unwrap().to_str().unwrap().contains("https://trmnl.com"));
    assert_eq!(r.headers.get("x-frame-options").unwrap(), "DENY");
    let r = b.htmx_get("/").await;
    assert!(r.body.starts_with("<title>Dashboard | Terminus</title>"));
    assert!(!r.contains("<html"));
    let css = b.get("/assets/app.css").await;
    assert_eq!(css.status, StatusCode::OK);
    assert!(b.get("/assets/icons/eye.svg").await.status.is_success());
    assert_eq!(b.get("/nope").await.status, StatusCode::NOT_FOUND);
    assert!(b.get("/problem_details").await.contains("duplicate_value"));
    assert!(b.get("/robots.txt").await.contains("User-Agent"));
}

#[tokio::test]
async fn remember_me_cookie_restores_session() {
    let mut b = Browser::logged_in().await;
    assert!(b.has_cookie("_remember"));
    assert!(b.get("/devices").await.status == StatusCode::OK);
    b.drop_cookie("terminus_session");
    assert_eq!(b.get("/devices").await.status, StatusCode::OK, "remember cookie re-logs in");
    // a tampered cookie does not
    b.drop_cookie("terminus_session");
    b.cookies_set("_remember", "1_deadbeef");
    assert_eq!(b.get("/devices").await.location(), "/login");
}

#[tokio::test]
async fn remember_settings_forget_and_disable() {
    let mut b = Browser::logged_in().await;
    let saved = b.post("/me/remember", &[("remember", "forget")]).await;
    assert_eq!(saved.status, StatusCode::FOUND);
    assert!(!b.has_cookie("_remember"));
    b.post("/me/remember", &[("remember", "remember")]).await;
    assert!(b.has_cookie("_remember"));
    let cookie = b.cookie("_remember");
    b.post("/me/remember", &[("remember", "disable")]).await;
    assert!(!b.has_cookie("_remember"));
    b.drop_cookie("terminus_session");
    b.cookies_set("_remember", &cookie);
    assert_eq!(b.get("/devices").await.location(), "/login", "disabled key no longer valid");
}

#[tokio::test]
async fn logout_forgets_remember_cookie() {
    let mut b = Browser::logged_in().await;
    b.post("/logout", &[]).await;
    assert!(!b.has_cookie("_remember"));
}

#[tokio::test]
async fn common_passwords_are_rejected_like_rodauth() {
    let mut b = Browser::new(false).await;
    b.get("/register").await;
    let r = b.post("/register", &[("name", "N"), ("login", "n@example.com"), ("password", "football")]).await;
    assert!(r.contains("is one of the most common passwords"));
    // exact, case-sensitive match only
    let r = b.post("/register", &[("name", "N"), ("login", "n@example.com"), ("password", "FootBall-xyz-1")]).await;
    assert!(!r.contains("most common"));
}

#[tokio::test]
async fn json_login_on_web_route_skips_csrf() {
    let mut b = Browser::new(false).await;
    b.create_user("j@example.com", PASSWORD, 2).await;
    let body = serde_json::json!({ "login": "j@example.com", "password": PASSWORD }).to_string().into_bytes();
    let r = b.request("POST", "/login", &[], Some("application/json".into()), body).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.contains("access_token") && r.contains("refresh_token"));
    let bad = serde_json::json!({ "login": "j@example.com", "password": "nope" }).to_string().into_bytes();
    let r = b.request("POST", "/login", &[], Some("application/json".into()), bad).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn login_throttle_is_shared_by_web_and_api() {
    let mut b = Browser::new(false).await;
    let json = |l: &str| serde_json::json!({ "login": l, "password": "x" }).to_string().into_bytes();
    for _ in 0..3 {
        b.request("POST", "/api/login", &[], Some("application/json".into()), json("Shared@example.com")).await;
    }
    for _ in 0..2 {
        b.request("POST", "/login", &[], Some("application/json".into()), json("shared@example.com")).await;
    }
    let r = b.request("POST", "/api/login", &[], Some("application/json".into()), json("shared@example.com")).await;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
}
