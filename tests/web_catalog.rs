mod web_support;

use axum::{Json, Router, extract::Query, routing::get};
use serde_json::json;
use std::collections::HashMap;
use web_support::*;

async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

#[tokio::test]
async fn community_catalog() {
    // monorepo-style archive: top-level dir + plugin dir
    let mut buf = std::io::Cursor::new(vec![]);
    {
        use std::io::Write;
        let mut z = zip::ZipWriter::new(&mut buf);
        let o = zip::write::SimpleFileOptions::default();
        for (n, b) in [
            ("repo-main/other/src/settings.yml", "name: Other\n"),
            ("repo-main/other/src/full.liquid", "O"),
            ("repo-main/mine/src/settings.yml", "name: Mine Cat\nstrategy: static\n"),
            ("repo-main/mine/src/full.liquid", "<p>mine</p>"),
        ] {
            z.start_file(n, o).unwrap();
            z.write_all(b.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }
    let zip = buf.into_inner();
    let app = Router::new().route(
        "/z.zip",
        get(move || {
            let z = zip.clone();
            async move { z }
        }),
    );
    let base = serve(app).await;
    let app2 = Router::new().route(
        "/catalog.yaml",
        get({
            let base = base.clone();
            move || {
                let base = base.clone();
                async move {
                    format!(
                        "mine:\n  name: Mine\n  author: {{name: Ann}}\n  license: MIT\n  author_bio: {{description: '<b>bio</b><script>alert(1)</script>'}}\n  byos: {{byos_rs: {{compatibility: true}}}}\n  trmnlp: {{zip_url: '{base}/z.zip', zip_entry_path: mine}}\nlaravel_only:\n  name: Laravel Plugin\n  byos: {{byos_laravel: {{compatibility: true, min_version: '99.0'}}}}\ntoo_new:\n  name: Too New\n  byos: {{byos_rs: {{compatibility: true, min_version: '99.0'}}}}\nhidden:\n  name: Hidden\n  byos: {{byos_laravel: {{compatibility: false}}}}\n"
                    )
                }
            }
        }),
    );
    let cat = serve(app2).await;

    let mut b = Browser::logged_in_with(|c| c.catalog_url = format!("{cat}/catalog.yaml")).await;
    let r = b.get("/extensions/catalog").await;
    assert!(r.contains("Mine") && r.contains("Laravel Plugin") && r.contains("<b>bio</b>"));
    assert!(!r.contains("Too New") && !r.contains("Hidden") && !r.contains("alert(1)"));
    assert!(!b.get("/extensions/catalog?query=zzz").await.contains("Laravel Plugin"));
    let r = b.post("/extensions/catalog", &[("id", "laravel_only")]).await;
    assert_eq!(r.location(), "/extensions/catalog");
    assert!(b.get("/extensions/catalog").await.contains("no download URL"));
    let r = b.post("/extensions/catalog", &[("id", "mine")]).await;
    assert_eq!(r.location(), "/extensions/catalog");
    assert!(b.get("/extensions/catalog").await.contains("Extension imported!"));
    let tpl: String = sqlx::query_scalar("SELECT template FROM extension WHERE name = 'mine_cat'").fetch_one(&b.state.db).await.unwrap();
    assert_eq!(tpl, "<p>mine</p>");

    let mut down = Browser::logged_in_with(|c| c.catalog_url = "http://127.0.0.1:1/c.yaml".into()).await;
    assert!(down.get("/extensions/catalog").await.contains("Unable to load catalog."));
}

#[tokio::test]
async fn gallery_sort_and_preview() {
    let app = Router::new()
        .route(
            "/recipes.json",
            get(|Query(q): Query<HashMap<String, String>>| async move {
                let sort = q.get("sort-by").cloned().unwrap_or_default();
                Json(json!({ "data": [{ "id": 7, "name": format!("Cat {sort}"), "screenshot_url": "https://x.test/c.png" }] }))
            }),
        )
        .route(
            "/recipes/7.json",
            get(|| async { Json(json!({ "data": { "id": 7, "name": "Cat One", "author_bio": { "description": "<i>by me</i><script>x</script>" }, "stats": { "installs": 2, "forks": 0 } } })) }),
        );
    let base = serve(app).await;
    let mut b = Browser::logged_in_with(|c| c.trmnl_api_uri = base.clone()).await;
    assert!(b.get("/extensions/gallery?sort=oldest").await.contains("Cat oldest"));
    assert!(b.get("/extensions/gallery?sort=bogus").await.contains("Cat newest"));
    assert!(b.get("/extensions/gallery").await.contains("sort=popularity"));
    let r = b.get("/extensions/gallery/7").await;
    assert!(r.contains("Cat One") && r.contains("<i>by me</i>") && r.contains("2 connections") && !r.contains("<script>x"));
    // single endpoint missing -> falls back to search
    let r = b.get("/extensions/gallery/8").await;
    assert_eq!(r.location(), "/extensions/gallery");
}
