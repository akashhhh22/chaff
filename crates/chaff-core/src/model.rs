//! Domain model and safety invariants for Chaff (`REQ-TYPE-001..005`).

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize};

use crate::error::ChaffError;

/// Deterministic identifier for a scanned media item (`REQ-TYPE-001`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct MediaId(pub u64);

impl MediaId {
    /// Wraps an explicit 64-bit media identifier.
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    /// Derives a deterministic 64-bit [`MediaId`] from normalized path and file byte length.
    pub fn from_path_and_size(path: &Path, byte_size: u64) -> Self {
        let mut hasher = blake3::Hasher::new();
        let normalized = path.to_string_lossy().replace('\\', "/");
        hasher.update(normalized.as_bytes());
        hasher.update(&[0]);
        hasher.update(&byte_size.to_le_bytes());
        let digest = hasher.finalize();
        let mut id_bytes = [0u8; 8];
        id_bytes.copy_from_slice(&digest.as_bytes()[..8]);
        Self(u64::from_le_bytes(id_bytes))
    }

    /// Returns the underlying `u64` identifier.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Source directory semantic classification (`REQ-TYPE-001`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum FolderOrigin {
    Camera,
    Screenshots,
    WhatsApp,
    Telegram,
    Downloads,
    Other,
}

impl FolderOrigin {
    /// Classifies a media path into its [`FolderOrigin`] (`REQ-TYPE-001`).
    pub fn from_path(path: &Path) -> Self {
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            let lower_stem = stem.to_ascii_lowercase();
            if lower_stem.starts_with("screenshot")
                || lower_stem.starts_with("screen_shot")
                || lower_stem.starts_with("screen shot")
                || lower_stem.starts_with("screen-")
            {
                return Self::Screenshots;
            }
        }

        let mut saw_camera = false;
        let mut saw_dcim = false;
        let mut saw_social_folder = false;
        let mut saw_downloads = false;

        for component in path.parent().into_iter().flat_map(Path::components) {
            let Component::Normal(os_seg) = component else {
                continue;
            };
            let seg = os_seg.to_string_lossy().to_ascii_lowercase();
            if seg.contains("whatsapp") {
                return Self::WhatsApp;
            }
            if seg.contains("telegram") {
                return Self::Telegram;
            }
            if seg == "screenshots" || seg == "screenshot" {
                return Self::Screenshots;
            }
            if seg == "download" || seg == "downloads" {
                saw_downloads = true;
            }
            if seg == "camera" {
                saw_camera = true;
            }
            if seg == "dcim" {
                saw_dcim = true;
            }
            if crate::social::is_social_folder_segment(&seg) {
                saw_social_folder = true;
            }
        }

        if saw_downloads {
            Self::Downloads
        } else if saw_camera || (saw_dcim && !saw_social_folder) {
            Self::Camera
        } else {
            Self::Other
        }
    }

    /// Deterministic duplicate survivorship priority (`Camera > Other > Screenshots > Downloads > Telegram > WhatsApp`).
    pub const fn survivorship_rank(self) -> u8 {
        match self {
            Self::Camera => 5,
            Self::Other => 4,
            Self::Screenshots => 3,
            Self::Downloads => 2,
            Self::Telegram => 1,
            Self::WhatsApp => 0,
        }
    }

    /// Returns `true` for messaging or download folders prone to forwarded media.
    pub const fn is_messaging_or_downloads(self) -> bool {
        matches!(self, Self::WhatsApp | Self::Telegram | Self::Downloads)
    }
}

/// Optional camera EXIF metadata (`REQ-TYPE-001`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CameraExif {
    pub make: Option<String>,
    pub model: Option<String>,
    pub captured_at_unix_secs: Option<u64>,
    pub exposure_time_num_den: Option<(u32, u32)>,
    pub f_number_tenths: Option<u16>,
    pub iso: Option<u32>,
    pub flash_fired: Option<bool>,
    pub orientation: Option<u16>,
}

impl CameraExif {
    /// Returns `true` iff authentic camera make/model and at least one optical exposure tag exist (`REQ-TYPE-001`).
    pub fn has_optical_signature(&self) -> bool {
        let has_camera_body = self
            .make
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
            || self
                .model
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());

