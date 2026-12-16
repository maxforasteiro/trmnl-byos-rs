//! Device logs (docs/spec/web.md §7.6).

use axum::extract::Path;

use super::find as find_device;
use crate::{
    models::device_log::DeviceLog,
    web::{
        ctx::{Ctx, Params, R, Web, WebErr, id},
        html::*,
        page::*,
    },
};

fn level_class(level: &str) -> &'static str {
    match level {
        "debug" => "bit-pill-hint",
        "info" => "bit-pill-active",
        "warn" => "bit-pill-caution",
        "error" => "bit-pill-alert",
        "fatal" => "bit-pill-danger",
        _ => "bit-pill-dark",
    }
}

fn row(c: &Ctx, device_id: i64, l: &DeviceLog) -> String {
    format!(
        r#"<tr class="log"><td><a href="/devices/{device_id}/logs/{id}">{id}</a></td><td>{}</td><td class="bit-text-left">{}</td><td>{}</td><td>{}</td><td>{}</td><td class="bit-actions">{}</td></tr>"#,
        pill(level_class(&l.level), &l.level),
        esc(&l.message),
        l.refresh_rate,
        l.retry,
        l.created_at.format("%Y-%m-%d %I:%M:%S %p"),
        Delete::new(c.csrf(), &format!("/devices/{device_id}/logs/{}", l.id), "device log").target("closest .log").render(),
        id = l.id
    )
}

pub async fn index(w: Web, Path(device_id): Path<String>, p: Params) -> R {
    let d = find_device(&w, &device_id).await?;
    let q = p.query().to_owned();
    let logs: Vec<DeviceLog> = if q.is_empty() {
        sqlx::query_as("SELECT * FROM device_log WHERE device_id = ? ORDER BY created_at DESC, id DESC").bind(d.id).fetch_all(&w.state.db).await?
    } else {
        let pattern = format!("%{}%", q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        sqlx::query_as("SELECT * FROM device_log WHERE device_id = ? AND message LIKE ? ESCAPE '\\' ORDER BY created_at ASC, id ASC").bind(d.id).bind(pattern).fetch_all(&w.state.db).await?
    };
    let label = d.label.clone().unwrap_or_default();
    let content = if logs.is_empty() {
        empty("No logs found.")
    } else {
        let rows: String = logs.iter().map(|l| row(&w, d.id, l)).collect();
        format!("<table><thead><tr><th>ID</th><th>Level</th><th>Message</th><th>Refresh Rate</th><th>Retries</th><th>Created</th><th>Actions</th></tr></thead><tbody>{rows}</tbody></table>")
    };
    let path = format!("/devices/{}/logs", d.id);
    let actions = search(&path, &q, ".bit-container", "next .bit-container")
        + &delete_all(w.csrf(), &format!("/bulk/devices/{}/logs", d.id), "Are you sure you want to delete all logs for this device?", ".bit-container");
    let body = format!(
        r#"<section class="bit-page page-devices">{}<div class="bit-container">{content}{}</div></section>"#,
        breadcrumbs(&[("Devices", Some("/devices")), (&label, Some(&format!("/devices/{}", d.id))), ("Logs", None)], Some(&actions)),
        tooltips(&["Search", "Clear", "Delete"])
    );
    Ok(index_response(w.0, &p, &path, &format!("{label} Logs"), body))
}

pub async fn show(w: Web, Path((device_id, log_id)): Path<(String, String)>) -> R {
    let d = find_device(&w, &device_id).await?;
    let l = DeviceLog::find(&w.state.db, id(&log_id)?).await?.filter(|l| l.device_id == d.id).ok_or_else(WebErr::not_found)?;
    let label = d.label.clone().unwrap_or_default();
    let source = format!(r#"<a href="https://github.com/usetrmnl/trmnl-firmware/blob/main/{p}#L{n}">{p}:{n}</a>"#, p = esc(&l.source_path), n = l.source_line);
    let rows = dl_row("ID", None, &l.id.to_string())
        + &dl_row("External ID", None, &l.external_id.to_string())
        + &dl_row("Level", None, &pill(level_class(&l.level), &l.level))
        + &dl_row("Message", None, &esc(&l.message))
        + &dl_row("Battery", None, &l.battery_voltage.to_string())
        + &dl_row("WiFi", None, &l.wifi_signal.to_string())
        + &dl_row("WiFi Status", None, &esc(&l.wifi_status))
        + &dl_row("Sleep Duration", None, &l.sleep_duration.to_string())
        + &dl_row("Command", None, &esc(&l.command))
        + &dl_row("Wake Reason", None, &esc(&l.wake_reason))
        + &dl_row("Refresh Rate", None, &l.refresh_rate.to_string())
        + &dl_row("Free Heap Size", None, &l.free_heap_size.to_string())
        + &dl_row("Max Alloc Size", None, &l.max_alloc_size.to_string())
        + &dl_row("Firmware", None, &esc(&l.firmware_version))
        + &dl_row("Retries", None, &l.retry.to_string())
        + &dl_row("Source", None, &source)
        + &dl_row("Created", None, &human_at(Some(l.created_at)))
        + &dl_row("Updated", None, &human_at(Some(l.updated_at)));
    let body = body_page(
        "page-devices",
        &[("Devices", Some("/devices")), (&label, Some(&format!("/devices/{}", d.id))), ("Logs", Some(&format!("/devices/{}/logs", d.id))), ("Log", None)],
        &dl(&rows),
        &[],
    );
    Ok(w.0.page(&format!("{label} Log {}", l.id), body))
}

pub async fn delete(w: Web, Path((device_id, log_id)): Path<(String, String)>) -> R {
    let d = find_device(&w, &device_id).await?;
    DeviceLog::delete_by_device(&w.state.db, d.id, id(&log_id)?).await?;
    Ok(w.0.empty())
}

pub async fn delete_every(w: Web, Path(device_id): Path<String>) -> R {
    let d = find_device(&w, &device_id).await?;
    DeviceLog::delete_all_by_device(&w.state.db, d.id).await?;
    Ok(w.0.respond(axum::response::Html(empty("No logs found."))))
}
