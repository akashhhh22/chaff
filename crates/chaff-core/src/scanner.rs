//! Pure-stdlib `std::fs::read_dir` walker, `rayon` streaming ingestion, and unified priority
//! planner (`REQ-ARCH-001..003`, `REQ-AND-004`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{BufReader, Cursor};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant, UNIX_EPOCH};

use image::{DynamicImage, ImageReader, Limits};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::cluster::{
    BurstCluster, QualityScore, cluster_and_judge_bursts, cluster_exact_duplicates,
    cluster_near_duplicates_with_luma, score_quality_from_preview,
};
use crate::config::ChaffConfig;
use crate::diet::plan_diet_candidates;
use crate::error::ChaffError;
use crate::exif::{parse_camera_exif_from_bytes, parse_camera_exif_from_reader};
use crate::hash::{
    compute_perceptual_hash_from_gray, downscale_shared_preview, hash_bytes_blake3,
};
use crate::meme::{
    FaceDetector, MemeAssessment, MemeSignal, apply_repeated_forward_boost,
    evaluate_meme_from_preview, record_meme_assessment,
};
use crate::model::{
    ActionPlan, CameraExif, ClutterKind, ConfidenceScore, Disposition, FolderOrigin, MediaId,
    MediaItem, ProtectionLock,
};
use crate::quality::{LumaStats, classify_quality_defect, compute_luma_stats_from_preview};
use crate::screenshot::{
    compute_flat_ui_ratio_from_preview, evaluate_screenshot_expiration, is_screenshot,
};
use crate::social::{SocialClassification, classify_social_with_hints};

const TRASH_DIR_NAME: &str = ".chaff-trash";
const MAX_INGEST_FILE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_IMAGE_DIMENSION: u32 = 16_384;
const MAX_IMAGE_DECODE_ALLOC_BYTES: u64 = 128 * 1024 * 1024;

fn bounded_ingest_pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 4));
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|idx| format!("chaff-ingest-{idx}"))
            .build()
            .ok()
    })
    .as_ref()
}

fn safe_image_limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_IMAGE_DECODE_ALLOC_BYTES);
    limits
}

fn unique_size_sentinel_hash(id: MediaId, byte_size: u64, path: &Path) -> [u8; 32] {
    let path_str = path.to_string_lossy();
    let mut buf = Vec::with_capacity(36 + path_str.len());
    buf.extend_from_slice(b"chaff-skip-exact-v1\0");
    buf.extend_from_slice(&id.get().to_le_bytes());
    buf.extend_from_slice(&byte_size.to_le_bytes());
    buf.extend_from_slice(path_str.as_bytes());
    hash_bytes_blake3(&buf)
}

const fn default_needs_exact_hash() -> bool {
    true
}

/// Explicit media entry supplied by platform catalog providers such as Android `MediaStore` (`REQ-AND-004`, `REQ-AND-006`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanEntryInput {
    pub path: PathBuf,
    pub content_uri: Option<String>,
    pub size_bytes: Option<u64>,
    pub modified_epoch_secs: Option<u64>,
    #[serde(default)]
    pub date_taken_epoch_secs: Option<u64>,
    pub precomputed_face_score: Option<ConfidenceScore>,
    #[serde(default = "default_needs_exact_hash")]
    pub needs_exact_hash: bool,
}

/// Non-fatal warning recorded for unreadable or corrupt media files during scanning (`REQ-ARCH-003`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanWarning {
    pub path: PathBuf,
    pub reason: String,
}

/// Aggregated category counts and reclaimable byte totals for a gallery scan (`REQ-ARCH-003`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ScanReport {
    pub scanned_files: usize,
    pub protected_items: usize,
    pub face_shielded_items: usize,
    pub exact_duplicates: usize,
    pub near_duplicates: usize,
    pub burst_rejects: usize,
    pub memes: usize,
    pub pocket_dark: usize,
    pub overexposed: usize,
    pub blurry: usize,
    pub expired_screenshots: usize,
    pub ghost_diet_candidates: usize,
    #[serde(default)]
    pub social_items: usize,
    pub total_planned_actions: usize,
    pub total_reclaimable_bytes: u64,
    pub warnings_count: usize,
}

