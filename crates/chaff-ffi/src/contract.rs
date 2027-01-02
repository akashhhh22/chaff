//! Pure-Rust panic-safe JSON contract for the Android JNI bridge (`REQ-AND-003..006`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chaff_core::{
    ActionKind, CameraExif, ChaffConfig, ChunkIngestTimings, ClutterKind, ConfidenceScore,
    DietOutcome, Disposition, FaceDetector, FolderOrigin, HeuristicFaceDetector, IngestedRecord,
    LumaStats, MediaId, MediaItem, MemeAssessment, MemeSignal, NoopFaceDetector, PerceptualHash,
    PlannedAction, ProtectionLock, QualityScore, ScanEntryInput, ScanReport, ScanResult,
    ScanWarning, SocialApp, SocialClassification, SocialSubGroup, discover_media_files,
    finalize_ingested_records, ingest_entries_chunk, scan_entries_and_plan,
};
use serde::{Deserialize, Serialize};

/// Lossless string serializer/deserializer for unsigned 64-bit IDs and perceptual hashes
/// crossing Android's `org.json.JSONObject` boundary (`REQ-AND-006`).
mod u64_decimal_str {
    use std::fmt;

    use serde::{Deserializer, Serializer, de};

    pub fn serialize<S>(value: &u64, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&value.to_string())
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<u64, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct U64StrVisitor;

        impl de::Visitor<'_> for U64StrVisitor {
            type Value = u64;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a lossless decimal or 0x-hex u64 string")
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                let trimmed = v.trim();
                if let Some(hex) = trimmed
                    .strip_prefix("0x")
                    .or_else(|| trimmed.strip_prefix("0X"))
                {
                    u64::from_str_radix(hex, 16).map_err(E::custom)
                } else {
                    trimmed.parse::<u64>().map_err(E::custom)
                }
            }

            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(v)
            }
        }

        deserializer.deserialize_any(U64StrVisitor)
    }
}

const fn default_true() -> bool {
    true
}

const STATIC_SERIALIZE_ERR_JSON: &str =
    r#"{"ok":false,"error":"internal FFI JSON serialization failure"}"#;

/// Panic-safe envelope returned by every FFI entrypoint (`REQ-AND-005`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FfiResponse<T> {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Engine metadata payload returned by [`chaff_version_json`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionData {
    pub version: String,
    pub engine: String,
    pub offline_only: bool,
}

/// Explicit Android `MediaStore` item passed in [`ScanRequest`] or [`IngestChunkRequest`] (`REQ-AND-004`, `REQ-AND-006`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AndroidMediaEntry {
    pub path: String,
    pub content_uri: String,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub modified_epoch_secs: Option<u64>,
    #[serde(default)]
    pub date_taken_epoch_secs: Option<u64>,
    #[serde(default)]
    pub needs_exact_hash: Option<bool>,
}

/// JSON input payload for [`scan_gallery_json`] (`REQ-AND-004`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScanRequest {
    #[serde(default)]
    pub entries: Vec<AndroidMediaEntry>,
    #[serde(default)]
    pub roots: Vec<String>,
    /// Optional Android ML Kit face confidence map (`0..=100`) keyed by `content_uri` or `path` (`REQ-AND-004`).
    #[serde(default)]
    pub face_scores: Option<HashMap<String, u8>>,
    #[serde(default)]
    pub now_epoch_secs: Option<u64>,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub memes_only: Option<bool>,
    #[serde(default)]
    pub enable_ghost_diet: Option<bool>,
    #[serde(default)]
    pub meme_threshold: Option<u8>,
    #[serde(default)]
    pub face_shield_enabled: Option<bool>,
    #[serde(default)]
    pub face_shield_threshold: Option<u8>,
    #[serde(default)]
    pub screenshot_ttl_hours: Option<u64>,
    #[serde(default)]
    pub diet_min_bytes: Option<u64>,
}

/// Actionable item mapped 1-to-1 back to its Android `MediaStore` `content_uri` (`REQ-AND-004`, `REQ-AND-006`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedUriAction {
    #[serde(with = "u64_decimal_str")]
    pub media_id: u64,
    pub path: String,
    pub content_uri: Option<String>,
    pub action_kind: ActionKind,
    pub clutter_kind: ClutterKind,
    pub reason: String,
    pub confidence: u8,
    pub meme_score: u8,
    pub protection_locks: Vec<ProtectionLock>,
    pub expected_size_bytes: u64,
    pub expected_modified_epoch_secs: u64,
    pub reclaimable_bytes: u64,
    /// Plain-language triggered signals (populated for meme transparency, `REQ-MEME-003`).
    #[serde(default)]
    pub signals: Vec<String>,
}

/// Full per-item transparency summary including shielded family photos (`REQ-AND-004`, `REQ-AND-006`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScannedItemSummary {
    #[serde(with = "u64_decimal_str")]
    pub media_id: u64,
    pub path: String,
    pub content_uri: Option<String>,
    pub origin: FolderOrigin,
    pub byte_size: u64,
    pub meme_score: u8,
    pub face_confidence: u8,
    pub protection_locks: Vec<ProtectionLock>,
    pub planned_action: Option<ActionKind>,
    pub clutter_kind: Option<ClutterKind>,
    pub reason: String,
    pub reclaimable_bytes: u64,
    /// Plain-language triggered signals (populated for meme transparency, `REQ-MEME-003`).
    #[serde(default)]
    pub signals: Vec<String>,
    /// Reliable social-app classification (never present for `Camera`/optical-EXIF originals, `REQ-SOC-002`).
    #[serde(default)]
    pub social: Option<SocialClassification>,
}

/// Social media item DTO powering the dedicated **Social** dashboard mode (`REQ-SOC-001..003`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocialItemDto {
    #[serde(with = "u64_decimal_str")]
    pub media_id: u64,
    pub path: String,
    pub content_uri: Option<String>,
    pub byte_size: u64,
    pub app: SocialApp,
    pub sub_group: SocialSubGroup,
    pub is_duplicate_or_forward: bool,
    pub duplicate_badge: Option<String>,
    pub clutter_kind: Option<ClutterKind>,
    pub reason: String,
    pub reclaimable_bytes: u64,
    pub is_protected: bool,
    pub protection_locks: Vec<ProtectionLock>,
    #[serde(default)]
    pub signals: Vec<String>,
}

