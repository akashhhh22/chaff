//! Core engine for Chaff ("Separate your memories from the chaff").

pub mod config;
pub mod error;
pub mod model;

pub use config::ChaffConfig;
pub use error::ChaffError;
pub use model::{
    ActionKind, ActionPlan, CameraExif, ClutterKind, ConfidenceScore, Disposition, ExecutionMode,
    ExecutionReport, FolderOrigin, MediaId, MediaItem, PerceptualHash, PlannedAction,
    ProtectionLock, UndoEntry, UndoManifest,
};

/// Workspace stub marker preserved for `chaff-cli` prior to CLI milestone.
pub const WORKSPACE_READY: bool = true;
