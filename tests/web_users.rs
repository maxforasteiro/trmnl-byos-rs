mod web_support;

use axum::http::StatusCode;
use web_support::*;

#[tokio::test]
async fn users_crud() {
    let mut b = Browser::logged_in().await;
    let r = b.get("/users").await;
    assert!(r.contains("admin@example.com") && r.contains("bit-pill-active"));
    assert!(r.contains(r#"<li id="1" class="bit-card user">"#));
    assert!(b.get("/users/new").await.contains("New User"));

    // validation
    let r = b.post("/users", &[("user[name]", ""), ("user[email]", "bad"), ("user[password]", "short"), ("user[status_id]", "1")]).await;
    assert!(r.contains("must be filled") && r.contains("size cannot be less than 10") && r.contains("is in invalid format"));

    let r = b.post("/users", &[("user[name]", "Bob"), ("user[email]", "bob@example.com"), ("user[password]", "supersecret1"), ("user[status_id]", "1")]).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.contains("bob@example.com") && r.contains("bit-pill-caution"));

    let r = b.post("/users", &[("user[name]", "Bob"), ("user[email]", "BOB@example.com"), ("user[password]", "supersecret1"), ("user[status_id]", "1")]).await;
    assert!(r.contains("Email must be unique"), "{}", r.body);

    let id: i64 = sqlx::query_scalar("SELECT id FROM \"user\" WHERE name = 'Bob'").fetch_one(&b.state.db).await.unwrap();
    let r = b.htmx_get(&format!("/users/{id}")).await;
    assert!(r.body.starts_with("<title>Bob | Terminus</title>") && r.contains("Unverified"));
    assert!(b.get(&format!("/users/{id}/edit")).await.contains("Edit User"));
    let r = b.put(&format!("/users/{id}"), &[("user[name]", "Bobby"), ("user[email]", "bob@example.com"), ("user[password]", "anotherpass1"), ("user[status_id]", "2")]).await;
    assert!(r.contains("Bobby") && r.contains("Verified"), "{} {}", r.status, r.body);
    // new password works
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM user_password_hash WHERE id = ?").bind(id).fetch_one(&b.state.db).await.unwrap();
    assert!(trmnl_byos::auth::verify_password("anotherpass1", &hash));

    assert_eq!(b.get("/users/abc").await.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(b.get("/users/999").await.status, StatusCode::NOT_FOUND);
    assert!(b.get("/users?query=zzz").await.contains("No users found."));
    assert!(b.get("/users?query=bob").await.contains("Bobby"));
}
