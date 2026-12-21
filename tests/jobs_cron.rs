use chrono::NaiveDate;
use serde_json::json;
use sqlx::types::Json;
use trmnl_byos::models::extension::Extension;

fn ext(unit: &str, interval: i64, days: &[&str], last: bool) -> Extension {
    let t = NaiveDate::from_ymd_opt(2025, 3, 4).unwrap().and_hms_opt(7, 15, 0).unwrap();
    Extension {
        id: 1,
        name: "n".into(),
        label: "L".into(),
        logo_data: Json(json!({})),
        description: None,
        kind: "poll".into(),
        tags: Json(vec![]),
        static_body: Json(json!({})),
        fields: Json(json!([])),
        template: None,
        data: Json(json!({})),
        interval,
        unit: unit.into(),
        days: Json(days.iter().map(|d| d.to_string()).collect()),
        last_day_of_month: last,
        start_at: t,
        mode: "light".into(),
        webhook_token: None,
        template_half_horizontal: None,
        template_half_vertical: None,
        template_quadrant: None,
        template_shared: None,
        transform_language: None,
        transform_code: None,
        catalog_id: None,
        catalog_version: None,
        honor_cache_headers: false,
        created_at: t,
        updated_at: t,
    }
}

#[test]
fn croner_parity() {
    let cron = |e: Extension| e.to_cron();
    assert_eq!(cron(ext("minute", 5, &[], false)).unwrap(), "*/5 * * * *");
    assert_eq!(cron(ext("hour", 2, &[], false)).unwrap(), "15 */2 * * *");
    assert_eq!(cron(ext("day", 3, &[], false)).unwrap(), "15 7 */3 * *");
    assert_eq!(cron(ext("week", 1, &["monday", "friday"], false)).unwrap(), "15 7 * * 1,5");
    assert_eq!(cron(ext("week", 9, &[], false)).unwrap(), "15 7 * * 0");
    assert_eq!(cron(ext("month", 2, &[], false)).unwrap(), "15 7 * */2 *");
    assert_eq!(cron(ext("month", 1, &[], true)).unwrap(), "15 7 L */1 *");
    assert_eq!(cron(ext("none", 1, &[], false)), None);
}

#[test]
fn generated_crons_parse() {
    use std::str::FromStr;
    for (u, last) in [("minute", false), ("hour", false), ("day", false), ("week", false), ("month", false), ("month", true)] {
        let c = ext(u, 2, &["sunday"], last).to_cron().unwrap();
        croner::Cron::from_str(&c).unwrap_or_else(|e| panic!("{c}: {e}"));
    }
}
