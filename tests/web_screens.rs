mod web_support;

use axum::http::StatusCode;
use web_support::*;

fn png() -> Vec<u8> {
    let mut out = std::io::Cursor::new(vec![]);
    image::DynamicImage::new_luma8(8, 4).write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

#[tokio::test]
async fn screens_crud() {
    let mut b = Browser::logged_in().await;
    assert!(b.get("/screens").await.contains("No screens found."));
    assert!(b.get("/screens/new").await.contains("New Screen"));
    let mid: i64 = sqlx::query_scalar("SELECT id FROM model ORDER BY label LIMIT 1").fetch_one(&b.state.db).await.unwrap();
    let mid = mid.to_string();

    let r = b.multipart("POST", "/screens", &[("screen[label]", ""), ("screen[name]", "n"), ("screen[model_id]", &mid)], &[]).await;
    assert!(r.contains("must be filled"));
    let r = b.multipart("POST", "/screens", &[("screen[label]", "L"), ("screen[name]", "n"), ("screen[model_id]", &mid)], &[("screen[image]", "x.png", "image/png", b"not an image")]).await;
    assert!(r.contains("Invalid file type"), "{}", web_support::msgs(&r.body));

    let data = png();
    let r = b.multipart("POST", "/screens", &[("screen[label]", "Mine"), ("screen[name]", "mine"), ("screen[model_id]", &mid)], &[("screen[image]", "x.png", "image/png", &data)]).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.contains("Mine") && r.contains("8x4") && r.contains("mine.png"), "{}", web_support::msgs(&r.body));
    let r = b.multipart("POST", "/screens", &[("screen[label]", "Mine"), ("screen[name]", "mine"), ("screen[model_id]", &mid)], &[("screen[image]", "x.png", "image/png", &data)]).await;
    assert!(r.contains("Name must be unique"), "{}", web_support::msgs(&r.body));

    let id: i64 = sqlx::query_scalar("SELECT id FROM screen WHERE name='mine'").fetch_one(&b.state.db).await.unwrap();
    let r = b.get(&format!("/screens/{id}")).await;
    assert!(r.contains("image/png") && r.contains("Mine Screen"));
    assert!(b.get(&format!("/screens/{id}/edit")).await.contains("Edit Screen"));
    let r = b.multipart("PUT", &format!("/screens/{id}"), &[("screen[label]", "Mine 2"), ("screen[name]", "mine"), ("screen[model_id]", &mid)], &[]).await;
    assert_eq!(r.location(), format!("/screens/{id}"));
    assert!(b.get("/screens?query=mine%202").await.contains("Mine 2"));
    let r = b.delete(&format!("/screens/{id}")).await;
    assert_eq!((r.status, r.body.as_str()), (StatusCode::OK, ""));
    assert_eq!(b.get(&format!("/screens/{id}")).await.status, StatusCode::NOT_FOUND);
}
