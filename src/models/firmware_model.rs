use super::join_model;

join_model!(
    /// `firmware_model` join (UNIQUE firmware_id, model_id).
    FirmwareModel,
    "firmware_model",
    firmware_id,
    model_id
);
