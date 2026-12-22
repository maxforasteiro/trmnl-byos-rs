//! Rodauth-equivalent pages: login, logout, register, `/me/*` (docs/spec/web.md §2).

use std::{collections::HashSet, sync::LazyLock};

use axum::{
    Router,
    extract::{FromRequest, FromRequestParts, Request, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::json;

use super::{
    ctx::{Ctx, Open, Params, R, Web},
    html::*,
};
use crate::{
    auth,
    models::{
        attrs,
        user::{User, valid_email},
        user_auth, user_status,
    },
    state::AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/login", get(login_form).post(login_post))
        .route("/logout", get(logout_form).post(logout))
        .route("/register", get(register_form).post(register))
        .route("/me/login", get(change_login_form).post(change_login))
        .route("/me/password", get(change_password_form).post(change_password))
        .route("/me/remember", get(remember_form).post(remember))
}

const UNVERIFIED_ALERT: &str = "Your account requires verification before proceeding. Please contact administration for access.";
/// Rodauth's `disallow_common_passwords` list (top 10 000), matched exactly and case-sensitively.
static COMMON_PASSWORDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| include_str!("common_passwords.txt").lines().collect());

#[allow(clippy::too_many_arguments)]
fn field(label: &str, id: &str, name: &str, kind: &str, value: &str, autocomplete: &str, error: Option<&str>, extra: &str) -> String {
    let invalid = if error.is_some() { " is-invalid" } else { "" };
    let err = error.map(|e| format!(r#"<span class="error_message">{}</span>"#, esc(e))).unwrap_or_default();
    format!(
        r#"<div class="form-group mb-3"><label for="{id}" class="form-label">{label}</label><input type="{kind}" name="{name}" id="{id}" value="{}" class="form-control{invalid}" required autocomplete="{autocomplete}"{extra}>{err}</div>"#,
        esc(value)
    )
}

fn login_page(c: Ctx, status: StatusCode, login: &str, err: &Errors) -> axum::response::Response {
    let first = |k: &str| err.get(k).and_then(|v| v.first()).map(String::as_str);
    let body = format!(
        r#"<form method="post" class="rodauth" role="form" id="login-form"><h1 class="label">Login</h1>{}{}{}<input type="submit" class="btn btn-primary" value="Login"></form><p><a href="/register">Register</a></p>"#,
        c.csrf_field(),
        field("Email", "login", "login", "email", login, "email", first("login"), r#" maxlength="255""#),
        field("Password", "password", "password", "password", "", "current-password", first("password"), ""),
    );
    let c2 = c;
    c2.auth_page(status, "Login", &body)
}

async fn login_form(o: Open) -> R {
    if o.user.is_some() {
        return Ok(o.0.redirect("/"));
    }
    Ok(login_page(o.0, StatusCode::OK, "", &Errors::new()))
}

/// `POST /login`: JSON bodies go to the shared JWT login (`api::jwt::login`), forms to the session login.
async fn login_post(State(state): State<AppState>, req: Request) -> Response {
    if super::ctx::is_json(req.headers()) {
        let guard = req.extensions().get::<crate::api::guard::Guard>().cloned();
        let Ok(body) = axum::body::to_bytes(req.into_body(), 1024 * 1024).await else {
            return (StatusCode::PAYLOAD_TOO_LARGE, "Payload Too Large").into_response();
        };
        return crate::api::jwt::login(State(state), guard.map(axum::Extension), body).await;
    }
    let (mut parts, body) = req.into_parts();
    let Ok(o) = Open::from_request_parts(&mut parts, &state).await else { return StatusCode::INTERNAL_SERVER_ERROR.into_response() };
    let p = match Params::from_request(Request::from_parts(parts, body), &state).await {
        Ok(p) => p,
        Err(e) => return e.into_response(),
    };
    login(o, p).await.unwrap_or_else(IntoResponse::into_response)
}

async fn login(o: Open, p: Params) -> R {
    let mut c = o.0;
    if c.user.is_some() {
        return Ok(c.redirect("/"));
    }
    let login = p.get("login").unwrap_or("").trim().to_owned();
    let password = p.get("password").unwrap_or("").to_owned();
    if c.login_throttled(&login) {
        return Ok((StatusCode::SERVICE_UNAVAILABLE, "Server Error").into_response());
    }
    let user = {
        let mut conn = c.state.db.acquire().await?;
        User::find_active_by_email(&mut conn, &login).await?
    };
    let mut errors = Errors::new();
    let Some(user) = user else {
        add_error(&mut errors, "login", "no matching login");
        c.flash_now_alert("There was an error signing in.");
        return Ok(login_page(c, StatusCode::UNAUTHORIZED, &login, &errors));
    };
    let hash = user_auth::password_hash(&c.state.db, user.id).await?.unwrap_or_default();
    if !auth::verify_password(&password, &hash) {
        add_error(&mut errors, "password", "invalid password");
        c.flash_now_alert("There was an error signing in.");
        return Ok(login_page(c, StatusCode::UNAUTHORIZED, &login, &errors));
    }
    user_auth::AuthenticationAuditLog::log(&c.state.db, user.id, "login", None).await?;
    if !user.verified() {
        return Ok(c.redirect_alert("/login", UNVERIFIED_ALERT));
    }
    c.start_session(user.id).await?;
    c.remember_login(user.id).await?;
    let to = c.take_login_redirect().filter(|t| t.starts_with('/') && !t.starts_with("//") && !t.contains('\\')).unwrap_or_else(|| "/".into());
    Ok(c.redirect_notice(&to, "You have been logged in."))
}

async fn logout_form(o: Open) -> R {
    let body = format!(
        r#"<form method="post" class="rodauth" role="form" id="logout-form"><h1 class="label">Logout</h1>{}<input type="submit" class="btn btn-warning" value="Logout"></form>"#,
        o.csrf_field()
    );
    Ok(o.0.auth_page(StatusCode::OK, "Logout", &body))
}

async fn logout(o: Open) -> R {
    let mut c = o.0;
    c.end_session().await?;
    Ok(c.redirect_notice("/", "You have been logged out."))
}

/// True while no account exists: the next registration becomes the verified admin and needs the setup code.
async fn bootstrapping(c: &Ctx) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT NOT EXISTS (SELECT 1 FROM \"user\")").fetch_one(&c.state.db).await
}

fn register_page(c: Ctx, status: StatusCode, name: &str, login: &str, err: &Errors, setup: bool) -> axum::response::Response {
    let first = |k: &str| err.get(k).and_then(|v| v.first()).map(String::as_str);
    let code = if setup { field("Setup code (see server log)", "setup_code", "setup_code", "password", "", "off", first("setup_code"), "") } else { String::new() };
    let body = format!(
        r#"<form method="post" class="rodauth" role="form" id="create-account-form"><h1 class="label">Register</h1>{}{}{}{}{code}<input type="submit" class="btn btn-primary" value="Create"></form>"#,
        c.csrf_field(),
        field("Name", "name", "name", "text", name, "name", first("name"), ""),
        field("Email", "login", "login", "email", login, "email", first("login"), r#" maxlength="255""#),
        field("Password", "password", "password", "password", "", "new-password", first("password"), ""),
    );
    c.auth_page(status, "Register", &body)
}

async fn register_form(o: Open) -> R {
    if o.user.is_some() {
        return Ok(o.0.redirect("/"));
    }
    let setup = bootstrapping(&o.0).await?;
    Ok(register_page(o.0, StatusCode::OK, "", "", &Errors::new(), setup))
}

fn password_errors(errors: &mut Errors, key: &str, password: &str) {
    if password.chars().count() < 6 {
        add_error(errors, key, "invalid password, does not meet requirements (minimum 6 characters)");
    } else if password.len() > 72 {
        add_error(errors, key, "invalid password, does not meet requirements (maximum 72 characters)");
    } else if COMMON_PASSWORDS.contains(password) {
        add_error(errors, key, "invalid password, does not meet requirements (is one of the most common passwords)");
    }
}

async fn register(o: Open, p: Params) -> R {
    let mut c = o.0;
    if c.user.is_some() {
        return Ok(c.redirect("/"));
    }
    let name = p.get("name").unwrap_or("").trim().to_owned();
    let login = p.get("login").unwrap_or("").trim().to_owned();
    let password = p.get("password").unwrap_or("").to_owned();
    let mut errors = Errors::new();
    if !valid_email(&login) {
        add_error(&mut errors, "login", "invalid login, not a valid email address");
    } else {
        let mut conn = c.state.db.acquire().await?;
        if User::find_by(&mut *conn, &attrs(json!({ "email": login }))).await?.is_some() {
            add_error(&mut errors, "login", "already an account with this login");
        }
    }
    password_errors(&mut errors, "password", &password);
    let setup = bootstrapping(&c).await?;
    let code_ok = setup && auth::constant_time_eq(p.get("setup_code").unwrap_or("").trim().as_bytes(), c.state.config.setup_code.as_bytes());
    if setup && !code_ok {
        add_error(&mut errors, "setup_code", "invalid setup code");
    }
    if !errors.is_empty() {
        c.flash_now_alert("There was an error creating your account");
        return Ok(register_page(c, StatusCode::UNPROCESSABLE_ENTITY, &name, &login, &errors, setup));
    }
    let hash = auth::hash_password(&password)?;
    // Without a verified setup code never fall into `User::register`'s "first user => Verified" rule (race-safe).
    let mut a = attrs(json!({ "email": login, "name": name }));
    if !code_ok {
        a.insert("status_id".into(), user_status::UNVERIFIED.into());
    }
    let user = match User::register(&c.state.db, &a, &hash).await {
        Ok(u) => u,
        Err(_) => {
            add_error(&mut errors, "login", "already an account with this login");
            c.flash_now_alert("There was an error creating your account");
            return Ok(register_page(c, StatusCode::UNPROCESSABLE_ENTITY, &name, &login, &errors, setup));
        }
    };
    user_auth::AuthenticationAuditLog::log(&c.state.db, user.id, "create_account", None).await?;
    if user.status_id == user_status::VERIFIED {
        c.start_session(user.id).await?;
        return Ok(c.redirect_notice("/", "Your account has been created"));
    }
    Ok(c.redirect_alert("/login", UNVERIFIED_ALERT))
}

// ---- /me/* (reachable by URL only) ----

fn me_form(c: Ctx, title: &str, id: &str, fields: &str, submit: &str) -> axum::response::Response {
    let body = format!(
        r#"<form method="post" class="rodauth" role="form" id="{id}"><h1 class="label">{title}</h1>{}{fields}<input type="submit" class="btn btn-primary" value="{submit}"></form>"#,
        c.csrf_field()
    );
    c.auth_page(StatusCode::OK, title, &body)
}

async fn change_login_form(w: Web) -> R {
    Ok(me_form(w.0, "Login Update", "change-login-form", &login_fields("", None, None), "Save"))
}

fn login_fields(login: &str, login_err: Option<&str>, pw_err: Option<&str>) -> String {
    field("Email", "login", "login", "email", login, "email", login_err, r#" maxlength="255""#) + &field("Password", "password", "password", "password", "", "current-password", pw_err, "")
}

async fn change_login(w: Web, p: Params) -> R {
    let mut c = w.0;
    let user = c.user.clone().expect("auth");
    let login = p.get("login").unwrap_or("").trim().to_owned();
    let hash = user_auth::password_hash(&c.state.db, user.id).await?.unwrap_or_default();
    let problem = if !auth::verify_password(p.get("password").unwrap_or(""), &hash) {
        Some((None, Some("invalid password")))
    } else if !valid_email(&login) {
        Some((Some("invalid login, not a valid email address"), None))
    } else if User::update(&c.state.db, user.id, &attrs(json!({ "email": login }))).await.is_err() {
        Some((Some("already an account with this login"), None))
    } else {
        None
    };
    match problem {
        None => {
            c.revoke_other_sessions(user.id).await?;
            Ok(c.redirect_notice("/", "Your login has been changed"))
        }
        Some((le, pe)) => {
            c.flash_now_alert("There was an error changing your login");
            Ok(me_form(c, "Login Update", "change-login-form", &login_fields(&login, le, pe), "Save"))
        }
    }
}

async fn change_password_form(w: Web) -> R {
    let f = field("Password", "password", "password", "password", "", "current-password", None, "") + &field("New Password", "new-password", "new-password", "password", "", "new-password", None, "");
    Ok(me_form(w.0, "Change Password", "change-password-form", &f, "Save"))
}

async fn change_password(w: Web, p: Params) -> R {
    let mut c = w.0;
    let user = c.user.clone().expect("auth");
    let hash = user_auth::password_hash(&c.state.db, user.id).await?.unwrap_or_default();
    let new = p.get("new-password").unwrap_or("").to_owned();
    let mut errors = Errors::new();
    if !auth::verify_password(p.get("password").unwrap_or(""), &hash) {
        add_error(&mut errors, "password", "invalid password");
    }
    password_errors(&mut errors, "new-password", &new);
    if !errors.is_empty() {
        c.flash_now_alert("There was an error changing your password");
        let first = |k: &str| errors.get(k).and_then(|v| v.first()).cloned();
        let f = field("Password", "password", "password", "password", "", "current-password", first("password").as_deref(), "")
            + &field("New Password", "new-password", "new-password", "password", "", "new-password", first("new-password").as_deref(), "");
        return Ok(me_form(c, "Change Password", "change-password-form", &f, "Save"));
    }
    user_auth::set_password_hash(&c.state.db, user.id, &auth::hash_password(&new)?).await?;
    c.revoke_other_sessions(user.id).await?;
    Ok(c.redirect_notice("/", "Your password has been changed"))
}

async fn remember_form(w: Web) -> R {
    let mut f = String::new();
    for (value, label) in [("remember", "Remember Me"), ("forget", "Forget Me On This Browser"), ("disable", "Disable Remember Me On All Browsers")] {
        f.push_str(&format!(r#"<div class="form-check"><input class="form-check-input" type="radio" name="remember" id="remember-{value}" value="{value}"><label class="form-check-label" for="remember-{value}">{label}</label></div>"#));
    }
    Ok(me_form(w.0, "Remember Settings", "remember-form", &f, "Save"))
}

async fn remember(w: Web, p: Params) -> R {
    let mut c = w.0;
    let uid = c.user.as_ref().expect("auth").id;
    match p.get("remember").unwrap_or("") {
        "remember" => c.remember_login(uid).await?,
        "forget" => c.add_cookie(auth::forget_cookie()),
        "disable" => {
            user_auth::RememberKey::delete(&c.state.db, uid).await?;
            c.add_cookie(auth::forget_cookie());
        }
        _ => {}
    }
    Ok(c.redirect_notice("/", "Your remember settings have been updated"))
}
