//! "Ghost Diet" crash-safe atomic image compaction (`REQ-DIET-001..003`).

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::{DynamicImage, ExtendedColorType, GenericImageView, ImageEncoder, ImageFormat, ImageReader, RgbImage, RgbaImage};
use serde::{Deserialize, Serialize};

use crate::config::ChaffConfig;
use crate::error::ChaffError;
use crate::model::{ActionKind, ActionPlan, ClutterKind, ConfidenceScore, MediaId, MediaItem};

/// Result of attempting Ghost Diet atomic shrink-in-place on one image (`REQ-DIET-001..003`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DietOutcome {
    /// Image shrank by at least `config.ghost_diet_min_savings_pct` (default `>= 25%`) and
    /// atomically replaced the original file via `<filename>.chaff.tmp`.
    Shrunk {
        original_bytes: u64,
        new_bytes: u64,
        saved_bytes: u64,
    },
    /// Re-encoded candidate failed the minimum savings gate (`< 25%` default); `.chaff.tmp`
    /// was removed and the original file remained bit-for-bit untouched.
    SkippedInsufficientSavings {
        original_bytes: u64,
        candidate_bytes: u64,
    },
}

impl DietOutcome {
    /// Returns actual bytes saved (`0` when skipped).
    pub const fn saved_bytes(&self) -> u64 {
        match *self {
            Self::Shrunk { saved_bytes, .. } => saved_bytes,
            Self::SkippedInsufficientSavings { .. } => 0,
        }
    }

    /// Returns `true` iff the original file was replaced with a smaller version.
    pub const fn was_shrunk(&self) -> bool {
        matches!(self, Self::Shrunk { .. })
    }
}

/// RAII cleanup guard ensuring `<filename>.chaff.tmp` never remains orphaned on disk (`REQ-DIET-003`).
struct TempFileGuard {
    path: PathBuf,
    armed: bool,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.armed && self.path.exists() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Computes the sibling `<filename>.chaff.tmp` temporary file path in the exact same directory
/// as `path` (`REQ-DIET-003`).
pub fn sibling_temp_path(path: &Path) -> Result<PathBuf, ChaffError> {
    let file_name = path
        .file_name()
        .ok_or_else(|| ChaffError::InvalidTrashTarget {
            path: path.to_path_buf(),
            reason: "path has no filename component".to_owned(),
        })?;
    let mut tmp_name = file_name.to_os_string();
    tmp_name.push(".chaff.tmp");
    Ok(match path.parent() {
        Some(parent) => parent.join(tmp_name),
        None => PathBuf::from(tmp_name),
    })
}

/// Identifies non-protected items meeting `config.effective_diet_min_bytes()` (`REQ-DIET-001`).
pub fn select_diet_candidates<'a>(
    items: &'a [MediaItem],
    config: &ChaffConfig,
) -> Vec<&'a MediaItem> {
    let min_bytes = config.effective_diet_min_bytes();
    items
        .iter()
        .filter(|item| !item.is_protected() && item.byte_size >= min_bytes)
        .collect()
}

/// Schedules eligible non-protected, non-deleted items meeting `diet_min_bytes` into `plan`
/// as [`ActionKind::GhostDiet`] (`ShrinkInPlace`) (`REQ-DIET-001`).
pub fn plan_diet_candidates(
    plan: &mut ActionPlan,
    items: &[MediaItem],
    config: &ChaffConfig,
) -> Result<Vec<MediaId>, ChaffError> {
    let already_scheduled: BTreeSet<MediaId> =
        plan.actions().iter().map(|a| a.media_id()).collect();
    let min_pct = u128::from(config.ghost_diet_min_savings_pct.clamp(1, 95));

    let mut scheduled = Vec::new();
    for item in select_diet_candidates(items, config) {
        if already_scheduled.contains(&item.id) {
            continue;
        }
        let estimated_savings = ((u128::from(item.byte_size) * min_pct) / 100) as u64;
        plan.try_add_action(
            item,
            ActionKind::ShrinkInPlace,
            ClutterKind::OversizedKeeper,
            ConfidenceScore::clamped(80),
            estimated_savings,
        )?;
        scheduled.push(item.id);
    }

    Ok(scheduled)
}

