//! Request context for the admin UI: session/flash/CSRF cookie, htmx detection, auth gate, form `Params`,
//! HTML error responses, and the CSRF + `_method` middleware (docs/spec/web.md §1).

use std::{collections::BTreeMap, ops::Deref};

use axum::{
    body::Body,
    extract::{FromRequest, FromRequestParts, Multipart, Request, State},
    http::{HeaderName, HeaderValue, Method, StatusCode, header, request::Parts},
    middleware::Next,
    response::{IntoResponse, Response},
};
use axum_extra::extract::cookie::{Cookie, SameSite, SignedCookieJar};
use bytes::Bytes;
use serde::{Deserialize, Serialize};

use super::{html, layout};
use crate::{auth, models::user::User, state::AppState};

pub const WEB_COOKIE: &str = "terminus.session";
const MAX_BODY: usize = 64 * 1024 * 1024;

#[derive(Serialize, Deserialize, Default, Clone)]
struct WebSession {
    csrf: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    notice: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    alert: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    login_redirect: Option<String>,
}

#[derive(Clone, Default)]
pub struct Flash {
    pub notice: Option<String>,
    pub alert: Option<String>,
}

pub struct Ctx {
    pub state: AppState,
    jar: SignedCookieJar,
    sess: WebSession,
    /// Flash visible to *this* request (what the previous request left behind plus `flash_now`).
    pub flash: Flash,
    pub htmx: bool,
    /// `HX-Source` header (htmx 4), e.g. `input#search`.
    pub hx_source: Option<String>,
    pub path: String,
    pub path_and_query: String,
    pub user: Option<User>,
    headers: Vec<(HeaderName, HeaderValue)>,
    guard: Option<crate::api::guard::Guard>,
    extra_cookies: Vec<Cookie<'static>>,
}

/// Authenticated context (redirects to `/login` otherwise). Derefs to [`Ctx`].
pub struct Web(pub Ctx);
/// Context without the auth gate (login/register pages).
pub struct Open(pub Ctx);

impl Deref for Web {
    type Target = Ctx;
    fn deref(&self) -> &Ctx {
        &self.0
    }
}
impl Deref for Open {
    type Target = Ctx;
    fn deref(&self) -> &Ctx {
        &self.0
    }
}
impl std::ops::DerefMut for Web {
    fn deref_mut(&mut self) -> &mut Ctx {
        &mut self.0
    }
}
impl std::ops::DerefMut for Open {
    fn deref_mut(&mut self) -> &mut Ctx {
        &mut self.0
    }
}

impl Ctx {
    fn build(parts: &Parts, state: &AppState) -> Ctx {
        let jar = SignedCookieJar::from_headers(&parts.headers, state.cookie_key.clone());
        let mut sess: WebSession = jar.get(WEB_COOKIE).and_then(|c| serde_json::from_str(c.value()).ok()).unwrap_or_default();
        if sess.csrf.is_empty() {
            sess.csrf = auth::random_token(24);
        }
        let flash = Flash { notice: sess.notice.take(), alert: sess.alert.take() };
        let hdr = |n: &str| parts.headers.get(n).and_then(|v| v.to_str().ok()).map(str::to_owned);
        Ctx {
            state: state.clone(),
            jar,
            sess,
            flash,
            htmx: hdr("hx-request").as_deref() == Some("true"),
            hx_source: hdr("hx-source"),
            path: parts.uri.path().to_owned(),
            path_and_query: parts.uri.path_and_query().map(|p| p.as_str().to_owned()).unwrap_or_default(),
            user: None,
            headers: vec![],
            guard: parts.extensions.get::<crate::api::guard::Guard>().cloned(),
            extra_cookies: vec![],
        }
    }

    /// Per-login throttle (shared with the JSON API): true when this login is over its limit.
    pub fn login_throttled(&self, login: &str) -> bool {
        self.guard.as_ref().is_some_and(|g| g.login_throttled(login))
    }

    pub fn guard(&self) -> Option<crate::api::guard::Guard> {
        self.guard.clone()
    }

    /// Queue an extra (unsigned) cookie such as `_remember`.
    pub fn add_cookie(&mut self, c: Cookie<'static>) {
        self.extra_cookies.push(c);
    }

    /// Rodauth `remember_login`.
    pub async fn remember_login(&mut self, user_id: i64) -> anyhow::Result<()> {
        let c = auth::remember_login(&self.state, user_id).await?;
        self.add_cookie(c);
        Ok(())
    }

