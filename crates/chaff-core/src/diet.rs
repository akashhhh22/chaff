//! "Ghost Diet" crash-safe atomic image compaction (`REQ-DIET-001..003`).

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::{
    DynamicImage, GenericImageView, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, RgbImage,
    RgbaImage,
};
use serde::{Deserialize, Serialize};

use crate::config::ChaffConfig;
use crate::error::ChaffError;
use crate::model::{ActionKind, ActionPlan, ClutterKind, ConfidenceScore, MediaId, MediaItem};

/// Result of attempting Ghost Diet atomic shrink-in-place on one image (`REQ-DIET-001..003`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DietOutcome {
    SkippedAnimation,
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
            Self::SkippedInsufficientSavings { .. } | Self::SkippedAnimation => 0,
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

fn encode_still(
    img: &DynamicImage,
    mut encoder: impl ImageEncoder,
    exif: Option<Vec<u8>>,
    profile: Option<Vec<u8>>,
) -> image::ImageResult<()> {
    if let Some(metadata) = exif {
        encoder
            .set_exif_metadata(metadata)
            .map_err(image::ImageError::Unsupported)?;
    }
    if let Some(icc) = profile {
        encoder
            .set_icc_profile(icc)
            .map_err(image::ImageError::Unsupported)?;
    }
    img.write_with_encoder(encoder)
}

fn valid_replacement<R: std::io::BufRead + std::io::Seek>(
    reader: ImageReader<R>,
    expected: (u32, u32),
) -> bool {
    reader
        .decode()
        .is_ok_and(|img| img.dimensions() == expected)
}

/// Atomically re-encodes `path` into a sibling `<filename>.chaff.tmp` file (optionally capping
/// dimensions to `config.ghost_diet_max_edge` via `fast_image_resize`), replacing the original
/// ONLY if savings meet `config.ghost_diet_min_savings_pct` (`>= 25%` default) (`REQ-DIET-001..003`).
pub fn shrink_image_atomic(path: &Path, config: &ChaffConfig) -> Result<DietOutcome, ChaffError> {
    let meta = fs::symlink_metadata(path)?;
    shrink_image_checked(path, config, meta.len(), modified_secs(&meta)?)
}

fn modified_secs(meta: &fs::Metadata) -> std::io::Result<u64> {
    Ok(meta
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs())
}

