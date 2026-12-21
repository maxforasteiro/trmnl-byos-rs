mod common;

use axum::http::StatusCode;
use common::*;
use serde_json::json;
use trmnl_byos::{
    error::AppError,
    jobs,
    models::{attrs, device::Device, model::Model, palette::Palette, playlist::Playlist, playlist_item::PlaylistItem, screen::Screen, user::User, user_status::UserStatus},
};

#[tokio::test]
async fn up_responds() {
    let t = TestApp::new().await;
    let res = t.get("/up").await;
    assert_status(&res, StatusCode::OK);
    let body = body_string(res).await;
    assert!(body.contains("<title>Health | Terminus</title>") && body.contains("background-color: green"));
}

#[tokio::test]
async fn schema_has_every_table_and_user_status_seed() {
    let t = TestApp::new().await;
    let tables: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '\\_%' ESCAPE '\\' AND name NOT LIKE 'sqlite_%'").fetch_all(t.pool()).await.unwrap();
    for name in [
        "account",
        "device",
        "device_log",
        "device_sensor",
        "extension",
        "extension_device",
        "extension_exchange",
        "extension_model",
        "firmware",
        "firmware_model",
        "job",
        "membership",
        "model",
        "model_palette",
        "palette",
        "playlist",
        "playlist_item",
        "schedule",
        "screen",
        "screen_template",
        "user",
        "user_active_session_key",
        "user_authentication_audit_log",
        "user_jwt_refresh_key",
        "user_password_hash",
        "user_recovery_code",
        "user_remember_key",
        "user_status",
    ] {
        assert!(tables.iter().any(|t| t == name), "missing table {name}");
    }
    let names: Vec<String> = UserStatus::all(t.pool()).await.unwrap().into_iter().map(|s| s.name).collect();
    assert_eq!(names, ["Unverified", "Verified", "Closed"]);
}

#[tokio::test]
async fn seed_is_idempotent_and_links_palettes() {
    let t = TestApp::seeded().await;
    trmnl_byos::db::seed_embedded(t.pool()).await.unwrap();
    assert_eq!(Palette::all(t.pool()).await.unwrap().len(), 12);
    let v2 = Model::find_by(t.pool(), &attrs(json!({ "name": "v2" }))).await.unwrap().unwrap();
    assert_eq!(v2.width, 1872);
    let mut conn = t.pool().acquire().await.unwrap();
    assert_eq!(v2.palettes(&mut conn).await.unwrap().len(), 3);
    assert_eq!(v2.default_palette(&mut conn).await.unwrap().unwrap().name, "gray-16");
    assert!(v2.css_variables().contains(&"--screen-w: 1040px;".to_string()));
}

#[tokio::test]
async fn crud_search_and_updated_at() {
    let t = TestApp::seeded().await;
    let model = Model::find_by(t.pool(), &attrs(json!({ "name": "og_png" }))).await.unwrap().unwrap();
    let mut a = Device::defaults(model.id);
    a.insert("label".into(), json!("Kitchen_1"));
    let d = Device::create(t.pool(), &a).await.unwrap();
    assert_eq!(Device::search(t.pool(), "label", "kitchen_").await.unwrap().len(), 1);
    assert_eq!(Device::search(t.pool(), "label", "kitchenx").await.unwrap().len(), 0);
    assert!(Device::search(t.pool(), "nope; drop table", "x").await.is_err());
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let u = Device::update(t.pool(), d.id, &attrs(json!({ "charging": true }))).await.unwrap().unwrap();
    assert!(u.charging && u.updated_at > d.updated_at);
    assert!(Device::delete(t.pool(), d.id).await.unwrap());
    assert!(Device::find(t.pool(), d.id).await.unwrap().is_none());
}

#[tokio::test]
async fn db_errors_map_to_problem_details() {
    let t = TestApp::seeded().await;
    let dup = attrs(json!({ "name": "bw", "label": "x" }));
    let err = Palette::create(t.pool(), &dup).await.unwrap_err();
    let p = AppError::from_db(err, Some(&dup)).problem;
    assert_eq!((p.status, p.type_.as_str()), (409, "/problem_details#duplicate_value"));
    assert_eq!(p.detail.unwrap(), "Name must be unique. Please use a value other than \"bw\".");

    let bad = attrs(json!({ "name": "p", "label": "p", "kind": "weird" }));
    let p = AppError::from_db(Palette::create(t.pool(), &bad).await.unwrap_err(), Some(&bad)).problem;
    assert_eq!((p.status, p.type_.as_str()), (422, "/problem_details#invalid_enum"));
    assert_eq!(p.detail.unwrap(), "Invalid value for kind: \"weird\". Use: trmnl, or terminus.");

    let fk = attrs(json!({ "model_id": 9999 }));
    let p = AppError::from_db(Device::create(t.pool(), &fk).await.unwrap_err(), Some(&fk)).problem;
    assert_eq!((p.status, p.type_.as_str()), (422, "/problem_details#invalid_foreign_key"));
}