/// Paired exact or near-duplicate comparison group linking kept winner to duplicate copies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicateGroup {
    pub is_exact: bool,
    pub winner_id: MediaId,
    pub copy_ids: Vec<MediaId>,
}

/// Complete output of Phase 1 streaming gallery scan and multi-stage planning (`REQ-ARCH-003`, `REQ-AND-004`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScanResult {
    pub items: Vec<MediaItem>,
    pub meme_assessments: BTreeMap<MediaId, MemeAssessment>,
    #[serde(default)]
    pub social_classifications: BTreeMap<MediaId, SocialClassification>,
    #[serde(default)]
    pub burst_groups: Vec<BurstCluster>,
    #[serde(default)]
    pub duplicate_groups: Vec<DuplicateGroup>,
    pub content_uris: BTreeMap<MediaId, String>,
    pub report: ScanReport,
    pub plan: ActionPlan,
    pub warnings: Vec<ScanWarning>,
}

/// Serializable per-image extracted feature record returned by chunked ingestion and cached
/// incrementally across repeat scans (`REQ-ARCH-003`, `REQ-AND-006`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IngestedRecord {
    pub item: MediaItem,
    pub content_uri: Option<String>,
    pub quality_score: QualityScore,
    pub luma_stats: LumaStats,
    pub flat_ui_ratio: f32,
    pub meme_assessment: MemeAssessment,
    #[serde(default = "default_needs_exact_hash")]
    pub exact_hash_computed: bool,
}

/// Cumulative worker-thread timing breakdown (milliseconds) across a chunk ingestion batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ChunkIngestTimings {
    pub io_exif_ms: u64,
    pub decode_ms: u64,
    pub resize_and_features_ms: u64,
}

/// Output of ingesting a single batch of media entries (`REQ-AND-006`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ChunkIngestResult {
    pub records: Vec<IngestedRecord>,
    pub warnings: Vec<ScanWarning>,
    #[serde(default)]
    pub timings: ChunkIngestTimings,
}

type IngestedMedia = IngestedRecord;

struct FixedFaceDetector(ConfidenceScore);

impl FaceDetector for FixedFaceDetector {
    fn face_confidence(&self, _image: &DynamicImage) -> ConfidenceScore {
        self.0
    }
}

fn is_supported_media_file(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    if file_name.ends_with(".chaff.tmp") {
        return false;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "jpg" | "jpeg" | "png" | "webp"
    )
}

/// Recursively discovers supported image files (`.jpg`, `.jpeg`, `.png`, `.webp`) under `root`
/// using only `std::fs::read_dir`, skipping `.chaff-trash`, symlinks, and unsupported extensions
/// (`REQ-ARCH-002`).
pub fn discover_media_files(root: &Path) -> Result<Vec<PathBuf>, ChaffError> {
    let root_meta = fs::symlink_metadata(root)?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(ChaffError::InvalidTrashTarget {
            path: root.to_path_buf(),
            reason: "scan root must be a real directory (not a symlink or file)".to_owned(),
        });
    }

    let mut discovered = Vec::new();
    let mut dir_stack = vec![root.to_path_buf()];

    while let Some(dir) = dir_stack.pop() {
        let entries = fs::read_dir(&dir)?;
        for entry_res in entries {
            let entry = entry_res?;
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };

            if meta.file_type().is_symlink() {
                continue;
            }

            if meta.is_dir() {
                if path.file_name().and_then(|n| n.to_str()) == Some(TRASH_DIR_NAME) {
                    continue;
                }
                dir_stack.push(path);
            } else if meta.is_file() && is_supported_media_file(&path) {
                discovered.push(path);
            }
        }
    }

    discovered.sort();
    Ok(discovered)
}

