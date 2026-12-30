//! Pure-stdlib `std::fs::read_dir` walker, `rayon` streaming ingestion, and unified priority
//! planner (`REQ-ARCH-001..003`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::cluster::{
    QualityScore, cluster_and_judge_bursts, cluster_exact_duplicates, cluster_near_duplicates,
    score_image_quality,
};
use crate::config::ChaffConfig;
use crate::diet::plan_diet_candidates;
use crate::error::ChaffError;
use crate::exif::parse_camera_exif_from_bytes;
use crate::hash::{compute_perceptual_hash, hash_bytes_blake3};
use crate::meme::{
    FaceDetector, MemeAssessment, apply_repeated_forward_boost, evaluate_meme,
    record_meme_assessment,
};
use crate::model::{
    ActionPlan, CameraExif, ClutterKind, ConfidenceScore, Disposition, FolderOrigin, MediaId,
    MediaItem, ProtectionLock,
};
use crate::quality::{LumaStats, classify_quality_defect, compute_luma_stats};
use crate::screenshot::{compute_flat_ui_ratio, evaluate_screenshot_expiration, is_screenshot};

const TRASH_DIR_NAME: &str = ".chaff-trash";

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
    pub total_planned_actions: usize,
    pub total_reclaimable_bytes: u64,
    pub warnings_count: usize,
}

/// Complete output of Phase 1 streaming gallery scan and multi-stage planning (`REQ-ARCH-003`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanResult {
    pub items: Vec<MediaItem>,
    pub report: ScanReport,
    pub plan: ActionPlan,
    pub warnings: Vec<ScanWarning>,
}

/// Compact scalar summary returned per worker task after dropping the decoded `DynamicImage` (`REQ-ARCH-003`).
struct IngestedMedia {
    item: MediaItem,
    quality_score: QualityScore,
    luma_stats: LumaStats,
    flat_ui_ratio: f32,
    meme_assessment: MemeAssessment,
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

fn ingest_single_file(
    path: &Path,
    config: &ChaffConfig,
    face_detector: &dyn FaceDetector,
) -> Result<IngestedMedia, ScanWarning> {
    let warn = |reason: String| ScanWarning {
        path: path.to_path_buf(),
        reason,
    };

    let meta = fs::metadata(path).map_err(|e| warn(e.to_string()))?;
    let byte_size = meta.len();
    if byte_size == 0 {
        return Err(warn("file is empty (0 bytes)".to_owned()));
    }

    let modified_at_unix_secs = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());

    let raw_bytes = fs::read(path).map_err(|e| warn(e.to_string()))?;
    let blake3_hash = hash_bytes_blake3(&raw_bytes);
    let exif = parse_camera_exif_from_bytes(&raw_bytes);
    let dyn_img = image::load_from_memory(&raw_bytes).map_err(|e| warn(e.to_string()))?;
    drop(raw_bytes);

    let (w, h) = (dyn_img.width(), dyn_img.height());
    if w == 0 || h == 0 {
        return Err(warn("image has zero width or height".to_owned()));
    }

    let perceptual_hash =
        compute_perceptual_hash(&dyn_img).map_err(|e| warn(e.to_string()))?;
    let quality_score = score_image_quality(&dyn_img, config.preview_max_edge)
        .map_err(|e| warn(e.to_string()))?;
    let luma_stats = compute_luma_stats(&dyn_img, config.preview_max_edge)
        .map_err(|e| warn(e.to_string()))?;
    let flat_ui_ratio = compute_flat_ui_ratio(&dyn_img, config.preview_max_edge)
        .map_err(|e| warn(e.to_string()))?;

    let id = MediaId::from_path_and_size(path, byte_size);
    let origin = FolderOrigin::from_path(path);
    let mut probe_item = MediaItem::new(
        id,
        path.to_path_buf(),
        byte_size,
        modified_at_unix_secs,
        (w, h),
        origin,
        exif.clone(),
        blake3_hash,
        perceptual_hash,
    );

    // Extract pixel-based meme & face confidence signals now, while deferring ProtectionLock
    // attachment to Step 3 of `scan_and_plan` (after Step 1/2 duplicate & burst judging).
    let meme_assessment = evaluate_meme(&mut probe_item, &dyn_img, 1, config, face_detector);
    let item = MediaItem::new(
        id,
        path.to_path_buf(),
        byte_size,
        modified_at_unix_secs,
        (w, h),
        origin,
        exif,
        blake3_hash,
        perceptual_hash,
    );

