//! Cookie-aware browser for web UI tests. Usage:
//! ```ignore
//! mod web_support; use web_support::*;
//! let mut b = Browser::logged_in().await;       // seeded app, verified user "admin@example.com", logged in
//! let r = b.get("/devices").await;               // Resp { status, headers, body }
//! let r = b.post("/devices", &[("device[label]", "x")]).await;   // adds _csrf_token automatically
//! let r = b.put(..) / b.delete(..) / b.htmx_get(..) / b.post_multipart(..)
//! ```

#![allow(dead_code)]

use std::collections::HashMap;

use axum::{
    body::Body,
    http::{HeaderMap, Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::json;
use tower::ServiceExt;
use trmnl_byos::{
    auth,
    config::Config,
    db,
    models::{attrs, user::User},
    state::AppState,
};

pub struct Resp {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: String,
}

impl Resp {
    pub fn location(&self) -> &str {
        self.headers.get("location").and_then(|v| v.to_str().ok()).unwrap_or("")
    }
    pub fn contains(&self, s: &str) -> bool {
        self.body.contains(s)
    }
}

pub struct Browser {
    pub state: AppState,
    pub router: axum::Router,
    cookies: HashMap<String, String>,
    pub csrf: String,
}

pub const PASSWORD: &str = "correct horse battery";

pub async fn app_state(seeded: bool) -> AppState {
    app_state_with(seeded, |_| {}).await
}

pub async fn app_state_with(seeded: bool, tweak: impl FnOnce(&mut Config)) -> AppState {
    let pool = db::memory().await.expect("memory db");
    if seeded {
        db::seed_embedded(&pool).await.expect("seed");
    }
    let mut config = Config::for_test();
    // Renders fail fast (nothing listens here) instead of launching a local Chrome.
    config.chrome_url = Some("http://127.0.0.1:1".into());
    let root = tempfile::tempdir().expect("tmp").keep();
    config.fonts_root = root.join("fonts");
    config.public_root = root;
    tweak(&mut config);
    AppState::new(pool, config)
}

impl Browser {
    pub async fn new(seeded: bool) -> Self {
        Self::with_config(seeded, |_| {}).await
    }

    pub async fn with_config(seeded: bool, tweak: impl FnOnce(&mut Config)) -> Self {
        let state = app_state_with(seeded, tweak).await;
        Self { router: trmnl_byos::app(state.clone()), state, cookies: HashMap::new(), csrf: String::new() }
    }

    /// Seeded app, a verified user and an authenticated session.
    pub async fn logged_in() -> Self {
        Self::logged_in_with(|_| {}).await
    }

    pub async fn logged_in_with(tweak: impl FnOnce(&mut Config)) -> Self {
        let mut b = Self::with_config(true, tweak).await;
        b.create_user("admin@example.com", PASSWORD, 2).await;
        b.login("admin@example.com", PASSWORD).await;
        b
    }

    /// A second, cookie-less browser on the same app (e.g. another device of the same user).
    pub fn sibling(&self) -> Self {
        Self { router: self.router.clone(), state: self.state.clone(), cookies: HashMap::new(), csrf: String::new() }
    }

    pub fn drop_cookie(&mut self, name: &str) {
        self.cookies.remove(name);
    }

    pub fn cookie(&self, name: &str) -> String {
        self.cookies.get(name).cloned().unwrap_or_default()
    }

    pub fn cookies_set(&mut self, name: &str, value: &str) {
        self.cookies.insert(name.into(), value.into());
    }

    pub fn cookie_header(&self) -> String {
        self.cookies.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ")
    }

    pub fn has_cookie(&self, name: &str) -> bool {
        self.cookies.contains_key(name)
    }

    pub async fn create_user(&self, email: &str, password: &str, status_id: i64) -> User {
        let hash = auth::hash_password_with_cost(password, 4).unwrap();
        let u = User::register(&self.state.db, &attrs(json!({ "email": email, "name": "Test" })), &hash).await.unwrap();
        sqlx::query("UPDATE \"user\" SET status_id = ? WHERE id = ?").bind(status_id).bind(u.id).execute(&self.state.db).await.unwrap();
        u
    }

    pub async fn login(&mut self, email: &str, password: &str) -> Resp {
        self.get("/login").await;
        self.post("/login", &[("login", email), ("password", password)]).await
    }

    pub async fn request(&mut self, method: &str, uri: &str, headers: &[(&str, &str)], ctype: Option<String>, body: Vec<u8>) -> Resp {
        let mut b = Request::builder().method(method).uri(uri);
        if !self.cookies.is_empty() {
            let c = self.cookies.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
            b = b.header("cookie", c);
        }
        if let Some(c) = ctype {
            b = b.header("content-type", c);
        }
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        let res = self.router.clone().oneshot(b.body(Body::from(body)).unwrap()).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        for v in headers.get_all("set-cookie") {
            let v = v.to_str().unwrap();
            let (pair, rest) = v.split_once(';').unwrap_or((v, ""));
            let (k, val) = pair.split_once('=').unwrap();
            if val.is_empty() || rest.to_lowercase().contains("max-age=0") {
                self.cookies.remove(k);
            } else {
                self.cookies.insert(k.to_owned(), val.to_owned());
            }
        }
        let body = String::from_utf8_lossy(&res.into_body().collect().await.unwrap().to_bytes()).into_owned();
        if let Some(i) = body.find("name=\"_csrf_token\" value=\"") {
            let rest = &body[i + 26..];
            self.csrf = rest[..rest.find('"').unwrap()].to_owned();
        }
        Resp { status, headers, body }
    }

    pub async fn get(&mut self, uri: &str) -> Resp {
        self.request("GET", uri, &[], None, vec![]).await
    }

    pub async fn htmx_get(&mut self, uri: &str) -> Resp {
        self.request("GET", uri, &[("hx-request", "true")], None, vec![]).await
    }

    /// Urlencoded form POST with the current CSRF token appended (fetches `/login` first when none is known).
    pub async fn form(&mut self, method: &str, uri: &str, fields: &[(&str, &str)], headers: &[(&str, &str)]) -> Resp {
        if self.csrf.is_empty() {
            self.get("/login").await;
        }
        let mut pairs: Vec<(String, String)> = fields.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let (m, over) = match method {
            "PUT" | "PATCH" | "DELETE" => ("POST", Some(method.to_lowercase())),
            m => (m, None),
        };
        if let Some(o) = over {
            pairs.push(("_method".into(), o));
        }
        pairs.push(("_csrf_token".into(), self.csrf.clone()));
        let body = serde_urlencoded::to_string(&pairs).unwrap();
        self.request(m, uri, headers, Some("application/x-www-form-urlencoded".into()), body.into_bytes()).await
    }

    pub async fn post(&mut self, uri: &str, fields: &[(&str, &str)]) -> Resp {
        self.form("POST", uri, fields, &[]).await
    }

    pub async fn put(&mut self, uri: &str, fields: &[(&str, &str)]) -> Resp {
        self.form("PUT", uri, fields, &[]).await
    }

    pub async fn htmx_put(&mut self, uri: &str, fields: &[(&str, &str)]) -> Resp {
        self.form("PUT", uri, fields, &[("hx-request", "true")]).await
    }

    pub async fn htmx_post(&mut self, uri: &str, fields: &[(&str, &str)]) -> Resp {
        self.form("POST", uri, fields, &[("hx-request", "true")]).await
    }

    pub async fn delete(&mut self, uri: &str) -> Resp {
        self.form("DELETE", uri, &[], &[("hx-request", "true")]).await
    }

    /// Multipart POST/PUT: `files` are `(field, filename, content_type, bytes)`.
    pub async fn multipart(&mut self, method: &str, uri: &str, fields: &[(&str, &str)], files: &[(&str, &str, &str, &[u8])]) -> Resp {
        if self.csrf.is_empty() {
            self.get("/login").await;
        }
        let boundary = "----testboundary";
        let mut body: Vec<u8> = vec![];
        let text = |k: &str, v: &str, body: &mut Vec<u8>| {
            body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").into_bytes());
        };
        let (m, over) = match method {
            "PUT" | "PATCH" | "DELETE" => ("POST", Some(method.to_lowercase())),
            m => (m, None),
        };
        text("_csrf_token", &self.csrf.clone(), &mut body);
        if let Some(o) = over {
            text("_method", &o, &mut body);
        }
        for (k, v) in fields {
            text(k, v, &mut body);
        }
        for (field, filename, ctype, data) in files {
            body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{filename}\"\r\nContent-Type: {ctype}\r\n\r\n").into_bytes());
            body.extend_from_slice(data);
            body.extend(b"\r\n");
        }
        body.extend(format!("--{boundary}--\r\n").into_bytes());
        self.request(m, uri, &[], Some(format!("multipart/form-data; boundary={boundary}")), body).await
    }
}

/// Error/alert snippets of a page, for assertion messages.
pub fn msgs(body: &str) -> String {
    body.match_indices("class=\"message\"").chain(body.match_indices("site-alert")).map(|(i, _)| body[i..(i + 200).min(body.len())].to_owned()).collect::<Vec<_>>().join(" | ")
}