        let has_optical_exposure = self
            .exposure_time_num_den
            .is_some_and(|(num, den)| num > 0 && den > 0)
            || self.f_number_tenths.is_some_and(|f| f > 0)
            || self.iso.is_some_and(|iso| iso > 0);

        has_camera_body && has_optical_exposure
    }
}

/// Bounded confidence score guaranteed to lie within `0..=100` (`REQ-TYPE-002`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize)]
pub struct ConfidenceScore(u8);

impl ConfidenceScore {
    pub const ZERO: Self = Self(0);
    pub const MAX: Self = Self(100);

    /// Creates a [`ConfidenceScore`] clamping values above `100` to `100` (`REQ-TYPE-002`).
    pub const fn new(raw: u8) -> Self {
        Self::clamped(raw)
    }

    /// Explicit clamping constructor saturating at `100` (`REQ-TYPE-002`).
    pub const fn clamped(raw: u8) -> Self {
        if raw > 100 { Self(100) } else { Self(raw) }
    }

    /// Fallible constructor returning [`ChaffError::InvalidConfidenceScore`] if `raw > 100` (`REQ-TYPE-002`).
    pub const fn try_new(raw: u8) -> Result<Self, ChaffError> {
        if raw <= 100 {
            Ok(Self(raw))
        } else {
            Err(ChaffError::InvalidConfidenceScore(raw))
        }
    }

    /// Returns the inner bounded score (`0..=100`).
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl From<ConfidenceScore> for u8 {
    fn from(score: ConfidenceScore) -> Self {
        score.0
    }
}

impl<'de> Deserialize<'de> for ConfidenceScore {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = u8::deserialize(deserializer)?;
        Self::try_new(raw).map_err(serde::de::Error::custom)
    }
}

/// Dual 64-bit structural perceptual hashes (`dHash` + `pHash`) (`REQ-TYPE-003`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct PerceptualHash {
    pub dhash: u64,
    pub phash: u64,
}

impl PerceptualHash {
    /// Constructs a [`PerceptualHash`] from 64-bit `dhash` and `phash` words.
    pub const fn new(dhash: u64, phash: u64) -> Self {
        Self { dhash, phash }
    }

    /// Constant-time Hamming distance (`0..=64`) between `dhash` values via `u64::count_ones()` (`REQ-TYPE-003`).
    pub const fn dhash_distance(&self, other: &Self) -> u32 {
        (self.dhash ^ other.dhash).count_ones()
    }

    /// Constant-time Hamming distance (`0..=64`) between `phash` values via `u64::count_ones()` (`REQ-TYPE-003`).
    pub const fn phash_distance(&self, other: &Self) -> u32 {
        (self.phash ^ other.phash).count_ones()
    }

    /// Sum of `dhash` and `phash` Hamming distances (`0..=128`).
    pub const fn combined_distance(&self, other: &Self) -> u32 {
        self.dhash_distance(other) + self.phash_distance(other)
    }
}

/// Non-bypassable retention lock preventing automatic trashing or purging (`REQ-TYPE-004`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ProtectionLock {
    /// Human face detected; protects real family/friend photos in WhatsApp/Telegram (`REQ-MEME-002`).
    FaceShieldProtected,
    /// Explicitly pinned or allowlisted by the user.
    UserPinned,
    /// Elected canonical camera/original survivor of a duplicate cluster (`REQ-DUP-001..002`).
    CameraOriginalProtected,
    /// Elected sharpest/best-exposed winner of a rapid camera burst (`REQ-DUP-003`).
    BurstWinner,
}

/// Canonical scanned media item record (`REQ-TYPE-001`, `REQ-TYPE-004`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaItem {
    pub id: MediaId,
    pub path: PathBuf,
    pub byte_size: u64,
    pub modified_at_unix_secs: u64,
    #[serde(default)]
    pub date_taken_at_unix_secs: Option<u64>,
    pub dimensions: (u32, u32),
    pub origin: FolderOrigin,
    pub exif: Option<CameraExif>,
    pub blake3_hash: [u8; 32],
    pub perceptual_hash: PerceptualHash,
    protection_locks: BTreeSet<ProtectionLock>,
}

