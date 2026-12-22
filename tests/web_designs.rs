mod web_support;

use axum::http::StatusCode;
use web_support::*;

#[tokio::test]
async fn designs_flow() {
    let mut b = Browser::logged_in().await;
    let mid: i64 = sqlx::query_scalar("SELECT id FROM model ORDER BY label LIMIT 1").fetch_one(&b.state.db).await.unwrap();
    let mid = mid.to_string();
    assert!(b.get("/designs").await.contains("No templates found."));
    let r = b.get("/designs/new").await;
    assert!(r.contains("Getting Started") && r.contains(r#"data-language="liquid""#) && r.contains(r#"name="model_id""#));

    let r = b.post("/designs", &[("design[label]", ""), ("design[name]", "d"), ("design[mode]", "text"), ("design[content]", "x"), ("model_id", &mid)]).await;
    assert!(r.contains("must be filled"));
    let r = b.post("/designs", &[("design[label]", "Dash"), ("design[name]", "dash"), ("design[mode]", "text"), ("design[content]", "<h1>hi</h1>"), ("model_id", &mid)]).await;
    let id: i64 = sqlx::query_scalar("SELECT id FROM screen_template WHERE name='dash'").fetch_one(&b.state.db).await.unwrap();
    assert_eq!(r.location(), format!("/designs/{id}/edit"));
    let r = b.post("/designs", &[("design[label]", "Dash"), ("design[name]", "dash"), ("design[mode]", "text"), ("design[content]", "x"), ("model_id", &mid)]).await;
    assert!(r.contains("must be unique"), "{}", msgs(&r.body));

    // give it a screen so the edit form has one
    let existing: Option<i64> = sqlx::query_scalar("SELECT id FROM screen WHERE template_id = ?").bind(id).fetch_optional(&b.state.db).await.unwrap();
    let sid = match existing {
        Some(s) => s,
        None => sqlx::query_scalar("INSERT INTO screen (model_id, label, name, template_id) VALUES (?, 'S', 'dash', ?) RETURNING id")
            .bind(mid.parse::<i64>().unwrap())
            .bind(id)
            .fetch_one(&b.state.db)
            .await
            .unwrap(),
    };
    let r = b.get(&format!("/designs/{id}/edit")).await;
    assert!(r.contains(&format!("hx-sse:connect=\"/preview/{sid}\"")) && r.contains("id=\"form\"") && r.contains(r#"name="screen_id""#));
    let r =
        b.put(&format!("/designs/{id}"), &[("design[label]", "Dash 2"), ("design[name]", "dash"), ("design[mode]", "dither"), ("design[content]", "<p>y</p>"), ("screen_id", &sid.to_string())]).await;
    assert!(r.contains("Dash 2"));
    let jobs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM job WHERE kind = 'screen_upsert'").fetch_one(&b.state.db).await.unwrap();
    assert_eq!(jobs, 1);
    let r = b.put(&format!("/designs/{id}"), &[("design[label]", "x")]).await;
    assert!(r.contains("must be filled"));

    let r = b.get(&format!("/designs/{id}")).await;
    assert!(r.contains("Art") && r.contains("Dash 2 Design"));
    assert!(b.get(&format!("/designs/{id}/clone/new")).await.contains("dash_clone"));
    let r = b.post(&format!("/designs/{id}/clone"), &[("design[label]", "C"), ("design[name]", "dash"), ("design[mode]", "text"), ("design[content]", "x"), ("model_id", &mid)]).await;
    assert!(r.contains("must be unique"));
    let r = b.post(&format!("/designs/{id}/clone"), &[("design[label]", "C"), ("design[name]", "c"), ("design[mode]", "text"), ("design[content]", "x"), ("model_id", &mid)]).await;
    assert_eq!(r.location(), "/designs");

    let r = b.get(&format!("/designs/{id}/export")).await;
    assert_eq!(r.headers.get("content-type").unwrap(), "application/zip");
    let zip = trmnl_byos::web::archive::zip_files(&[("configuration.yml", b"version: 1.0.0\nname: imp\nlabel: Imp\nmode: text\n"), ("index.html.liquid", b"<b>x</b>")]).unwrap();
    let r = b.multipart("POST", "/designs/import", &[("model_id", "")], &[("design[attachment]", "d.zip", "application/zip", &zip)]).await;
    assert_eq!(r.location(), "/designs");
    assert!(b.get("/designs").await.contains("Design imported!"));
    b.multipart("POST", "/designs/import", &[], &[("design[attachment]", "d.zip", "application/zip", &zip)]).await;
    assert!(b.get("/designs").await.contains("must be unique"));

    let r = b.delete(&format!("/designs/{id}")).await;
    assert!(r.status == StatusCode::OK && r.contains("bit-page") && !r.contains("Dash 2"));

    // SSE preview (requires a session)
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let anon = b.router.clone().oneshot(Request::get(format!("/preview/{sid}")).body(Body::empty()).unwrap()).await.unwrap();
    assert_ne!(anon.headers().get("content-type").map(|v| v.as_bytes()), Some(&b"text/event-stream"[..]));
    let cookie = b.cookie_header();
    let res = b.router.clone().oneshot(Request::get(format!("/preview/{sid}")).header("cookie", cookie).body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.headers().get("content-type").unwrap(), "text/event-stream");
    assert_eq!(res.headers().get("x-accel-buffering").unwrap(), "no");
    let mut body = res.into_body();
    let frame = tokio::time::timeout(std::time::Duration::from_secs(3), body.frame()).await.unwrap().unwrap().unwrap();
    let text = String::from_utf8(frame.into_data().unwrap().to_vec()).unwrap();
    assert!(text.contains("event: preview") && (text.contains("Preview") || text.contains("Loader")));
}
