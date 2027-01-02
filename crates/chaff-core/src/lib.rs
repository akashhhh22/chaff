//! Core engine for Chaff ("Separate your memories from the chaff").

pub mod bktree;
pub mod cluster;
pub mod config;
pub mod diet;
pub mod error;
pub mod executor;
pub mod exif;
pub mod hash;
pub mod meme;
pub mod model;
pub mod quality;
pub mod scanner;
pub mod screenshot;
pub mod social;

pub use bktree::{BkMatch, BkTree};
pub use cluster::{
    BurstCluster, BurstFrameScore, DuplicateCluster, QualityScore, cluster_and_judge_bursts,
    cluster_exact_duplicates, cluster_near_duplicates, cluster_near_duplicates_with_luma,
    evaluate_frame_signals, record_duplicate_and_burst_plan, score_image_quality,
};
pub use config::ChaffConfig;
pub use diet::{
    DietOutcome, plan_diet_candidates, select_diet_candidates, shrink_image_atomic,
    sibling_temp_path,
};
pub use error::ChaffError;
pub use executor::{LocalFsExecutor, MediaActionExecutor, UndoReport, execute_plan, undo_run};
pub use exif::{parse_camera_exif_from_bytes, parse_camera_exif_from_reader};
pub use hash::{
    GrayPreview, RgbPreview, SharedPreview, center_crop_laplacian_variance, compute_dhash,
    compute_perceptual_hash, compute_perceptual_hash_from_gray, compute_phash, downscale_grayscale,
    downscale_grayscale_max_edge, downscale_shared_preview, hash_bytes_blake3, hash_reader_blake3,
    laplacian_sharpness_variance, resize_gray_preview, resize_rgb_preview_max_edge,
};
pub use meme::{
    FaceDetector, HeuristicFaceDetector, MemeAssessment, MemeSignal, NoopFaceDetector,
    evaluate_meme, is_document_or_note_page, plan_meme_cleanup, record_meme_assessment,
};
pub use model::{
    ActionKind, ActionPlan, CameraExif, ClutterKind, ConfidenceScore, Disposition, ExecutionMode,
    ExecutionReport, FolderOrigin, MediaId, MediaItem, PerceptualHash, PlannedAction,
    ProtectionLock, UndoEntry, UndoManifest,
};
pub use quality::{LumaStats, classify_quality_defect, compute_luma_stats, sweep_quality_defects};
pub use scanner::{
    ChunkIngestResult, ChunkIngestTimings, DuplicateGroup, IngestedRecord, ScanEntryInput,
    ScanReport, ScanResult, ScanWarning, discover_media_files, finalize_ingested_records,
    ingest_entries_chunk, scan_and_plan, scan_entries_and_plan,
};
pub use screenshot::{
    compute_flat_ui_ratio, evaluate_screenshot_expiration, is_screenshot,
    sweep_expired_screenshots,
};
pub use social::{
    SocialApp, SocialClassification, SocialSubGroup, classify_social, classify_social_with_hints,
};

/// Workspace version marker.
pub const WORKSPACE_READY: bool = true;