/// Per-frame DTO inside [`BurstGroupDto`] (`REQ-DUP-003`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BurstFrameDto {
    #[serde(with = "u64_decimal_str")]
    pub media_id: u64,
    pub path: String,
    pub content_uri: Option<String>,
    pub byte_size: u64,
    pub timestamp_secs: u64,
    pub score_pct: u8,
    pub center_sharpness: f64,
    pub exposure_score: f64,
    pub pixel_count: u64,
    pub is_suggested_winner: bool,
    pub is_protected: bool,
    pub reason: String,
}

/// Full burst group DTO exposing suggested winner + all siblings (`REQ-DUP-003`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BurstGroupDto {
    pub group_id: String,
    #[serde(with = "u64_decimal_str")]
    pub suggested_winner_media_id: u64,
    pub suggested_winner_uri: Option<String>,
    pub reason: String,
    pub span_secs: u64,
    pub frames: Vec<BurstFrameDto>,
}

/// Single image entry inside [`DuplicateGroupDto`] (kept Original or duplicate Copy).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicateFrameDto {
    pub protection_locks: Vec<ProtectionLock>,
    #[serde(with = "u64_decimal_str")]
    pub media_id: u64,
    pub path: String,
    pub folder_label: String,
    pub width: u32,
    pub height: u32,
    pub byte_size: u64,
    pub content_uri: Option<String>,
    pub dhash_distance: u32,
    pub phash_distance: u32,
}

/// Side-by-side duplicate comparison group linking kept Original to its copies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicateGroupDto {
    pub group_id: String,
    pub is_exact: bool,
    pub winner: DuplicateFrameDto,
    pub copies: Vec<DuplicateFrameDto>,
}

/// Output payload inside `FfiResponse<ScanGalleryData>` (`REQ-AND-002`, `REQ-AND-004`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScanGalleryData {
    pub run_id: String,
    /// `content://` URIs ready for `MediaStore.createTrashRequest()` (`REQ-AND-002`).
    pub trash_uris: Vec<String>,
    /// File paths eligible for Ghost Diet compaction.
    pub diet_paths: Vec<String>,
    pub actions: Vec<PlannedUriAction>,
    pub items: Vec<ScannedItemSummary>,
    #[serde(default)]
    pub social_items: Vec<SocialItemDto>,
    #[serde(default)]
    pub burst_groups: Vec<BurstGroupDto>,
    #[serde(default)]
    pub duplicate_groups: Vec<DuplicateGroupDto>,
    pub report: ScanReport,
    pub warnings: Vec<ScanWarning>,
}

/// Alias for [`ScanGalleryData`] returned by single-shot scan and chunked finalize (`REQ-AND-006`).
pub type ScanResponseDto = ScanGalleryData;

/// Input payload for [`ingest_chunk_json`] (`REQ-AND-006`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IngestChunkRequest {
    #[serde(default)]
    pub entries: Vec<AndroidMediaEntry>,
    #[serde(default)]
    pub face_scores: Option<HashMap<String, u8>>,
    #[serde(default)]
    pub face_shield_enabled: Option<bool>,
    #[serde(default)]
    pub face_shield_threshold: Option<u8>,
    #[serde(default)]
    pub meme_threshold: Option<u8>,
    #[serde(default)]
    pub flush_to_disk: Option<bool>,
}

/// FFI-safe 64-bit perceptual hash DTO encoding `dhash` and `phash` as lossless decimal strings (`REQ-AND-006`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PerceptualHashDto {
    #[serde(with = "u64_decimal_str")]
    pub dhash: u64,
    #[serde(with = "u64_decimal_str")]
    pub phash: u64,
}

/// FFI-safe [`MediaItem`] DTO encoding `id` and `perceptual_hash` as lossless decimal strings (`REQ-AND-006`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaItemDto {
    #[serde(with = "u64_decimal_str")]
    pub id: u64,
    pub path: PathBuf,
    pub byte_size: u64,
    pub modified_at_unix_secs: u64,
    #[serde(default)]
    pub date_taken_at_unix_secs: Option<u64>,
    pub dimensions: (u32, u32),
    pub origin: FolderOrigin,
    pub exif: Option<CameraExif>,
    pub blake3_hash: [u8; 32],
    pub perceptual_hash: PerceptualHashDto,
    #[serde(default)]
    pub protection_locks: BTreeSet<ProtectionLock>,
}

/// FFI-safe [`MemeAssessment`] DTO encoding `media_id` as a lossless decimal string (`REQ-AND-006`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemeAssessmentDto {
    #[serde(with = "u64_decimal_str")]
    pub media_id: u64,
    pub meme_score: ConfidenceScore,
    pub face_confidence: ConfidenceScore,
    pub face_shield_triggered: bool,
    pub signals: Vec<MemeSignal>,
    pub recommended_disposition: Disposition,
    #[serde(default)]
    pub is_document_note: bool,
    #[serde(default)]
    pub is_poster_or_flyer: bool,
}

/// FFI-safe [`IngestedRecord`] DTO safe for round-tripping through Android `org.json.JSONObject` (`REQ-AND-006`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IngestedRecordDto {
    pub item: MediaItemDto,
    pub content_uri: Option<String>,
    pub quality_score: QualityScore,
    pub luma_stats: LumaStats,
    pub flat_ui_ratio: f32,
    pub meme_assessment: MemeAssessmentDto,
    #[serde(default = "default_true")]
    pub exact_hash_computed: bool,
}

impl From<IngestedRecord> for IngestedRecordDto {
    fn from(rec: IngestedRecord) -> Self {
        let locks = rec.item.protection_locks().clone();
        Self {
            item: MediaItemDto {
                id: rec.item.id.get(),
                path: rec.item.path,
                byte_size: rec.item.byte_size,
                modified_at_unix_secs: rec.item.modified_at_unix_secs,
                date_taken_at_unix_secs: rec.item.date_taken_at_unix_secs,
                dimensions: rec.item.dimensions,
                origin: rec.item.origin,
                exif: rec.item.exif,
                blake3_hash: rec.item.blake3_hash,
                perceptual_hash: PerceptualHashDto {
                    dhash: rec.item.perceptual_hash.dhash,
                    phash: rec.item.perceptual_hash.phash,
                },
                protection_locks: locks,
            },
            content_uri: rec.content_uri,
            quality_score: rec.quality_score,
            luma_stats: rec.luma_stats,
            flat_ui_ratio: rec.flat_ui_ratio,
            meme_assessment: MemeAssessmentDto {
                media_id: rec.meme_assessment.media_id.get(),
                meme_score: rec.meme_assessment.meme_score,
                face_confidence: rec.meme_assessment.face_confidence,
                face_shield_triggered: rec.meme_assessment.face_shield_triggered,
                signals: rec.meme_assessment.signals,
                recommended_disposition: rec.meme_assessment.recommended_disposition,
                is_document_note: rec.meme_assessment.is_document_note,
                is_poster_or_flyer: rec.meme_assessment.is_poster_or_flyer,
            },
            exact_hash_computed: rec.exact_hash_computed,
        }
    }
}

