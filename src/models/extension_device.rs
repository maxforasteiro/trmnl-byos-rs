use super::join_model;

join_model!(
    /// `extension_device` join (UNIQUE extension_id, device_id).
    ExtensionDevice,
    "extension_device",
    extension_id,
    device_id
);