impl MediaItem {
    /// Constructs an unlocked [`MediaItem`].
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: MediaId,
        path: PathBuf,
        byte_size: u64,
        modified_at_unix_secs: u64,
        dimensions: (u32, u32),
        origin: FolderOrigin,
        exif: Option<CameraExif>,
        blake3_hash: [u8; 32],
        perceptual_hash: PerceptualHash,
    ) -> Self {
        Self {
            id,
            path,
            byte_size,
            modified_at_unix_secs,
            date_taken_at_unix_secs: None,
            dimensions,
            origin,
            exif,
            blake3_hash,
            perceptual_hash,
            protection_locks: BTreeSet::new(),
        }
    }

    /// Builder helper setting platform catalog `DATE_TAKEN` epoch seconds (`REQ-DUP-003`).
    #[must_use]
    pub const fn with_date_taken(mut self, date_taken_unix_secs: u64) -> Self {
        self.date_taken_at_unix_secs = Some(date_taken_unix_secs);
        self
    }

    /// Capture timestamp following `EXIF DateTimeOriginal -> MediaStore DATE_TAKEN -> DATE_MODIFIED` (`REQ-DUP-003`).
    pub fn effective_capture_timestamp(&self) -> u64 {
        self.exif
            .as_ref()
            .and_then(|e| e.captured_at_unix_secs)
            .or(self.date_taken_at_unix_secs)
            .unwrap_or(self.modified_at_unix_secs)
    }

    /// Attaches a [`ProtectionLock`] to this item (`REQ-TYPE-004`).
    pub fn add_protection_lock(&mut self, lock: ProtectionLock) -> bool {
        self.protection_locks.insert(lock)
    }

    /// Builder helper returning `self` with `lock` attached (`REQ-TYPE-004`).
    pub fn with_protection_lock(mut self, lock: ProtectionLock) -> Self {
        self.protection_locks.insert(lock);
        self
    }

    /// Read-only set of active [`ProtectionLock`]s on this item.
    pub fn protection_locks(&self) -> &BTreeSet<ProtectionLock> {
        &self.protection_locks
    }

    /// Returns `true` if `lock` is active on this item.
    pub fn has_protection_lock(&self, lock: ProtectionLock) -> bool {
        self.protection_locks.contains(&lock)
    }

    /// Returns `true` iff at least one [`ProtectionLock`] is present (`REQ-TYPE-004`).
    pub fn is_protected(&self) -> bool {
        !self.protection_locks.is_empty()
    }
}

/// Detected clutter or optimization category (`REQ-TYPE-005`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ClutterKind {
    ExactDuplicate,
    NearDuplicate,
    BurstInferior,
    PocketDark,
    Overexposed,
    Blurry,
    ExpiredScreenshot,
    Meme,
    OversizedKeeper,
}

/// High-level policy verdict for an evaluated item (`REQ-TYPE-004`, `REQ-TYPE-005`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Disposition {
    Keep,
    Review,
    GhostDiet,
    AutoTrash,
    AutoPurge,
}

impl Disposition {
    /// Returns `true` for destructive removals (`AutoTrash` or `AutoPurge`).
    pub const fn is_destructive(self) -> bool {
        matches!(self, Self::AutoTrash | Self::AutoPurge)
    }

    /// Converts an actionable disposition into its executable [`ActionKind`].
    pub const fn into_action_kind(self) -> Option<ActionKind> {
        match self {
            Self::Keep | Self::Review => None,
            Self::GhostDiet => Some(ActionKind::GhostDiet),
            Self::AutoTrash => Some(ActionKind::AutoTrash),
            Self::AutoPurge => Some(ActionKind::AutoPurge),
        }
    }
}

/// Concrete storage mutation kind scheduled inside an [`ActionPlan`] (`REQ-TYPE-004`, `REQ-TYPE-005`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ActionKind {
    /// Atomic `.chaff.tmp` shrink-in-place compaction (`REQ-DIET-001..003`).
    GhostDiet,
    /// Reversible move to `.chaff-trash/<run-id>/` (`REQ-DEL-002`).
    AutoTrash,
    /// Permanent opt-in deletion (`REQ-DEL-003`).
    AutoPurge,
}

