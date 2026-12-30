//! Ultra-lean Android JNI bridge crate for Chaff (`REQ-AND-001..006`).

pub mod contract;
pub mod jni_bridge;

pub use contract::{
    AndroidMediaEntry, FfiResponse, FinalizePlanRequest, IngestChunkData, IngestChunkRequest,
    IngestChunkResponse, IngestedRecordDto, MediaItemDto, MemeAssessmentDto, PerceptualHashDto,
    PlannedUriAction, ScanGalleryData, ScanRequest, ScanResponseDto, ScannedItemSummary,
    ShrinkImagesData, ShrinkImagesRequest, ShrinkItemResult, ShrinkTargetInput, VersionData,
    chaff_version_json, execute_in_ffi_envelope, finalize_plan_json, ingest_chunk_json,
    scan_gallery_json, shrink_images_json,
};