    pub fn csrf(&self) -> &str {
        &self.sess.csrf
    }

    pub fn csrf_field(&self) -> String {
        html::hidden("_csrf_token", &self.sess.csrf)
    }

    /// `_method` + `_csrf_token` hidden inputs for forms that PUT/PATCH/DELETE.
    pub fn form_fields(&self, method: Option<&str>) -> String {
        let m = method.map(|m| html::hidden("_method", m)).unwrap_or_default();
        m + &self.csrf_field()
    }

    pub fn search_source(&self) -> bool {
        self.hx_source.as_deref() == Some("input#search")
    }

    pub fn flash_now_alert(&mut self, msg: impl Into<String>) {
        self.flash.alert = Some(msg.into());
    }

    pub fn flash_now_notice(&mut self, msg: impl Into<String>) {
        self.flash.notice = Some(msg.into());
    }

    pub fn set_notice(&mut self, msg: impl Into<String>) {
        self.sess.notice = Some(msg.into());
    }

    pub fn set_alert(&mut self, msg: impl Into<String>) {
        self.sess.alert = Some(msg.into());
    }

    pub fn header(mut self, name: &'static str, value: &str) -> Self {
        if let Ok(v) = HeaderValue::from_str(value) {
            self.headers.push((HeaderName::from_static(name), v));
        }
        self
    }

    /// `HX-Push-Url` (query string percent-encoded).
    pub fn push_url(self, url: &str) -> Self {
        self.header("hx-push-url", url)
    }

    fn finish(mut self, mut res: Response) -> Response {
        let mut cookie = Cookie::new(WEB_COOKIE, serde_json::to_string(&self.sess).unwrap_or_default());
        cookie.set_http_only(true);
        cookie.set_same_site(SameSite::Lax);
        cookie.set_path("/");
        cookie.set_max_age(time_secs(3600));
        cookie.set_secure(auth::secure_cookies(&self.state.config));
        self.jar = self.jar.add(cookie);
        for (k, v) in self.headers.drain(..) {
            res.headers_mut().insert(k, v);
        }
        let mut res = (self.jar, res).into_response();
        for c in self.extra_cookies.drain(..) {
            if let Ok(v) = HeaderValue::from_str(&c.to_string()) {
                res.headers_mut().append(header::SET_COOKIE, v);
            }
        }
        res
    }

    /// Respond with arbitrary content (cookie bookkeeping only).
    pub fn respond(self, res: impl IntoResponse) -> Response {
        let r = res.into_response();
        self.finish(r)
    }

    /// Full page, or fragment when the request came from htmx (§3.2).
    pub fn page(self, title: &str, body: String) -> Response {
        if self.htmx { self.fragment(title, body) } else { self.full(title, body) }
    }

    /// Always the full layout.
    pub fn full(self, title: &str, body: String) -> Response {
        let page = layout::app(&self, title, &body);
        self.respond(axum::response::Html(page))
    }

    /// Title + body, no layout. A pending flash is injected right inside the `.bit-page` section.
    pub fn fragment(self, title: &str, body: String) -> Response {
        let body = match (layout::flash_html(&self.flash), body.find('>')) {
            (f, Some(i)) if !f.is_empty() && body.starts_with("<section") => format!("{}{f}{}", &body[..=i], &body[i + 1..]),
            _ => body,
        };
        self.respond(axum::response::Html(html::page_title(title) + &body))
    }

    /// Login/register style page (auth layout) with an explicit status.
    pub fn auth_page(self, status: StatusCode, title: &str, body: &str) -> Response {
        let page = layout::auth(&self, title, body);
        self.respond((status, axum::response::Html(page)))
    }

    pub fn redirect(self, to: &str) -> Response {
        let mut res = StatusCode::FOUND.into_response();
        if let Ok(v) = HeaderValue::from_str(to) {
            res.headers_mut().insert(header::LOCATION, v);
        }
        self.respond(res)
    }

    pub fn redirect_notice(mut self, to: &str, msg: impl Into<String>) -> Response {
        self.set_notice(msg);
        self.redirect(to)
    }

    pub fn redirect_alert(mut self, to: &str, msg: impl Into<String>) -> Response {
        self.set_alert(msg);
        self.redirect(to)
    }