impl ActionKind {
    /// Alias for [`ActionKind::GhostDiet`] atomic shrink-in-place compaction (`REQ-DIET-001..003`).
    #[allow(non_upper_case_globals)]
    pub const ShrinkInPlace: Self = Self::GhostDiet;

    /// Returns `true` for destructive removals (`AutoTrash` or `AutoPurge`).
    pub const fn is_destructive(self) -> bool {
        matches!(self, Self::AutoTrash | Self::AutoPurge)
    }
}

/// Validated single-item action inside an [`ActionPlan`] (`REQ-TYPE-004`, `REQ-TYPE-005`).
///
/// Fields are private so callers cannot construct an action targeting a protected item
/// for `AutoTrash` or `AutoPurge`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedAction {
    media_id: MediaId,
    path: PathBuf,
    kind: ActionKind,
    clutter: ClutterKind,
    confidence: ConfidenceScore,
    estimated_bytes_saved: u64,
}

impl PlannedAction {
    /// Constructs a [`PlannedAction`], rejecting any protected [`MediaItem`] when `kind`
    /// is [`ActionKind::AutoTrash`] or [`ActionKind::AutoPurge`] (`REQ-TYPE-004`).
    pub fn try_new(
        item: &MediaItem,
        kind: ActionKind,
        clutter: ClutterKind,
        confidence: ConfidenceScore,
        estimated_bytes_saved: u64,
    ) -> Result<Self, ChaffError> {
        if kind.is_destructive() && item.is_protected() {
            return Err(ChaffError::ProtectedItemViolation {
                media_id: item.id,
                path: item.path.clone(),
                locks: item.protection_locks.iter().copied().collect(),
            });
        }

        let bounded_savings = match kind {
            ActionKind::AutoTrash | ActionKind::AutoPurge => item.byte_size,
            ActionKind::GhostDiet => estimated_bytes_saved.min(item.byte_size),
        };

        Ok(Self {
            media_id: item.id,
            path: item.path.clone(),
            kind,
            clutter,
            confidence,
            estimated_bytes_saved: bounded_savings,
        })
    }

    pub const fn media_id(&self) -> MediaId {
        self.media_id
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub const fn kind(&self) -> ActionKind {
        self.kind
    }

    pub const fn clutter(&self) -> ClutterKind {
        self.clutter
    }

    pub const fn confidence(&self) -> ConfidenceScore {
        self.confidence
    }

    pub const fn estimated_bytes_saved(&self) -> u64 {
        self.estimated_bytes_saved
    }
}

/// Validated cleanup plan produced by Phase 1 planning (`REQ-TYPE-004`, `REQ-TYPE-005`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ActionPlan {
    run_id: String,
    created_at_unix_secs: u64,
    actions: Vec<PlannedAction>,
    protected_skipped: usize,
    total_estimated_bytes_saved: u64,
}

impl ActionPlan {
    /// Creates an empty [`ActionPlan`] for a non-empty `run_id` (`REQ-TYPE-005`).
    pub fn new(run_id: impl Into<String>, created_at_unix_secs: u64) -> Result<Self, ChaffError> {
        let run_id = run_id.into();
        if run_id.trim().is_empty() {
            return Err(ChaffError::InvalidRunId);
        }
        Ok(Self {
            run_id,
            created_at_unix_secs,
            actions: Vec::new(),
            protected_skipped: 0,
            total_estimated_bytes_saved: 0,
        })
    }

    /// Schedules an action for `item`, hard-rejecting any item with a [`ProtectionLock`]
    /// when `kind` is [`ActionKind::AutoTrash`] or [`ActionKind::AutoPurge`] (`REQ-TYPE-004`).
    pub fn try_add_action(
        &mut self,
        item: &MediaItem,
        kind: ActionKind,
        clutter: ClutterKind,
        confidence: ConfidenceScore,
        estimated_bytes_saved: u64,
    ) -> Result<(), ChaffError> {
        let action = PlannedAction::try_new(item, kind, clutter, confidence, estimated_bytes_saved)?;
        if self
            .actions
            .iter()
            .any(|existing| existing.media_id == item.id)
        {
            return Err(ChaffError::DuplicateMediaAction(item.id));
        }

        self.total_estimated_bytes_saved = self
            .total_estimated_bytes_saved
            .saturating_add(action.estimated_bytes_saved);
        self.actions.push(action);
        Ok(())
    }

