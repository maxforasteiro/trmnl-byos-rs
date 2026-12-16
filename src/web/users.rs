//! Users admin (docs/spec/web.md §10). No delete route.

use axum::{Router, extract::Path, routing::get};
use serde_json::json;

use super::{
    ctx::{Ctx, Params, R, Web, WebErr, db_flash, id},
    html::*,
    page::*,
};
use crate::{
    auth,
    models::{
        attrs,
        user::{User, valid_email},
        user_auth,
        user_status::UserStatus,
    },
    state::AppState,
};

pub fn router() -> Router<AppState> {
    Router::new().route("/users", get(index).post(create)).route("/users/new", get(new)).route("/users/{id}", get(show).put(update)).route("/users/{id}/edit", get(edit))
}

const POP: &str = "users";
const TIPS: &[&str] = &["Info", "New", "Search", "Clear", "View", "Edit"];

fn pill_class(status_id: i64) -> &'static str {
    match status_id {
        1 => "caution",
        2 => "active",
        3 => "inactive",
        _ => "unknown",
    }
}

async fn status_name(c: &Ctx, user: &User) -> sqlx::Result<String> {
    Ok(UserStatus::find(&c.state.db, user.status_id).await?.map(|s| s.name).unwrap_or_default())
}

async fn index_body(c: &Ctx, query: &str) -> sqlx::Result<String> {
    let users = if query.is_empty() { User::all(&c.state.db).await? } else { User::search(&c.state.db, "name", query).await? };
    let statuses = UserStatus::all(&c.state.db).await?;
    let cards = users
        .iter()
        .map(|u| {
            let status = statuses.iter().find(|s| s.id == u.status_id).map(|s| s.name.as_str()).unwrap_or_default();
            let inner = format!(
                r#"<h2 class="label">{}</h2><a href="mailto:{e}">{e}</a>{}<div class="actions">{}{}</div>"#,
                esc(u.name.as_deref().unwrap_or_default()),
                pill(&format!("bit-pill-{}", pill_class(u.status_id)), status),
                action_view(&format!("/users/{}", u.id)),
                action_edit(&format!("/users/{}/edit", u.id)),
                e = esc(&u.email)
            );
            card(u.id, "user", &inner)
        })
        .collect();
    Ok(index_page(Index {
        class: "page-users",
        title: "Users",
        actions: search_gallery("/users", query) + &action_new("/users/new"),
        cards,
        empty: "No users found.",
        tips: TIPS,
        popovers: popover("users/index", "overview"),
    }))
}

async fn index(w: Web, p: Params) -> R {
    let body = index_body(&w, p.query()).await?;
    Ok(index_response(w.0, &p, "/users", "Users", body))
}