#[derive(Default)]
struct PhaseDurations {
    io_exif: Duration,
    decode: Duration,
    resize_and_features: Duration,
}

fn ingest_entry(
    entry: &ScanEntryInput,
    config: &ChaffConfig,
    fallback_face_detector: &dyn FaceDetector,
) -> Result<(IngestedMedia, PhaseDurations), ScanWarning> {
    let path = &entry.path;
    let warn = |reason: String| ScanWarning {
        path: path.to_path_buf(),
        reason,
    };

    let t_io = Instant::now();
    let meta = fs::metadata(path).map_err(|e| warn(e.to_string()))?;
    let disk_len = meta.len();
    if disk_len > MAX_INGEST_FILE_BYTES {
        return Err(warn(format!(
            "file size ({disk_len} bytes) exceeds 128 MiB safety limit"
        )));
    }
    let byte_size = entry.size_bytes.filter(|&s| s > 0).unwrap_or(disk_len);
    if byte_size == 0 || disk_len == 0 {
        return Err(warn("file is empty (0 bytes)".to_owned()));
    }

    let modified_at_unix_secs = entry.modified_epoch_secs.unwrap_or_else(|| {
        meta.modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs())
    });

    let (effective_size, id, blake3_hash, exif, dyn_img, exact_hash_computed, io_exif, decode) =
        if entry.needs_exact_hash {
            let raw_bytes = fs::read(path).map_err(|e| warn(e.to_string()))?;
            let actual_size = raw_bytes.len() as u64;
            if actual_size == 0 {
                return Err(warn("file is empty (0 bytes)".to_owned()));
            }
            let eff_size = if entry.size_bytes.is_some() {
                byte_size
            } else {
                actual_size
            };
            let item_id = MediaId::from_path_and_size(path, eff_size);
            let digest = hash_bytes_blake3(&raw_bytes);
            let parsed_exif = parse_camera_exif_from_bytes(&raw_bytes);
            let io_dur = t_io.elapsed();

            let t_decode = Instant::now();
            let mut reader = ImageReader::new(Cursor::new(&raw_bytes))
                .with_guessed_format()
                .map_err(|e| warn(e.to_string()))?;
            reader.limits(safe_image_limits());
            let decoded = reader.decode().map_err(|e| warn(e.to_string()))?;
            let decode_dur = t_decode.elapsed();
            drop(raw_bytes);
            (
                eff_size,
                item_id,
                digest,
                parsed_exif,
                decoded,
                true,
                io_dur,
                decode_dur,
            )
        } else {
            let eff_size = if entry.size_bytes.is_some() {
                byte_size
            } else {
                disk_len
            };
            let item_id = MediaId::from_path_and_size(path, eff_size);
            let parsed_exif = File::open(path).ok().and_then(|file| {
                let mut exif_reader = BufReader::new(file);
                parse_camera_exif_from_reader(&mut exif_reader)
            });
            let sentinel = unique_size_sentinel_hash(item_id, eff_size, path);
            let io_dur = t_io.elapsed();

            let t_decode = Instant::now();
            let decode_file = File::open(path).map_err(|e| warn(e.to_string()))?;
            let mut reader = ImageReader::new(BufReader::new(decode_file))
                .with_guessed_format()
                .map_err(|e| warn(e.to_string()))?;
            reader.limits(safe_image_limits());
            let decoded = reader.decode().map_err(|e| warn(e.to_string()))?;
            let decode_dur = t_decode.elapsed();
            (
                eff_size,
                item_id,
                sentinel,
                parsed_exif,
                decoded,
                false,
                io_dur,
                decode_dur,
            )
        };

    let (w, h) = (dyn_img.width(), dyn_img.height());
    if w == 0 || h == 0 {
        return Err(warn("image has zero width or height".to_owned()));
    }

    let t_feat = Instant::now();
    // Single-pass SIMD downscale into a shared <= 256px RGB + Grayscale preview buffer.
    let shared_preview = downscale_shared_preview(&dyn_img, config.preview_max_edge.min(256))
        .map_err(|e| warn(e.to_string()))?;
    let perceptual_hash =
        compute_perceptual_hash_from_gray(&shared_preview.gray).map_err(|e| warn(e.to_string()))?;
    let quality_score = score_quality_from_preview(&shared_preview.gray, w, h);
    let luma_stats = compute_luma_stats_from_preview(&shared_preview.gray);
    let flat_ui_ratio = compute_flat_ui_ratio_from_preview(&shared_preview.gray);

    let origin = FolderOrigin::from_path(path);
    let mut probe_item = MediaItem::new(
        id,
        path.to_path_buf(),
        effective_size,
        modified_at_unix_secs,
        (w, h),
        origin,
        exif.clone(),
        blake3_hash,
        perceptual_hash,
    );

    let fixed_detector;
    let active_detector: &dyn FaceDetector = match entry.precomputed_face_score {
        Some(score) => {
            fixed_detector = FixedFaceDetector(score);
            &fixed_detector
        }
        None => fallback_face_detector,
    };

    // Extract pixel-based meme & face confidence signals from the shared preview while deferring
    // ProtectionLock attachment to finalize_ingested_records so cached records adapt to runtime options.
    let meme_assessment = evaluate_meme_from_preview(
        &mut probe_item,
        &shared_preview,
        &dyn_img,
        1,
        config,
        active_detector,
    );
    let mut item = MediaItem::new(
        id,
        path.to_path_buf(),
        effective_size,
        modified_at_unix_secs,
        (w, h),
        origin,
        exif,
        blake3_hash,
        perceptual_hash,
    );
    item.date_taken_at_unix_secs = entry.date_taken_epoch_secs;

    // REQ-ARCH-003: explicitly drop the decoded bitmap and shared preview inside the rayon worker closure.
    drop(shared_preview);
    drop(dyn_img);
    let resize_and_features = t_feat.elapsed();

    Ok((
        IngestedMedia {
            item,
            content_uri: entry.content_uri.clone(),
            quality_score,
            luma_stats,
            flat_ui_ratio,
            meme_assessment,
            exact_hash_computed,
        },
        PhaseDurations {
            io_exif,
            decode,
            resize_and_features,
        },
    ))
}

