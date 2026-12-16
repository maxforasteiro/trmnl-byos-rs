//! Bulk device CSV import (docs/spec/web.md §7.7).

use std::time::Duration;

use serde_json::json;

use crate::{
    models::{attrs, device, model::Model, playlist::Playlist},
    web::{
        ctx::{Ctx, Params, R, Web},
        html::*,
        page::*,
    },
};

pub fn popover(c: &Ctx) -> String {
    let form = format!(
        r#"<form action="/bulk/devices/import" method="post" enctype="multipart/form-data" class="bit-form">{}<p>Please choose one of the following to import your devices.</p><div class="form-field"><label class="key" for="devices_attachment">Attachment</label><input type="file" id="devices_attachment" name="devices[attachment]" class="value" accept="text/csv"><p class="help">Please attach a <a href="https://en.wikipedia.org/wiki/Comma-separated_values">CSV</a> file to import devices. You can download, customize, and import this <a href="/assets/devices.csv">template</a> if you need an example of the expected structure. All attributes are optional except for the model name. Use the same values as used for the UI and API.</p></div><div class="form-field"><label class="key" for="devices_uri">URI</label><input type="url" id="devices_uri" name="devices[uri]" class="value"><p class="help">Enter the URI of the CSV file to download and import.</p></div><div class="form-actions"><input type="submit" value="Import" class="bit-button-accept">{}</div></form>"#,
        c.csrf_field(),
        cancel_link("/devices")
    );
    popover_content("bulk_import", "Bulk Import", &form)
}

const HEADERS: &[(&str, &str)] = &[
    ("Label", "label"),
    ("Model Name", "model_name"),
    ("Playlist Name", "playlist_name"),
    ("MAC Address", "mac_address"),
    ("API Key", "api_key"),
    ("Refresh Rate", "refresh_rate"),
    ("Image Timeout", "image_timeout"),
    ("Firmware Update", "firmware_update"),
    ("Display Compatibility", "display_compatibility"),
    ("Display Profile", "display_profile"),
    ("Command", "command"),
    ("Touch Bar", "touch_bar"),
    ("Sleep Start At", "sleep_start_at"),
    ("Sleep Stop At", "sleep_stop_at"),
    ("Screen Duration", "screen_duration"),
];

async fn download(c: &Ctx, uri: &str) -> Option<Vec<u8>> {
    let client = reqwest::Client::builder().timeout(Duration::from_secs(c.state.config.http_timeout_read.max(1))).build().ok()?;
    let res = client.get(uri).send().await.ok()?.error_for_status().ok()?;
    Some(res.bytes().await.ok()?.to_vec())
}

/// Imports every CSV row; returns the collected per-row error messages.
async fn import_csv(c: &Ctx, data: &[u8]) -> Vec<String> {
    let mut rdr = csv::ReaderBuilder::new().flexible(true).trim(csv::Trim::All).from_reader(data);
    let headers: Vec<Option<&str>> = match rdr.headers() {
        Ok(h) => h.iter().map(|n| HEADERS.iter().find(|(h, _)| *h == n).map(|(_, k)| *k)).collect(),
        Err(e) => return vec![format!("Invalid CSV: {e}.")],
    };
    let mut errors = vec![];
    for (n, rec) in rdr.records().enumerate() {
        let Ok(rec) = rec else {
            errors.push(format!("Row {}: invalid CSV row.", n + 1));
            continue;
        };
        let mut f = Fields::new();
        for (key, v) in headers.iter().zip(rec.iter()) {
            if let Some(k) = key
                && !v.is_empty()
            {
                f.insert((*k).into(), v.into());
            }
        }
        let Some(model_name) = f.get("model_name").cloned() else {
            errors.push(detail("", &errors_one("model_name", "must be filled")));
            continue;
        };
        let Ok(Some(model)) = Model::find_by(&c.state.db, &attrs(json!({ "name": model_name }))).await else {
            errors.push(format!("Unable to find model by name: \"{model_name}\"."));
            continue;
        };
        if let Some(name) = f.get("playlist_name").cloned() {
            let Ok(Some(p)) = Playlist::find_by(&c.state.db, &attrs(json!({ "name": name }))).await else {
                errors.push(format!("Unable to find playlist by name: \"{name}\"."));
                continue;
            };
            f.insert("playlist_id".into(), p.id.to_string());
        }
        f.insert("model_id".into(), model.id.to_string());
        // Absent optional attributes fall back to the creator's defaults.
        for (k, v) in [("refresh_rate", "900"), ("image_timeout", "0"), ("screen_duration", "0"), ("display_profile", "default"), ("command", "screen_forward"), ("touch_bar", "tap")] {
            f.entry(k.into()).or_insert_with(|| v.into());
        }
        f.entry("label".into()).or_insert_with(|| format!("Device {}", device::random_alphanumeric(5)));
        f.entry("mac_address".into()).or_insert_with(device::random_mac);
        f.entry("api_key".into()).or_insert_with(|| device::random_alphanumeric(30));
        match super::validate(&f) {
            Err(ve) => errors.push(detail("", &ve)),
            Ok(a) => {
                if let Err(err) = super::create_device(&c.state, a).await {
                    errors.push(format!("Unable to import device: {err}."));
                }
            }
        }
    }
    errors
}

pub async fn import(w: Web, p: Params) -> R {
    let c = w.0;
    let upload = p.file("devices[attachment]");
    let uri = p.filled("devices[uri]");
    let data = match (upload, uri) {
        (None, None) => return Ok(c.redirect_alert("/devices", "devices attachment or uri must be filled.")),
        (Some(_), Some(_)) => return Ok(c.redirect_alert("/devices", "devices must provide either attachment or uri but not both.")),
        (Some(u), None) if u.data.len() > 512_000 => return Ok(c.redirect_alert("/devices", "devices attachment must be less than 500.0 KB.")),
        (Some(u), None) => u.data.to_vec(),
        (None, Some(uri)) => match download(&c, uri).await {
            Some(d) => d,
            None => return Ok(c.redirect_alert("/devices", "Unable to download file.")),
        },
    };
    let errors = import_csv(&c, &data).await;
    if errors.is_empty() { Ok(c.redirect_notice("/devices", "Devices imported!")) } else { Ok(c.redirect_alert("/devices", errors.join(" "))) }
}
