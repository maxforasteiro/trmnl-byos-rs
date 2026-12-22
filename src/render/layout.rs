//! HTML wrappers (Ruby `layouts/extension.html.erb`, `layouts/interrupt.html.erb`).

/// Extension layout. `content` must already be sanitized; `screen_variables` is the model's CSS variable lines.
/// `plugins.css/js` come from the local vendor cache when present (see `render::vendor`), else trmnl.com.
pub fn extension_document(content: &str, screen_variables: &str) -> String {
    let (css, js) = super::vendor::urls();
    let csp = super::chromium::PAGE_CSP;
    format!(
        r#"<!DOCTYPE html><html lang="en"><head><meta name="viewport" content="width=device-width,initial-scale=1,shrink-to-fit=no"><title></title><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="{csp}"><meta name="description" content="A TRMNL server."><meta name="author" content="TRMNL"><link title="TRMNL: Stylesheet" rel="stylesheet" href="{css}"><style>:where(body){{align-items:center;display:flex;flex-direction:column;justify-content:center;}}.screen {{ {screen_variables} }}</style><script src="{js}"></script></head><body class="trmnl">{content}</body></html>"#
    )
}

/// Minimal wrapper for sanitized user HTML that lost its document wrapper.
pub fn plain_document(content: &str) -> String {
    format!(r#"<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><title></title></head><body class="trmnl">{content}</body></html>"#)
}

const INTERRUPT_CSS: &str = "*{margin:0}:where(html){font-family:Verdana}:where(main){align-items:center;display:flex;flex-direction:column;height:100vh;justify-content:center;width:100vw;font-size:clamp(1rem,2.5vw,2rem)}:where(dl){display:grid;gap:0 1rem;grid-template:auto / 1fr 1fr;margin:2rem 0 0 0}.dark{background-color:black;color:white}.light{background-color:white;color:black}.hero{font-size:clamp(25vw,25vmin,25vh);height:auto}.key{font-weight:600;text-align:right}.message{margin:1rem;text-align:center}";

pub fn interrupt_document(main: &str) -> String {
    format!(
        r#"<!DOCTYPE html><html lang="en"><head><meta name="viewport" content="width=device-width,initial-scale=1,shrink-to-fit=no"><meta charset="utf-8"><title></title><style>{INTERRUPT_CSS}</style></head><body>{main}</body></html>"#
    )
}

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}