fn downscale_color_if_needed(
    decoded: DynamicImage,
    max_edge_opt: Option<u32>,
) -> Result<DynamicImage, ChaffError> {
    let Some(max_edge) = max_edge_opt else {
        return Ok(decoded);
    };
    if max_edge == 0 {
        return Err(ChaffError::InvalidImageDimensions {
            width: 0,
            height: 0,
        });
    }

    let (src_w, src_h) = decoded.dimensions();
    let longest = src_w.max(src_h);
    if longest <= max_edge {
        return Ok(decoded);
    }

    let scale = f64::from(max_edge) / f64::from(longest);
    let dst_w = ((f64::from(src_w) * scale).round() as u32).max(1);
    let dst_h = ((f64::from(src_h) * scale).round() as u32).max(1);

    let mut resizer = Resizer::new();
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Lanczos3));

    if decoded.color().has_alpha() {
        let rgba = decoded.to_rgba8();
        let src = ImageRef::new(src_w, src_h, rgba.as_raw(), PixelType::U8x4)
            .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
        let mut dst = Image::new(dst_w, dst_h, PixelType::U8x4);
        resizer
            .resize(&src, &mut dst, &options)
            .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
        let out = RgbaImage::from_raw(dst_w, dst_h, dst.into_vec())
            .ok_or_else(|| ChaffError::ResizeFailed("RGBA buffer size mismatch".to_owned()))?;
        Ok(DynamicImage::ImageRgba8(out))
    } else {
        let rgb = decoded.to_rgb8();
        let src = ImageRef::new(src_w, src_h, rgb.as_raw(), PixelType::U8x3)
            .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
        let mut dst = Image::new(dst_w, dst_h, PixelType::U8x3);
        resizer
            .resize(&src, &mut dst, &options)
            .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
        let out = RgbImage::from_raw(dst_w, dst_h, dst.into_vec())
            .ok_or_else(|| ChaffError::ResizeFailed("RGB buffer size mismatch".to_owned()))?;
        Ok(DynamicImage::ImageRgb8(out))
    }
}

fn encode_preserving_format(
    path: &Path,
    img: &DynamicImage,
    format: ImageFormat,
    jpeg_quality: u8,
) -> Result<Vec<u8>, ChaffError> {
    let mut encoded = Vec::new();
    match format {
        ImageFormat::Jpeg => {
            let rgb = img.to_rgb8();
            let mut enc = JpegEncoder::new_with_quality(&mut encoded, jpeg_quality.clamp(1, 100));
            enc.encode(
                rgb.as_raw(),
                rgb.width(),
                rgb.height(),
                ExtendedColorType::Rgb8,
            )
            .map_err(|e| ChaffError::ImageEncodeFailed {
                path: path.to_path_buf(),
                reason: e.to_string(),
            })?;
        }
        ImageFormat::Png => {
            let enc =
                PngEncoder::new_with_quality(&mut encoded, CompressionType::Best, PngFilter::Adaptive);
            if img.color().has_alpha() {
                let rgba = img.to_rgba8();
                enc.write_image(
                    rgba.as_raw(),
                    rgba.width(),
                    rgba.height(),
                    ExtendedColorType::Rgba8,
                )
                .map_err(|e| ChaffError::ImageEncodeFailed {
                    path: path.to_path_buf(),
                    reason: e.to_string(),
                })?;
            } else {
                let rgb = img.to_rgb8();
                enc.write_image(
                    rgb.as_raw(),
                    rgb.width(),
                    rgb.height(),
                    ExtendedColorType::Rgb8,
                )
                .map_err(|e| ChaffError::ImageEncodeFailed {
                    path: path.to_path_buf(),
                    reason: e.to_string(),
                })?;
            }
        }
        ImageFormat::WebP => {
            img.write_to(&mut Cursor::new(&mut encoded), ImageFormat::WebP)
                .map_err(|e| ChaffError::ImageEncodeFailed {
                    path: path.to_path_buf(),
                    reason: e.to_string(),
                })?;
        }
        unsupported => {
            return Err(ChaffError::ImageEncodeFailed {
                path: path.to_path_buf(),
                reason: format!("unsupported Ghost Diet format {unsupported:?}"),
            });
        }
    }
    Ok(encoded)
}

