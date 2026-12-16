//! Dashboard, problem details (docs/spec/web.md §4, §5).

use axum::{Router, routing::get};

use super::{
    ctx::{R, Web},
    html::*,
};
use crate::{models::firmware::Firmware, state::AppState};

pub fn router() -> Router<AppState> {
    Router::new().route("/", get(index)).route("/problem_details", get(problem_details))
}

async fn count(pool: &sqlx::SqlitePool, table: &str) -> i64 {
    sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}")).fetch_one(pool).await.unwrap_or(0)
}

fn ip_addresses() -> Vec<(String, &'static str)> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback() && i.ip().is_ipv4() && (i.name.starts_with("en") || i.name.starts_with("wl") || i.name.starts_with("eth")))
        .map(|i| (i.ip().to_string(), if i.name == "en0" { "wireless" } else { "wired" }))
        .collect()
}

async fn index(w: Web) -> R {
    let pool = &w.state.db;
    let firmware = {
        let mut c = pool.acquire().await?;
        Firmware::latest(&mut c).await?
    };
    let mut ips: String = ip_addresses().into_iter().map(|(ip, kind)| format!(r#"<li class="bit-secret">{} ({kind})</li>"#, esc(&ip))).collect();
    ips.push_str(&format!(r#"<li class="bit-secret">{} (API)</li>"#, esc(w.state.config.api_uri.as_deref().unwrap_or_default())));
    let mut fw = String::new();
    if let Some(f) = firmware {
        fw.push_str(&format!(r#"<li><a href="/firmware">{}</a>: Latest.</li>"#, esc(&f.version)));
    }
    fw.push_str(r#"<li><a href="https://trmnl.com/flash">Flash</a>: A flashing tool.</li><li><a href="https://tailor.trmnl.com">Tailor</a>: A branding tool.</li>"#);

    let mut counts = String::new();
    for (label, table, path) in [
        ("Designs", "screen_template", "/designs"),
        ("Devices", "device", "/devices"),
        ("Extensions", "extension", "/extensions"),
        ("Firmware", "firmware", "/firmware"),
        ("Models", "model", "/models"),
        ("Playlists", "playlist", "/playlists"),
        ("Screens", "screen", "/screens"),
        ("Users", "\"user\"", "/users"),
    ] {
        counts.push_str(&format!(
            r#"<fieldset class="box"><legend class="label bit-text-center">{label}</legend><p class="number"><a href="{path}">{}</a></p></fieldset>"#,
            count(pool, table).await
        ));
    }
    let body = format!(
        r#"<section class="page-dashboard"><header class="bit-header"><h1 class="label">Dashboard</h1></header><div class="column"><div class="widgets"><fieldset class="box"><legend class="label">IP Addresses{}</legend><ul class="list">{ips}</ul></fieldset><fieldset class="box"><legend class="label">Firmware{}</legend><ul class="list">{fw}</ul></fieldset></div><div class="widgets"><fieldset class="box"><legend class="label">Tools{}</legend><ul class="list"><li><a href="https://trmnl.com/wifi-troubleshoot">WiFi Troubleshoot</a>: Diagnose common network issues.</li></ul></fieldset></div><div class="widgets">{counts}</div></div>{}{}{}{}</section>"#,
        info_trigger("ip_addresses", 20),
        info_trigger("firmware", 20),
        info_trigger("tools", 20),
        tooltip("Info"),
        popover("dashboard/popovers", "ip_addresses"),
        popover("dashboard/popovers", "firmware"),
        popover("dashboard/popovers", "tools"),
    );
    Ok(w.0.page("Dashboard", body))
}

async fn problem_details(w: Web) -> R {
    Ok(w.0.page("Problem Details", include_str!("../../templates/problem_details.html").to_owned()))
}
