mod web_support;

use web_support::*;

#[tokio::test]
async fn mashup_form_and_validation() {
    let mut b = Browser::logged_in().await;
    b.htmx_post("/playlists", &[("playlist[label]", "Main"), ("playlist[name]", "main"), ("playlist[mode]", "manual")]).await;
    let pid: i64 = sqlx::query_scalar("SELECT id FROM playlist WHERE name='main'").fetch_one(&b.state.db).await.unwrap();

    assert!(b.get(&format!("/playlists/{pid}/items/new")).await.contains(&format!("/playlists/{pid}/mashups/new")));
    let r = b.get(&format!("/playlists/{pid}/mashups/new")).await;
    for layout in ["full", "1Lx1R", "1Lx2R", "2Lx1R", "1Tx1B", "2Tx1B", "1Tx2B", "2x2"] {
        assert!(r.contains(&format!(r#"value="{layout}""#)), "{layout}");
    }
    assert!(r.contains("playlist_item[text_scale_level]") && r.contains("mashup[extension_ids][]") && r.contains("mashup[device_id]"));

    // too few slots chosen -> form again with message, nothing created
    let r = b.htmx_post(&format!("/playlists/{pid}/mashups"), &[("mashup[layout]", "1Lx1R"), ("mashup[extension_ids][]", ""), ("mashup[extension_ids][]", "")]).await;
    assert!(r.contains("needs 2 extension(s)"));
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM playlist_item").fetch_one(&b.state.db).await.unwrap();
    assert_eq!(n, 0);
}
