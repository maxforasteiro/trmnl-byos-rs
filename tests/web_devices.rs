mod web_support;

use axum::http::StatusCode;
use web_support::*;

async fn og(b: &Browser) -> i64 {
    sqlx::query_scalar("SELECT id FROM model WHERE label = 'TRMNL OG (2-bit)'").fetch_one(&b.state.db).await.unwrap()
}

fn form<'a>(model: &'a str, mac: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![
        ("device[label]", "Kitchen"),
        ("device[model_id]", model),
        ("device[playlist_id]", ""),
        ("device[mac_address]", mac),
        ("device[api_key]", "KEY123"),
        ("device[refresh_rate]", "900"),
        ("device[image_timeout]", "0"),
        ("device[firmware_update]", "1"),
        ("device[firmware_reset]", "0"),
        ("device[display_compatibility]", "0"),
        ("device[display_profile]", "default"),
        ("device[command]", "screen_forward"),
        ("device[screen_duration]", "0"),
        ("device[touch_bar]", "tap"),
        ("device[sleep_start_at]", ""),
        ("device[sleep_stop_at]", ""),
    ]
}

#[tokio::test]
async fn devices_crud() {
    let mut b = Browser::logged_in().await;
    let mid = og(&b).await.to_string();
    assert!(b.get("/devices").await.contains("No devices found."));
    let r = b.get("/devices/new").await;
    assert!(r.contains("New Device") && r.contains("popover-api_key") && r.contains("Device ") && r.contains("selected"));

    let mut bad = form(&mid, "nope");
    bad[5].1 = "0";
    bad[14].1 = "20:00";
    let r = b.post("/devices", &bad).await;
    assert!(r.contains("must consists of six capitalized hexadecimal segments") && r.contains("must be greater than 0"));
    assert!(r.contains("must have corresponding stop time") && r.contains("must have corresponding start time") == false);

    let r = b.post("/devices", &form(&mid, "AA:BB:CC:DD:EE:FF")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.contains("Kitchen") && r.contains("bit-card device") && r.contains("Battery"));
    let (id, pid): (i64, Option<i64>) = sqlx::query_as("SELECT id, playlist_id FROM device").fetch_one(&b.state.db).await.unwrap();
    assert!(pid.is_some());
    let welcome: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM screen WHERE kind='welcome' AND device_id = ?").bind(id).fetch_one(&b.state.db).await.unwrap();
    assert_eq!(welcome, 1);
    // idempotent on MAC
    b.post("/devices", &form(&mid, "AA:BB:CC:DD:EE:FF")).await;
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM device").fetch_one(&b.state.db).await.unwrap(), 1);

    let r = b.get(&format!("/devices/{id}")).await;
    assert!(r.contains("Kitchen Device") && r.contains("bit-secret") && r.contains("Next Screen") && r.contains("popover-sleep_stop"));
    assert!(b.get(&format!("/devices/{id}/edit")).await.contains("Edit Device"));
    let mut upd = form(&mid, "AA:BB:CC:DD:EE:FF");
    upd[0].1 = "Kitchen 2";
    upd[11].1 = "pause";
    upd[14].1 = "20:00";
    upd[15].1 = "06:00";
    let r = b.htmx_put(&format!("/devices/{id}"), &upd).await;
    assert!(r.body.starts_with("<title>Kitchen 2 Device | Terminus</title>") && r.contains("08:00 PM") == false && r.contains("06:00 AM"), "{}", r.body);
    assert_eq!(b.get("/devices?query=kitchen").await.status, StatusCode::OK);

    // logs
    sqlx::query("INSERT INTO device_log (device_id, external_id, message, source_path, source_line, retry, wifi_signal, wifi_status, refresh_rate, sleep_duration, firmware_version, command, wake_reason, battery_voltage, free_heap_size, max_alloc_size, level) VALUES (?, 1, 'hello world', 'src/x.cpp', 10, 0, -50, 'connected', 900, 0, '1.0.0', 'screen_forward', 'timer', 4.0, 1, 1, 'warn')")
        .bind(id)
        .execute(&b.state.db)
        .await
        .unwrap();
    let r = b.get(&format!("/devices/{id}/logs")).await;
    assert!(r.contains("bit-pill-caution") && r.contains("hello world") && r.contains("Delete All"));
    assert!(b.get(&format!("/devices/{id}/logs?query=zzz")).await.contains("No logs found."));
    let r = b.get(&format!("/devices/{id}/logs/1")).await;
    assert!(r.contains("src/x.cpp:10") && r.contains("trmnl-firmware/blob/main/src/x.cpp#L10"));
    let r = b.delete(&format!("/bulk/devices/{id}/logs")).await;
    assert!(r.contains("No logs found."));

    // csv import
    let csv = "Label,Model Name,MAC Address,API Key,Refresh Rate\nImported,og_plus,11:22:33:44:55:66,K,100\nBad,nomodel,,,\n";
    let r = b.multipart("POST", "/bulk/devices/import", &[], &[("devices[attachment]", "d.csv", "text/csv", csv.as_bytes())]).await;
    assert_eq!(r.location(), "/devices");
    let r = b.get("/devices").await;
    assert!(r.contains("Unable to find model by name: &quot;nomodel&quot;.") && r.contains("Imported"), "{}", r.body);
    let r = b.multipart("POST", "/bulk/devices/import", &[], &[]).await;
    assert_eq!(r.location(), "/devices");

    let r = b.delete(&format!("/devices/{id}")).await;
    assert_eq!((r.status, r.body.as_str()), (StatusCode::OK, ""));
    assert_eq!(b.get(&format!("/devices/{id}")).await.status, StatusCode::NOT_FOUND);
    assert_eq!(b.get("/devices/x").await.status, StatusCode::UNPROCESSABLE_ENTITY);
}