impl From<IngestedRecordDto> for IngestedRecord {
    fn from(dto: IngestedRecordDto) -> Self {
        let mut item = MediaItem::new(
            MediaId::new(dto.item.id),
            dto.item.path,
            dto.item.byte_size,
            dto.item.modified_at_unix_secs,
            dto.item.dimensions,
            dto.item.origin,
            dto.item.exif,
            dto.item.blake3_hash,
            PerceptualHash::new(dto.item.perceptual_hash.dhash, dto.item.perceptual_hash.phash),
        );
        item.date_taken_at_unix_secs = dto.item.date_taken_at_unix_secs;
        for lock in dto.item.protection_locks {
            item.add_protection_lock(lock);
        }

        Self {
            item,
            content_uri: dto.content_uri,
            quality_score: dto.quality_score,
            luma_stats: dto.luma_stats,
            flat_ui_ratio: dto.flat_ui_ratio,
            meme_assessment: MemeAssessment {
                media_id: MediaId::new(dto.meme_assessment.media_id),
                meme_score: dto.meme_assessment.meme_score,
                face_confidence: dto.meme_assessment.face_confidence,
                face_shield_triggered: dto.meme_assessment.face_shield_triggered,
                signals: dto.meme_assessment.signals,
                recommended_disposition: dto.meme_assessment.recommended_disposition,
                is_document_note: dto.meme_assessment.is_document_note,
                is_poster_or_flyer: dto.meme_assessment.is_poster_or_flyer,
            },
            exact_hash_computed: dto.exact_hash_computed,
        }
    }
}

/// Output payload inside `FfiResponse<IngestChunkData>` (`REQ-AND-006`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IngestChunkData {
    pub records: Vec<IngestedRecordDto>,
    pub warnings: Vec<ScanWarning>,
    #[serde(default)]
    pub timings: ChunkIngestTimings,
}

/// Alias for [`IngestChunkData`] (`REQ-AND-006`).
pub type IngestChunkResponse = IngestChunkData;

/// Input payload for [`finalize_plan_json`] (`REQ-AND-006`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FinalizePlanRequest {
    #[serde(default)]
    pub records: Vec<IngestedRecordDto>,
    #[serde(default)]
    pub warnings: Vec<ScanWarning>,
    #[serde(default)]
    pub now_epoch_secs: Option<u64>,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub memes_only: Option<bool>,
    #[serde(default)]
    pub enable_ghost_diet: Option<bool>,
    #[serde(default)]
    pub meme_threshold: Option<u8>,
    #[serde(default)]
    pub face_shield_enabled: Option<bool>,
    #[serde(default)]
    pub face_shield_threshold: Option<u8>,
    #[serde(default)]
    pub screenshot_ttl_hours: Option<u64>,
    #[serde(default)]
    pub diet_min_bytes: Option<u64>,
}

/// One uncached/changed entry returned by [`diff_cache_json`] (`REQ-AND-006`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffCacheItem {
    pub index: usize,
    pub needs_exact_hash: bool,
}

/// Lean diff response returned by [`diff_cache_json`] (zero record JSON sent to Kotlin) (`REQ-AND-006`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffCacheData {
    pub total_entries: usize,
    pub cache_hits: usize,
    pub cache_load_ms: u64,
    pub missing: Vec<DiffCacheItem>,
}

/// Lean chunk response returned by [`ingest_chunk_to_cache_json`] (`REQ-AND-006`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IngestChunkToCacheData {
    pub ingested_count: usize,
    pub warnings: Vec<ScanWarning>,
    pub timings: ChunkIngestTimings,
    pub cache_save_ms: u64,
}

/// Planning options passed to [`finalize_from_cache_json`] (`REQ-AND-006`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FinalizeOptionsRequest {
    #[serde(default)]
    pub warnings: Vec<ScanWarning>,
    #[serde(default)]
    pub now_epoch_secs: Option<u64>,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub memes_only: Option<bool>,
    #[serde(default)]
    pub enable_ghost_diet: Option<bool>,
    #[serde(default)]
    pub meme_threshold: Option<u8>,
    #[serde(default)]
    pub face_shield_enabled: Option<bool>,
    #[serde(default)]
    pub face_shield_threshold: Option<u8>,
    #[serde(default)]
    pub screenshot_ttl_hours: Option<u64>,
    #[serde(default)]
    pub diet_min_bytes: Option<u64>,
}

/// Optional structured item inside [`ShrinkImagesRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShrinkTargetInput {
    pub path: String,
    #[serde(default)]
    pub content_uri: Option<String>,
    pub protection_locks: Vec<ProtectionLock>,
    pub expected_size_bytes: u64,
    pub expected_modified_epoch_secs: u64,
}

/// Input payload for [`shrink_images_json`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ShrinkImagesRequest {
    #[serde(default)]
    pub items: Vec<ShrinkTargetInput>,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub jpeg_quality: Option<u8>,
    #[serde(default)]
    pub max_edge: Option<u32>,
    #[serde(default)]
    pub min_savings_pct: Option<u8>,
}

/// Per-file outcome inside [`ShrinkImagesData`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShrinkItemResult {
    pub path: String,
    pub content_uri: Option<String>,
    pub shrunk: bool,
    pub skipped_reason: Option<String>,
    pub saved_bytes: u64,
}

/// Output payload inside `FfiResponse<ShrinkImagesData>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShrinkImagesData {
    pub shrunk_count: usize,
    pub skipped_insufficient_savings_count: usize,
    pub skipped_protected_count: usize,
    pub total_saved_bytes: u64,
    pub results: Vec<ShrinkItemResult>,
}