    // REQ-ARCH-003: explicitly drop the decoded bitmap inside the rayon worker closure.
    drop(dyn_img);

    Ok(IngestedMedia {
        item,
        quality_score,
        luma_stats,
        flat_ui_ratio,
        meme_assessment,
    })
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
/// [`ActionPlan`] across exact duplicates -> bursts/near-duplicates -> memes/Face Shield ->
/// exposure/blur defects -> screenshot TTL -> optional Ghost Diet.
pub fn scan_and_plan(
    root: &Path,
    config: &ChaffConfig,
    face_detector: &dyn FaceDetector,
    now_epoch_secs: u64,
    run_id: &str,
) -> Result<ScanResult, ChaffError> {
    let paths = discover_media_files(root)?;

    let ingested_results: Vec<Result<IngestedMedia, ScanWarning>> = paths
        .par_iter()
        .map(|path| ingest_single_file(path, config, face_detector))
        .collect();

    let mut items = Vec::with_capacity(ingested_results.len());
    let mut quality_by_id = BTreeMap::new();
    let mut luma_by_id = BTreeMap::new();
    let mut flat_ui_by_id = BTreeMap::new();
    let mut meme_by_id = BTreeMap::new();
    let mut forward_counts = BTreeMap::new();
    let mut warnings = Vec::new();

    for res in ingested_results {
        match res {
            Ok(ing) => {
                let id = ing.item.id;
                quality_by_id.insert(id, ing.quality_score);
                luma_by_id.insert(id, ing.luma_stats);
                flat_ui_by_id.insert(id, ing.flat_ui_ratio);
                meme_by_id.insert(id, ing.meme_assessment);
                forward_counts.insert(id, 1usize);
                items.push(ing.item);
            }
            Err(w) => warnings.push(w),
        }
    }

    // Run cluster discovery on lightweight metadata clones first so we compute forward counts
    // and only lock true non-meme originals when not operating in `--memes-only` mode.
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

    // Stage 2a probe: rapid-fire camera bursts among items not rejected as exact duplicates.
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

    // Stage 2b probe: perceptual near-duplicates among remaining items.
    let mut near_probe: Vec<MediaItem> = items
        .iter()
        .filter(|i| !exact_reject_ids.contains(&i.id) && !burst_reject_ids.contains(&i.id))
        .cloned()
        .collect();
    let near_clusters = cluster_near_duplicates(&mut near_probe, config);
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

    // Apply repeated-forward boost to meme assessments now that cluster sizes are known.
    for item in &items {
        if let Some(assess) = meme_by_id.get_mut(&item.id) {
            let count = forward_counts.get(&item.id).copied().unwrap_or(1);
            apply_repeated_forward_boost(assess, item, count, config);
        }
    }

    // Attach survivor ProtectionLocks onto real `items` (excluding unprotected viral memes
    // so duplicate meme copies don't shield one copy from Meme Terminator).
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
                        .is_some_and(|m| m.meme_score >= config.effective_meme_threshold());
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
        // Priority 1: Exact duplicates (REQ-DUP-001)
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

        // Priority 2a: Burst rejects (REQ-DUP-003)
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

        // Priority 2b: Perceptual near-duplicates (REQ-DUP-002)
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

    // Priority 3: Meme Terminator + Face Shield (REQ-MEME-001..003)
    // Attach FaceShieldProtected to any non-scheduled EXIF-stripped / messaging / meme-candidate
    // item whose face confidence met threshold so real family photos never get deleted.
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
        // Priority 4: Pocket-dark / Overexposed / Blurry sweeper (REQ-BLUR-001..003)
        // Exclude screenshots (light-mode white UIs & dark-mode OLED UIs belong to Screenshot TTL).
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

        // Priority 5: Screenshot TTL Decay (REQ-SHOT-001..002)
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

        // Priority 6: Optional Ghost Diet keeper compaction (REQ-DIET-001..003)
        if config.enable_ghost_diet {
            plan_diet_candidates(&mut plan, &items, config)?;
        }
    }

    let report = build_scan_report(&items, &plan, warnings.len());

    Ok(ScanResult {
        items,
        report,
        plan,
        warnings,
    })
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
