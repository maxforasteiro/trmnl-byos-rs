mod common;

use common::*;
use serde_json::json;
use trmnl_byos::{
    models::{attrs, device::Device, extension::Extension, model::Model, playlist::Playlist, playlist_item::PlaylistItem, screen::Screen},
    render::mashup::{self, LAYOUTS, Mashup},
};

async fn ext(t: &TestApp, name: &str, extra: serde_json::Value) -> Extension {
    let mut a = attrs(json!({ "name": name, "label": name, "kind": "static", "static_body": { "n": name }, "template": format!("<p>full {name} {{{{ size }}}}</p>") }));
    a.extend(attrs(extra));
    Extension::create(t.pool(), &a).await.unwrap()
}

#[tokio::test]
async fn every_layout_renders_slots_with_sized_templates() {
    let t = TestApp::new().await;
    let model = Model::create(t.pool(), &attrs(json!({ "name": "og", "label": "OG", "width": 800, "height": 480 }))).await.unwrap();
    let device = Device::create(t.pool(), &attrs(json!({ "model_id": model.id, "scale_level": "large" }))).await.unwrap();
    let e = ext(
        &t,
        "a",
        json!({ "template_shared": "<i>shared</i>", "template_half_vertical": "<p>hv {{ size }}</p>", "template_half_horizontal": "<p>hh {{ size }}</p>", "template_quadrant": "<p>q {{ size }}</p>" }),
    )
    .await;
    let fallback = ext(&t, "b", json!({})).await;

    for (layout, sizes) in LAYOUTS {
        let ids: Vec<i64> = (0..sizes.len()).map(|i| if i == 0 { e.id } else { fallback.id }).collect();
        let m = Mashup { layout: layout.into(), extension_ids: ids, name: String::new() };
        let (doc, mode) = mashup::html(&t.state, &m, Some("xlarge"), model.id, Some(device.id)).await.unwrap();
        assert_eq!(mode, "text");
        assert!(doc.contains("screen--scale-large screen--text-scale-xlarge"), "{layout}: {doc}");
        assert_eq!(doc.contains("class=\"mashup mashup--"), layout != "full", "{layout}");
        for s in sizes {
            assert!(doc.contains(&format!("view view--{s}\"")), "{layout} {s}");
        }
        // slot 0 uses its size template (+ shared prelude); full falls back to `template`
        let first = match sizes[0] {
            "half_vertical" => "<p>hv half_vertical</p>",
            "half_horizontal" => "<p>hh half_horizontal</p>",
            "quadrant" => "<p>q quadrant</p>",
            _ => "<p>full a full</p>",
        };
        assert!(doc.contains(&format!("<i>shared</i>\n{first}")), "{layout}: {doc}");
        // slot 1 has no sized templates: falls back to `template` rendered with its size
        if sizes.len() > 1 {
            assert!(doc.contains(&format!("<p>full b {}</p>", sizes[1])), "{layout}");
        }
    }
}

#[tokio::test]
async fn rejects_wrong_slot_count() {
    let t = TestApp::new().await;
    let m = Mashup { layout: "2x2".into(), extension_ids: vec![1, 2], name: String::new() };
    assert!(mashup::html(&t.state, &m, None, 1, None).await.is_err());
}

#[tokio::test]
async fn rerender_finds_items_by_member_extension() {
    let t = TestApp::new().await;
    let model = Model::create(t.pool(), &attrs(json!({ "name": "og", "label": "OG", "width": 800, "height": 480 }))).await.unwrap();
    let e = ext(&t, "a", json!({})).await;
    let screen = Screen::create(t.pool(), &attrs(json!({ "model_id": model.id, "name": "mashup-1", "label": "M" }))).await.unwrap();
    let pl = Playlist::create(t.pool(), &attrs(json!({ "name": "p", "label": "P" }))).await.unwrap();
    let m = Mashup { layout: "1Lx1R".into(), extension_ids: vec![e.id, e.id], name: "M".into() };
    let item = PlaylistItem::create_with_position(t.pool(), pl.id, 1, &attrs(json!({ "screen_id": screen.id, "mashup": mashup::to_value(&m), "text_scale_level": "small" }))).await.unwrap();
    assert_eq!(Mashup::from_value(&item.mashup.unwrap().0), Some(m));
    // Chromium is absent in tests: the render error is logged, not propagated.
    mashup::rerender_for_extension(&t.state, e.id).await.unwrap();
}
