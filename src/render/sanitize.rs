//! HTML sanitizer: ammonia configured like Ruby's `Sanitize::Config::RELAXED` + `config/sanitize.yml` (spec jobs.md §3.2).
//!
//! Divergences: ammonia parses a fragment, so `<!DOCTYPE>`, `<html>`, `<head>` and `<body>` wrappers are dropped (use
//! [`super::layout`] to wrap sanitized content); inline `style` values are filtered by a deny-list (`url(`, `expression(`,
//! `javascript:`, `@import`, `behavior`) instead of Ruby's CSS property allow-list; `<style>` bodies are kept unmodified.
use std::collections::{HashMap, HashSet};

use ammonia::Builder;

const RELAXED_TAGS: &str = "a abbr b bdo blockquote br caption cite code col colgroup dd del dfn dl dt em figcaption figure h1 h2 h3 h4 h5 h6 hgroup i img ins kbd li mark ol p pre q rp rt ruby s samp small strike strong sub summary sup table tbody td tfoot th thead time tr u ul var wbr div span";
const EXTRA_TAGS: &str = "canvas circle defs ellipse g html line link path polygon polyline rect script source style svg text tspan";
const STROKE: &str = "stroke stroke-dasharray stroke-dashoffset stroke-linecap stroke-linejoin stroke-opacity stroke-width";
const FILL: &str = "fill fill-opacity";

fn tag_attrs() -> Vec<(&'static str, String)> {
    let shape = |own: &str| format!("{own} {STROKE} {FILL} shape-rendering transform");
    vec![
        ("a", "href".into()),
        ("blockquote", "cite".into()),
        ("col", "span width".into()),
        ("colgroup", "span width".into()),
        ("img", "align alt height src width".into()),
        ("ins", "cite datetime".into()),
        ("del", "cite datetime".into()),
        ("ol", "reversed start type".into()),
        ("q", "cite".into()),
        ("table", "summary width".into()),
        ("td", "abbr axis colspan rowspan width".into()),
        ("th", "abbr axis colspan rowspan width".into()),
        ("time", "datetime".into()),
        ("ul", "type".into()),
        ("canvas", "id width height".into()),
        ("circle", shape("cx cy r")),
        ("ellipse", shape("cx cy rx ry")),
        ("g", "stroke stroke-width fill transform".into()),
        ("line", shape("x1 x2 y1 y2")),
        ("link", "href rel".into()),
        ("path", shape("d")),
        ("polygon", shape("points")),
        ("polyline", shape("points")),
        ("rect", shape("x y width height rx ry")),
        ("script", "src".into()),
        ("source", "type src srcset sizes media height width".into()),
        ("svg", "height width x y version viewbox viewBox shape-rendering xmlns".into()),
        ("text", format!("x y dx dy rotate {STROKE} {FILL} transform")),
        ("tspan", format!("x y dx dy rotate {STROKE} {FILL}")),
    ]
}

fn safe_style(v: &str) -> bool {
    let l = v.to_ascii_lowercase();
    !["url(", "expression(", "javascript:", "@import", "behavior", "-moz-binding"].iter().any(|b| l.contains(b))
}

pub fn sanitize(html: &str) -> String {
    builder(true).clean(html).to_string()
}

/// Strip active markup (`<script>`, `<style>`, `<link>`, handlers, ...) from untrusted *data* (webhook merge variables,
/// polled API responses) before it is interpolated into a template, so data can never inject script into the
/// renderer. Only strings containing `<` are touched; formatting tags allowed by [`sanitize`] survive.
pub fn sanitize_data(v: &mut serde_json::Value) {
    use serde_json::Value;
    static DATA: std::sync::LazyLock<Builder<'static>> = std::sync::LazyLock::new(|| builder(false));
    match v {
        Value::String(s) if s.contains('<') => *s = DATA.clean(s).to_string(),
        Value::Array(a) => a.iter_mut().for_each(sanitize_data),
        Value::Object(m) => {
            if m.keys().any(|k| k.contains('<')) {
                *m = std::mem::take(m).into_iter().map(|(k, v)| (if k.contains('<') { DATA.clean(&k).to_string() } else { k }, v)).collect();
            }
            m.values_mut().for_each(sanitize_data);
        }
        _ => {}
    }
}

/// `scripts`: keep `<script>/<style>/<link>` (template markup) or drop them with their content (untrusted data).
fn builder(scripts: bool) -> Builder<'static> {
    let split = |s: &'static str| s.split_whitespace().collect::<HashSet<_>>();
    let mut tags = split(RELAXED_TAGS);
    tags.extend(split(EXTRA_TAGS));
    if !scripts {
        for t in ["script", "style", "link"] {
            tags.remove(t);
        }
    }
    static ATTRS: std::sync::OnceLock<Vec<(&'static str, String)>> = std::sync::OnceLock::new();
    let attrs: HashMap<&str, HashSet<&str>> = ATTRS
        .get_or_init(tag_attrs)
        .iter()
        .filter(|(t, _)| tags.contains(t))
        .map(|(t, a)| (*t, a.split_whitespace().collect()))
        .collect();
    let mut b = Builder::default();
    b.tags(tags)
        .tag_attributes(attrs)
        .generic_attributes(split("class dir hidden id lang style tabindex title translate"))
        .add_generic_attribute_prefixes(["data-"])
        .url_schemes(split("http https mailto"))
        .link_rel(None)
        .attribute_filter(|_, attr, value| if attr == "style" && !safe_style(value) { None } else { Some(value.into()) });
    if scripts {
        b.clean_content_tags(HashSet::new());
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_dangerous_keeps_extensions() {
        let out = sanitize(
            r#"<div class="a" data-x="1" onclick="x()"><iframe src="x"></iframe><svg viewBox="0 0 1 1"><path d="M0"/></svg><link rel="stylesheet" href="https://t/x.css"><a href="javascript:alert(1)">x</a><script src="https://t/p.js"></script></div>"#,
        );
        assert!(out.contains(r#"class="a""#) && out.contains(r#"data-x="1""#));
        assert!(!out.contains("onclick") && !out.contains("iframe") && !out.contains("javascript:"));
        assert!(out.contains("<svg") && out.contains("<path d=\"M0\"") && out.contains("<link") && out.contains("<script src"));
        assert!(out.to_lowercase().contains("viewbox"));
    }

    #[test]
    fn data_loses_active_markup_only() {
        let mut v = serde_json::json!({"t": "<b>Hi</b><script>alert(1)</script><script src=\"https://e/x.js\"></script><img src=x onerror=y()><style>*{}</style>", "n": [1, "a & b", "<i>x</i>"], "<script>k</script>": "\"q\""});
        sanitize_data(&mut v);
        let t = v["t"].as_str().unwrap();
        assert!(t.contains("<b>Hi</b>") && !t.contains("script") && !t.contains("alert") && !t.contains("onerror") && !t.contains("style"));
        assert_eq!(v["n"], serde_json::json!([1, "a & b", "<i>x</i>"]));
        assert!(v.as_object().unwrap().keys().all(|k| !k.contains("script")));
    }

    #[test]
    fn style_filter_and_idempotent() {
        let out = sanitize(r#"<p style="color:red">a</p><p style="background:url(x)">b</p><style>.a{color:red}</style>"#);
        assert!(out.contains(r#"style="color:red""#) && !out.contains("url(x)") && out.contains(".a{color:red}"));
        assert_eq!(sanitize(&out), out);
    }
}
