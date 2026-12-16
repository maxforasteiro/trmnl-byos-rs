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
    models::{user::User, user_auth::ActiveSessionKey},
    state::AppState,
};

pub const SESSION_COOKIE: &str = "terminus_session";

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
    Ok(jar.add(cookie))
}

pub async fn end_session(state: &AppState, jar: SignedCookieJar) -> Result<SignedCookieJar> {
    if let Some((uid, sid)) = jar.get(SESSION_COOKIE).and_then(|c| parse_cookie(c.value())) {
        ActiveSessionKey::delete(&state.db, uid, &sid).await?;
    }
    Ok(jar.remove(Cookie::build(SESSION_COOKIE).path("/")))
}

fn parse_cookie(v: &str) -> Option<(i64, String)> {
    let (u, s) = v.split_once(':')?;
    Some((u.parse().ok()?, s.to_owned()))
}

fn expired(config: &Config, created: NaiveDateTime, last_use: NaiveDateTime) -> bool {
    let now = Utc::now().naive_utc();
    config.session_expiration_enabled
        && ((now - created).num_seconds() > config.session_lifetime_limit || (now - last_use).num_seconds() > config.session_inactivity_limit)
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
