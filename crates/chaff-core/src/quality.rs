//! Pocket-dark, flash-overexposed, and blurry camera shot detection (`REQ-BLUR-001..003`).

use std::collections::BTreeMap;

use image::DynamicImage;
use serde::{Deserialize, Serialize};

use crate::config::ChaffConfig;
use crate::error::ChaffError;
use crate::hash::{
    GrayPreview, center_crop_laplacian_variance, downscale_grayscale_max_edge,
    grid_3x3_sharpness_and_p95_sobel, laplacian_sharpness_variance,
};
use crate::model::{
    ActionPlan, CameraExif, ClutterKind, ConfidenceScore, Disposition, FolderOrigin, MediaId,
    MediaItem,
};

/// Downscaled grayscale luminance & sharpness statistics (`REQ-BLUR-001..003`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LumaStats {
    /// Mean grayscale luminance (`0.0..=255.0`).
    pub mean_luma: f64,
    /// Standard deviation of grayscale luminance.
    pub luma_std_dev: f64,
    /// 99th-percentile grayscale luminance (`0..=255`).
    pub p99_luma: u8,
    /// Fraction of deep-shadow pixels (`luma <= 12`).
    pub clipped_dark_ratio: f64,
    /// Fraction of blown-highlight pixels (`luma >= 248`).
    pub clipped_bright_ratio: f64,
    /// Full-frame 3x3 Laplacian variance reused from [`crate::hash::laplacian_sharpness_variance`].
    pub global_sharpness: f64,
    /// Center-crop (50%x50%) 3x3 Laplacian variance reused from [`crate::hash::center_crop_laplacian_variance`].
    pub center_sharpness: f64,
    /// Maximum 3x3 Laplacian variance across the 3x3 (9-tile) preview grid (`REQ-BLUR-003`).
    #[serde(default)]
    pub best_tile_sharpness: f64,
    /// 95th-percentile normalized Sobel gradient magnitude across the preview (`REQ-BLUR-003`).
    #[serde(default)]
    pub p95_sobel_gradient: f64,
}

/// Computes [`LumaStats`] directly from a compact grayscale preview (`REQ-BLUR-001..003`).
pub(crate) fn compute_luma_stats_from_preview(preview: &GrayPreview) -> LumaStats {
    let global_sharpness =
        laplacian_sharpness_variance(&preview.pixels, preview.width, preview.height);
    let center_sharpness = center_crop_laplacian_variance(preview);
    let (best_tile_sharpness, p95_sobel_gradient) = grid_3x3_sharpness_and_p95_sobel(preview);

    let mut hist = [0u32; 256];
    for &px in &preview.pixels {
        hist[px as usize] += 1;
    }

    let total = preview.pixels.len().max(1);
    let total_f = total as f64;
    let p99_target = ((total * 99).div_ceil(100)).max(1) as u64;

    let mut sum = 0.0f64;
    let mut sum_sq = 0.0f64;
    let mut cumulative = 0u64;
    let mut p99_luma = 255u8;
    let mut found_p99 = false;

    for (val, &count) in hist.iter().enumerate() {
        if count == 0 {
            continue;
        }
        let vf = val as f64;
        let cf = f64::from(count);
        sum += vf * cf;
        sum_sq += (vf * vf) * cf;
        cumulative += u64::from(count);
        if !found_p99 && cumulative >= p99_target {
            p99_luma = val as u8;
            found_p99 = true;
        }
    }

    let mean_luma = sum / total_f;
    let variance = ((sum_sq / total_f) - (mean_luma * mean_luma)).max(0.0);
    let luma_std_dev = variance.sqrt();

    let dark_count: u64 = hist[..=12].iter().map(|&c| u64::from(c)).sum();
    let bright_count: u64 = hist[248..].iter().map(|&c| u64::from(c)).sum();

    LumaStats {
        mean_luma,
        luma_std_dev,
        p99_luma,
        clipped_dark_ratio: (dark_count as f64) / total_f,
        clipped_bright_ratio: (bright_count as f64) / total_f,
        global_sharpness,
        center_sharpness,
        best_tile_sharpness,
        p95_sobel_gradient,
    }
}

/// Computes [`LumaStats`] on a memory-bounded downscaled grayscale preview (`REQ-BLUR-001..003`).
pub fn compute_luma_stats(
    image: &DynamicImage,
    preview_max_edge: u32,
) -> Result<LumaStats, ChaffError> {
    let preview = downscale_grayscale_max_edge(image, preview_max_edge)?;
    Ok(compute_luma_stats_from_preview(&preview))
}

