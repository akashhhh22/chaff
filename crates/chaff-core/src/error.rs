//! Domain error types for Chaff (`REQ-TYPE-002`, `REQ-TYPE-004`, `REQ-TYPE-005`).

use std::path::PathBuf;

use thiserror::Error;

use crate::model::{MediaId, ProtectionLock};

/// Canonical error type across `chaff-core` planning, validation, and execution boundaries.
#[derive(Debug, Error)]
pub enum ChaffError {
    /// Attempted to schedule or execute destructive removal (`AutoTrash` or `AutoPurge`)
    /// on an item carrying one or more [`ProtectionLock`]s (`REQ-TYPE-004`).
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

    /// Underlying filesystem I/O failure.
    #[error("filesystem I/O error: {0}")]
    Io(#[from] std::io::Error),
}