/// Executes `op` inside `std::panic::catch_unwind`, guaranteeing a valid JSON [`FfiResponse`]
/// string and preventing any panic from unwinding across FFI (`REQ-AND-005`).
pub fn execute_in_ffi_envelope<T, F>(op: F) -> String
where
    T: Serialize,
    F: FnOnce() -> Result<T, String>,
{
    let response: FfiResponse<T> = match catch_unwind(AssertUnwindSafe(op)) {
        Ok(Ok(data)) => FfiResponse {
            ok: true,
            data: Some(data),
            error: None,
        },
        Ok(Err(err_msg)) => FfiResponse {
            ok: false,
            data: None,
            error: Some(err_msg),
        },
        Err(panic_payload) => {
            let msg = if let Some(s) = panic_payload.downcast_ref::<&str>() {
                format!("FFI panic intercepted: {s}")
            } else if let Some(s) = panic_payload.downcast_ref::<String>() {
                format!("FFI panic intercepted: {s}")
            } else {
                "FFI panic intercepted: unknown panic payload".to_owned()
            };
            FfiResponse {
                ok: false,
                data: None,
                error: Some(msg),
            }
        }
    };

    serde_json::to_string(&response).unwrap_or_else(|_| STATIC_SERIALIZE_ERR_JSON.to_owned())
}

/// Returns engine version and offline-privacy metadata as `FfiResponse<VersionData>` JSON (`REQ-AND-003`).
pub fn chaff_version_json() -> String {
    execute_in_ffi_envelope(|| {
        Ok(VersionData {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            engine: "chaff-core".to_owned(),
            offline_only: true,
        })
    })
}

fn current_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn build_scan_config(req: &ScanRequest) -> Result<ChaffConfig, String> {
    let mut config = ChaffConfig::default();

    if let Some(memes_only) = req.memes_only {
        config.memes_only = memes_only;
    }
    if let Some(diet) = req.enable_ghost_diet {
        config.enable_ghost_diet = diet;
    }
    if let Some(shield_on) = req.face_shield_enabled {
        config.face_shield_enabled = shield_on;
    }
    if let Some(raw_meme_thresh) = req.meme_threshold {
        let score = ConfidenceScore::try_new(raw_meme_thresh).map_err(|e| e.to_string())?;
        config.meme_threshold = score;
        config.meme_score_threshold = score;
    }
    if let Some(raw_face_thresh) = req.face_shield_threshold {
        let score = ConfidenceScore::try_new(raw_face_thresh).map_err(|e| e.to_string())?;
        config.face_shield_threshold = score;
        config.face_shield_min_confidence = score;
    }
    if let Some(ttl_hours) = req.screenshot_ttl_hours {
        config.screenshot_ttl_hours = ttl_hours;
        config.screenshot_ttl_secs = ttl_hours.saturating_mul(3_600);
    }
    if let Some(min_bytes) = req.diet_min_bytes {
        config.diet_min_bytes = min_bytes;
        config.ghost_diet_min_bytes = min_bytes;
    }

    Ok(config)
}

fn resolve_precomputed_face_score(
    face_scores: Option<&HashMap<String, u8>>,
    content_uri: Option<&str>,
    path: &Path,
) -> Option<ConfidenceScore> {
    let map = face_scores?;
    if let Some(uri) = content_uri
        && let Some(&raw) = map.get(uri)
    {
        return Some(ConfidenceScore::clamped(raw));
    }

    let path_str = path.to_string_lossy();
    if let Some(&raw) = map.get(path_str.as_ref()) {
        return Some(ConfidenceScore::clamped(raw));
    }

    let normalized = path_str.replace('\\', "/");
    map.get(&normalized).copied().map(ConfidenceScore::clamped)
}

fn describe_clutter_reason(clutter: ClutterKind, meme_score: u8, confidence: u8) -> String {
    match clutter {
        ClutterKind::ExactDuplicate => {
            "Exact byte-for-byte duplicate of a higher-priority original".to_owned()
        }
        ClutterKind::NearDuplicate => format!(
            "Perceptual near-duplicate / recompressed copy (confidence {confidence}%)"
        ),
        ClutterKind::BurstInferior => {
            "Inferior or softer frame in a rapid camera burst".to_owned()
        }
        ClutterKind::Meme => format!(
            "Forwarded/captioned meme candidate (MemeScore {meme_score}/100)"
        ),
        ClutterKind::PocketDark => "Accidental pitch-black pocket capture".to_owned(),
        ClutterKind::Overexposed => "Severely blown-out / overexposed flash shot".to_owned(),
        ClutterKind::Blurry => "Out-of-focus or motion-blurred camera photo".to_owned(),
        ClutterKind::ExpiredScreenshot => "Expired screenshot past configured TTL".to_owned(),
        ClutterKind::OversizedKeeper => {
            "Oversized keeper eligible for >=25% Ghost Diet compaction".to_owned()
        }
    }
}

fn describe_item_retention(item: &MediaItem) -> String {
    if item.has_protection_lock(ProtectionLock::FaceShieldProtected) {
        "Protected by Face Shield (human face detected)".to_owned()
    } else if item.has_protection_lock(ProtectionLock::UserPinned) {
        "Protected by explicit user pin".to_owned()
    } else if item.has_protection_lock(ProtectionLock::BurstWinner) {
        "Protected sharpest winner of camera burst".to_owned()
    } else if item.has_protection_lock(ProtectionLock::CameraOriginalProtected) {
        "Protected canonical camera original".to_owned()
    } else {
        "Retained clean memory".to_owned()
    }
}

