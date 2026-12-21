use super::join_model;

join_model!(
    /// `extension_model` join (UNIQUE extension_id, model_id).
    ExtensionModel,
    "extension_model",
    extension_id,
    model_id
);
