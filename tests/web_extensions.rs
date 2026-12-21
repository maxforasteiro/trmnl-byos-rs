mod web_support;

use axum::http::StatusCode;
use axum::{Json, Router, routing::get};
use serde_json::json;
use web_support::*;

fn form(extra: &[(&'static str, &'static str)]) -> Vec<(&'static str, &'static str)> {
    let mut f = vec![
        ("extension[label]", "Weather"),
        ("extension[name]", "weather"),
        ("extension[description]", ""),
        ("extension[mode]", "text"),
        ("extension[kind]", "poll"),
        ("extension[tags]", "a b"),
        ("extension[static_body]", ""),
        ("extension[template]", "<p>hi</p>"),
        ("extension[fields]", ""),
        ("extension[data]", "{\"a\":1}"),
        ("extension[start_at]", "2026-01-01T00:00"),
        ("extension[interval]", "1"),
        ("extension[unit]", "hour"),
        ("extension[last_day_of_month]", "0"),
        ("extension[days][]", "monday"),
    ];
    f.extend_from_slice(extra);
    f
}

#[tokio::test]
async fn extensions_flow() {
    let mut b = Browser::logged_in().await;
    assert!(b.get("/extensions").await.contains("No extensions found."));
    let r = b.get("/extensions/new").await;
    assert!(r.contains("New Extension") && r.contains("manage exchanges after this extension is created") && r.contains("Build Matrix"));

    let mut bad = form(&[]);
    bad[12].1 = "hour";
    bad[11].1 = "30";
    bad[8].1 = "not json";
    let r = b.post("/extensions", &bad).await;
    assert!(r.contains("invalid schedule for hour 30.") && r.contains("must be a JSON object"));

    let mid: i64 = sqlx::query_scalar("SELECT id FROM model ORDER BY label LIMIT 1").fetch_one(&b.state.db).await.unwrap();
    let mid = mid.to_string();
    let mut ok = form(&[]);
    ok.push(("model_ids[]", &mid));
    let r = b.post("/extensions", &ok).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.contains("Weather") && r.contains("<span>poll</span>"));
    let id: i64 = sqlx::query_scalar("SELECT id FROM extension WHERE name='weather'").fetch_one(&b.state.db).await.unwrap();
    let sched: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM schedule WHERE name = 'extension-weather'").fetch_one(&b.state.db).await.unwrap();
    assert_eq!(sched, 1);
    let r = b.post("/extensions", &ok).await;
    assert!(r.contains("must be unique"), "{}", msgs(&r.body));

    let r = b.get(&format!("/extensions/{id}/edit")).await;
    assert!(r.contains("Edit Extension") && r.contains("popover-preview") && r.contains("Build") && r.contains("sandbox=\"allow-scripts\""));
    assert!(r.contains(&format!("/extensions/{id}/sources")));
    let mut upd = form(&[]);
    upd[0].1 = "Weather 2";
    let r = b.put(&format!("/extensions/{id}"), &upd).await;
    assert_eq!(r.location(), format!("/extensions/{id}/edit"));
    assert!(b.get(&format!("/extensions/{id}/edit")).await.contains("Changes saved."));
    upd[11].1 = "99";
    let r = b.put(&format!("/extensions/{id}"), &upd).await;
    assert!(r.contains("Extension interval invalid schedule for hour 99."));

    // exchanges
    let r = b.get(&format!("/extensions/{id}/exchanges")).await;
    assert!(r.contains("No exchanges found."));
    assert!(b.get(&format!("/extensions/{id}/exchanges/new")).await.contains("Make a HTTP GET exchange."));
    let r = b.post(&format!("/extensions/{id}/exchanges"), &[("exchange[template]", ""), ("exchange[verb]", "get")]).await;
    assert!(r.contains("Exchange template must be filled."));
    let r = b.post(&format!("/extensions/{id}/exchanges"), &[("exchange[template]", "https://example.test/a"), ("exchange[verb]", "get"), ("exchange[headers]", "{}"), ("exchange[body]", "")]).await;
    assert_eq!(r.location(), format!("/extensions/{id}/exchanges"));
    let r = b.get(&format!("/extensions/{id}/exchanges")).await;
    assert!(r.contains("https://example.test/a") && r.contains("Success") && r.contains("curl"));
    let xid: i64 = sqlx::query_scalar("SELECT id FROM extension_exchange").fetch_one(&b.state.db).await.unwrap();
    assert!(b.get(&format!("/extensions/{id}/exchanges/{xid}/edit")).await.contains("Edit Exchange"));
    let r = b.get(&format!("/extensions/{id}/sources")).await;
    assert!(r.contains("extension_sources"));
    assert!(b.get(&format!("/extensions/{id}/sensors")).await.contains("&quot;sensors&quot;"));

    // build + preview + export + clone
    let r = b.htmx_post(&format!("/extensions/{id}/build"), &[]).await;
    assert_eq!(r.status, StatusCode::ACCEPTED);
    let jobs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM job WHERE kind='batch_extension'").fetch_one(&b.state.db).await.unwrap();
    assert_eq!(jobs, 1);
    let r = b.get(&format!("/extensions/{id}/preview?model_id={mid}")).await;
    assert!(r.headers.get("content-security-policy").unwrap().to_str().unwrap().ends_with("sandbox allow-scripts"));
    let did: i64 = sqlx::query_scalar("INSERT INTO device (label, mac_address, api_key, model_id, scale_level) VALUES ('Kitchen', 'AA:BB:CC:DD:EE:02', 'k2', ?, 'large') RETURNING id")
        .bind(mid.parse::<i64>().unwrap())
        .fetch_one(&b.state.db)
        .await
        .unwrap();
    sqlx::query("UPDATE extension SET template = '<div class=\"{{ extension.css_classes }}\">x</div>'").execute(&b.state.db).await.unwrap();
    let r = b.get(&format!("/extensions/{id}/preview?device_id={did}")).await;
    assert!(r.contains("screen--scale-large"), "{}", r.body);
    assert!(!b.get(&format!("/extensions/{id}/preview?model_id={mid}")).await.contains("screen--scale-"));
    let r = b.get(&format!("/extensions/{id}/edit")).await;
    assert!(r.contains("id=\"preview_device\"") && r.contains("Kitchen"));
    let (m2, n2, w2, h2): (i64, String, i64, i64) = sqlx::query_as("SELECT id, name, width, height FROM model WHERE id != ? AND name != (SELECT name FROM model WHERE id = ?) AND (width != (SELECT width FROM model WHERE id = ?) OR height != (SELECT height FROM model WHERE id = ?)) LIMIT 1")
        .bind(mid.parse::<i64>().unwrap())
        .bind(mid.parse::<i64>().unwrap())
        .bind(mid.parse::<i64>().unwrap())
        .bind(mid.parse::<i64>().unwrap())
        .fetch_one(&b.state.db)
        .await
        .unwrap();
    let did2: i64 = sqlx::query_scalar("INSERT INTO device (label, mac_address, api_key, model_id, scale_level) VALUES ('Hall', 'AA:BB:CC:DD:EE:03', 'k3', ?, NULL) RETURNING id")
        .bind(m2)
        .fetch_one(&b.state.db)
        .await
        .unwrap();
    let r = b.get(&format!("/extensions/{id}/preview?device_id={did2}")).await;
    assert!(r.contains(&format!("screen--{n2}")) && !r.contains("screen--scale-"), "{}", r.body);
    sqlx::query("UPDATE model SET rotation = 90 WHERE id = ?").bind(m2).execute(&b.state.db).await.unwrap();
    let r = b.get(&format!("/extensions/{id}/edit")).await;
    assert!(r.contains(&format!("<option value=\"{did2}\" data-w=\"{h2}\" data-h=\"{w2}\">Hall</option>")), "{}", r.body);
    sqlx::query("UPDATE model SET rotation = 0 WHERE id = ?").bind(m2).execute(&b.state.db).await.unwrap();
    let r = b.get(&format!("/extensions/{id}/edit")).await;
    assert!(r.contains(&format!("<option value=\"{did2}\" data-w=\"{w2}\" data-h=\"{h2}\">Hall</option>")), "{}", r.body);
    let r = b.get(&format!("/extensions/{id}/export")).await;
    assert_eq!(r.headers.get("content-type").unwrap(), "application/zip");
    assert!(b.get(&format!("/extensions/{id}/clone/new")).await.contains("weather_clone"));
    let r = b.post(&format!("/extensions/{id}/clone"), &form(&[])).await;
    assert!(r.contains("must be unique"));
    let mut c = form(&[]);
    c[0].1 = "Copy";
    c[1].1 = "copy";
    let r = b.post(&format!("/extensions/{id}/clone"), &c).await;
    assert_eq!(r.location(), "/extensions");
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM extension_exchange").fetch_one(&b.state.db).await.unwrap();
    assert_eq!(n, 2);

    let zip = trmnl_byos::web::archive::zip_files(&[("configuration.yml", b"version: 1.0.0\nlabel: Imp\nname: imp\nkind: static\n"), ("template.html.liquid", b"<b>x</b>")]).unwrap();
    let r = b.multipart("POST", "/extensions/import", &[], &[("extension[attachment]", "e.zip", "application/zip", &zip)]).await;
    assert_eq!(r.location(), "/extensions");
    assert!(b.get("/extensions").await.contains("Extension imported!"));

    let r = b.delete(&format!("/extensions/{id}")).await;
    assert_eq!((r.status, r.body.as_str()), (StatusCode::OK, ""));
    let sched: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM schedule WHERE name = 'extension-weather'").fetch_one(&b.state.db).await.unwrap();
    assert_eq!(sched, 0);
    assert_eq!(b.get(&format!("/extensions/{id}/edit")).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn gallery() {
    let zip = trmnl_byos::web::archive::zip_files(&[("settings.yml", b"name: Remote Cat\nstrategy: polling\npolling_url: https://example.test/cat\n"), ("full.liquid", b"<p>cat</p>")]).unwrap();
    let app = Router::new()
        .route(
            "/recipes.json",
            get(|| async { Json(json!({ "data": [{ "id": 7, "name": "Cat", "screenshot_url": "https://x.test/c.png", "stats": { "installs": 3, "forks": 1 } }], "next_page_url": "x" })) }),
        )
        .route(
            "/api/plugin_settings/7/archive",
            get(move || {
                let z = zip.clone();
                async move { z }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let mut b = Browser::logged_in_with(|c| c.trmnl_api_uri = base.clone()).await;
    let r = b.get("/extensions/gallery").await;
    assert!(r.contains("Cat") && r.contains("3 connections") && r.contains("1 fork") && r.contains("hx-trigger=\"revealed\""));
    let r = b.htmx_get("/extensions/gallery?query=cat").await;
    assert!(r.headers.get("hx-push-url").is_some() && r.body.starts_with("<title>"));
    let r = b.post("/extensions/gallery", &[("id", "7")]).await;
    assert_eq!(r.location(), "/extensions/gallery");
    let r = b.get("/extensions/gallery").await;
    assert!(r.contains("Extension imported!") && r.contains("/extensions/1/edit"));
    let kind: String = sqlx::query_scalar("SELECT kind FROM extension WHERE name = 'remote_cat'").fetch_one(&b.state.db).await.unwrap();
    assert_eq!(kind, "poll");

    let mut down = Browser::logged_in_with(|c| c.trmnl_api_uri = "http://127.0.0.1:1".into()).await;
    assert!(down.get("/extensions/gallery").await.contains("Unable to process TRMNL API."));
}
