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

fn plugin_zip(settings: &str, full: &str) -> Vec<u8> {
    use std::io::Write;
    let mut buf = std::io::Cursor::new(vec![]);
    let mut z = zip::ZipWriter::new(&mut buf);
    let o = zip::write::SimpleFileOptions::default();
    for (n, b) in [("p/settings.yml", settings), ("p/full.liquid", full)] {
        z.start_file(n, o).unwrap();
        z.write_all(b.as_bytes()).unwrap();
    }
    z.finish().unwrap();
    buf.into_inner()
}

const F1: &str = "name: Upd\nstrategy: static\ncustom_fields:\n  - keyname: a\n    default: x\n";
const F2: &str = "name: Upd\nstrategy: static\ncustom_fields:\n  - keyname: a\n    default: x\n  - keyname: b\n    default: y\n";
const F3: &str = "name: Upd\nstrategy: static\ncustom_fields:\n  - keyname: a\n    default: x\n  - keyname: c\n    default: z\n";

fn ver(settings: &str, full: &str) -> String {
    trmnl_byos::extensions::catalog::version(&[("settings.yml".to_owned(), settings.as_bytes().to_vec()), ("full.liquid".to_owned(), full.as_bytes().to_vec())])
}

#[tokio::test]
async fn catalog_update() {
    use std::sync::{Arc, Mutex};
    let zip = Arc::new(Mutex::new((plugin_zip(F1, "v1"), 0u64)));
    let z = zip.clone();
    let base = serve(Router::new().route(
        "/z.zip",
        get(move || {
            let z = z.clone();
            async move {
                let (bytes, delay) = z.lock().unwrap().clone();
                tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                bytes
            }
        }),
    ))
    .await;
    let yaml = format!("upd:\n  name: Upd\n  byos: {{byos_rs: {{compatibility: true}}}}\n  trmnlp: {{zip_url: '{base}/z.zip'}}\n");
    let cat = serve(Router::new().route("/c.yaml", get(move || async move { yaml.clone() }))).await;
    let mut b = Browser::logged_in_with(|c| c.catalog_url = format!("{cat}/c.yaml")).await;
    b.post("/extensions/catalog", &[("id", "upd")]).await;
    let db = b.state.db.clone();
    let id: i64 = sqlx::query_scalar("SELECT id FROM extension WHERE catalog_id = 'upd'").fetch_one(&db).await.unwrap();
    assert!(b.get("/extensions/catalog").await.contains(&format!("/extensions/{id}/catalog_update")));
    sqlx::query(r#"UPDATE extension SET data = '{"values":{"a":"mine"}}' WHERE id = ?"#).bind(id).execute(&db).await.unwrap();
    let url = format!("/extensions/{id}/catalog_update");
    let tpl = || sqlx::query_scalar::<_, String>("SELECT template FROM extension WHERE id = ?").bind(id).fetch_one(&db);

    b.post(&url, &[]).await;
    assert!(b.get("/extensions/catalog").await.contains("already up to date"));

    // field change: warn with a real form bound to the shown versions
    zip.lock().unwrap().0 = plugin_zip(F2, "v2");
    let (v1, v2) = (ver(F1, "v1"), ver(F2, "v2"));
    let page = b.post(&url, &[]).await;
    assert!(page.contains("Settings fields changed") && page.contains("Added: b"));
    assert!(page.contains(r#"<form action="/extensions/"#) && page.contains(&format!(r#"value="{v2}""#)) && !page.contains("&lt;form"));
    assert_eq!(tpl().await.unwrap(), "v1");

    // upstream changed again between warn and confirm: the old confirmation is void
    zip.lock().unwrap().0 = plugin_zip(F3, "v3");
    let page = b.post(&url, &[("confirm", &v2), ("from", &v1)]).await;
    assert!(page.contains("Added: c") && page.contains("Update anyway"));
    assert_eq!(tpl().await.unwrap(), "v1");
    assert!(b.post(&url, &[("confirm", "1")]).await.contains("Update anyway"));

    zip.lock().unwrap().0 = plugin_zip(F2, "v2");
    b.post(&url, &[("confirm", &v2), ("from", &v1)]).await;
    assert!(b.get("/extensions/catalog").await.contains("Extension updated!"));
    assert_eq!(tpl().await.unwrap(), "v2");
    let data: String = sqlx::query_scalar("SELECT data FROM extension WHERE id = ?").bind(id).fetch_one(&db).await.unwrap();
    assert!(data.contains(r#""a":"mine""#) && data.contains(r#""b":"y""#));
    let snap: String = sqlx::query_scalar("SELECT snapshot FROM extension_backup WHERE extension_id = ?").bind(id).fetch_one(&db).await.unwrap();
    assert!(snap.contains(r#""template":"v1""#));

    // edit saved while the download is in flight is kept and backed up
    *zip.lock().unwrap() = (plugin_zip(F2, "v4"), 400);
    let edit = {
        let db = db.clone();
        async move {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            sqlx::query(r#"UPDATE extension SET data = '{"values":{"a":"edited","b":"y"}}' WHERE id = ?"#).bind(id).execute(&db).await.unwrap();
        }
    };
    let (r, _) = tokio::join!(b.post(&url, &[]), edit);
    assert_eq!(r.location(), "/extensions/catalog");
    assert_eq!(tpl().await.unwrap(), "v4");
    let data: String = sqlx::query_scalar("SELECT data FROM extension WHERE id = ?").bind(id).fetch_one(&db).await.unwrap();
    assert!(data.contains(r#""a":"edited""#));
    let snap: String = sqlx::query_scalar("SELECT snapshot FROM extension_backup WHERE extension_id = ? ORDER BY id DESC LIMIT 1").bind(id).fetch_one(&db).await.unwrap();
    assert!(snap.contains("edited") && snap.contains(r#""template":"v2""#));
}
