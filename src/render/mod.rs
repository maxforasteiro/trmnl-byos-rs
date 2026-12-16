//! Screen rendering pipeline: HTML -> Chromium screenshot -> dither/convert -> stored image (docs/spec/jobs.md §3).
pub mod image;
pub mod mold;
pub mod liquid;
pub mod sanitize;
pub mod storage;
