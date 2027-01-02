//! Ultra-lean Android JNI bridge crate for Chaff (`REQ-AND-001..006`).

pub mod cache;
pub mod contract;
pub mod jni_bridge;

pub use contract::{
    AndroidMediaEntry, DiffCacheData, DiffCacheItem, FfiResponse, FinalizeOptionsRequest,
    FinalizePlanRequest, IngestChunkData, IngestChunkRequest, IngestChunkResponse,
    IngestChunkToCacheData, IngestedRecordDto, MediaItemDto, MemeAssessmentDto,
    PerceptualHashDto, PlannedUriAction, ScanGalleryData, ScanRequest, ScanResponseDto,
    ScannedItemSummary, ShrinkImagesData, ShrinkImagesRequest, ShrinkItemResult, ShrinkTargetInput,
    VersionData, chaff_version_json, diff_cache_json, execute_in_ffi_envelope,
    finalize_from_cache_json, finalize_plan_json, ingest_chunk_json, ingest_chunk_to_cache_json,
    scan_gallery_json, shrink_images_json,
};
