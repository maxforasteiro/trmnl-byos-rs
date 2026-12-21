mod web_support;

use axum::http::StatusCode;
use web_support::*;

async fn screen(b: &Browser, name: &str) -> i64 {
    let mid: i64 = sqlx::query_scalar("SELECT id FROM model ORDER BY label LIMIT 1").fetch_one(&b.state.db).await.unwrap();
    sqlx::query_scalar("INSERT INTO screen (model_id, label, name) VALUES (?, ?, ?) RETURNING id").bind(mid).bind(name.to_uppercase()).bind(name).fetch_one(&b.state.db).await.unwrap()
}

#[tokio::test]
async fn playlists_flow() {
    let mut b = Browser::logged_in().await;
    assert!(b.get("/playlists").await.contains("No playlists found."));
    assert!(b.get("/playlists/new").await.contains("Automatically advance screen"));
    let r = b.post("/playlists", &[("playlist[label]", ""), ("playlist[name]", "p"), ("playlist[mode]", "automatic")]).await;
    assert!(r.contains("must be filled"));
    let r = b.htmx_post("/playlists", &[("playlist[label]", "Main"), ("playlist[name]", "main"), ("playlist[mode]", "manual")]).await;
    assert!(r.body.starts_with("<title>Playlists | Terminus</title>") && r.contains("Main") && r.contains("Manual"));
    let r = b.post("/playlists", &[("playlist[label]", "Main"), ("playlist[name]", "main"), ("playlist[mode]", "manual")]).await;
    assert!(r.contains("Name must be unique") || r.contains("must be unique"), "{}", msgs(&r.body));
    let pid: i64 = sqlx::query_scalar("SELECT id FROM playlist WHERE name='main'").fetch_one(&b.state.db).await.unwrap();

    // items
    let (s1, s2) = (screen(&b, "one").await, screen(&b, "two").await);
    let r = b.get(&format!("/playlists/{pid}/items/new")).await;
    assert!(r.contains("playlist_item[screen_id]") && r.contains("data-remove"));
    let r = b.htmx_post(&format!("/playlists/{pid}/items"), &[("playlist_item[screen_id]", &s1.to_string())]).await;
    assert!(r.contains(r#"<div class="item">"#));
    b.post(&format!("/playlists/{pid}/items"), &[("playlist_item[screen_id]", &s2.to_string())]).await;
    let positions: Vec<i64> = sqlx::query_scalar("SELECT position FROM playlist_item ORDER BY position").fetch_all(&b.state.db).await.unwrap();
    assert_eq!(positions, vec![1, 2]);
    let cur: Option<i64> = sqlx::query_scalar("SELECT current_item_id FROM playlist WHERE id = ?").bind(pid).fetch_one(&b.state.db).await.unwrap();
    assert!(cur.is_some());
    assert!(b.get(&format!("/playlists/{pid}/items")).await.contains("Add Item"));
    let item: i64 = sqlx::query_scalar("SELECT id FROM playlist_item ORDER BY position LIMIT 1").fetch_one(&b.state.db).await.unwrap();
    assert!(b.get(&format!("/playlists/{pid}/items/{item}/edit")).await.contains("hx-put"));
    let r = b.put(&format!("/playlists/{pid}/items/{item}"), &[("playlist_item[screen_id]", &s2.to_string())]).await;
    assert!(r.contains("item"));
    assert!(b.get(&format!("/playlists/{pid}/items/{item}/edit")).await.contains("playlist_item[refresh_rate]"));
    async fn rate(pool: &sqlx::SqlitePool, item: i64) -> Option<i64> {
        sqlx::query_scalar("SELECT refresh_rate FROM playlist_item WHERE id = ?").bind(item).fetch_one(pool).await.unwrap()
    }
    assert_eq!(rate(&b.state.db, item).await, None);
    b.put(&format!("/playlists/{pid}/items/{item}"), &[("playlist_item[screen_id]", &s2.to_string()), ("playlist_item[refresh_rate]", "300")]).await;
    assert_eq!(rate(&b.state.db, item).await, Some(300));
    for (input, stored) in [("1", Some(30)), ("999999", Some(86400)), ("0", None), ("-5", None)] {
        b.put(&format!("/playlists/{pid}/items/{item}"), &[("playlist_item[screen_id]", &s2.to_string()), ("playlist_item[refresh_rate]", input)]).await;
        assert_eq!(rate(&b.state.db, item).await, stored, "{input}");
    }
    b.put(&format!("/playlists/{pid}/items/{item}"), &[("playlist_item[screen_id]", &s2.to_string()), ("playlist_item[refresh_rate]", "")]).await;
    assert_eq!(rate(&b.state.db, item).await, None);

    assert!(b.get(&format!("/playlists/{pid}")).await.contains("Current Screen"));
    assert!(b.get(&format!("/playlists/{pid}/edit")).await.contains(&format!("hx-get=\"/playlists/{pid}/items\"")));

    // slideshow is circular and touches manual playlists
    let r = b.get(&format!("/playlists/{pid}/screens/{s2}")).await;
    assert!(r.contains("2 of 2") || r.contains("1 of 2"));
    assert!(r.contains(r#"data-direction="forward""#) && r.contains("BracketRight"));

    // mirror
    let did: i64 = sqlx::query_scalar("INSERT INTO device (label, mac_address, api_key, model_id) VALUES ('D', 'AA:BB:CC:DD:EE:01', 'k', (SELECT id FROM model LIMIT 1)) RETURNING id")
        .fetch_one(&b.state.db)
        .await
        .unwrap();
    assert!(b.get(&format!("/playlists/{pid}/mirror/edit")).await.contains("mirror[device_ids][]"));
    let r = b.htmx_put(&format!("/playlists/{pid}/mirror"), &[("mirror[device_ids][]", &did.to_string())]).await;
    assert_eq!(r.headers.get("hx-push-url").unwrap(), &format!("/playlists/{pid}"));
    let dp: Option<i64> = sqlx::query_scalar("SELECT playlist_id FROM device WHERE id = ?").bind(did).fetch_one(&b.state.db).await.unwrap();
    assert_eq!(dp, Some(pid));
    b.put(&format!("/playlists/{pid}/mirror"), &[]).await;
    let dp: Option<i64> = sqlx::query_scalar("SELECT playlist_id FROM device WHERE id = ?").bind(did).fetch_one(&b.state.db).await.unwrap();
    assert_eq!(dp, None);

    // clone
    assert!(b.get(&format!("/playlists/{pid}/clone/new")).await.contains("Main Clone"));
    let r = b.post(&format!("/playlists/{pid}/clone"), &[("playlist[label]", "Main"), ("playlist[name]", "main"), ("playlist[mode]", "manual")]).await;
    assert!(r.contains("must be unique"));
    let r = b.post(&format!("/playlists/{pid}/clone"), &[("playlist[label]", "Copy"), ("playlist[name]", "copy"), ("playlist[mode]", "manual")]).await;
    assert_eq!(r.location(), "/playlists");
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM playlist_item WHERE playlist_id = (SELECT id FROM playlist WHERE name='copy')").fetch_one(&b.state.db).await.unwrap();
    assert_eq!(n, 2);

    // clone keeps the per-item play duration
    sqlx::query("UPDATE playlist_item SET refresh_rate = 120 WHERE playlist_id = ?").bind(pid).execute(&b.state.db).await.unwrap();
    b.post(&format!("/playlists/{pid}/clone"), &[("playlist[label]", "Rate"), ("playlist[name]", "rate_copy"), ("playlist[mode]", "manual")]).await;
    let rates: Vec<Option<i64>> =
        sqlx::query_scalar("SELECT refresh_rate FROM playlist_item WHERE playlist_id = (SELECT id FROM playlist WHERE name = 'rate_copy')").fetch_all(&b.state.db).await.unwrap();
    assert!(!rates.is_empty() && rates.iter().all(|r| *r == Some(120)), "{rates:?}");

    // clone keeps item schedule
    sqlx::query("UPDATE playlist_item SET repeat_type='week', repeat_interval=2, repeat_days='[1,3]', start_at='2030-01-02 03:04:05', text_scale_level='large' WHERE id = ?")
        .bind(item)
        .execute(&b.state.db)
        .await
        .unwrap();
    b.post(&format!("/playlists/{pid}/clone"), &[("playlist[label]", "Copy2"), ("playlist[name]", "copy2"), ("playlist[mode]", "manual")]).await;
    let (rt, ri, rd, st, tl): (String, i64, String, String, String) = sqlx::query_as("SELECT repeat_type, repeat_interval, repeat_days, start_at, text_scale_level FROM playlist_item WHERE playlist_id = (SELECT id FROM playlist WHERE name='copy2') AND text_scale_level IS NOT NULL").fetch_one(&b.state.db).await.unwrap();
    assert_eq!((rt.as_str(), ri, rd.as_str(), tl.as_str()), ("week", 2, "[1,3]", "large"));
    assert!(st.starts_with("2030-01-02"), "{st}");
    sqlx::query("UPDATE playlist_item SET stop_at='2030-02-03 04:05:06', hidden_at='2030-03-04 05:06:07' WHERE id = ?").bind(item).execute(&b.state.db).await.unwrap();
    b.post(&format!("/playlists/{pid}/clone"), &[("playlist[label]", "Copy4"), ("playlist[name]", "copy4"), ("playlist[mode]", "manual")]).await;
    let q = "SELECT CAST(start_at AS TEXT), CAST(stop_at AS TEXT), CAST(hidden_at AS TEXT) FROM playlist_item WHERE ";
    let orig: (String, String, String) = sqlx::query_as(&format!("{q}id = ?")).bind(item).fetch_one(&b.state.db).await.unwrap();
    let copy: (String, String, String) = sqlx::query_as(&format!("{q}stop_at IS NOT NULL AND playlist_id = (SELECT id FROM playlist WHERE name='copy4')")).fetch_one(&b.state.db).await.unwrap();
    assert_eq!(orig, copy);

    // clone gives mashup items their own screen
    let ms = screen(&b, "mash").await;
    sqlx::query("INSERT INTO playlist_item (playlist_id, screen_id, position, mashup) VALUES (?, ?, 9, '{\"layout\":\"full\",\"extension_ids\":[1],\"name\":\"m\"}')")
        .bind(pid)
        .bind(ms)
        .execute(&b.state.db)
        .await
        .unwrap();
    b.post(&format!("/playlists/{pid}/clone"), &[("playlist[label]", "Copy3"), ("playlist[name]", "copy3"), ("playlist[mode]", "manual")]).await;
    let (cs, cn): (i64, String) =
        sqlx::query_as("SELECT screen_id, (SELECT name FROM screen WHERE id = screen_id) FROM playlist_item WHERE mashup IS NOT NULL AND playlist_id = (SELECT id FROM playlist WHERE name='copy3')")
            .fetch_one(&b.state.db)
            .await
            .unwrap();
    assert_ne!(cs, ms);
    assert!(cn.starts_with("mashup-"), "{cn}");

    let r = b.delete(&format!("/playlists/{pid}/items/{item}")).await;
    assert_eq!((r.status, r.body.as_str()), (StatusCode::OK, ""));
    let r = b.delete(&format!("/playlists/{pid}")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(b.get(&format!("/playlists/{pid}")).await.status, StatusCode::NOT_FOUND);
    let copy: i64 = sqlx::query_scalar("SELECT id FROM playlist WHERE name='copy'").fetch_one(&b.state.db).await.unwrap();
    assert!(b.get(&format!("/playlists/{copy}/screens")).await.contains("htmx-slide"));
}

#[tokio::test]
async fn clone_copies_mashup_image_and_cleans_up_on_failure() {
    let mut b = Browser::logged_in().await;
    let root = b.state.config.public_root.clone();
    let uploads = || std::fs::read_dir(root.join("uploads")).map(|d| d.filter_map(|e| e.ok()).filter(|e| e.path().is_file()).count()).unwrap_or(0);
    b.htmx_post("/playlists", &[("playlist[label]", "Main"), ("playlist[name]", "main"), ("playlist[mode]", "manual")]).await;
    let pid: i64 = sqlx::query_scalar("SELECT id FROM playlist WHERE name='main'").fetch_one(&b.state.db).await.unwrap();
    let mid: i64 = sqlx::query_scalar("SELECT id FROM model ORDER BY label LIMIT 1").fetch_one(&b.state.db).await.unwrap();
    let mashup = r#"{"layout":"full","extension_ids":[1],"name":"m"}"#;
    let db = b.state.db.clone();
    let add = |sid: i64, pos: i64| sqlx::query("INSERT INTO playlist_item (playlist_id, screen_id, position, mashup) VALUES (?, ?, ?, ?)").bind(pid).bind(sid).bind(pos).bind(mashup).execute(&db);

    let id = trmnl_byos::render::storage::put(&root, b"png-bytes", "png").unwrap();
    let data = format!(r#"{{"id":"{id}","storage":"store","metadata":{{"filename":"a.png"}}}}"#);
    let s1: i64 = sqlx::query_scalar("INSERT INTO screen (model_id, label, name, image_data) VALUES (?, 'A', 'a', ?) RETURNING id").bind(mid).bind(data).fetch_one(&b.state.db).await.unwrap();
    add(s1, 1).await.unwrap();
    let before = uploads();
    b.post(&format!("/playlists/{pid}/clone"), &[("playlist[label]", "C"), ("playlist[name]", "c"), ("playlist[mode]", "manual")]).await;
    let cloned: String =
        sqlx::query_scalar("SELECT json_extract(image_data, '$.id') FROM screen WHERE id = (SELECT screen_id FROM playlist_item WHERE playlist_id = (SELECT id FROM playlist WHERE name='c'))")
            .fetch_one(&b.state.db)
            .await
            .unwrap();
    assert_ne!(cloned, id);
    assert_eq!(std::fs::read(root.join("uploads").join(&cloned)).unwrap(), b"png-bytes");
    assert_eq!(uploads(), before + 1);

    // second item references a missing file: clone fails, no new files remain
    let missing = format!("{}.png", "0".repeat(32));
    let data = format!(r#"{{"id":"{missing}","storage":"store","metadata":{{"filename":"b.png"}}}}"#);
    let s2: i64 = sqlx::query_scalar("INSERT INTO screen (model_id, label, name, image_data) VALUES (?, 'B', 'b', ?) RETURNING id").bind(mid).bind(data).fetch_one(&b.state.db).await.unwrap();
    add(s2, 2).await.unwrap();
    let before = uploads();
    b.post(&format!("/playlists/{pid}/clone"), &[("playlist[label]", "D"), ("playlist[name]", "d"), ("playlist[mode]", "manual")]).await;
    assert_eq!(uploads(), before);
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM playlist WHERE name='d'").fetch_one(&b.state.db).await.unwrap();
    assert_eq!(n, 0);
}

#[tokio::test]
async fn playlists_reorder() {
    let mut b = Browser::logged_in().await;
    for n in ["a", "b", "c"] {
        b.post("/playlists", &[("playlist[label]", n), ("playlist[name]", n), ("playlist[mode]", "manual")]).await;
    }
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM playlist ORDER BY id").fetch_all(&b.state.db).await.unwrap();
    let body = b.get("/playlists").await.body;
    assert!(body.contains("/playlists/reorder"));
    let (x, y, z) = (ids[0].to_string(), ids[1].to_string(), ids[2].to_string());
    b.post("/playlists/reorder", &[("ids[]", &z), ("ids[]", &x), ("ids[]", &y)]).await;
    let labels: Vec<String> = trmnl_byos::models::playlist::Playlist::all(&b.state.db).await.unwrap().into_iter().map(|p| p.label).collect();
    assert_eq!(labels, ["c", "a", "b"]);
    b.post("/playlists", &[("playlist[label]", "d"), ("playlist[name]", "d"), ("playlist[mode]", "manual")]).await;
    let labels: Vec<String> = trmnl_byos::models::playlist::Playlist::all(&b.state.db).await.unwrap().into_iter().map(|p| p.label).collect();
    assert_eq!(labels, ["c", "a", "b", "d"]);
}

#[tokio::test]
async fn playlists_reorder_validation() {
    let mut b = Browser::logged_in().await;
    for n in ["a", "b"] {
        b.post("/playlists", &[("playlist[label]", n), ("playlist[name]", n), ("playlist[mode]", "manual")]).await;
    }
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM playlist ORDER BY id").fetch_all(&b.state.db).await.unwrap();
    let (x, y) = (ids[0].to_string(), ids[1].to_string());
    let r = b.post("/playlists/reorder", &[("ids[]", &x), ("ids[]", &x)]).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let many: Vec<String> = (1..=501).map(|i| i.to_string()).collect();
    let fields: Vec<(&str, &str)> = many.iter().map(|v| ("ids[]", v.as_str())).collect();
    assert_eq!(b.post("/playlists/reorder", &fields).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    b.post("/playlists/reorder", &[("ids[]", "99999"), ("ids[]", &y), ("ids[]", &x)]).await;
    let pos: Vec<(i64, i64)> = sqlx::query_as("SELECT id, position FROM playlist ORDER BY position").fetch_all(&b.state.db).await.unwrap();
    assert_eq!(pos, [(ids[1], 1), (ids[0], 2)]);
}

#[tokio::test]
async fn playlists_reorder_script_and_header_csrf() {
    let mut b = Browser::logged_in().await;
    b.post("/playlists", &[("playlist[label]", "a"), ("playlist[name]", "a"), ("playlist[mode]", "manual")]).await;
    let body = b.get("/playlists").await.body;
    assert!(body.contains("'X-CSRF-Token':window.reorderToken") && body.contains(&format!("window.reorderToken=\"{}\"", b.csrf)), "{body}");
    let id: i64 = sqlx::query_scalar("SELECT id FROM playlist").fetch_one(&b.state.db).await.unwrap();
    let csrf = b.csrf.clone();
    let r = b.request("POST", "/playlists/reorder", &[("x-csrf-token", &csrf)], Some("application/x-www-form-urlencoded".into()), format!("ids[]={id}").into_bytes()).await;
    assert_eq!(r.status, StatusCode::OK);
    let r = b.request("POST", "/playlists/reorder", &[], Some("application/x-www-form-urlencoded".into()), format!("ids[]={id}").into_bytes()).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn playlists_reorder_script_uses_delegation() {
    let mut b = Browser::logged_in().await;
    b.post("/playlists", &[("playlist[label]", "a"), ("playlist[name]", "a"), ("playlist[mode]", "manual")]).await;
    for body in [b.get("/playlists").await.body, b.get("/playlists?query=zzz").await.body] {
        assert!(body.contains("document.addEventListener('dragstart'") && body.contains("document.addEventListener('dragover'"), "{body}");
        assert!(body.contains("setData('text/plain'") && body.contains("effectAllowed='move'") && body.contains("compareDocumentPosition(l)&4") && !body.contains("clientY"));
        assert!(!body.contains(".ondragstart") && !body.contains("querySelectorAll('li')"));
        assert!(body.contains("'X-CSRF-Token':window.reorderToken") && body.contains(&format!("window.reorderToken=\"{}\"", b.csrf)));
    }
}