fn build_scan_gallery_data(scan_res: ScanResult) -> ScanGalleryData {
    let items_by_id: BTreeMap<MediaId, &MediaItem> =
        scan_res.items.iter().map(|i| (i.id, i)).collect();
    let actions_by_id: BTreeMap<MediaId, &PlannedAction> = scan_res
        .plan
        .actions()
        .iter()
        .map(|a| (a.media_id(), a))
        .collect();

    let mut trash_uris = Vec::new();
    let mut diet_paths = Vec::new();
    let mut actions = Vec::with_capacity(scan_res.plan.actions().len());

    for act in scan_res.plan.actions() {
        let id = act.media_id();
        let content_uri = scan_res.content_uris.get(&id).cloned();
        let (meme_score, signals) = scan_res
            .meme_assessments
            .get(&id)
            .map_or((0, Vec::new()), |m| {
                let tags = if act.clutter() == ClutterKind::Meme {
                    m.signals
                        .iter()
                        .map(|s| s.plain_label().to_owned())
                        .collect()
                } else {
                    Vec::new()
                };
                (m.meme_score.get(), tags)
            });
        let locks: Vec<ProtectionLock> = items_by_id
            .get(&id)
            .map(|it| it.protection_locks().iter().copied().collect())
            .unwrap_or_default();
        let conf = act.confidence().get();
        let reason = describe_clutter_reason(act.clutter(), meme_score, conf);

        if act.kind().is_destructive() {
            if let Some(ref uri) = content_uri {
                trash_uris.push(uri.clone());
            }
        } else if act.kind() == ActionKind::GhostDiet {
            diet_paths.push(act.path().to_string_lossy().into_owned());
        }

        actions.push(PlannedUriAction {
            media_id: id.get(),
            path: act.path().to_string_lossy().into_owned(),
            content_uri,
            action_kind: act.kind(),
            clutter_kind: act.clutter(),
            reason,
            confidence: conf,
            meme_score,
            protection_locks: locks,
            expected_size_bytes: items_by_id.get(&id).map_or(0, |it| it.byte_size),
            expected_modified_epoch_secs: items_by_id
                .get(&id)
                .map_or(0, |it| it.modified_at_unix_secs),
            reclaimable_bytes: act.estimated_bytes_saved(),
            signals,
        });
    }

    let mut items = Vec::with_capacity(scan_res.items.len());
    let mut social_items = Vec::new();
    for item in &scan_res.items {
        let content_uri = scan_res.content_uris.get(&item.id).cloned();
        let (meme_score, face_confidence, signals) =
            scan_res
                .meme_assessments
                .get(&item.id)
                .map_or((0, 0, Vec::new()), |m| {
                    let tags = m
                        .signals
                        .iter()
                        .map(|s| s.plain_label().to_owned())
                        .collect();
                    (m.meme_score.get(), m.face_confidence.get(), tags)
                });
        let locks: Vec<ProtectionLock> = item.protection_locks().iter().copied().collect();
        let social = scan_res.social_classifications.get(&item.id).cloned();

        let (planned_action, clutter_kind, reason, reclaimable_bytes) =
            if let Some(act) = actions_by_id.get(&item.id) {
                (
                    Some(act.kind()),
                    Some(act.clutter()),
                    describe_clutter_reason(act.clutter(), meme_score, act.confidence().get()),
                    act.estimated_bytes_saved(),
                )
            } else {
                (None, None, describe_item_retention(item), 0)
            };

        if let Some(ref cls) = social {
            let duplicate_badge = match clutter_kind {
                Some(ClutterKind::ExactDuplicate) => Some("Exact duplicate".to_owned()),
                Some(ClutterKind::NearDuplicate) => Some("Near duplicate".to_owned()),
                _ if cls.is_duplicate_or_forward => Some("Repeated forward".to_owned()),
                _ => None,
            };
            social_items.push(SocialItemDto {
                media_id: item.id.get(),
                path: item.path.to_string_lossy().into_owned(),
                content_uri: content_uri.clone(),
                byte_size: item.byte_size,
                app: cls.app,
                sub_group: cls.sub_group,
                is_duplicate_or_forward: cls.is_duplicate_or_forward,
                duplicate_badge,
                clutter_kind,
                reason: reason.clone(),
                reclaimable_bytes: if reclaimable_bytes > 0 {
                    reclaimable_bytes
                } else {
                    item.byte_size
                },
                is_protected: item.is_protected(),
                protection_locks: locks.clone(),
                signals: signals.clone(),
            });
        }

        items.push(ScannedItemSummary {
            media_id: item.id.get(),
            path: item.path.to_string_lossy().into_owned(),
            content_uri,
            origin: item.origin,
            byte_size: item.byte_size,
            meme_score,
            face_confidence,
            protection_locks: locks,
            planned_action,
            clutter_kind,
            reason,
            reclaimable_bytes,
            signals,
            social,
        });
    }

    let burst_groups: Vec<BurstGroupDto> = scan_res
        .burst_groups
        .iter()
        .map(|burst| {
            let winner_uri = scan_res.content_uris.get(&burst.winner_id).cloned();
            let frames = burst
                .frames
                .iter()
                .map(|f| {
                    let item = items_by_id.get(&f.media_id);
                    let path = item
                        .map(|i| i.path.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let byte_size = item.map_or(0, |i| i.byte_size);
                    let is_protected = item.is_some_and(|i| i.is_protected());
                    BurstFrameDto {
                        media_id: f.media_id.get(),
                        path,
                        content_uri: scan_res.content_uris.get(&f.media_id).cloned(),
                        byte_size,
                        timestamp_secs: f.timestamp_secs,
                        score_pct: f.score_pct,
                        center_sharpness: f.center_sharpness,
                        exposure_score: f.exposure_score,
                        pixel_count: f.pixel_count,
                        is_suggested_winner: f.is_suggested_winner,
                        is_protected,
                        reason: f.reason.clone(),
                    }
                })
                .collect();
            BurstGroupDto {
                group_id: format!("burst-{}", burst.winner_id.get()),
                suggested_winner_media_id: burst.winner_id.get(),
                suggested_winner_uri: winner_uri,
                reason: burst.winner_reason.clone(),
                span_secs: burst.span_secs,
                frames,
            }
        })
        .collect();

    let folder_label_for = |path: &Path| -> String {
        path.parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map_or_else(|| "Gallery".to_owned(), str::to_owned)
    };

    let duplicate_groups: Vec<DuplicateGroupDto> = scan_res
        .duplicate_groups
        .iter()
        .filter_map(|dup| {
            let winner_item = items_by_id.get(&dup.winner_id)?;
            let winner = DuplicateFrameDto {
                media_id: winner_item.id.get(),
                protection_locks: winner_item.protection_locks().iter().copied().collect(),
                path: winner_item.path.to_string_lossy().into_owned(),
                folder_label: folder_label_for(&winner_item.path),
                width: winner_item.dimensions.0,
                height: winner_item.dimensions.1,
                byte_size: winner_item.byte_size,
                content_uri: scan_res.content_uris.get(&winner_item.id).cloned(),
                dhash_distance: 0,
                phash_distance: 0,
            };
            let copies: Vec<DuplicateFrameDto> = dup
                .copy_ids
                .iter()
                .filter_map(|cid| {
                    let copy_item = items_by_id.get(cid)?;
                    let (d_dist, p_dist) = if dup.is_exact {
                        (0, 0)
                    } else {
                        (
                            winner_item
                                .perceptual_hash
                                .dhash_distance(&copy_item.perceptual_hash),
                            winner_item
                                .perceptual_hash
                                .phash_distance(&copy_item.perceptual_hash),
                        )
                    };
                    Some(DuplicateFrameDto {
                        media_id: copy_item.id.get(),
                        protection_locks: copy_item.protection_locks().iter().copied().collect(),
                        path: copy_item.path.to_string_lossy().into_owned(),
                        folder_label: folder_label_for(&copy_item.path),
                        width: copy_item.dimensions.0,
                        height: copy_item.dimensions.1,
                        byte_size: copy_item.byte_size,
                        content_uri: scan_res.content_uris.get(&copy_item.id).cloned(),
                        dhash_distance: d_dist,
                        phash_distance: p_dist,
                    })
                })
                .collect();
            if copies.is_empty() {
                return None;
            }
            let prefix = if dup.is_exact { "exact" } else { "near" };
            Some(DuplicateGroupDto {
                group_id: format!("{prefix}-{}", dup.winner_id.get()),
                is_exact: dup.is_exact,
                winner,
                copies,
            })
        })
        .collect();

    ScanGalleryData {
        run_id: scan_res.plan.run_id().to_owned(),
        trash_uris,
        diet_paths,
        actions,
        items,
        social_items,
        burst_groups,
        duplicate_groups,
        report: scan_res.report,
        warnings: scan_res.warnings,
    }
}

/// Parses `request_json`, runs parallel streaming scan + planning (with optional ML Kit `face_scores`
/// and `HeuristicFaceDetector` fallback), and maps actions 1-to-1 to `MediaStore` `content_uri`s
/// (`REQ-AND-004`, `REQ-AND-005`).
pub fn scan_gallery_json(request_json: &str) -> String {
    execute_in_ffi_envelope(|| {
        let req: ScanRequest = serde_json::from_str(request_json)
            .map_err(|e| format!("invalid ScanRequest JSON: {e}"))?;
        let config = build_scan_config(&req)?;
        let now_epoch_secs = req.now_epoch_secs.unwrap_or_else(current_epoch_secs);
        let run_id = req
            .run_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("android-run-{now_epoch_secs}"));

        let mut scan_inputs = Vec::with_capacity(req.entries.len());
        for entry in &req.entries {
            let path = PathBuf::from(&entry.path);
            let precomputed_face_score = resolve_precomputed_face_score(
                req.face_scores.as_ref(),
                Some(entry.content_uri.as_str()),
                &path,
            );
            scan_inputs.push(ScanEntryInput {
                path,
                content_uri: Some(entry.content_uri.clone()),
                size_bytes: entry.size_bytes,
                modified_epoch_secs: entry.modified_epoch_secs,
                date_taken_epoch_secs: entry.date_taken_epoch_secs,
                precomputed_face_score,
                needs_exact_hash: entry.needs_exact_hash.unwrap_or(true),
            });
        }

        for root_str in &req.roots {
            let root_path = Path::new(root_str);
            let discovered = discover_media_files(root_path).map_err(|e| e.to_string())?;
            for path in discovered {
                let precomputed_face_score =
                    resolve_precomputed_face_score(req.face_scores.as_ref(), None, &path);
                scan_inputs.push(ScanEntryInput {
                    path,
                    content_uri: None,
                    size_bytes: None,
                    modified_epoch_secs: None,
                    date_taken_epoch_secs: None,
                    precomputed_face_score,
                    needs_exact_hash: true,
                });
            }
        }

        let heuristic = HeuristicFaceDetector;
        let noop = NoopFaceDetector;
        let fallback_detector: &dyn FaceDetector = if config.face_shield_enabled {
            &heuristic
        } else {
            &noop
        };

        let scan_res = scan_entries_and_plan(
            &scan_inputs,
            &config,
            fallback_detector,
            now_epoch_secs,
            &run_id,
        )
        .map_err(|e| e.to_string())?;

        Ok(build_scan_gallery_data(scan_res))
    })
}