    /// Evaluates a proposed [`Disposition`] for `item`: if destructive (`AutoTrash` or `AutoPurge`)
    /// and `item.is_protected()`, blocks scheduling, increments `protected_skipped`, and returns
    /// [`Disposition::Keep`] (`REQ-TYPE-004`).
    pub fn evaluate_candidate(
        &mut self,
        item: &MediaItem,
        proposed: Disposition,
        clutter: ClutterKind,
        confidence: ConfidenceScore,
        estimated_bytes_saved: u64,
    ) -> Result<Disposition, ChaffError> {
        if proposed.is_destructive() && item.is_protected() {
            self.protected_skipped = self.protected_skipped.saturating_add(1);
            return Ok(Disposition::Keep);
        }

        if let Some(kind) = proposed.into_action_kind() {
            self.try_add_action(item, kind, clutter, confidence, estimated_bytes_saved)?;
        }

        Ok(proposed)
    }

    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    pub const fn created_at_unix_secs(&self) -> u64 {
        self.created_at_unix_secs
    }

    pub fn actions(&self) -> &[PlannedAction] {
        &self.actions
    }

    pub const fn protected_skipped(&self) -> usize {
        self.protected_skipped
    }

    pub const fn total_estimated_bytes_saved(&self) -> u64 {
        self.total_estimated_bytes_saved
    }
}

impl<'de> Deserialize<'de> for ActionPlan {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct RawActionPlan {
            run_id: String,
            created_at_unix_secs: u64,
            actions: Vec<PlannedAction>,
            protected_skipped: usize,
            total_estimated_bytes_saved: u64,
        }

        let raw = RawActionPlan::deserialize(deserializer)?;
        if raw.run_id.trim().is_empty() {
            return Err(serde::de::Error::custom(ChaffError::InvalidRunId));
        }

        let mut seen = BTreeSet::new();
        let mut computed_total: u64 = 0;
        for action in &raw.actions {
            if !seen.insert(action.media_id) {
                return Err(serde::de::Error::custom(ChaffError::DuplicateMediaAction(
                    action.media_id,
                )));
            }
            computed_total = computed_total.saturating_add(action.estimated_bytes_saved);
        }

        if computed_total != raw.total_estimated_bytes_saved {
            return Err(serde::de::Error::custom(
                ChaffError::InconsistentPlanTotals {
                    declared: raw.total_estimated_bytes_saved,
                    computed: computed_total,
                },
            ));
        }

        Ok(Self {
            run_id: raw.run_id,
            created_at_unix_secs: raw.created_at_unix_secs,
            actions: raw.actions,
            protected_skipped: raw.protected_skipped,
            total_estimated_bytes_saved: raw.total_estimated_bytes_saved,
        })
    }
}

/// Phase 2 execution mode (`REQ-TYPE-005`, `REQ-DEL-001..003`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ExecutionMode {
    #[default]
    DryRun,
    StageToTrash,
    AutoPurge,
}

/// Summary report emitted by Phase 2 plan execution (`REQ-TYPE-005`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionReport {
    pub run_id: String,
    pub mode: ExecutionMode,
    pub trashed_count: usize,
    pub purged_count: usize,
    pub shrunk_count: usize,
    pub skipped_count: usize,
    pub bytes_reclaimed: u64,
    pub manifest_path: Option<PathBuf>,
}

/// Single staged file record inside an [`UndoManifest`] (`REQ-TYPE-005`, `REQ-DEL-002`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoEntry {
    pub media_id: MediaId,
    pub staged_relative_path: PathBuf,
    pub original_path: PathBuf,
    pub blake3_hash: [u8; 32],
    pub byte_size: u64,
    pub modified_at_unix_secs: u64,
}

/// Reversible trash manifest persisted to `.chaff-trash/<run-id>/manifest.json` (`REQ-TYPE-005`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoManifest {
    pub run_id: String,
    pub created_at_unix_secs: u64,
    pub entries: Vec<UndoEntry>,
}