async fn show_body(c: &Ctx, user: &User) -> sqlx::Result<String> {
    let name = user.name.clone().unwrap_or_default();
    let rows = dl_row("Name", None, &esc(&name))
        + &dl_row("Email", Some("email"), &format!(r#"<a href="mailto:{e}">{e}</a>"#, e = esc(&user.email)))
        + &dl_row("Status", Some("status"), &esc(&status_name(c, user).await?))
        + &dl_row("Created", None, &human_at(Some(user.created_at)))
        + &dl_row("Updated", None, &human_at(Some(user.updated_at)));
    let inner = format!(
        r#"<div class="bit-card user"><h2 class="label">{}</h2><div class="actions">{}</div>{}</div>{}"#,
        esc(&name),
        action_edit(&format!("/users/{}/edit", user.id)),
        dl(&rows),
        all_popovers(POP)
    );
    Ok(body_page("page-users", &[("Users", Some("/users")), (&name, None)], &inner, &["Edit", "Info"]))
}

async fn find(c: &Ctx, id_s: &str) -> Result<User, WebErr> {
    User::find(&c.state.db, id(id_s)?).await?.ok_or_else(WebErr::not_found)
}

async fn show(w: Web, Path(id_s): Path<String>) -> R {
    let user = find(&w, &id_s).await?;
    let body = show_body(&w, &user).await?;
    Ok(w.0.page(&user.name.clone().unwrap_or_default(), body))
}

async fn form_body(c: &Ctx, user: Option<&User>, fields: &Fields, errors: &Errors) -> sqlx::Result<String> {
    let statuses = UserStatus::all(&c.state.db).await?;
    let name = val(fields, "name", user.and_then(|u| u.name.as_deref()).unwrap_or(""));
    let email = val(fields, "email", user.map(|u| u.email.as_str()).unwrap_or(""));
    let status = val(fields, "status_id", &user.map(|u| u.status_id.to_string()).unwrap_or_default()).to_owned();
    let (title, action, method, save) = match user {
        Some(u) => ("Edit User", format!("/users/{}", u.id), Some("put"), save_button("put", &format!("/users/{}", u.id))),
        None => ("New User", "/users".to_owned(), None, save_button("post", "/users")),
    };
    let cancel = match user {
        Some(u) => cancel_htmx(&format!("/users/{}", u.id)),
        None => cancel_link("/users"),
    };
    let password = form_field("password", errors, &(label_for("user_password", "Password", None) + &secret_input("user_password", "user[password]", val(fields, "password", ""))));
    let status_select =
        field(errors, "status_id", "user_status_id", "Status", Some("status"), &id_select("user_status_id", "user[status_id]", statuses.iter().map(|s| (s.id, s.name.clone())).collect(), &status));
    let fieldset = format!(
        r#"<fieldset class="column">{}{}{password}{status_select}</fieldset>"#,
        field(errors, "name", "user_name", "Name", None, &text_input("user_name", "user[name]", name, r#"autocomplete="name""#)),
        field(errors, "email", "user_email", "Email", None, &text_input("user_email", "user[email]", email, r#"autocomplete="email""#)),
    );
    let form = format!(
        r#"<div class="users"><form action="{action}" method="post" class="bit-card bit-form user"><h1 class="label">{title}</h1>{}{fieldset}<div class="form-actions">{save}{cancel}</div></form></div>{}"#,
        c.form_fields(method),
        all_popovers(POP)
    );
    let crumbs: Vec<(String, Option<String>)> = match user {
        Some(u) => vec![("Users".into(), Some("/users".into())), (u.name.clone().unwrap_or_default(), Some(format!("/users/{}", u.id))), ("Edit".into(), None)],
        None => vec![("Users".into(), Some("/users".into())), ("New".into(), None)],
    };
    let refs: Vec<(&str, Option<&str>)> = crumbs.iter().map(|(a, b)| (a.as_str(), b.as_deref())).collect();
    Ok(body_page("page-users", &refs, &form, &["Info"]))
}

async fn new(w: Web) -> R {
    let body = form_body(&w, None, &Fields::new(), &Errors::new()).await?;
    Ok(w.0.page("New User", body))
}

async fn edit(w: Web, Path(id_s): Path<String>) -> R {
    let user = find(&w, &id_s).await?;
    let body = form_body(&w, Some(&user), &Fields::new(), &Errors::new()).await?;
    Ok(w.0.page(&format!("Edit {}", user.name.clone().unwrap_or_default()), body))
}

/// Shared validation. `creating` requires a password.
fn validate(f: &Fields, creating: bool) -> Errors {
    let mut e = Errors::new();
    require(&mut e, f, "name");
    if let Some(email) = require(&mut e, f, "email")
        && !valid_email(&email)
    {
        add_error(&mut e, "email", "is in invalid format");
    }
    match f.get("password").map(String::as_str).filter(|v| !v.is_empty()) {
        Some(pw) if pw.chars().count() < 10 => add_error(&mut e, "password", "size cannot be less than 10"),
        None if creating => add_error(&mut e, "password", "must be filled"),
        _ => {}
    }
    match f.get("status_id").map(|v| v.trim()).filter(|v| !v.is_empty()) {
        Some(v) if v.parse::<i64>().is_err() => add_error(&mut e, "status_id", "must be an integer"),
        None if !creating => add_error(&mut e, "status_id", "must be filled"),
        None => add_error(&mut e, "status_id", "must be filled"),
        _ => {}
    }
    e
}

async fn create(w: Web, p: Params) -> R {
    let mut c = w.0;
    let f = fields_of(&p, "user");
    let errors = validate(&f, true);
    if !errors.is_empty() {
        let body = form_body(&c, None, &f, &errors).await?;
        return Ok(c.page("New User", body));
    }
    let hash = auth::hash_password(f["password"].as_str())?;
    let a = attrs(json!({ "name": f["name"].trim(), "email": f["email"].trim(), "status_id": f["status_id"].trim().parse::<i64>().unwrap_or(1) }));
    match User::register(&c.state.db, &a, &hash).await {
        Ok(_) => {
            let body = index_body(&c, "").await?;
            Ok(c.page("Users", body))
        }
        Err(e) => match db_flash(&e, &p) {
            Some(msg) => {
                c.flash_now_alert(msg);
                let body = form_body(&c, None, &f, &Errors::new()).await?;
                Ok(c.page("New User", body))
            }
            None => Err(e.into()),
        },
    }
}

async fn update(w: Web, Path(id_s): Path<String>, p: Params) -> R {
    let mut c = w.0;
    let user = find(&c, &id_s).await?;
    let f = fields_of(&p, "user");
    let errors = validate(&f, false);
    if !errors.is_empty() {
        let body = form_body(&c, Some(&user), &f, &errors).await?;
        return Ok(c.page(&format!("Edit {}", user.name.clone().unwrap_or_default()), body));
    }
    let a = attrs(json!({ "name": f["name"].trim(), "email": f["email"].trim(), "status_id": f["status_id"].trim().parse::<i64>().unwrap_or(user.status_id) }));
    match User::update(&c.state.db, user.id, &a).await {
        Ok(_) => {
            if let Some(pw) = f.get("password").filter(|v| !v.is_empty()) {
                user_auth::set_password_hash(&c.state.db, user.id, &auth::hash_password(pw)?).await?;
            }
            let user = find(&c, &id_s).await?;
            let body = show_body(&c, &user).await?;
            Ok(c.page(&user.name.clone().unwrap_or_default(), body))
        }
        Err(e) => match db_flash(&e, &p) {
            Some(msg) => {
                c.flash_now_alert(msg);
                let body = form_body(&c, Some(&user), &f, &Errors::new()).await?;
                Ok(c.page(&format!("Edit {}", user.name.clone().unwrap_or_default()), body))
            }
            None => Err(e.into()),
        },
    }
}