/// Runs Ghost Diet atomic shrink-in-place on requested non-protected paths and returns saved bytes
/// inside `FfiResponse<ShrinkImagesData>` (`REQ-DIET-001..003`, `REQ-AND-005`).
pub fn shrink_images_json(request_json: &str) -> String {
    execute_in_ffi_envelope(|| {
        let req: ShrinkImagesRequest = serde_json::from_str(request_json)
            .map_err(|e| format!("invalid ShrinkImagesRequest JSON: {e}"))?;

        let mut config = ChaffConfig::default();
        if let Some(q) = req.jpeg_quality {
            config.ghost_diet_jpeg_quality = q.clamp(1, 100);
        }
        if let Some(max_edge) = req.max_edge {
            config.ghost_diet_max_edge = Some(max_edge);
        }
        if let Some(min_pct) = req.min_savings_pct {
            config.ghost_diet_min_savings_pct = min_pct.clamp(1, 99);
        }

        if !req.paths.is_empty() {
            return Err(
                "Ghost Diet requires structured items with locks, size and modification time"
                    .into(),
            );
        }
        let targets = req.items;

        let mut shrunk_count = 0usize;
        let mut skipped_insufficient_savings_count = 0usize;
        let mut skipped_protected_count = 0usize;
        let mut total_saved_bytes = 0u64;
        let mut results = Vec::with_capacity(targets.len());

        for target in targets {
            if !target.protection_locks.is_empty() {
                skipped_protected_count += 1;
                results.push(ShrinkItemResult {
                    path: target.path,
                    content_uri: target.content_uri,
                    shrunk: false,
                    skipped_reason: Some(format!(
                        "protected item skipped (locks: {:?})",
                        target.protection_locks
                    )),
                    saved_bytes: 0,
                });
                continue;
            }

            match chaff_core::diet::shrink_image_checked(
                Path::new(&target.path),
                &config,
                target.expected_size_bytes,
                target.expected_modified_epoch_secs,
            ) {
                Ok(DietOutcome::Shrunk { saved_bytes, .. }) => {
                    shrunk_count += 1;
                    total_saved_bytes = total_saved_bytes.saturating_add(saved_bytes);
                    results.push(ShrinkItemResult {
                        path: target.path,
                        content_uri: target.content_uri,
                        shrunk: true,
                        skipped_reason: None,
                        saved_bytes,
                    });
                }
                Ok(DietOutcome::SkippedAnimation) => {
                    results.push(ShrinkItemResult {
                        path: target.path,
                        content_uri: target.content_uri,
                        shrunk: false,
                        skipped_reason: Some("animation preserved".to_owned()),
                        saved_bytes: 0,
                    });
                }
                Ok(DietOutcome::SkippedInsufficientSavings { .. }) => {
                    skipped_insufficient_savings_count += 1;
                    results.push(ShrinkItemResult {
                        path: target.path,
                        content_uri: target.content_uri,
                        shrunk: false,
                        skipped_reason: Some(
                            "re-encoded size did not meet minimum savings threshold".to_owned(),
                        ),
                        saved_bytes: 0,
                    });
                }
                Err(err) => {
                    results.push(ShrinkItemResult {
                        path: target.path,
                        content_uri: target.content_uri,
                        shrunk: false,
                        skipped_reason: Some(err.to_string()),
                        saved_bytes: 0,
                    });
                }
            }
        }

        Ok(ShrinkImagesData {
            shrunk_count,
            skipped_insufficient_savings_count,
            skipped_protected_count,
            total_saved_bytes,
            results,
        })
    })
}