#[tokio::test]
async fn playlist_rotation_and_items() {
    let t = TestApp::seeded().await;
    let model = Model::find_by(t.pool(), &attrs(json!({ "name": "og_png" }))).await.unwrap().unwrap();
    let mut screens = vec![];
    for n in ["a", "b", "c"] {
        let mut conn = t.pool().acquire().await.unwrap();
        screens.push(Screen::upsert(&mut conn, model.id, n, &attrs(json!({ "label": n }))).await.unwrap().id);
    }
    let pl = Playlist::create_with_items(t.pool(), &attrs(json!({ "name": "p", "label": "P" })), &screens).await.unwrap();
    let items = pl.items(t.pool()).await.unwrap();
    assert_eq!(items.iter().map(|i| i.position).collect::<Vec<_>>(), [1, 2, 3]);
    assert_eq!(pl.current_item_id, Some(items[0].id));

    {
        // The in-memory test pool has ONE connection: never hold one while using the pool.
        let mut conn = t.pool().acquire().await.unwrap();
        assert_eq!(PlaylistItem::subsequent(&mut conn, pl.id, 3).await.unwrap().unwrap().position, 1);
        assert_eq!(PlaylistItem::previous(&mut conn, pl.id, 1).await.unwrap().unwrap().position, 3);
    }
    let extra = PlaylistItem::create_with_position(t.pool(), pl.id, 1, &attrs(json!({ "screen_id": screens[0] }))).await.unwrap();
    assert_eq!(extra.position, 4);

    let pl = Playlist::update_with_items(t.pool(), pl.id, &attrs(json!({})), Some(&screens[..2])).await.unwrap().unwrap();
    assert_eq!(pl.current_item_id, None);
    assert_eq!(pl.items(t.pool()).await.unwrap().len(), 2);
}

#[tokio::test]
async fn user_registration_rules() {
    let t = TestApp::new().await;
    let h = trmnl_byos::auth::hash_password_with_cost("pw", 4).unwrap();
    let first = User::register(t.pool(), &attrs(json!({ "email": "A@x.io" })), &h).await.unwrap();
    let second = User::register(t.pool(), &attrs(json!({ "email": "b@x.io" })), &h).await.unwrap();
    assert!(first.verified() && !second.verified());
    assert!(User::register(t.pool(), &attrs(json!({ "email": "a@X.io" })), &h).await.is_err(), "email unique case-insensitively");
    assert!(User::register(t.pool(), &attrs(json!({ "email": "nope" })), &h).await.is_err());
}

#[tokio::test]
async fn job_queue_claims_retries_and_completes() {
    let t = TestApp::new().await;
    let q = &t.state.jobs;
    q.enqueue("sync_sensor", json!([])).await.unwrap();
    q.enqueue_in("sync_font", json!([]), std::time::Duration::from_secs(3600)).await.unwrap();
    assert!(jobs::queue::work_once(&t.state).await.unwrap());
    assert!(!jobs::queue::work_once(&t.state).await.unwrap(), "delayed job is not due");
    assert_eq!(q.count("ready").await.unwrap(), 1);

    q.enqueue("bogus", json!([])).await.unwrap();
    jobs::queue::work_once(&t.state).await.unwrap();
    let (state, attempts): (String, i64) = sqlx::query_as("SELECT state, attempts FROM job WHERE kind = 'bogus'").fetch_one(t.pool()).await.unwrap();
    assert_eq!((state.as_str(), attempts), ("ready", 1));
}

#[tokio::test]
async fn scheduler_boot_registers_builtin_and_extension_schedules() {
    let t = TestApp::new().await;
    models_extension(&t).await;
    jobs::scheduler::boot(&t.state).await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM schedule").fetch_one(t.pool()).await.unwrap();
    assert_eq!(n, 5);
    assert_eq!(t.state.jobs.count("ready").await.unwrap(), 4);
    let now = chrono::Utc::now();
    let fired = jobs::scheduler::tick(&t.state, now - chrono::Duration::minutes(2), now).await.unwrap();
    assert!(fired >= 1, "every-minute sensor schedule must fire");
}

async fn models_extension(t: &TestApp) {
    use trmnl_byos::models::extension::Extension;
    let e = Extension::create(t.pool(), &attrs(json!({ "name": "weather", "label": "Weather", "unit": "hour", "interval": 2 }))).await.unwrap();
    assert_eq!(e.to_cron().unwrap(), format!("{} */2 * * *", chrono::Timelike::minute(&e.start_at)));
}
