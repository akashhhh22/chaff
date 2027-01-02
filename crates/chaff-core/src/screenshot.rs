//! Screenshot classification and deterministic TTL expiration (`REQ-SHOT-001..002`).

use std::collections::BTreeMap;

use image::DynamicImage;

use crate::config::ChaffConfig;
use crate::error::ChaffError;
use crate::hash::{GrayPreview, downscale_grayscale_max_edge};
use crate::model::{
    ActionPlan, CameraExif, ClutterKind, ConfidenceScore, Disposition, FolderOrigin, MediaId,
    MediaItem,
};

/// Computes the fraction (`0.0..=1.0`) of flat uniform UI pixels directly from a compact
/// grayscale preview (`REQ-SHOT-001`).
pub(crate) fn compute_flat_ui_ratio_from_preview(preview: &GrayPreview) -> f32 {
    if preview.width < 2 || preview.height < 2 {
        return 1.0;
    }

    let stride = preview.width as usize;
    let height = preview.height as usize;
    let mut flat_count = 0u64;
    let mut total_pairs = 0u64;

    for y in 1..height {
        let row = y * stride;
        let prev_row = (y - 1) * stride;
        for x in 1..stride {
            let curr = preview.pixels[row + x];
            let left = preview.pixels[row + x - 1];
            let up = preview.pixels[prev_row + x];
            if curr.abs_diff(left) <= 2 && curr.abs_diff(up) <= 2 {
                flat_count += 1;
            }
            total_pairs += 1;
        }
    }

    if total_pairs == 0 {
        0.0
    } else {
        (flat_count as f32) / (total_pairs as f32)
    }
}

/// Computes the fraction (`0.0..=1.0`) of downscaled preview pixels belonging to flat
/// uniform UI regions (`REQ-SHOT-001`).
pub fn compute_flat_ui_ratio(
    image: &DynamicImage,
    preview_max_edge: u32,
) -> Result<f32, ChaffError> {
    let preview = downscale_grayscale_max_edge(image, preview_max_edge)?;
    Ok(compute_flat_ui_ratio_from_preview(&preview))
}

fn has_screenshot_filename_prefix(item: &MediaItem) -> bool {
    let Some(stem) = item.path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let lower = stem.to_ascii_lowercase();
    lower.starts_with("screenshot_")
        || lower.starts_with("screen_")
        || lower.starts_with("screenshot")
        || lower.starts_with("screen shot")
        || lower.starts_with("screen-")
}

/// Identifies whether `item` is a screenshot via `FolderOrigin::Screenshots`, filename prefix
/// (`Screenshot_`, `screen_`), OR tall portrait aspect ratio (`height / width >= 1.9`) without
/// optical camera EXIF combined with high flat UI color ratio (`REQ-SHOT-001`).
pub fn is_screenshot(
    item: &MediaItem,
    flat_ui_ratio: Option<f32>,
    config: &ChaffConfig,
) -> bool {
    if item
        .exif
        .as_ref()
        .is_some_and(CameraExif::has_optical_signature)
    {
        return false;
    }

    if item.origin == FolderOrigin::Screenshots || has_screenshot_filename_prefix(item) {
        return true;
    }

    let (w, h) = item.dimensions;
    if w == 0 || h == 0 {
        return false;
    }
    let aspect_ratio = (h as f32) / (w as f32);
    aspect_ratio >= config.screenshot_min_aspect_ratio
        && flat_ui_ratio.is_some_and(|ratio| ratio >= config.screenshot_min_flat_ui_ratio)
}

/// Deterministically evaluates screenshot TTL decay against an explicit `now_epoch_secs` clock
/// (never calling `SystemTime::now()`), returning `Some(confidence)` iff `item` is an expired
/// screenshot (`age >= screenshot_ttl`) (`REQ-SHOT-002`).
pub fn evaluate_screenshot_expiration(
    item: &MediaItem,
    flat_ui_ratio: Option<f32>,
    now_epoch_secs: u64,
    config: &ChaffConfig,
) -> Option<ConfidenceScore> {
    if !is_screenshot(item, flat_ui_ratio, config) {
        return None;
    }

    let item_ts = item
        .exif
        .as_ref()
        .and_then(|e| e.captured_at_unix_secs)
        .unwrap_or(item.modified_at_unix_secs);
    let age_secs = now_epoch_secs.saturating_sub(item_ts);
    let ttl_secs = config.effective_screenshot_ttl_secs();

    if age_secs < ttl_secs {
        return None;
    }

    // Scale confidence from 75 (right at TTL expiration) up to 98 (>= 6 days past TTL).
    let overdue_secs = age_secs.saturating_sub(ttl_secs);
    let six_days_secs = 6 * 86_400;
    let progress = (overdue_secs.min(six_days_secs) as f64) / (six_days_secs as f64);
    let score = (75.0 + progress * 23.0).round() as u8;
    Some(ConfidenceScore::clamped(score))
}

/// Sweeps `items` at `now_epoch_secs`, scheduling unlocked expired screenshots as
/// `ClutterKind::ExpiredScreenshot` (`AutoTrash`) in `plan` while preserving fresh or
/// `ProtectionLock`ed screenshots (`REQ-SHOT-001..002`, `REQ-TYPE-004`).
pub fn sweep_expired_screenshots(
    plan: &mut ActionPlan,
    items: &[MediaItem],
    flat_ui_ratios: &BTreeMap<MediaId, f32>,
    now_epoch_secs: u64,
    config: &ChaffConfig,
) -> Result<Vec<MediaId>, ChaffError> {
    let mut scheduled = Vec::new();
    for item in items {
        let ratio = flat_ui_ratios.get(&item.id).copied();
        let Some(confidence) =
            evaluate_screenshot_expiration(item, ratio, now_epoch_secs, config)
        else {
            continue;
        };
        let verdict = plan.evaluate_candidate(
            item,
            Disposition::AutoTrash,
            ClutterKind::ExpiredScreenshot,
            confidence,
            item.byte_size,
        )?;
        if verdict == Disposition::AutoTrash {
            scheduled.push(item.id);
        }
    }
    Ok(scheduled)
}