fn is_camera_keeper(item: &MediaItem) -> bool {
    item.origin == FolderOrigin::Camera
        || item
            .exif
            .as_ref()
            .is_some_and(CameraExif::has_optical_signature)
}

/// Streams all supported media under `root` in parallel via `rayon`, immediately dropping decoded
/// `DynamicImage` frames inside each worker closure (`REQ-ARCH-003`), and builds a deterministic
/// [`ActionPlan`].
pub fn scan_and_plan(
    root: &Path,
    config: &ChaffConfig,
    face_detector: &dyn FaceDetector,
    now_epoch_secs: u64,
    run_id: &str,
) -> Result<ScanResult, ChaffError> {
    let entries: Vec<ScanEntryInput> = discover_media_files(root)?
        .into_iter()
        .map(|path| ScanEntryInput {
            path,
            content_uri: None,
            size_bytes: None,
            modified_epoch_secs: None,
            date_taken_epoch_secs: None,
            precomputed_face_score: None,
            needs_exact_hash: true,
        })
        .collect();

    scan_entries_and_plan(&entries, config, face_detector, now_epoch_secs, run_id)
}

/// Ingests a chunk of [`ScanEntryInput`] items using a bounded `rayon` worker pool
/// (`min(4, available_parallelism)`) and strict `image::Limits` (`REQ-AND-006`).
pub fn ingest_entries_chunk(
    entries: &[ScanEntryInput],
    config: &ChaffConfig,
    fallback_face_detector: &dyn FaceDetector,
) -> ChunkIngestResult {
    let run_batch = || -> Vec<Result<(IngestedRecord, PhaseDurations), ScanWarning>> {
        entries
            .par_iter()
            .map(|entry| ingest_entry(entry, config, fallback_face_detector))
            .collect()
    };

    let ingested_results = match bounded_ingest_pool() {
        Some(pool) => pool.install(run_batch),
        None => run_batch(),
    };

    let mut records = Vec::with_capacity(ingested_results.len());
    let mut warnings = Vec::new();
    let mut total_io = Duration::ZERO;
    let mut total_decode = Duration::ZERO;
    let mut total_feat = Duration::ZERO;
    for res in ingested_results {
        match res {
            Ok((rec, dur)) => {
                total_io += dur.io_exif;
                total_decode += dur.decode;
                total_feat += dur.resize_and_features;
                records.push(rec);
            }
            Err(w) => warnings.push(w),
        }
    }

    ChunkIngestResult {
        records,
        warnings,
        timings: ChunkIngestTimings {
            io_exif_ms: total_io.as_millis() as u64,
            decode_ms: total_decode.as_millis() as u64,
            resize_and_features_ms: total_feat.as_millis() as u64,
        },
    }
}

