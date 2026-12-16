mod web_support;

use serde_json::{Value, json};
use trmnl_byos::{
    extensions::{exchange, fetch, recipes},
    models::extension::Extension,
    render::{liquid, sanitize::sanitize},
};
use web_support::*;

const NAMES: [&str; 8] = ["train-oebb", "weather-met-no", "zen-quotes", "day-in-history", "home-assistant", "sunrise-sunset", "pollen-eu", "holidays-ical"];

fn fixture(name: &str) -> Value {
    match name {
        "train-oebb" => json!({"departures": [
            {"scheduledTime": "2026-01-01T10:00:00+01:00", "time": "2026-01-01T10:05:00+01:00", "isCancelled": false, "train": "RJX 63", "destination": "Salzburg", "platform": "2"},
            {"scheduledTime": "2026-01-01T10:10:00+01:00", "time": "2026-01-01T10:10:00+01:00", "isCancelled": true, "train": "S1", "destination": "Gänserndorf", "platform": "1"}]}),
        "weather-met-no" => {
            json!({"properties": {"timeseries": [{"data": {"instant": {"details": {"air_temperature": 12.3, "wind_speed": 4.1, "relative_humidity": 70}}, "next_1_hours": {"summary": {"symbol_code": "partlycloudy_day"}}}}]}})
        }
        "zen-quotes" => json!([{"q": "Be here now.", "a": "Ram Dass"}]),
        "day-in-history" => {
            json!({"metadata": {"events": [0], "births": [0], "deaths": [], "current_date": "Jan 1"}, "events": [{"year": "1900", "text": "Event text"}], "births": [{"year": "1950", "text": "Birth text"}]})
        }
        "home-assistant" => {
            json!([{"entity_id": "sun.sun"}, {"entity_id": "weather.forecast_home", "state": "partly-cloudy", "attributes": {"temperature": 20, "temperature_unit": "°C", "wind_speed": 5, "wind_speed_unit": "km/h", "humidity": 55}}])
        }
        "sunrise-sunset" => json!({"today": {"sunrise": "07:41", "sunset": "16:09"}, "tomorrow": {"sunrise": "07:41", "sunset": "16:10"}}),
        "pollen-eu" => {
            let hours: Vec<String> = (0..48).map(|h| format!("2026-01-0{}T{:02}:00", 1 + h / 24, h % 24)).collect();
            let series: Vec<f64> = (0..48).map(|h| f64::from(h) / 10.0).collect();
            let mut hourly = json!({"time": hours});
            let mut current = json!({});
            for k in ["alder", "birch", "grass", "mugwort", "ragweed"] {
                hourly[format!("{k}_pollen")] = json!(series);
                current[format!("{k}_pollen")] = json!(1.5);
            }
            hourly["alder_pollen"][3] = Value::Null;
            json!({"current": current, "hourly": hourly})
        }
        "holidays-ical" => json!([{"events": [
            {"summary": "Old Year", "start_at": "2000-01-01T00:00:00+00:00", "end_at": "2000-01-02T00:00:00+00:00", "location": null},
            {"summary": "Far Future Day", "start_at": "2999-05-01T00:00:00+00:00", "end_at": "2999-05-02T00:00:00+00:00", "location": "Austria"}]}]),
        _ => unreachable!(),
    }
}

fn render(name: &str, template: &str) -> String {
    let ctx = json!({"extension": {"css_classes": "screen", "values": {"calendar": "austria"}}, "source_1": fixture(name)});
    liquid::render(template, &ctx).unwrap_or_else(|e| panic!("{name}: {e:#}"))
}

#[tokio::test]
async fn seeds_eight_recipes_idempotently() {
    let state = app_state(false).await;
    let first = recipes::seed(&state.db).await.unwrap();
    assert_eq!(first.len(), 8);
    assert!(recipes::seed(&state.db).await.unwrap().is_empty());
    let rows = Extension::all(&state.db).await.unwrap();
    assert_eq!(rows.len(), 8);
    for n in NAMES {
        let e = rows.iter().find(|e| e.name == n).unwrap_or_else(|| panic!("missing {n}"));
        assert_eq!(e.kind, "poll");
        assert!(e.to_cron().is_some(), "{n} has no schedule");
        let ex = exchange::for_extension(&state, e.id).await.unwrap();
        assert_eq!(ex.len(), 1, "{n} exchanges");
        assert!(ex[0].template.starts_with("http"));
    }
}