/// Ingests a batch of `MediaStore` entries on a bounded `rayon` pool and returns serializable
/// [`IngestedRecord`]s + chunk warnings inside `FfiResponse<IngestChunkData>` (`REQ-AND-006`).
pub fn ingest_chunk_json(request_json: &str) -> String {
    execute_in_ffi_envelope(|| {
        let req: IngestChunkRequest = serde_json::from_str(request_json)
            .map_err(|e| format!("invalid IngestChunkRequest JSON: {e}"))?;

        // Always capture face_confidence during ingestion unless explicitly disabled so cached
        // IngestedRecords can dynamically toggle Face Shield ON/OFF during finalize_plan_json.
        let mut config = ChaffConfig {
            face_shield_enabled: req.face_shield_enabled.unwrap_or(true),
            ..ChaffConfig::default()
        };
        if let Some(raw_face_thresh) = req.face_shield_threshold {
            let score = ConfidenceScore::try_new(raw_face_thresh).map_err(|e| e.to_string())?;
            config.face_shield_threshold = score;
            config.face_shield_min_confidence = score;
        }
        if let Some(raw_meme_thresh) = req.meme_threshold {
            let score = ConfidenceScore::try_new(raw_meme_thresh).map_err(|e| e.to_string())?;
            config.meme_threshold = score;
            config.meme_score_threshold = score;
        }

        let mut scan_inputs = Vec::with_capacity(req.entries.len());
        for entry in &req.entries {
            let path = PathBuf::from(&entry.path);
            let precomputed_face_score = resolve_precomputed_face_score(
                req.face_scores.as_ref(),
                Some(entry.content_uri.as_str()),
                &path,
            );
            scan_inputs.push(ScanEntryInput {
                path,
                content_uri: Some(entry.content_uri.clone()),
                size_bytes: entry.size_bytes,
                modified_epoch_secs: entry.modified_epoch_secs,
                date_taken_epoch_secs: entry.date_taken_epoch_secs,
                precomputed_face_score,
                needs_exact_hash: entry.needs_exact_hash.unwrap_or(true),
            });
        }

        let heuristic = HeuristicFaceDetector;
        let noop = NoopFaceDetector;
        let fallback_detector: &dyn FaceDetector = if config.face_shield_enabled {
            &heuristic
        } else {
            &noop
        };

        let out = ingest_entries_chunk(&scan_inputs, &config, fallback_detector);
        Ok(IngestChunkData {
            records: out.records.into_iter().map(IngestedRecordDto::from).collect(),
            warnings: out.warnings,
            timings: out.timings,
        })
    })
}

/// Finalizes an `ActionPlan` and [`ScanResponseDto`] from combined cached + freshly-ingested
/// [`IngestedRecordDto`]s inside `FfiResponse<ScanGalleryData>` (`REQ-AND-006`).
pub fn finalize_plan_json(request_json: &str) -> String {
    execute_in_ffi_envelope(|| {
        let req: FinalizePlanRequest = serde_json::from_str(request_json)
            .map_err(|e| format!("invalid FinalizePlanRequest JSON: {e}"))?;

        let proxy_scan_req = ScanRequest {
            now_epoch_secs: req.now_epoch_secs,
            run_id: req.run_id.clone(),
            memes_only: req.memes_only,
            enable_ghost_diet: req.enable_ghost_diet,
            meme_threshold: req.meme_threshold,
            face_shield_enabled: req.face_shield_enabled,
            face_shield_threshold: req.face_shield_threshold,
            screenshot_ttl_hours: req.screenshot_ttl_hours,
            diet_min_bytes: req.diet_min_bytes,
            ..ScanRequest::default()
        };
        let config = build_scan_config(&proxy_scan_req)?;
        let now_epoch_secs = req.now_epoch_secs.unwrap_or_else(current_epoch_secs);
        let run_id = req
            .run_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("android-run-{now_epoch_secs}"));

        let core_records: Vec<IngestedRecord> =
            req.records.into_iter().map(IngestedRecord::from).collect();

        let scan_res =
            finalize_ingested_records(&core_records, req.warnings, &config, now_epoch_secs, &run_id)
                .map_err(|e| e.to_string())?;

        Ok(build_scan_gallery_data(scan_res))
    })
}

/// Diffs `entries_json` (`Vec<AndroidMediaEntry>`) against the Rust-owned cache at `cache_path`
/// and returns only uncached/changed entry indices + cache hit count (`REQ-AND-006`).
pub fn diff_cache_json(cache_path: &str, entries_json: &str) -> String {
    execute_in_ffi_envelope(|| {
        let path = crate::cache::validate_cache_path(cache_path)?;
        let entries: Vec<AndroidMediaEntry> = serde_json::from_str(entries_json)
            .map_err(|e| format!("invalid entries JSON: {e}"))?;
        let (cache_load_ms, cache_hits, missing_pairs) =
            crate::cache::load_and_diff(&path, &entries);
        let missing = missing_pairs
            .into_iter()
            .map(|(index, needs_exact_hash)| DiffCacheItem {
                index,
                needs_exact_hash,
            })
            .collect();

        Ok(DiffCacheData {
            total_entries: entries.len(),
            cache_hits,
            cache_load_ms,
            missing,
        })
    })
}

