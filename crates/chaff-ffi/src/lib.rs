//! Ultra-lean Android JNI bridge crate for Chaff (`REQ-AND-001..005`).

pub mod contract;
pub mod jni_bridge;

pub use contract::{
    AndroidMediaEntry, FfiResponse, PlannedUriAction, ScanGalleryData, ScanRequest,
    ScannedItemSummary, ShrinkImagesData, ShrinkImagesRequest, ShrinkItemResult,
    ShrinkTargetInput, VersionData, chaff_version_json, execute_in_ffi_envelope, scan_gallery_json,
    shrink_images_json,
};
