use super::join_model;

join_model!(
    /// `model_palette` join (UNIQUE model_id, palette_id).
    ModelPalette,
    "model_palette",
    model_id,
    palette_id
);