#[tokio::test]
async fn user_edits_survive_reseed() {
    let state = app_state(false).await;
    recipes::seed(&state.db).await.unwrap();
    sqlx::query("UPDATE extension SET template = 'mine' WHERE name = 'zen-quotes'").execute(&state.db).await.unwrap();
    recipes::seed(&state.db).await.unwrap();
    let t: String = sqlx::query_scalar("SELECT template FROM extension WHERE name = 'zen-quotes'").fetch_one(&state.db).await.unwrap();
    assert_eq!(t, "mine");
}

#[test]
fn every_template_renders_with_fixture() {
    let all = recipes::all().unwrap();
    assert_eq!(all.len(), 8);
    for r in all {
        let html = render(&r.name, &r.template);
        assert!(html.contains("view view--full"), "{}", r.name);
        let clean = sanitize(&html);
        assert!(clean.contains("title_bar"), "{} lost its title bar", r.name);
        match r.name.as_str() {
            "train-oebb" => assert!(clean.contains("Salzburg") && clean.contains("Ausfall") && clean.contains("gray-out")),
            "weather-met-no" => assert!(clean.contains("12.3") && clean.contains("Partlycloudy day")),
            "zen-quotes" => assert!(clean.contains("Be here now.") && clean.contains("Ram Dass")),
            "day-in-history" => assert!(clean.contains("Event text") && clean.contains("Birth text")),
            "home-assistant" => assert!(clean.contains("20") && clean.contains("Partly cloudy")),
            "sunrise-sunset" => assert!(clean.contains("07:41") && clean.contains("16:10")),
            "holidays-ical" => assert!(clean.contains("Far Future Day") && !clean.contains("Old Year") && clean.contains("May 1")),
            _ => {}
        }
    }
}

#[test]
fn pollen_scripts_survive_sanitizer() {
    let r = recipes::all().unwrap().into_iter().find(|r| r.name == "pollen-eu").unwrap();
    let html = sanitize(&render("pollen-eu", &r.template));
    assert!(html.contains(r#"<script src="https://trmnl.com/js/highcharts/12.3.0/highcharts.js">"#));
    assert!(html.contains(r#"<script src="https://trmnl.com/js/chartkick/5.0.1/chartkick.min.js">"#));
    assert!(html.contains(r#"id="chart-pollen""#));
    for s in ["new Chartkick[\"LineChart\"]", "item => item[1]", "null]", "getTime()"] {
        assert!(html.contains(s), "inline script mangled: missing {s}");
    }
}

#[test]
fn holidays_url_is_templated_from_field() {
    let r = recipes::all().unwrap().into_iter().find(|r| r.name == "holidays-ical").unwrap();
    let ctx = json!({"extension": {"values": {"calendar": "germany"}}});
    let url = trmnl_byos::extensions::port::render_template(&r.exchanges[0].template, &ctx).unwrap();
    assert_eq!(url, "https://www.officeholidays.com/ics-clean/germany");
    assert!(fetch::parse("text/calendar", b"BEGIN:VCALENDAR\nEND:VCALENDAR\n").is_ok());
}

#[tokio::test]
async fn web_install_action_is_idempotent() {
    let mut b = Browser::logged_in().await;
    assert!(b.get("/extensions").await.contains("Built-in recipes"));
    let r = b.post("/extensions/recipes", &[]).await;
    assert_eq!(r.location(), "/extensions");
    assert_eq!(Extension::all(&b.state.db).await.unwrap().len(), 8);
    b.post("/extensions/recipes", &[]).await;
    assert_eq!(Extension::all(&b.state.db).await.unwrap().len(), 8);
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM schedule WHERE name LIKE 'extension-%'").fetch_one(&b.state.db).await.unwrap();
    assert_eq!(n, 8);
}
