//! Render job description (Ruby `Screens::Mold`, spec jobs.md §3.1).
use anyhow::{Result, anyhow};
use sqlx::SqlitePool;

use crate::models::{device::Device, model::Model, palette::Palette};

#[derive(Debug, Clone, Default)]
pub struct Mold {
    pub model_id: i64,
    pub device_id: Option<i64>,
    pub extension_id: Option<i64>,
    pub template_id: Option<i64>,
    pub name: String,
    pub label: String,
    pub kind: String,
    pub mode: Option<String>,
    pub mime_type: String,
    pub bit_depth: u8,
    pub palette_name: Option<String>,
    pub colors: i64,
    pub color_codes: Vec<String>,
    pub grays: i64,
    pub rotation: i64,
    pub offset_x: u32,
    pub offset_y: u32,
    pub width: u32,
    pub height: u32,
}

impl Mold {
    /// Model from `model_id`, else the device's model. Palette from the model's default palette (else grays 0, no colors).
    pub async fn build(pool: &SqlitePool, model_id: Option<i64>, device_id: Option<i64>) -> Result<Self> {
        let model_id = match (model_id, device_id) {
            (Some(m), _) => m,
            (None, Some(d)) => Device::find(pool, d).await?.ok_or_else(|| anyhow!("Unable to find model: device {d} missing"))?.model_id,
            _ => return Err(anyhow!("Unable to find model: no model_id or device_id")),
        };
        let model = Model::find(pool, model_id).await?.ok_or_else(|| anyhow!("Unable to find model {model_id}"))?;
        let palette = match model.default_palette_id {
            Some(p) => Palette::find(pool, p).await?,
            None => None,
        };
        let (palette_name, grays, color_codes) = match palette {
            Some(p) => (Some(p.name), p.grays, p.colors.0),
            None => (None, 0, vec![]),
        };
        Ok(Self {
            model_id,
            device_id,
            kind: "general".into(),
            mime_type: model.mime_type,
            bit_depth: model.bit_depth.clamp(0, 255) as u8,
            palette_name,
            colors: model.colors,
            color_codes,
            grays,
            rotation: model.rotation,
            offset_x: model.offset_x.max(0) as u32,
            offset_y: model.offset_y.max(0) as u32,
            width: model.width.max(1) as u32,
            height: model.height.max(1) as u32,
            ..Default::default()
        })
    }

    pub fn dither(&self) -> bool {
        self.mode.as_deref() == Some("dither")
    }
    pub fn color(&self) -> bool {
        self.dither() && !self.color_codes.is_empty()
    }
    /// `png` or `bmp`.
    pub fn subtype(&self) -> &str {
        self.mime_type.rsplit('/').next().unwrap_or("png")
    }
    pub fn file_name(&self) -> String {
        format!("{}.{}", self.name, self.subtype())
    }
    /// Browser viewport: the pre-rotation orientation.
    pub fn viewport(&self) -> (u32, u32) {
        viewport(self.width, self.height, self.rotation)
    }
}

/// Pre-rotation viewport for a panel size: width/height swap at 90 degrees.
pub fn viewport<T>(width: T, height: T, rotation: i64) -> (T, T) {
    if rotation.abs() == 90 { (height, width) } else { (width, height) }
}
