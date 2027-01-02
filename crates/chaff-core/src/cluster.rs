//! Exact duplicate detection, BK-Tree near-duplicate clustering, and Burst "Best-Shot" Judge
//! (`REQ-DUP-001..003`).

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use image::{DynamicImage, GenericImageView};
use serde::{Deserialize, Serialize};

use crate::bktree::BkTree;
use crate::config::ChaffConfig;
use crate::error::ChaffError;
use crate::hash::{
    GrayPreview, center_crop_laplacian_variance, compute_perceptual_hash,
    downscale_grayscale_max_edge, laplacian_sharpness_variance,
};
use crate::model::{
    ActionPlan, CameraExif, ClutterKind, ConfidenceScore, Disposition, FolderOrigin, MediaId,
    MediaItem, PerceptualHash, ProtectionLock,
};

/// Disjoint-set (Union-Find) for connected-component clustering (`REQ-DUP-002..003`).
struct UnionFind {
    parent: Vec<usize>,
    rank: Vec<u8>,
}

impl UnionFind {
    fn new(size: usize) -> Self {
        Self {
            parent: (0..size).collect(),
            rank: vec![0; size],
        }
    }

    fn find(&mut self, mut x: usize) -> usize {
        let mut root = x;
        while self.parent[root] != root {
            root = self.parent[root];
        }
        while self.parent[x] != root {
            let next = self.parent[x];
            self.parent[x] = root;
            x = next;
        }
        root
    }

    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra == rb {
            return;
        }
        match self.rank[ra].cmp(&self.rank[rb]) {
            Ordering::Less => self.parent[ra] = rb,
            Ordering::Greater => self.parent[rb] = ra,
            Ordering::Equal => {
                self.parent[rb] = ra;
                self.rank[ra] = self.rank[ra].saturating_add(1);
            }
        }
    }
}

/// Elected survivor and disposable/protected non-winners for an exact or near-duplicate group
/// (`REQ-DUP-001`, `REQ-DUP-002`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateCluster {
    /// Elected canonical original (`ProtectionLock::CameraOriginalProtected` attached).
    pub winner_id: MediaId,
    /// Unlocked duplicate items eligible for `AutoTrash`.
    pub duplicate_ids: Vec<MediaId>,
    /// Duplicate items skipped because they already held a `ProtectionLock`.
    pub protected_retained_ids: Vec<MediaId>,
}

/// Deterministic frame quality metrics used by the Burst "Best-Shot" Judge (`REQ-DUP-003`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct QualityScore {
    /// 3x3 Laplacian variance over the central 50% width x 50% height region.
    pub center_sharpness: f64,
    /// 3x3 Laplacian variance over the full downscaled preview.
    pub global_sharpness: f64,
    /// Mean grayscale luminance (`0.0..=255.0`).
    pub mean_luma: f64,
    /// Fraction of pixels clipped in deep shadow (`luma <= 8`).
    pub clipped_dark_ratio: f64,
    /// Fraction of pixels clipped in blown highlights (`luma >= 248`).
    pub clipped_bright_ratio: f64,
    /// Balanced mid-tone exposure factor (`0.0..=1.0`, higher is better exposed).
    pub exposure_score: f64,
    /// Total pixel resolution (`width * height`) of the source image.
    pub pixel_count: u64,
}