/// Runs the deterministic 6-stage Chaff planning pipeline over pre-ingested [`IngestedRecord`]s
/// (fresh + cached) without re-decoding image files (`REQ-AND-006`).
pub fn finalize_ingested_records(
    records: &[IngestedRecord],
    warnings: Vec<ScanWarning>,
    config: &ChaffConfig,
    now_epoch_secs: u64,
    run_id: &str,
) -> Result<ScanResult, ChaffError> {
    let mut items = Vec::with_capacity(records.len());
    let mut content_uris = BTreeMap::new();
    let mut quality_by_id = BTreeMap::new();
    let mut luma_by_id = BTreeMap::new();
    let mut flat_ui_by_id = BTreeMap::new();
    let mut meme_by_id = BTreeMap::new();
    let mut forward_counts = BTreeMap::new();
    let mut seen_ids = BTreeSet::new();

    for rec in records {
        let id = rec.item.id;
        if !seen_ids.insert(id) {
            continue;
        }

        // Rebuild a clean MediaItem preserving only explicit UserPinned locks so cached records
        // dynamically re-evaluate FaceShieldProtected / BurstWinner / CameraOriginalProtected.
        let mut item = MediaItem::new(
            rec.item.id,
            rec.item.path.clone(),
            rec.item.byte_size,
            rec.item.modified_at_unix_secs,
            rec.item.dimensions,
            rec.item.origin,
            rec.item.exif.clone(),
            rec.item.blake3_hash,
            rec.item.perceptual_hash,
        );
        item.date_taken_at_unix_secs = rec.item.date_taken_at_unix_secs;
        if rec.item.has_protection_lock(ProtectionLock::UserPinned) {
            item.add_protection_lock(ProtectionLock::UserPinned);
        }

        let mut assess = rec.meme_assessment.clone();
        if let Some(pos) = assess
            .signals
            .iter()
            .position(|s| *s == MemeSignal::RepeatedForwardBoost)
        {
            assess.signals.remove(pos);
            assess.meme_score =
                ConfidenceScore::clamped(assess.meme_score.get().saturating_sub(15));
        }

        let shield_triggered = config.face_shield_enabled
            && assess.face_confidence >= config.effective_face_shield_threshold();
        assess.face_shield_triggered = shield_triggered;
        if shield_triggered && !is_camera_keeper(&item) {
            item.add_protection_lock(ProtectionLock::FaceShieldProtected);
            assess.recommended_disposition = Disposition::Keep;
        }

        if let Some(ref uri) = rec.content_uri {
            content_uris.insert(id, uri.clone());
        }
        quality_by_id.insert(id, rec.quality_score);
        luma_by_id.insert(id, rec.luma_stats);
        flat_ui_by_id.insert(id, rec.flat_ui_ratio);
        meme_by_id.insert(id, assess);
        forward_counts.insert(id, 1usize);
        items.push(item);
    }

    let mut exact_probe = items.clone();
    let exact_clusters = cluster_exact_duplicates(&mut exact_probe);

    let mut exact_reject_ids = BTreeSet::new();
    for cluster in &exact_clusters {
        let size = 1 + cluster.duplicate_ids.len() + cluster.protected_retained_ids.len();
        if let Some(cnt) = forward_counts.get_mut(&cluster.winner_id) {
            *cnt = (*cnt).max(size);
        }
        for &id in cluster
            .duplicate_ids
            .iter()
            .chain(cluster.protected_retained_ids.iter())
        {
            exact_reject_ids.insert(id);
            if let Some(cnt) = forward_counts.get_mut(&id) {
                *cnt = (*cnt).max(size);
            }
        }
    }

    let mut burst_probe: Vec<MediaItem> = items
        .iter()
        .filter(|i| !exact_reject_ids.contains(&i.id))
        .cloned()
        .collect();
    let burst_clusters = cluster_and_judge_bursts(&mut burst_probe, &quality_by_id, config);
    let mut burst_reject_ids = BTreeSet::new();
    for b in &burst_clusters {
        for &id in b.rejected_ids.iter().chain(b.protected_retained_ids.iter()) {
            burst_reject_ids.insert(id);
        }
    }

    let mut near_probe: Vec<MediaItem> = items
        .iter()
        .filter(|i| !exact_reject_ids.contains(&i.id) && !burst_reject_ids.contains(&i.id))
        .cloned()
        .collect();
    let mean_luma_by_id: BTreeMap<MediaId, f64> = luma_by_id
        .iter()
        .map(|(&id, s)| (id, s.mean_luma))
        .collect();
    let near_clusters = cluster_near_duplicates_with_luma(&mut near_probe, &mean_luma_by_id, config);
    for cluster in &near_clusters {
        let size = 1 + cluster.duplicate_ids.len() + cluster.protected_retained_ids.len();
        if let Some(cnt) = forward_counts.get_mut(&cluster.winner_id) {
            *cnt = (*cnt).max(size);
        }
        for &id in cluster
            .duplicate_ids
            .iter()
            .chain(cluster.protected_retained_ids.iter())
        {
            if let Some(cnt) = forward_counts.get_mut(&id) {
                *cnt = (*cnt).max(size);
            }
        }
    }

    for item in &items {
        if let Some(assess) = meme_by_id.get_mut(&item.id) {
            let count = forward_counts.get(&item.id).copied().unwrap_or(1);
            apply_repeated_forward_boost(assess, item, count, config);
        }
    }

    let index_by_id: BTreeMap<MediaId, usize> =
        items.iter().enumerate().map(|(idx, i)| (i.id, idx)).collect();

    if !config.memes_only {
        for b in &burst_clusters {
            if let Some(&idx) = index_by_id.get(&b.winner_id) {
                items[idx].add_protection_lock(ProtectionLock::BurstWinner);
            }
        }
        for c in exact_clusters.iter().chain(near_clusters.iter()) {
            if let Some(&idx) = index_by_id.get(&c.winner_id) {
                let item = &items[idx];
                let is_unprotected_meme = !is_camera_keeper(item)
                    && !item.is_protected()
                    && meme_by_id
                        .get(&c.winner_id)
                        .is_some_and(|m| m.recommended_disposition != Disposition::Keep);
                let is_expired_screen = evaluate_screenshot_expiration(
                    item,
                    flat_ui_by_id.get(&c.winner_id).copied(),
                    now_epoch_secs,
                    config,
                )
                .is_some();
                let is_optical_defect = !is_screenshot(
                    item,
                    flat_ui_by_id.get(&c.winner_id).copied(),
                    config,
                ) && luma_by_id
                    .get(&c.winner_id)
                    .and_then(|s| classify_quality_defect(item, s, config))
                    .is_some();

                if !is_unprotected_meme && !is_expired_screen && !is_optical_defect {
                    items[idx].add_protection_lock(ProtectionLock::CameraOriginalProtected);
                }
            }
        }
    }

    let mut plan = ActionPlan::new(run_id, now_epoch_secs)?;
    let mut scheduled_ids = BTreeSet::new();

    if !config.memes_only {
        for c in &exact_clusters {
            for &id in c
                .duplicate_ids
                .iter()
                .chain(c.protected_retained_ids.iter())
            {
                if scheduled_ids.contains(&id) {
                    continue;
                }
                if let Some(&idx) = index_by_id.get(&id) {
                    let item = &items[idx];
                    let verdict = plan.evaluate_candidate(
                        item,
                        Disposition::AutoTrash,
                        ClutterKind::ExactDuplicate,
                        ConfidenceScore::MAX,
                        item.byte_size,
                    )?;
                    if verdict.into_action_kind().is_some() {
                        scheduled_ids.insert(id);
                    }
                }
            }
        }

        for b in &burst_clusters {
            for &id in b.rejected_ids.iter().chain(b.protected_retained_ids.iter()) {
                if scheduled_ids.contains(&id) {
                    continue;
                }
                if let Some(&idx) = index_by_id.get(&id) {
                    let item = &items[idx];
                    let verdict = plan.evaluate_candidate(
                        item,
                        Disposition::AutoTrash,
                        ClutterKind::BurstInferior,
                        ConfidenceScore::clamped(85),
                        item.byte_size,
                    )?;
                    if verdict.into_action_kind().is_some() {
                        scheduled_ids.insert(id);
                    }
                }
            }
        }

        for c in &near_clusters {
            for &id in c
                .duplicate_ids
                .iter()
                .chain(c.protected_retained_ids.iter())
            {
                if scheduled_ids.contains(&id) {
                    continue;
                }
                if let Some(&idx) = index_by_id.get(&id) {
                    let item = &items[idx];
                    let verdict = plan.evaluate_candidate(
                        item,
                        Disposition::AutoTrash,
                        ClutterKind::NearDuplicate,
                        ConfidenceScore::clamped(90),
                        item.byte_size,
                    )?;
                    if verdict.into_action_kind().is_some() {
                        scheduled_ids.insert(id);
                    }
                }
            }
        }
    }

    for item in &mut items {
        if scheduled_ids.contains(&item.id) {
            continue;
        }
        if let Some(assess) = meme_by_id.get_mut(&item.id) {
            if assess.face_shield_triggered && !is_camera_keeper(item) {
                item.add_protection_lock(ProtectionLock::FaceShieldProtected);
                assess.recommended_disposition = Disposition::Keep;
            }
            let verdict = record_meme_assessment(&mut plan, item, assess, config)?;
            if verdict.into_action_kind().is_some() {
                scheduled_ids.insert(item.id);
            }
        }
    }

    if !config.memes_only {
        for item in &items {
            if scheduled_ids.contains(&item.id) {
                continue;
            }
            let ratio = flat_ui_by_id.get(&item.id).copied();
            if is_screenshot(item, ratio, config) {
                continue;
            }
            if let Some(stats) = luma_by_id.get(&item.id)
                && let Some((clutter, confidence)) = classify_quality_defect(item, stats, config)
            {
                let verdict = plan.evaluate_candidate(
                    item,
                    Disposition::AutoTrash,
                    clutter,
                    confidence,
                    item.byte_size,
                )?;
                if verdict.into_action_kind().is_some() {
                    scheduled_ids.insert(item.id);
                }
            }
        }

        for item in &items {
            if scheduled_ids.contains(&item.id) {
                continue;
            }
            let ratio = flat_ui_by_id.get(&item.id).copied();
            if let Some(confidence) =
                evaluate_screenshot_expiration(item, ratio, now_epoch_secs, config)
            {
                let verdict = plan.evaluate_candidate(
                    item,
                    Disposition::AutoTrash,
                    ClutterKind::ExpiredScreenshot,
                    confidence,
                    item.byte_size,
                )?;
                if verdict.into_action_kind().is_some() {
                    scheduled_ids.insert(item.id);
                }
            }
        }

        if config.enable_ghost_diet {
            plan_diet_candidates(&mut plan, &items, config)?;
        }
    }

    let mut social_classifications = BTreeMap::new();
    for item in &items {
        let ratio = flat_ui_by_id.get(&item.id).copied();
        let is_shot = is_screenshot(item, ratio, config);
        let is_repeated_forward = forward_counts.get(&item.id).copied().unwrap_or(1) > 1;
        let is_poster = meme_by_id.get(&item.id).is_some_and(|m| {
            m.is_poster_or_flyer && !m.is_document_note && !m.face_shield_triggered
        });
        if let Some(cls) = classify_social_with_hints(item, is_repeated_forward, is_shot, is_poster)
        {
            social_classifications.insert(item.id, cls);
        }
    }

    let mut duplicate_groups = Vec::with_capacity(exact_clusters.len() + near_clusters.len());
    for c in &exact_clusters {
        let copy_ids: Vec<MediaId> = c
            .duplicate_ids
            .iter()
            .chain(c.protected_retained_ids.iter())
            .copied()
            .collect();
        if !copy_ids.is_empty() {
            duplicate_groups.push(DuplicateGroup {
                is_exact: true,
                winner_id: c.winner_id,
                copy_ids,
            });
        }
    }
    for c in &near_clusters {
        let copy_ids: Vec<MediaId> = c
            .duplicate_ids
            .iter()
            .chain(c.protected_retained_ids.iter())
            .copied()
            .collect();
        if !copy_ids.is_empty() {
            duplicate_groups.push(DuplicateGroup {
                is_exact: false,
                winner_id: c.winner_id,
                copy_ids,
            });
        }
    }

    let mut report = build_scan_report(&items, &plan, warnings.len());
    report.social_items = social_classifications.len();

    Ok(ScanResult {
        items,
        meme_assessments: meme_by_id,
        social_classifications,
        burst_groups: burst_clusters,
        duplicate_groups,
        content_uris,
        report,
        plan,
        warnings,
    })
}

