//! Authentication primitives. OWNED BY THE AUTH/WEB agent from here on; the signatures below are the contract
//! other modules rely on:
//!
//! - `hash_password` / `verify_password`: bcrypt (`$2a$`/`$2b$`, compatible with Rodauth hashes).
//! - `WebUser`: axum extractor for HTML routes. Signed cookie `terminus_session` = `<user_id>:<session_id>`,
//!   validated against `user_active_session_key`; rejects with a 303 redirect to `/login`.
//! - `ApiUser`: axum extractor for `/api` management routes. `Authorization: <jwt>` (or `Bearer <jwt>`),
//!   HS256 signed with `APP_SECRET`; rejects with 401 `{"error":"Please login to continue"}`.
//! - `issue_access_token` / `decode_access_token`: JWT helpers (lifetime = `API_ACCESS_TOKEN_PERIOD`).
//! - `start_session` / `end_session`: web session cookie helpers.

use anyhow::Result;
use axum::{
    Json,
    extract::FromRequestParts,
    http::{StatusCode, header, request::Parts},
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::cookie::{Cookie, SameSite, SignedCookieJar};
use chrono::{NaiveDateTime, Utc};
use jsonwebtoken::{DecodingKey, EncodingKey, Header, Validation};
use rand::RngCore;
use serde::{Deserialize, Serialize};

use crate::{
    config::Config,
    models::{
        now,
        user::User,
        user_auth::{ActiveSessionKey, RememberKey},
    },
    state::AppState,
};

pub const SESSION_COOKIE: &str = "terminus_session";
pub const REMEMBER_COOKIE: &str = "_remember";
pub const REMEMBER_DAYS: i64 = 14;

/// Cookies get `Secure` when the public URL is https (or `SECURE_COOKIES=true`).
pub fn secure_cookies(config: &Config) -> bool {
    config.secure_cookies.unwrap_or_else(|| config.api_uri.as_deref().is_some_and(|u| u.starts_with("https://")))
}

/// Cookie value for a stored remember key: `<user_id>_<sha256(app_secret:key)>` (the raw key never leaves the DB).
fn remember_value(config: &Config, user_id: i64, key: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{user_id}_{}", hex::encode(Sha256::digest(format!("{}:{key}", config.app_secret))))
}

/// Rodauth `remember_login`: reuse the user's live key or mint one (14 days); returns the `_remember` cookie.
pub async fn remember_login(state: &AppState, user_id: i64) -> Result<Cookie<'static>> {
    let existing = RememberKey::find(&state.db, user_id).await?.filter(|k| k.deadline > now());
    let key = match existing {
        Some(k) => k,
        None => RememberKey::set(&state.db, user_id, &random_token(32), now() + chrono::Duration::days(REMEMBER_DAYS)).await?,
    };
    let mut c = Cookie::new(REMEMBER_COOKIE, remember_value(&state.config, user_id, &key.key));
    c.set_http_only(true);
    c.set_same_site(SameSite::Lax);
    c.set_path("/");
    c.set_secure(secure_cookies(&state.config));
    c.set_max_age(time::Duration::days(REMEMBER_DAYS));
    Ok(c)
}

/// Expired `_remember` cookie (Rodauth `forget_login`).
pub fn forget_cookie() -> Cookie<'static> {
    let mut c = Cookie::new(REMEMBER_COOKIE, "");
    c.set_path("/");
    c.set_max_age(time::Duration::ZERO);
    c
}

/// User behind a valid `_remember` cookie (verified account, unexpired key, constant-time match).
pub async fn remembered_user(state: &AppState, headers: &axum::http::HeaderMap) -> Option<User> {
    let jar = axum_extra::extract::CookieJar::from_headers(headers);
    let value = jar.get(REMEMBER_COOKIE)?.value().to_owned();
    let (uid, _) = value.split_once('_')?;
    let uid: i64 = uid.parse().ok()?;
    let row = RememberKey::find(&state.db, uid).await.ok()??;
    if row.deadline <= now() || !ct_eq(&value, &remember_value(&state.config, uid, &row.key)) {
        return None;
    }
    User::find(&state.db, uid).await.ok()?.filter(User::verified)
}

pub fn hash_password(password: &str) -> Result<String> {
    Ok(bcrypt::hash(password, bcrypt::DEFAULT_COST)?)
}

/// Cheap hash for tests.
pub fn hash_password_with_cost(password: &str, cost: u32) -> Result<String> {
    Ok(bcrypt::hash(password, cost)?)
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    bcrypt::verify(password, hash).unwrap_or(false)
}

/// Constant-time string equality.
pub fn ct_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// Length-dependent but content-independent comparison for secrets (setup code).
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn random_token(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut b);
    hex::encode(b)
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Claims {
    /// User id.
    pub sub: i64,
    pub iat: i64,
    pub exp: i64,
}