/// Classifies an image into `PocketDark`, `Overexposed`, or `Blurry` (in strict precedence order
/// so dark/blown shots are never misclassified as `Blurry`) (`REQ-BLUR-001..003`).
pub fn classify_quality_defect(
    item: &MediaItem,
    stats: &LumaStats,
    config: &ChaffConfig,
) -> Option<(ClutterKind, ConfidenceScore)> {
    // 1. REQ-BLUR-001: Pocket-dark frame (excludes night-sky scenes via std_dev & p99_luma)
    let max_dark_mean = f64::from(config.pocket_dark_max_mean_luma);
    if stats.mean_luma <= max_dark_mean
        && stats.luma_std_dev <= f64::from(config.pocket_dark_max_std_dev)
        && stats.p99_luma <= config.pocket_dark_max_p99_luma
    {
        let ratio = if max_dark_mean > f64::EPSILON {
            (1.0 - (stats.mean_luma / max_dark_mean)).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let score = (85.0 + ratio * 15.0).round() as u8;
        return Some((ClutterKind::PocketDark, ConfidenceScore::clamped(score)));
    }

    // 2. REQ-BLUR-002: Overexposed flash blowout (excludes high-contrast white documents via std_dev & edges)
    let min_clip = f64::from(config.overexposed_min_clipped_ratio);
    let min_bright_mean = f64::from(config.overexposed_min_mean_luma);
    let max_blown_edges = f64::from(config.blur_global_laplacian_min) * 2.0;
    if (stats.clipped_bright_ratio >= min_clip || stats.mean_luma >= min_bright_mean)
        && stats.luma_std_dev <= f64::from(config.overexposed_max_std_dev)
        && stats.global_sharpness < max_blown_edges
    {
        let score = (85.0 + (stats.clipped_bright_ratio.clamp(0.0, 1.0) * 15.0)).round() as u8;
        return Some((ClutterKind::Overexposed, ConfidenceScore::clamped(score)));
    }

    // 3. REQ-BLUR-003: 3x3 max-tile blurry camera shot detection (zero false positives on bokeh/sky/walls)
    let is_camera_capture = item.origin == FolderOrigin::Camera
        || item
            .exif
            .as_ref()
            .is_some_and(CameraExif::has_optical_signature);
    if !is_camera_capture {
        return None;
    }

    // Reject naturally smooth scenes (clear sky, fog, blank wall).
    if stats.luma_std_dev < f64::from(config.blur_min_luma_std_dev) {
        return None;
    }

    // If ANY tile or edge percentile is crisp, the photo has an in-focus subject -> KEEP IT.
    if stats.best_tile_sharpness >= f64::from(config.blur_best_tile_crisp_min)
        || stats.p95_sobel_gradient >= f64::from(config.blur_p95_sobel_crisp_min)
    {
        return None;
    }

    let max_best_tile = f64::from(config.blur_best_tile_laplacian_min);
    let max_global = f64::from(config.blur_global_laplacian_min);
    let max_p95_sobel = f64::from(config.blur_p95_sobel_min);

    if stats.best_tile_sharpness < max_best_tile
        && stats.global_sharpness < max_global
        && stats.p95_sobel_gradient < max_p95_sobel
    {
        let deficit = if max_best_tile > f64::EPSILON {
            (1.0 - (stats.best_tile_sharpness / max_best_tile)).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let score = (75.0 + deficit * 23.0).round() as u8;
        return Some((ClutterKind::Blurry, ConfidenceScore::clamped(score)));
    }

    None
}

/// Evaluates `items` against `stats_by_id` and records unlocked defects as `AutoTrash` in `plan`,
/// while preserving any item holding a [`crate::model::ProtectionLock`] (`REQ-BLUR-001..003`, `REQ-TYPE-004`).
pub fn sweep_quality_defects(
    plan: &mut ActionPlan,
    items: &[MediaItem],
    stats_by_id: &BTreeMap<MediaId, LumaStats>,
    config: &ChaffConfig,
) -> Result<Vec<(MediaId, ClutterKind)>, ChaffError> {
    let mut scheduled = Vec::new();
    for item in items {
        let Some(stats) = stats_by_id.get(&item.id) else {
            continue;
        };
        let Some((clutter, confidence)) = classify_quality_defect(item, stats, config) else {
            continue;
        };
        let verdict = plan.evaluate_candidate(
            item,
            Disposition::AutoTrash,
            clutter,
            confidence,
            item.byte_size,
        )?;
        if verdict == Disposition::AutoTrash {
            scheduled.push((item.id, clutter));
        }
    }
    Ok(scheduled)
}