    /// 200 with empty body (htmx delete).
    pub fn empty(self) -> Response {
        self.respond(StatusCode::OK)
    }

    /// Pop the post-login redirect target stored by the auth gate.
    pub fn take_login_redirect(&mut self) -> Option<String> {
        self.sess.login_redirect.take()
    }

    pub async fn start_session(&mut self, user_id: i64) -> anyhow::Result<()> {
        self.jar = auth::start_session(&self.state, self.jar.clone(), user_id).await?;
        Ok(())
    }

    /// Session from a valid `_remember` cookie when there is no live session.
    async fn load_remembered(&mut self, parts: &Parts) {
        if let Some(u) = auth::remembered_user(&self.state, &parts.headers).await
            && self.start_session(u.id).await.is_ok()
        {
            self.user = Some(u);
        }
    }

    /// Revoke every other session/remember key/refresh token of `user_id`, then re-remember this browser.
    pub async fn revoke_other_sessions(&mut self, user_id: i64) -> anyhow::Result<()> {
        auth::revoke_other_sessions(&self.state, &self.jar, user_id).await?;
        self.remember_login(user_id).await
    }

    pub async fn end_session(&mut self) -> anyhow::Result<()> {
        self.add_cookie(auth::forget_cookie());
        self.jar = auth::end_session(&self.state, self.jar.clone()).await?;
        Ok(())
    }
}

fn time_secs(s: i64) -> time::Duration {
    time::Duration::seconds(s)
}

impl FromRequestParts<AppState> for Open {
    type Rejection = Response;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Response> {
        let mut ctx = Ctx::build(parts, state);
        if let Ok(auth::WebUser(u)) = auth::WebUser::from_request_parts(parts, state).await {
            ctx.user = Some(u);
        } else {
            ctx.load_remembered(parts).await;
        }
        Ok(Open(ctx))
    }
}