/// Ingests a chunk of `MediaStore` entries, merges into the Rust-owned cache at `cache_path`,
/// checkpoints atomically, and returns lean counts + warnings + timing telemetry (`REQ-AND-006`).
pub fn ingest_chunk_to_cache_json(cache_path: &str, chunk_json: &str) -> String {
    execute_in_ffi_envelope(|| {
        let path = crate::cache::validate_cache_path(cache_path)?;
        let req: IngestChunkRequest = serde_json::from_str(chunk_json)
            .map_err(|e| format!("invalid IngestChunkRequest JSON: {e}"))?;

        let mut config = ChaffConfig {
            face_shield_enabled: req.face_shield_enabled.unwrap_or(true),
            ..ChaffConfig::default()
        };
        if let Some(raw_face_thresh) = req.face_shield_threshold {
            let score = ConfidenceScore::try_new(raw_face_thresh).map_err(|e| e.to_string())?;
            config.face_shield_threshold = score;
            config.face_shield_min_confidence = score;
        }
        if let Some(raw_meme_thresh) = req.meme_threshold {
            let score = ConfidenceScore::try_new(raw_meme_thresh).map_err(|e| e.to_string())?;
            config.meme_threshold = score;
            config.meme_score_threshold = score;
        }

        let flush_to_disk = req.flush_to_disk.unwrap_or(true);
        if req.entries.is_empty() {
            let cache_save_ms = crate::cache::merge_and_checkpoint(
                &path,
                Vec::new(),
                Vec::new(),
                flush_to_disk,
            )?;
            return Ok(IngestChunkToCacheData {
                ingested_count: 0,
                warnings: Vec::new(),
                timings: ChunkIngestTimings::default(),
                cache_save_ms,
            });
        }

        let mut entry_meta_by_path: HashMap<String, (u64, u64)> =
            HashMap::with_capacity(req.entries.len());
        let mut scan_inputs = Vec::with_capacity(req.entries.len());
        for entry in &req.entries {
            entry_meta_by_path.insert(
                entry.path.clone(),
                (
                    entry.size_bytes.unwrap_or(0),
                    entry.modified_epoch_secs.unwrap_or(0),
                ),
            );
            let entry_path = PathBuf::from(&entry.path);
            let precomputed_face_score = resolve_precomputed_face_score(
                req.face_scores.as_ref(),
                Some(entry.content_uri.as_str()),
                &entry_path,
            );
            scan_inputs.push(ScanEntryInput {
                path: entry_path,
                content_uri: Some(entry.content_uri.clone()),
                size_bytes: entry.size_bytes,
                modified_epoch_secs: entry.modified_epoch_secs,
                date_taken_epoch_secs: entry.date_taken_epoch_secs,
                precomputed_face_score,
                needs_exact_hash: entry.needs_exact_hash.unwrap_or(true),
            });
        }

        let heuristic = HeuristicFaceDetector;
        let noop = NoopFaceDetector;
        let fallback_detector: &dyn FaceDetector = if config.face_shield_enabled {
            &heuristic
        } else {
            &noop
        };

        let out = ingest_entries_chunk(&scan_inputs, &config, fallback_detector);
        let ingested_count = out.records.len();
        let new_skipped: Vec<crate::cache::SkippedCacheEntry> = out
            .warnings
            .iter()
            .filter_map(|w| {
                let path_str = w.path.to_string_lossy().into_owned();
                let &(size_bytes, modified_epoch_secs) = entry_meta_by_path.get(&path_str)?;
                Some(crate::cache::SkippedCacheEntry {
                    path: path_str,
                    size_bytes,
                    modified_epoch_secs,
                    reason: w.reason.clone(),
                })
            })
            .collect();
        let cache_save_ms =
            crate::cache::merge_and_checkpoint(&path, out.records, new_skipped, flush_to_disk)?;

        Ok(IngestChunkToCacheData {
            ingested_count,
            warnings: out.warnings,
            timings: out.timings,
            cache_save_ms,
        })
    })
}

/// Reads cached records directly inside Rust from `cache_path`, refreshes `content_uri` mappings
/// against `active_entries_json`, runs the 6-stage planner, and returns only the lean
/// `ScanResponseDto` (`REQ-AND-006`).
pub fn finalize_from_cache_json(
    cache_path: &str,
    active_entries_json: &str,
    options_json: &str,
) -> String {
    execute_in_ffi_envelope(|| {
        let path = crate::cache::validate_cache_path(cache_path)?;
        let active_entries: Vec<AndroidMediaEntry> = serde_json::from_str(active_entries_json)
            .map_err(|e| format!("invalid active_entries JSON: {e}"))?;
        let req: FinalizeOptionsRequest = serde_json::from_str(options_json)
            .map_err(|e| format!("invalid FinalizeOptionsRequest JSON: {e}"))?;

        let proxy_scan_req = ScanRequest {
            now_epoch_secs: req.now_epoch_secs,
            run_id: req.run_id.clone(),
            memes_only: req.memes_only,
            enable_ghost_diet: req.enable_ghost_diet,
            meme_threshold: req.meme_threshold,
            face_shield_enabled: req.face_shield_enabled,
            face_shield_threshold: req.face_shield_threshold,
            screenshot_ttl_hours: req.screenshot_ttl_hours,
            diet_min_bytes: req.diet_min_bytes,
            ..ScanRequest::default()
        };
        let config = build_scan_config(&proxy_scan_req)?;
        let now_epoch_secs = req.now_epoch_secs.unwrap_or_else(current_epoch_secs);
        let run_id = req
            .run_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("android-run-{now_epoch_secs}"));

        let core_records = crate::cache::resolve_active_records(&path, &active_entries);
        let scan_res =
            finalize_ingested_records(&core_records, req.warnings, &config, now_epoch_secs, &run_id)
                .map_err(|e| e.to_string())?;

        Ok(build_scan_gallery_data(scan_res))
    })
}