impl QualityScore {
    /// Computes weighted burst composite score (`0.55` center sharpness + `0.25` resolution + `0.20` exposure)
    /// normalized against the burst cluster maxima (`REQ-DUP-003`).
    pub fn composite_score(&self, max_center_sharpness: f64, max_pixel_count: u64) -> f64 {
        let norm_sharp = if max_center_sharpness > f64::EPSILON {
            (self.center_sharpness / max_center_sharpness).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let norm_res = if max_pixel_count > 0 {
            (self.pixel_count as f64 / max_pixel_count as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        0.55 * norm_sharp + 0.25 * norm_res + 0.20 * self.exposure_score.clamp(0.0, 1.0)
    }
}

/// Elected winner and non-winners for a rapid-fire camera burst cluster (`REQ-DUP-003`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BurstCluster {
    /// Elected sharpest, best-exposed frame (`ProtectionLock::BurstWinner` attached).
    pub winner_id: MediaId,
    /// Unlocked inferior burst frames eligible for `AutoTrash`.
    pub rejected_ids: Vec<MediaId>,
    /// Non-winner frames retained because they already held another `ProtectionLock`.
    pub protected_retained_ids: Vec<MediaId>,
}

/// Computes deterministic [`QualityScore`] from a compact grayscale preview (`REQ-DUP-003`).
pub(crate) fn score_quality_from_preview(
    preview: &GrayPreview,
    orig_w: u32,
    orig_h: u32,
) -> QualityScore {
    let global_sharpness =
        laplacian_sharpness_variance(&preview.pixels, preview.width, preview.height);
    let center_sharpness = center_crop_laplacian_variance(preview);

    let total_px = preview.pixels.len().max(1) as f64;
    let mut sum_luma = 0u64;
    let mut dark_clipped = 0u64;
    let mut bright_clipped = 0u64;

    for &px in &preview.pixels {
        sum_luma += u64::from(px);
        if px <= 8 {
            dark_clipped += 1;
        } else if px >= 248 {
            bright_clipped += 1;
        }
    }

    let mean_luma = (sum_luma as f64) / total_px;
    let clipped_dark_ratio = (dark_clipped as f64) / total_px;
    let clipped_bright_ratio = (bright_clipped as f64) / total_px;

    let clip_penalty = ((clipped_dark_ratio + clipped_bright_ratio).clamp(0.0, 1.0)) * 0.70;
    let tone_penalty = if mean_luma < 55.0 {
        ((55.0 - mean_luma) / 55.0) * 0.60
    } else if mean_luma > 205.0 {
        ((mean_luma - 205.0) / 50.0) * 0.60
    } else {
        ((mean_luma - 128.0).abs() / 128.0) * 0.10
    };
    let exposure_score = (1.0 - clip_penalty - tone_penalty).clamp(0.0, 1.0);

    QualityScore {
        center_sharpness,
        global_sharpness,
        mean_luma,
        clipped_dark_ratio,
        clipped_bright_ratio,
        exposure_score,
        pixel_count: u64::from(orig_w) * u64::from(orig_h),
    }
}

/// Computes deterministic [`QualityScore`] from `image` using a downscaled grayscale preview (`REQ-DUP-003`).
pub fn score_image_quality(
    image: &DynamicImage,
    preview_max_edge: u32,
) -> Result<QualityScore, ChaffError> {
    let (orig_w, orig_h) = image.dimensions();
    let preview = downscale_grayscale_max_edge(image, preview_max_edge)?;
    Ok(score_quality_from_preview(&preview, orig_w, orig_h))
}

/// Convenience helper computing both [`PerceptualHash`] and [`QualityScore`] for a frame (`REQ-DUP-002..003`).
pub fn evaluate_frame_signals(
    image: &DynamicImage,
    config: &ChaffConfig,
) -> Result<(PerceptualHash, QualityScore), ChaffError> {
    let phash = compute_perceptual_hash(image)?;
    let quality = score_image_quality(image, config.preview_max_edge)?;
    Ok((phash, quality))
}

fn effective_timestamp(item: &MediaItem) -> u64 {
    item.exif
        .as_ref()
        .and_then(|e| e.captured_at_unix_secs)
        .unwrap_or(item.modified_at_unix_secs)
}

fn has_optical_exif(item: &MediaItem) -> bool {
    item.exif
        .as_ref()
        .is_some_and(CameraExif::has_optical_signature)
}

/// Exact duplicate survivor ordering (`REQ-DUP-001`):
/// 1. `FolderOrigin::survivorship_rank()` descending
/// 2. Optical `CameraExif` descending
/// 3. Oldest timestamp ascending
/// 4. Shortest path length ascending, then lexicographical path ascending
fn cmp_exact_survivor(a: &MediaItem, b: &MediaItem) -> Ordering {
    b.origin
        .survivorship_rank()
        .cmp(&a.origin.survivorship_rank())
        .then_with(|| has_optical_exif(b).cmp(&has_optical_exif(a)))
        .then_with(|| effective_timestamp(a).cmp(&effective_timestamp(b)))
        .then_with(|| a.path.as_os_str().len().cmp(&b.path.as_os_str().len()))
        .then_with(|| a.path.cmp(&b.path))
        .then_with(|| a.id.cmp(&b.id))
}

/// Near-duplicate survivor ordering (`REQ-DUP-002`):
/// 1. Highest pixel resolution (`width * height`) descending
/// 2. `FolderOrigin::survivorship_rank()` descending
/// 3. Optical `CameraExif` descending
/// 4. Largest `byte_size` descending
/// 5. Exact survivor tie-breakers (oldest timestamp, shortest path)
fn cmp_near_survivor(a: &MediaItem, b: &MediaItem) -> Ordering {
    let pixels_a = u64::from(a.dimensions.0) * u64::from(a.dimensions.1);
    let pixels_b = u64::from(b.dimensions.0) * u64::from(b.dimensions.1);
    pixels_b
        .cmp(&pixels_a)
        .then_with(|| {
            b.origin
                .survivorship_rank()
                .cmp(&a.origin.survivorship_rank())
        })
        .then_with(|| has_optical_exif(b).cmp(&has_optical_exif(a)))
        .then_with(|| b.byte_size.cmp(&a.byte_size))
        .then_with(|| cmp_exact_survivor(a, b))
}

/// Groups exact duplicates by 32-byte `blake3_hash`, attaches `ProtectionLock::CameraOriginalProtected`
/// to the winner (`FolderOrigin` survivorship rank -> optical EXIF -> oldest timestamp -> shortest path),
/// and returns all multi-item clusters (`REQ-DUP-001`).
pub fn cluster_exact_duplicates(items: &mut [MediaItem]) -> Vec<DuplicateCluster> {
    let mut by_digest: BTreeMap<[u8; 32], Vec<usize>> = BTreeMap::new();
    for (idx, item) in items.iter().enumerate() {
        by_digest.entry(item.blake3_hash).or_default().push(idx);
    }

    let mut clusters = Vec::new();
    for mut group in by_digest.into_values() {
        if group.len() < 2 {
            continue;
        }
        group.sort_by(|&ia, &ib| cmp_exact_survivor(&items[ia], &items[ib]));
        let winner_idx = group[0];
        items[winner_idx].add_protection_lock(ProtectionLock::CameraOriginalProtected);
        let winner_id = items[winner_idx].id;

        let mut duplicate_ids = Vec::new();
        let mut protected_retained_ids = Vec::new();
        for &idx in &group[1..] {
            if items[idx].is_protected() {
                protected_retained_ids.push(items[idx].id);
            } else {
                duplicate_ids.push(items[idx].id);
            }
        }

        clusters.push(DuplicateCluster {
            winner_id,
            duplicate_ids,
            protected_retained_ids,
        });
    }

    // Sort clusters by winner_id for deterministic ordering independent of digest order
    clusters.sort_by_key(|c| c.winner_id);
    clusters
}

/// Clusters near-duplicates using a `PerceptualHash` [`BkTree`] and connected-component
/// grouping so each item belongs to at most one cluster, attaching `ProtectionLock::CameraOriginalProtected`
/// to each cluster's highest-resolution / highest-origin winner (`REQ-DUP-002`).
pub fn cluster_near_duplicates(
    items: &mut [MediaItem],
    config: &ChaffConfig,
) -> Vec<DuplicateCluster> {
    if items.len() < 2 {
        return Vec::new();
    }

    // Chebyshev metric max(dhash_dist, phash_dist) satisfies all metric axioms on PerceptualHash.
    let mut tree: BkTree<PerceptualHash, usize> =
        BkTree::new(|a: &PerceptualHash, b: &PerceptualHash| {
            a.dhash_distance(b).max(a.phash_distance(b))
        });
    let radius = config
        .near_dup_max_dhash_distance
        .max(config.near_dup_max_phash_distance);

    let mut uf = UnionFind::new(items.len());
    for (idx, item) in items.iter().enumerate() {
        for hit in tree.search_within(&item.perceptual_hash, radius) {
            let other_idx = *hit.value;
            let d_dist = item
                .perceptual_hash
                .dhash_distance(&items[other_idx].perceptual_hash);
            let p_dist = item
                .perceptual_hash
                .phash_distance(&items[other_idx].perceptual_hash);
            if d_dist <= config.near_dup_max_dhash_distance
                && p_dist <= config.near_dup_max_phash_distance
            {
                uf.union(idx, other_idx);
            }
        }
        tree.insert(item.perceptual_hash, idx);
    }

    let mut components: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for idx in 0..items.len() {
        let root = uf.find(idx);
        components.entry(root).or_default().push(idx);
    }

    let mut clusters = Vec::new();
    for mut group in components.into_values() {
        if group.len() < 2 {
            continue;
        }
        group.sort_by(|&ia, &ib| cmp_near_survivor(&items[ia], &items[ib]));
        let winner_idx = group[0];
        items[winner_idx].add_protection_lock(ProtectionLock::CameraOriginalProtected);
        let winner_id = items[winner_idx].id;

        let mut duplicate_ids = Vec::new();
        let mut protected_retained_ids = Vec::new();
        for &idx in &group[1..] {
            if items[idx].is_protected() {
                protected_retained_ids.push(items[idx].id);
            } else {
                duplicate_ids.push(items[idx].id);
            }
        }

        clusters.push(DuplicateCluster {
            winner_id,
            duplicate_ids,
            protected_retained_ids,
        });
    }

    clusters.sort_by_key(|c| c.winner_id);
    clusters
}

/// Clusters rapid-fire camera bursts within `config.burst_window_secs` and perceptual similarity
/// via `BkTree` + connected components, elects 1 `ProtectionLock::BurstWinner` per burst using
/// [`QualityScore`], and marks unlocked non-winners as burst rejects (`REQ-DUP-003`).
pub fn cluster_and_judge_bursts(
    items: &mut [MediaItem],
    quality_scores: &BTreeMap<MediaId, QualityScore>,
    config: &ChaffConfig,
) -> Vec<BurstCluster> {
    let eligible_indices: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.origin == FolderOrigin::Camera || has_optical_exif(item))
        .map(|(idx, _)| idx)
        .collect();

    if eligible_indices.len() < 2 {
        return Vec::new();
    }

    let mut dhash_tree: BkTree<u64, usize> =
        BkTree::new(|a: &u64, b: &u64| (*a ^ *b).count_ones());
    let mut phash_tree: BkTree<u64, usize> =
        BkTree::new(|a: &u64, b: &u64| (*a ^ *b).count_ones());
    let mut uf = UnionFind::new(eligible_indices.len());

    for (pos, &item_idx) in eligible_indices.iter().enumerate() {
        let item = &items[item_idx];
        let ts = effective_timestamp(item);

        for hit in dhash_tree.search_within(&item.perceptual_hash.dhash, config.burst_max_hash_distance) {
            let other_pos = *hit.value;
            let other_ts = effective_timestamp(&items[eligible_indices[other_pos]]);
            if ts.abs_diff(other_ts) <= config.burst_window_secs {
                uf.union(pos, other_pos);
            }
        }
        for hit in phash_tree.search_within(&item.perceptual_hash.phash, config.burst_max_hash_distance) {
            let other_pos = *hit.value;
            let other_ts = effective_timestamp(&items[eligible_indices[other_pos]]);
            if ts.abs_diff(other_ts) <= config.burst_window_secs {
                uf.union(pos, other_pos);
            }
        }

        dhash_tree.insert(item.perceptual_hash.dhash, pos);
        phash_tree.insert(item.perceptual_hash.phash, pos);
    }

    let mut components: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (pos, &item_idx) in eligible_indices.iter().enumerate() {
        let root = uf.find(pos);
        components.entry(root).or_default().push(item_idx);
    }

    let mut bursts = Vec::new();
    for mut group in components.into_values() {
        if group.len() < 2 {
            continue;
        }

        let mut max_sharpness = 0.0f64;
        let mut max_pixels = 0u64;
        for &idx in &group {
            let fallback_px =
                u64::from(items[idx].dimensions.0) * u64::from(items[idx].dimensions.1);
            if let Some(q) = quality_scores.get(&items[idx].id) {
                max_sharpness = max_sharpness.max(q.center_sharpness);
                max_pixels = max_pixels.max(q.pixel_count);
            } else {
                max_pixels = max_pixels.max(fallback_px);
            }
        }

        group.sort_by(|&ia, &ib| {
            let qa = quality_scores
                .get(&items[ia].id)
                .map_or(0.0, |q| q.composite_score(max_sharpness, max_pixels));
            let qb = quality_scores
                .get(&items[ib].id)
                .map_or(0.0, |q| q.composite_score(max_sharpness, max_pixels));
            qb.total_cmp(&qa)
                .then_with(|| cmp_near_survivor(&items[ia], &items[ib]))
        });

        let winner_idx = group[0];
        items[winner_idx].add_protection_lock(ProtectionLock::BurstWinner);
        let winner_id = items[winner_idx].id;

        let mut rejected_ids = Vec::new();
        let mut protected_retained_ids = Vec::new();
        for &idx in &group[1..] {
            if items[idx].is_protected() {
                protected_retained_ids.push(items[idx].id);
            } else {
                rejected_ids.push(items[idx].id);
            }
        }

        bursts.push(BurstCluster {
            winner_id,
            rejected_ids,
            protected_retained_ids,
        });
    }

    bursts.sort_by_key(|b| b.winner_id);
    bursts
}

/// Schedules unlocked rejects from exact duplicates, near-duplicates, and burst clusters
/// into `plan` while respecting all [`ProtectionLock`] invariants (`REQ-DUP-001..003`).
pub fn record_duplicate_and_burst_plan(
    plan: &mut ActionPlan,
    items: &[MediaItem],
    exact_clusters: &[DuplicateCluster],
    near_clusters: &[DuplicateCluster],
    burst_clusters: &[BurstCluster],
) -> Result<(), ChaffError> {
    let by_id: BTreeMap<MediaId, &MediaItem> = items.iter().map(|i| (i.id, i)).collect();
    let mut visited = BTreeSet::new();

    let mut schedule = |ids: &[MediaId], clutter: ClutterKind, score: u8| -> Result<(), ChaffError> {
        let confidence = ConfidenceScore::clamped(score);
        for &id in ids {
            if !visited.insert(id) {
                continue;
            }
            if let Some(&item) = by_id.get(&id) {
                plan.evaluate_candidate(
                    item,
                    Disposition::AutoTrash,
                    clutter,
                    confidence,
                    item.byte_size,
                )?;
            }
        }
        Ok(())
    };

    for c in exact_clusters {
        schedule(&c.duplicate_ids, ClutterKind::ExactDuplicate, 100)?;
        schedule(&c.protected_retained_ids, ClutterKind::ExactDuplicate, 100)?;
    }
    for c in near_clusters {
        schedule(&c.duplicate_ids, ClutterKind::NearDuplicate, 90)?;
        schedule(&c.protected_retained_ids, ClutterKind::NearDuplicate, 90)?;
    }
    for b in burst_clusters {
        schedule(&b.rejected_ids, ClutterKind::BurstInferior, 85)?;
        schedule(&b.protected_retained_ids, ClutterKind::BurstInferior, 85)?;
    }

    Ok(())
}
