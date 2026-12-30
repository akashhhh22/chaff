//! Domain error types for Chaff (`REQ-TYPE-*`, `REQ-DIET-*`, `REQ-DEL-*`).

use std::path::PathBuf;

use thiserror::Error;

use crate::model::{MediaId, ProtectionLock};

/// Canonical error type across `chaff-core` planning, validation, and execution boundaries.
#[derive(Debug, Error)]
pub enum ChaffError {
    /// Attempted to schedule or execute destructive removal (`AutoTrash` or `AutoPurge`)
    /// on an item carrying one or more [`ProtectionLock`]s (`REQ-TYPE-004`, `REQ-DEL-003`).
    #[error(
        "protected item violation for {media_id:?} at '{}': active locks {locks:?}",
        path.display()
    )]
    ProtectedItemViolation {
        media_id: MediaId,
        path: PathBuf,
        locks: Vec<ProtectionLock>,
    },

    /// Attempted to construct a [`crate::model::ConfidenceScore`] outside `0..=100` (`REQ-TYPE-002`).
    #[error("invalid confidence score {0}: expected value in 0..=100")]
    InvalidConfidenceScore(u8),

    /// Run identifier was empty or whitespace-only (`REQ-TYPE-005`).
    #[error("run_id must not be empty or whitespace")]
    InvalidRunId,

    /// Attempted to schedule more than one action for the same [`MediaId`] within one [`crate::model::ActionPlan`].
    #[error("duplicate planned action for media item {0:?}")]
    DuplicateMediaAction(MediaId),

    /// Deserialized [`crate::model::ActionPlan`] had inconsistent byte totals (`REQ-TYPE-005`).
    #[error(
        "action plan byte total mismatch: declared {declared} bytes, computed {computed} bytes"
    )]
    InconsistentPlanTotals { declared: u64, computed: u64 },

    /// Image or target resize dimensions were zero (`REQ-ARCH-003`, `REQ-DUP-002`).
    #[error("invalid image dimensions {width}x{height}: width and height must be non-zero")]
    InvalidImageDimensions { width: u32, height: u32 },

    /// SIMD downscaling failure from `fast_image_resize` (`REQ-ARCH-003`, `REQ-DUP-002`).
    #[error("image resize error: {0}")]
    ResizeFailed(String),

    /// Image decoding failure during Ghost Diet or scanning (`REQ-DIET-001`).
    #[error("failed to decode image '{}': {reason}", path.display())]
    ImageDecodeFailed { path: PathBuf, reason: String },

    /// Image encoding failure during Ghost Diet (`REQ-DIET-001`).
    #[error("failed to encode image '{}': {reason}", path.display())]
    ImageEncodeFailed { path: PathBuf, reason: String },

    /// Action in [`crate::model::ActionPlan`] referenced a [`MediaId`] absent from the verified item set (`REQ-DEL-003`).
    #[error("cannot execute action for unverified media item {0:?}")]
    UnknownMediaId(MediaId),

    /// Invalid or unsafe file/trash target path (`REQ-DIET-003`, `REQ-DEL-002`).
    #[error("invalid target path '{}': {reason}", path.display())]
    InvalidTrashTarget { path: PathBuf, reason: String },

    /// Requested undo `run_id` contained unsafe path separators or traversal segments (`REQ-DEL-002`).
    #[error("invalid undo run_id '{0}'")]
    InvalidUndoRunId(String),

    /// Undo manifest `.chaff-trash/<run-id>/manifest.json` did not exist (`REQ-DEL-002`).
    #[error("undo manifest not found at '{}'", .0.display())]
    UndoManifestNotFound(PathBuf),

    /// Staged trash file failed BLAKE3 integrity verification prior to undo restore (`REQ-DEL-002`).
    #[error("staged trash file failed BLAKE3 integrity check at '{}'", path.display())]
    TrashIntegrityMismatch { path: PathBuf },

    /// Refused to overwrite an unexpected existing file at `original_path` during undo (`REQ-DEL-002`).
    #[error("cannot restore over existing file at '{}'", .0.display())]
    RestoreTargetAlreadyExists(PathBuf),

    /// JSON serialization/deserialization error for `UndoManifest` (`REQ-DEL-002`).
    #[error("manifest JSON error: {0}")]
    ManifestJson(String),

    /// Underlying filesystem I/O failure.
    #[error("filesystem I/O error: {0}")]
    Io(#[from] std::io::Error),
}