/// Atomically re-encodes `path` into a sibling `<filename>.chaff.tmp` file (optionally capping
/// dimensions to `config.ghost_diet_max_edge` via `fast_image_resize`), replacing the original
/// ONLY if savings meet `config.ghost_diet_min_savings_pct` (`>= 25%` default) (`REQ-DIET-001..003`).
pub fn shrink_image_atomic(path: &Path, config: &ChaffConfig) -> Result<DietOutcome, ChaffError> {
    let tmp_path = sibling_temp_path(path)?;
    let mut guard = TempFileGuard::new(tmp_path.clone());

    let orig_meta = fs::metadata(path)?;
    let old_size = orig_meta.len();
    if old_size == 0 {
        return Err(ChaffError::ImageDecodeFailed {
            path: path.to_path_buf(),
            reason: "source file is empty".to_owned(),
        });
    }
    let orig_modified = orig_meta.modified().ok();

    let reader = ImageReader::open(path)?.with_guessed_format()?;
    let target_format = ImageFormat::from_path(path)
        .ok()
        .or_else(|| reader.format())
        .unwrap_or(ImageFormat::Jpeg);

    let decoded = reader.decode().map_err(|e| ChaffError::ImageDecodeFailed {
        path: path.to_path_buf(),
        reason: e.to_string(),
    })?;

    let resized = downscale_color_if_needed(decoded, config.ghost_diet_max_edge)?;
    let encoded_bytes =
        encode_preserving_format(path, &resized, target_format, config.ghost_diet_jpeg_quality)?;

    // Write and sync sibling `.chaff.tmp`, closing handle before size check / rename (Windows-safe).
    {
        let mut tmp_file = File::create(&tmp_path)?;
        tmp_file.write_all(&encoded_bytes)?;
        tmp_file.flush()?;
        tmp_file.sync_all()?;
    }

    let new_size = fs::metadata(&tmp_path)?.len();
    let min_savings_pct = config.ghost_diet_min_savings_pct.min(99);
    let max_allowed = ((u128::from(old_size) * u128::from(100 - min_savings_pct)) / 100) as u64;

    if new_size == 0 || new_size >= max_allowed {
        let _ = fs::remove_file(&tmp_path);
        guard.disarm();
        return Ok(DietOutcome::SkippedInsufficientSavings {
            original_bytes: old_size,
            candidate_bytes: new_size,
        });
    }

    // Confirm `.chaff.tmp` header is validly decodable before replacing the original file.
    {
        let check_reader = ImageReader::open(&tmp_path)?.with_guessed_format()?;
        check_reader
            .into_dimensions()
            .map_err(|e| ChaffError::ImageDecodeFailed {
                path: tmp_path.clone(),
                reason: e.to_string(),
            })?;
    }

    fs::rename(&tmp_path, path)?;
    guard.disarm();

    if let Some(mtime) = orig_modified
        && let Ok(replaced) = File::options().write(true).open(path)
    {
        let _ = replaced.set_modified(mtime);
    }

    Ok(DietOutcome::Shrunk {
        original_bytes: old_size,
        new_bytes: new_size,
        saved_bytes: old_size - new_size,
    })
}