/// Check the scan snapshot before processing and again at the replacement boundary.
pub fn shrink_image_checked(
    path: &Path,
    config: &ChaffConfig,
    old_size: u64,
    expected_modified_secs: u64,
) -> Result<DietOutcome, ChaffError> {
    let verify = || -> Result<_, ChaffError> {
        let meta = fs::symlink_metadata(path)?;
        if !meta.is_file()
            || meta.len() != old_size
            || modified_secs(&meta)? != expected_modified_secs
        {
            return Err(ChaffError::InvalidTrashTarget {
                path: path.to_owned(),
                reason: "media changed since scan".into(),
            });
        }
        Ok(meta.modified()?)
    };
    let orig_modified = verify()?;
    if old_size == 0 {
        return Err(ChaffError::ImageDecodeFailed {
            path: path.to_path_buf(),
            reason: "source file is empty".to_owned(),
        });
    }
    let reader = ImageReader::open(path)?.with_guessed_format()?;
    let decode_error = |e: image::ImageError| ChaffError::ImageDecodeFailed {
        path: path.to_owned(),
        reason: e.to_string(),
    };
    let format = reader.format();
    let mut decoder: Box<dyn ImageDecoder> = match format {
        Some(ImageFormat::Gif) => return Ok(DietOutcome::SkippedAnimation),
        Some(ImageFormat::WebP) => {
            let webp =
                image::codecs::webp::WebPDecoder::new(reader.into_inner()).map_err(decode_error)?;
            if webp.has_animation() {
                return Ok(DietOutcome::SkippedAnimation);
            }
            Box::new(webp)
        }
        Some(ImageFormat::Png) => {
            let png =
                image::codecs::png::PngDecoder::new(reader.into_inner()).map_err(decode_error)?;
            if png.is_apng().map_err(decode_error)? {
                return Ok(DietOutcome::SkippedAnimation);
            }
            Box::new(png)
        }
        _ => Box::new(reader.into_decoder().map_err(decode_error)?),
    };
    let exif = decoder.exif_metadata().map_err(decode_error)?;
    let profile = decoder.icc_profile().map_err(decode_error)?;
    let decoded = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    let resized = downscale_color_if_needed(decoded, config.ghost_diet_max_edge)?;
    let dimensions = resized.dimensions();
    let mut encoded_bytes = Vec::new();
    match format {
        Some(ImageFormat::Jpeg) => encode_still(
            &resized,
            JpegEncoder::new_with_quality(
                &mut encoded_bytes,
                config.ghost_diet_jpeg_quality.clamp(1, 100),
            ),
            exif,
            profile,
        ),
        Some(ImageFormat::Png) => encode_still(
            &resized,
            PngEncoder::new_with_quality(
                &mut encoded_bytes,
                CompressionType::Best,
                PngFilter::Adaptive,
            ),
            exif,
            profile,
        ),
        Some(ImageFormat::WebP) => encode_still(
            &resized,
            image::codecs::webp::WebPEncoder::new_lossless(&mut encoded_bytes),
            exif,
            profile,
        ),
        _ => {
            return Err(ChaffError::ImageEncodeFailed {
                path: path.to_owned(),
                reason: "unsupported format".into(),
            });
        }
    }
    .map_err(|e| ChaffError::ImageEncodeFailed {
        path: path.to_owned(),
        reason: e.to_string(),
    })?;
    drop(resized);

    let tmp_path = sibling_temp_path(path)?;
    let mut guard;
    // Write and sync sibling `.chaff.tmp`, closing handle before size check / rename (Windows-safe).
    {
        let mut tmp_file = File::create_new(&tmp_path)?;
        guard = TempFileGuard::new(tmp_path.clone());
        tmp_file.write_all(&encoded_bytes)?;
        tmp_file.flush()?;
        tmp_file.set_modified(orig_modified)?;
        tmp_file.sync_all()?;
    }

    drop(encoded_bytes);
    let new_size = fs::metadata(&tmp_path)?.len();
    let min_savings_pct = config.ghost_diet_min_savings_pct.min(99);
    let max_allowed = ((u128::from(old_size) * u128::from(100 - min_savings_pct)) / 100) as u64;

    if new_size == 0 || new_size >= max_allowed {
        return Ok(DietOutcome::SkippedInsufficientSavings {
            original_bytes: old_size,
            candidate_bytes: new_size,
        });
    }

    // Decode all pixels before replacing the original.
    {
        let check_reader = ImageReader::open(&tmp_path)?.with_guessed_format()?;
        if !valid_replacement(check_reader, dimensions) {
            return Err(ChaffError::ImageDecodeFailed {
                path: tmp_path.clone(),
                reason: "invalid replacement image".to_owned(),
            });
        }
    }

    if verify()? != orig_modified {
        return Err(ChaffError::InvalidTrashTarget {
            path: path.to_owned(),
            reason: "media changed while shrinking".into(),
        });
    }
    fs::rename(&tmp_path, path)?;
    guard.disarm();

    Ok(DietOutcome::Shrunk {
        original_bytes: old_size,
        new_bytes: new_size,
        saved_bytes: old_size - new_size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn wave1_truncated_pixel_data_is_not_a_valid_replacement() {
        let mut bytes = Vec::new();
        DynamicImage::new_rgb8(32, 32)
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .unwrap();
        let idat = bytes.windows(4).position(|w| w == b"IDAT").unwrap();
        bytes.truncate(idat + 5);
        let reader = || ImageReader::with_format(Cursor::new(&bytes), ImageFormat::Png);
        assert_eq!(reader().into_dimensions().unwrap(), (32, 32));
        assert!(!valid_replacement(reader(), (32, 32)));
    }
}
