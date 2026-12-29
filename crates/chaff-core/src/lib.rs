//! Core engine for Chaff ("Separate your memories from the chaff").

pub mod bktree;
pub mod cluster;
pub mod config;
pub mod error;
pub mod hash;
pub mod model;

pub use bktree::{BkMatch, BkTree};
pub use cluster::{
    BurstCluster, DuplicateCluster, QualityScore, cluster_and_judge_bursts,
    cluster_exact_duplicates, cluster_near_duplicates, evaluate_frame_signals,
    record_duplicate_and_burst_plan, score_image_quality,
};
pub use config::ChaffConfig;
pub use error::ChaffError;
pub use hash::{
    GrayPreview, center_crop_laplacian_variance, compute_dhash, compute_perceptual_hash,
    compute_phash, downscale_grayscale, downscale_grayscale_max_edge, hash_bytes_blake3,
    hash_reader_blake3, laplacian_sharpness_variance,
};
pub use model::{
    ActionKind, ActionPlan, CameraExif, ClutterKind, ConfidenceScore, Disposition, ExecutionMode,
    ExecutionReport, FolderOrigin, MediaId, MediaItem, PerceptualHash, PlannedAction,
    ProtectionLock, UndoEntry, UndoManifest,
};

/// Workspace stub marker preserved for `chaff-cli` prior to CLI milestone.
pub const WORKSPACE_READY: bool = true;