pub fn issue_access_token(config: &Config, user_id: i64) -> Result<String> {
    let now = Utc::now().timestamp();
    let claims = Claims { sub: user_id, iat: now, exp: now + config.api_access_token_period };
    Ok(jsonwebtoken::encode(&Header::default(), &claims, &EncodingKey::from_secret(config.app_secret.as_bytes()))?)
}

pub fn decode_access_token(config: &Config, token: &str) -> Result<Claims> {
    let data = jsonwebtoken::decode::<Claims>(token, &DecodingKey::from_secret(config.app_secret.as_bytes()), &Validation::default())?;
    Ok(data.claims)
}

/// Create a DB session row and return the jar with the signed session cookie set.
pub async fn start_session(state: &AppState, jar: SignedCookieJar, user_id: i64) -> Result<SignedCookieJar> {
    let session_id = random_token(24);
    ActiveSessionKey::create(&state.db, user_id, &session_id).await?;
    let mut cookie = Cookie::new(SESSION_COOKIE, format!("{user_id}:{session_id}"));
    cookie.set_http_only(true);
    cookie.set_same_site(SameSite::Lax);
    cookie.set_path("/");
    cookie.set_secure(secure_cookies(&state.config));
    Ok(jar.add(cookie))
}

pub async fn end_session(state: &AppState, jar: SignedCookieJar) -> Result<SignedCookieJar> {
    if let Some((uid, sid)) = jar.get(SESSION_COOKIE).and_then(|c| parse_cookie(c.value())) {
        ActiveSessionKey::delete(&state.db, uid, &sid).await?;
    }
    Ok(jar.remove(Cookie::build(SESSION_COOKIE).path("/")))
}

/// After a credential change: drop every other web session, all remember keys and all API refresh tokens of
/// `user_id`, keeping only the session in `jar` (if any).
pub async fn revoke_other_sessions(state: &AppState, jar: &SignedCookieJar, user_id: i64) -> Result<()> {
    let keep = jar.get(SESSION_COOKIE).and_then(|c| parse_cookie(c.value())).filter(|(uid, _)| *uid == user_id).map(|(_, sid)| sid).unwrap_or_default();
    let mut tx = state.db.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("DELETE FROM user_active_session_key WHERE user_id = ? AND session_id <> ?").bind(user_id).bind(&keep).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM user_jwt_refresh_key WHERE user_id = ?").bind(user_id).execute(&mut *tx).await?;
    RememberKey::delete(&mut *tx, user_id).await?;
    tx.commit().await?;
    Ok(())
}

fn parse_cookie(v: &str) -> Option<(i64, String)> {
    let (u, s) = v.split_once(':')?;
    Some((u.parse().ok()?, s.to_owned()))
}

fn expired(config: &Config, created: NaiveDateTime, last_use: NaiveDateTime) -> bool {
    let now = Utc::now().naive_utc();
    config.session_expiration_enabled && ((now - created).num_seconds() > config.session_lifetime_limit || (now - last_use).num_seconds() > config.session_inactivity_limit)
}

/// Logged-in verified user for HTML routes.
pub struct WebUser(pub User);

impl FromRequestParts<AppState> for WebUser {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let login = || Redirect::to("/login").into_response();
        let jar: SignedCookieJar = SignedCookieJar::from_request_parts(parts, state).await.map_err(|_| login())?;
        let (uid, sid) = jar.get(SESSION_COOKIE).and_then(|c| parse_cookie(c.value())).ok_or_else(login)?;
        let session = ActiveSessionKey::find(&state.db, uid, &sid).await.ok().flatten().ok_or_else(login)?;
        if expired(&state.config, session.created_at, session.last_use) {
            let _ = ActiveSessionKey::delete(&state.db, uid, &sid).await;
            return Err(login());
        }
        let user = User::find(&state.db, uid).await.ok().flatten().filter(User::verified).ok_or_else(login)?;
        let _ = ActiveSessionKey::touch(&state.db, uid, &sid).await;
        Ok(Self(user))
    }
}

/// Authenticated verified user for JSON management routes.
pub struct ApiUser(pub User);

fn unauthorized() -> Response {
    (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": "Please login to continue" }))).into_response()
}

impl FromRequestParts<AppState> for ApiUser {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let raw = parts.headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).ok_or_else(unauthorized)?;
        let token = raw.strip_prefix("Bearer ").unwrap_or(raw).trim();
        let claims = decode_access_token(&state.config, token).map_err(|_| unauthorized())?;
        let user = User::find(&state.db, claims.sub).await.ok().flatten().filter(User::verified).ok_or_else(unauthorized)?;
        Ok(Self(user))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_and_jwt_roundtrip() {
        let h = hash_password_with_cost("secret", 4).unwrap();
        assert!(verify_password("secret", &h));
        assert!(!verify_password("nope", &h));
        let cfg = Config::for_test();
        let t = issue_access_token(&cfg, 7).unwrap();
        assert_eq!(decode_access_token(&cfg, &t).unwrap().sub, 7);
        assert!(decode_access_token(&cfg, "garbage").is_err());
    }
}