impl FromRequestParts<AppState> for Web {
    type Rejection = Response;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Response> {
        let mut ctx = Ctx::build(parts, state);
        match auth::WebUser::from_request_parts(parts, state).await {
            Ok(auth::WebUser(u)) => {
                ctx.user = Some(u);
                Ok(Web(ctx))
            }
            Err(_) => {
                ctx.load_remembered(parts).await;
                if ctx.user.is_some() {
                    return Ok(Web(ctx));
                }
                if parts.method == Method::GET && !ctx.htmx {
                    ctx.sess.login_redirect = Some(ctx.path_and_query.clone());
                }
                ctx.sess.alert = Some("Please log in to continue.".into());
                Err(ctx.redirect("/login"))
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------
// Errors

pub struct WebErr(pub Response);
pub type R = Result<Response, WebErr>;

impl IntoResponse for WebErr {
    fn into_response(self) -> Response {
        self.0
    }
}

impl WebErr {
    pub fn status(status: StatusCode, body: &'static str) -> Self {
        WebErr((status, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], body).into_response())
    }
    pub fn not_found() -> Self {
        Self::status(StatusCode::NOT_FOUND, include_str!("../../public/404.html"))
    }
    pub fn unprocessable() -> Self {
        WebErr((StatusCode::UNPROCESSABLE_ENTITY, "Unprocessable Content").into_response())
    }
    pub fn forbidden() -> Self {
        WebErr((StatusCode::FORBIDDEN, "Forbidden").into_response())
    }
}

impl From<sqlx::Error> for WebErr {
    fn from(e: sqlx::Error) -> Self {
        match e {
            sqlx::Error::RowNotFound => Self::not_found(),
            e => {
                tracing::error!(error = %e, "web db error");
                Self::status(StatusCode::INTERNAL_SERVER_ERROR, include_str!("../../public/500.html"))
            }
        }
    }
}

impl From<anyhow::Error> for WebErr {
    fn from(e: anyhow::Error) -> Self {
        tracing::error!(error = %e, "web error");
        Self::status(StatusCode::INTERNAL_SERVER_ERROR, include_str!("../../public/500.html"))
    }
}

/// Non-integer path ids => 422 (§1.7).
pub fn id(s: &str) -> Result<i64, WebErr> {
    s.parse().map_err(|_| WebErr::unprocessable())
}

/// DB error => the Ruby flash sentence (§1.7), or `None` when it is not a constraint error.
pub fn db_flash(err: &sqlx::Error, fields: &Params) -> Option<String> {
    let msg = match err {
        sqlx::Error::Database(d) => d.message().to_owned(),
        _ => return None,
    };
    if let Some(rest) = msg.strip_prefix("UNIQUE constraint failed: ") {
        let cols: Vec<&str> = rest.split(',').filter_map(|c| c.trim().rsplit('.').next()).collect();
        let col = cols.iter().find(|c| !c.ends_with("_id")).or(cols.first())?.to_string();
        let val = fields.any_value(&col).unwrap_or_default();
        return Some(format!("{} must be unique. Please use a value other than \"{val}\".", html::capitalize(&col)));
    }
    if msg.starts_with("FOREIGN KEY constraint failed") {
        return Some("Invalid value: does not exist.".into());
    }
    if msg.starts_with("CHECK constraint failed") {
        let col = msg.rsplit(": ").next().unwrap_or("value").to_owned();
        return Some(format!("Invalid value for {col}."));
    }
    None
}

// ---------------------------------------------------------------------------------------------------------
// Params

#[derive(Debug, Clone)]
pub struct Upload {
    pub field: String,
    pub filename: String,
    pub content_type: String,
    pub data: Bytes,
}

/// Merged query-string + urlencoded/multipart body parameters. Names keep their brackets: `device[label]`,
/// `model_ids[]`.
#[derive(Debug, Default, Clone)]
pub struct Params {
    pub pairs: Vec<(String, String)>,
    pub files: Vec<Upload>,
}

impl Params {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.pairs.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    /// Non-blank value.
    pub fn filled(&self, key: &str) -> Option<&str> {
        self.get(key).map(str::trim).filter(|v| !v.is_empty())
    }

    pub fn get_all(&self, key: &str) -> Vec<&str> {
        let k = format!("{key}[]");
        self.pairs.iter().filter(|(n, _)| *n == k || n == key).map(|(_, v)| v.as_str()).collect()
    }

    pub fn ids(&self, key: &str) -> Vec<i64> {
        self.get_all(key).into_iter().filter_map(|v| v.parse().ok()).collect()
    }

    pub fn int(&self, key: &str) -> Option<i64> {
        self.filled(key).and_then(|v| v.parse().ok())
    }

    pub fn file(&self, field: &str) -> Option<&Upload> {
        self.files.iter().find(|f| f.field == field && !f.filename.is_empty() && !f.data.is_empty())
    }

    /// `scope[key]` => value for every key of the scope (arrays `scope[key][]` are joined by `,`? no: use `list`).
    pub fn scope(&self, scope: &str) -> BTreeMap<String, String> {
        let prefix = format!("{scope}[");
        let mut m = BTreeMap::new();
        for (k, v) in &self.pairs {
            if let Some(rest) = k.strip_prefix(&prefix)
                && let Some(key) = rest.strip_suffix(']')
                && !key.ends_with('[')
                && !key.contains('[')
            {
                m.insert(key.to_owned(), v.clone());
            }
        }
        m
    }

    /// `scope[key][]` values.
    pub fn list(&self, scope: &str, key: &str) -> Vec<String> {
        let name = format!("{scope}[{key}][]");
        self.pairs.iter().filter(|(k, _)| *k == name).map(|(_, v)| v.clone()).collect()
    }

    pub fn query(&self) -> &str {
        self.get("query").unwrap_or("")
    }

    /// Value of any `x[col]` / `col` parameter (error messages).
    pub fn any_value(&self, col: &str) -> Option<&str> {
        let suffix = format!("[{col}]");
        self.pairs.iter().find(|(k, _)| k == col || k.ends_with(&suffix)).map(|(_, v)| v.as_str())
    }
}

impl FromRequest<AppState> for Params {
    type Rejection = WebErr;

    async fn from_request(req: Request, state: &AppState) -> Result<Self, WebErr> {
        let mut p = Params::default();
        if let Some(q) = req.uri().query() {
            p.pairs = serde_urlencoded::from_str(q).unwrap_or_default();
        }
        let ctype = req.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
        if ctype.starts_with("multipart/form-data") {
            let mut mp = Multipart::from_request(req, state).await.map_err(|_| WebErr::unprocessable())?;
            while let Some(field) = mp.next_field().await.map_err(|_| WebErr::unprocessable())? {
                let name = field.name().unwrap_or_default().to_owned();
                if name == "_csrf_token" || name == "_method" {
                    continue;
                }
                match field.file_name().map(str::to_owned) {
                    Some(filename) => {
                        let content_type = field.content_type().unwrap_or("application/octet-stream").to_owned();
                        let data = field.bytes().await.map_err(|_| WebErr::unprocessable())?;
                        p.files.push(Upload { field: name, filename, content_type, data });
                    }
                    None => {
                        let v = field.text().await.map_err(|_| WebErr::unprocessable())?;
                        p.pairs.push((name, v));
                    }
                }
            }
        } else {
            let bytes = axum::body::to_bytes(req.into_body(), MAX_BODY).await.map_err(|_| WebErr::unprocessable())?;
            if ctype.starts_with("application/x-www-form-urlencoded") {
                let body: Vec<(String, String)> = serde_urlencoded::from_bytes(&bytes).unwrap_or_default();
                p.pairs.extend(body.into_iter().filter(|(k, _)| k != "_csrf_token" && k != "_method"));
            }
        }
        Ok(p)
    }
}

// ---------------------------------------------------------------------------------------------------------
// CSRF + method override middleware

fn multipart_field(body: &[u8], name: &str) -> Option<String> {
    let marker = format!("name=\"{name}\"");
    let hay = String::from_utf8_lossy(body);
    let i = hay.find(&marker)?;
    let rest = &hay[i + marker.len()..];
    let start = rest.find("\r\n\r\n")? + 4;
    let end = rest[start..].find("\r\n")?;
    Some(rest[start..start + end].to_owned())
}

pub fn is_json(headers: &axum::http::HeaderMap) -> bool {
    headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|c| c.trim_start().to_ascii_lowercase().starts_with("application/json"))
}

/// 403 unless the session's CSRF token is supplied (`_csrf_token` form field, query, or `X-CSRF-Token`);
/// rewrites `POST` + `_method=put|patch|delete`.
pub async fn csrf(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    if matches!(method, Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE) || path.starts_with("/api/") || path == "/api" {
        return next.run(req).await;
    }
    let (mut parts, body) = req.into_parts();
    // JSON login (JWT) is not cookie-authenticated; a cross-site page cannot send JSON without a preflight.
    if path == "/login" && is_json(&parts.headers) {
        return next.run(Request::from_parts(parts, body)).await;
    }
    let jar = SignedCookieJar::from_headers(&parts.headers, state.cookie_key.clone());
    let expected = jar.get(WEB_COOKIE).and_then(|c| serde_json::from_str::<WebSession>(c.value()).ok()).map(|s| s.csrf).unwrap_or_default();
    // No session cookie means no valid token: reject before buffering an unauthenticated body.
    if expected.is_empty() {
        return (StatusCode::FORBIDDEN, "Forbidden").into_response();
    }
    let Ok(bytes) = axum::body::to_bytes(body, MAX_BODY).await else {
        return (StatusCode::PAYLOAD_TOO_LARGE, "Payload Too Large").into_response();
    };
    let ctype = parts.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
    let mut token = parts.headers.get("x-csrf-token").and_then(|v| v.to_str().ok()).map(str::to_owned);
    let mut over: Option<String> = None;
    if ctype.starts_with("application/x-www-form-urlencoded") {
        for (k, v) in serde_urlencoded::from_bytes::<Vec<(String, String)>>(&bytes).unwrap_or_default() {
            match k.as_str() {
                "_csrf_token" => token = token.or(Some(v)),
                "_method" => over = Some(v),
                _ => {}
            }
        }
    } else if ctype.starts_with("multipart/form-data") {
        token = token.or_else(|| multipart_field(&bytes, "_csrf_token"));
        over = multipart_field(&bytes, "_method");
    }
    if let Some(q) = parts.uri.query() {
        for (k, v) in serde_urlencoded::from_str::<Vec<(String, String)>>(q).unwrap_or_default() {
            if k == "_csrf_token" {
                token = token.or(Some(v));
            }
        }
    }
    if !token.as_deref().is_some_and(|t| auth::ct_eq(t, &expected)) {
        return (StatusCode::FORBIDDEN, "Forbidden").into_response();
    }
    if method == Method::POST
        && let Some(m) = over
    {
        match m.to_ascii_lowercase().as_str() {
            "put" => parts.method = Method::PUT,
            "patch" => parts.method = Method::PATCH,
            "delete" => parts.method = Method::DELETE,
            _ => {}
        }
    }
    next.run(Request::from_parts(parts, Body::from(bytes))).await
}
