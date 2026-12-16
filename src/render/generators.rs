//! Interrupt screens (welcome/sleep/identify/error/guest/refresh): HTML ported from Ruby `templates/screens/interrupts/*`.
use super::layout::{escape, interrupt_document};
use crate::models::device::Device;

pub const KINDS: [&str; 6] = ["welcome", "sleep", "identify", "error", "guest", "refresh"];

/// Kinds rendered once per (device, model) and cached by `render_screen_cached`.
pub fn cached_kind(kind: &str) -> bool {
    matches!(kind, "welcome" | "sleep" | "identify")
}

fn label(kind: &str) -> &'static str {
    match kind {
        "error" => "Display Error!",
        "guest" => "Welcome To Our Place!",
        "identify" => "Device Identification",
        "refresh" => "Screen Refresh",
        "welcome" => "Welcome to Terminus!",
        _ => "",
    }
}

fn row(k: &str, v: &str) -> String {
    format!(r#"<dl><dt class="key">{k}:</dt><dd class="value">{}</dd></dl>"#, escape(v))
}

/// Full HTML document for an interrupt `kind`. `message` is used by `error` and `refresh`.
pub fn interrupt_html(kind: &str, device: &Device, message: Option<&str>) -> Option<String> {
    let l = label(kind);
    let msg = || format!(r#"<p class="message">{}</p>"#, escape(message.unwrap_or_default()));
    let main = match kind {
        "error" => format!(r#"<main class="light"><h1>{l}</h1>{}</main>"#, msg()),
        "guest" => format!(r#"<main class="light"><h1>{l}</h1></main>"#),
        "refresh" => format!(
            r#"<main class="light"><h1>{l}</h1><p class="message">{}</p></main>"#,
            escape(message.unwrap_or("Your screen is being updated and will be displayed shortly..."))
        ),
        "sleep" => r#"<main class="dark"><p class="hero">🌌</p></main>"#.to_owned(),
        "welcome" => format!(r#"<main class="light"><h1>{l}</h1>{}</main>"#, row("ID", &device.id.to_string())),
        "identify" => format!(
            r#"<main class="light"><h1>{l}</h1>{}{}{}</main>"#,
            row("ID", &device.id.to_string()),
            row("Label", device.label.as_deref().unwrap_or_default()),
            row("Firmware Version", device.firmware_version.as_deref().unwrap_or_default())
        ),
        _ => return None,
    };
    Some(interrupt_document(&main))
}

/// Ruby `Device#screen_name/screen_label`.
pub fn screen_name(kind: &str, device_id: i64) -> String {
    format!("{kind}_{device_id}")
}

pub fn screen_label(kind: &str, device_label: &str) -> String {
    let mut c = kind.chars();
    let cap: String = c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default();
    format!("{device_label} ({cap})")
}