/// Streams an explicit slice of [`ScanEntryInput`] items (from Android `MediaStore` or directory
/// discovery) across the bounded `rayon` worker pool and executes the deterministic 6-stage Chaff
/// planning pipeline (`REQ-ARCH-003`, `REQ-AND-004`, `REQ-AND-006`).
pub fn scan_entries_and_plan(
    entries: &[ScanEntryInput],
    config: &ChaffConfig,
    fallback_face_detector: &dyn FaceDetector,
    now_epoch_secs: u64,
    run_id: &str,
) -> Result<ScanResult, ChaffError> {
    let chunk = ingest_entries_chunk(entries, config, fallback_face_detector);
    finalize_ingested_records(&chunk.records, chunk.warnings, config, now_epoch_secs, run_id)
}

fn build_scan_report(items: &[MediaItem], plan: &ActionPlan, warnings_count: usize) -> ScanReport {
    let mut report = ScanReport {
        scanned_files: items.len(),
        protected_items: items.iter().filter(|i| i.is_protected()).count(),
        face_shielded_items: items
            .iter()
            .filter(|i| i.has_protection_lock(ProtectionLock::FaceShieldProtected))
            .count(),
        total_planned_actions: plan.actions().len(),
        total_reclaimable_bytes: plan.total_estimated_bytes_saved(),
        warnings_count,
        ..ScanReport::default()
    };

    for action in plan.actions() {
        match action.clutter() {
            ClutterKind::ExactDuplicate => report.exact_duplicates += 1,
            ClutterKind::NearDuplicate => report.near_duplicates += 1,
            ClutterKind::BurstInferior => report.burst_rejects += 1,
            ClutterKind::Meme => report.memes += 1,
            ClutterKind::PocketDark => report.pocket_dark += 1,
            ClutterKind::Overexposed => report.overexposed += 1,
            ClutterKind::Blurry => report.blurry += 1,
            ClutterKind::ExpiredScreenshot => report.expired_screenshots += 1,
            ClutterKind::OversizedKeeper => report.ghost_diet_candidates += 1,
        }
    }

    report
}
