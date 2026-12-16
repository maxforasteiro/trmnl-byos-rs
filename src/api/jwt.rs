//! JWT login and refresh (Rodauth `login` + `jwt_refresh`), JSON only. Mounted at `/api/login` and `/api/jwt`.

use axum::{
    Json,
    body::Bytes,
    extract::{Extension, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use chrono::Duration;
use jsonwebtoken::{DecodingKey, Validation};
use serde_json::{Value, json};

use super::{body_value, guard::Guard};
use crate::{
    auth::{self, Claims},
    models::{
        now,
        user::User,
        user_auth::{self, AuthenticationAuditLog, JwtRefreshKey},
    },
    state::AppState,
};

fn err(status: StatusCode, body: Value) -> Response {
    (status, Json(body)).into_response()
}

fn tokens(state: &AppState, access: &str, refresh: Option<String>, success: Option<&str>) -> Response {
    let mut body = serde_json::Map::new();
    body.insert("access_token".into(), access.into());
    if let Some(r) = refresh {
        body.insert("refresh_token".into(), r.into());
    }
    if let Some(s) = success {
        body.insert("success".into(), s.into());
    }
    let _ = state;
    let mut res = Json(Value::Object(body)).into_response();
    if let Ok(v) = HeaderValue::from_str(access) {
        res.headers_mut().insert(header::AUTHORIZATION, v);
    }
    res
}

async fn new_refresh(state: &AppState, user_id: i64) -> anyhow::Result<String> {
    let key = auth::random_token(32);
    let deadline = now() + Duration::days(14);
    let row = JwtRefreshKey::create(&state.db, user_id, &key, deadline).await?;
    Ok(format!("{}_{}_{}", row.id, user_id, key))
}

pub async fn login(State(state): State<AppState>, guard: Option<Extension<Guard>>, body: Bytes) -> Response {
    let body = body_value(&body);
    let login = body.get("login").and_then(Value::as_str).unwrap_or_default().trim().to_owned();
    let password = body.get("password").and_then(Value::as_str).unwrap_or_default();
    if let Some(Extension(g)) = &guard
        && g.login_throttled(&login)
    {
        return (StatusCode::SERVICE_UNAVAILABLE, "Server Error").into_response();
    }
    let bad = |field: &str, msg: &str| {
        err(StatusCode::UNAUTHORIZED, json!({ "error": "There was an error logging in", "field-error": [field, msg] }))
    };
    let mut conn = match state.db.acquire().await {
        Ok(c) => c,
        Err(_) => return err(StatusCode::INTERNAL_SERVER_ERROR, json!({ "error": "Server Error" })),
    };
    let Ok(Some(user)) = User::find_active_by_email(&mut conn, &login).await else { return bad("login", "no matching login") };
    drop(conn);
    let hash = user_auth::password_hash(&state.db, user.id).await.ok().flatten();
    if !hash.is_some_and(|h| auth::verify_password(password, &h)) {
        let _ = AuthenticationAuditLog::log(&state.db, user.id, "invalid password", None).await;
        return bad("password", "invalid password");
    }
    if !user.verified() {
        return err(StatusCode::FORBIDDEN, json!({ "error": "unverified account, please verify account before logging in" }));
    }
    let (Ok(access), Ok(refresh)) = (auth::issue_access_token(&state.config, user.id), new_refresh(&state, user.id).await) else {
        return err(StatusCode::INTERNAL_SERVER_ERROR, json!({ "error": "Server Error" }));
    };
    let _ = AuthenticationAuditLog::log(&state.db, user.id, "login", None).await;
    tokens(&state, &access, Some(refresh), Some("You have been logged in."))
}

pub async fn refresh(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let invalid = || err(StatusCode::BAD_REQUEST, json!({ "error": "invalid JWT refresh token" }));
    let unauthorized = || err(StatusCode::UNAUTHORIZED, json!({ "error": "Please login to continue" }));
    let Some(raw) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) else { return unauthorized() };
    let token = raw.strip_prefix("Bearer ").unwrap_or(raw).trim();
    // An expired access token may still be exchanged; the signature must be valid.
    let mut v = Validation::default();
    v.validate_exp = false;
    let Ok(claims) = jsonwebtoken::decode::<Claims>(token, &DecodingKey::from_secret(state.config.app_secret.as_bytes()), &v).map(|d| d.claims) else {
        return unauthorized();
    };
    let body = body_value(&body);
    let Some(rt) = body.get("refresh_token").and_then(Value::as_str) else { return invalid() };
    let mut parts = rt.splitn(3, '_');
    let (Some(Ok(id)), Some(Ok(uid)), Some(key)) = (parts.next().map(str::parse::<i64>), parts.next().map(str::parse::<i64>), parts.next()) else {
        return invalid();
    };
    if uid != claims.sub {
        return invalid();
    }
    let Ok(Some(row)) = JwtRefreshKey::find(&state.db, id, uid, key).await else { return invalid() };
    if row.deadline < now() {
        return invalid();
    }
    let user = User::find(&state.db, uid).await.ok().flatten().filter(User::verified);
    if user.is_none() {
        return unauthorized();
    }
    let _ = JwtRefreshKey::delete(&state.db, id).await;
    let (Ok(access), Ok(refresh)) = (auth::issue_access_token(&state.config, uid), new_refresh(&state, uid).await) else {
        return err(StatusCode::INTERNAL_SERVER_ERROR, json!({ "error": "Server Error" }));
    };
    tokens(&state, &access, Some(refresh), None)
}
