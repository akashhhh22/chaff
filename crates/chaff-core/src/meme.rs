//! Multi-signal Meme Terminator and pluggable Face Shield safety contract (`REQ-MEME-001..003`).

use std::collections::BTreeMap;
use std::path::Path;

use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::{DynamicImage, GenericImageView};
use serde::{Deserialize, Serialize};

use crate::config::ChaffConfig;
use crate::error::ChaffError;
use crate::hash::{
    GrayPreview, RgbPreview, SharedPreview, downscale_grayscale_max_edge,
    resize_rgb_preview_max_edge,
};
use crate::model::{
    ActionPlan, CameraExif, ClutterKind, ConfidenceScore, Disposition, MediaId, MediaItem,
    ProtectionLock,
};

/// Thread-safe (`Send + Sync`) human face detector abstraction (`REQ-MEME-002`).
///
/// Designed for zero-C-dependency pure-Rust heuristics today and JNI/MediaPipe/MLKit injection on Android.
pub trait FaceDetector: Send + Sync {
    /// Returns estimated confidence (`0..=100`) that `image` contains a real human face.
    fn face_confidence(&self, image: &DynamicImage) -> ConfidenceScore;

    /// Optional fast path using a pre-downscaled compact [`RgbPreview`] to avoid resizing full
    /// multi-megapixel bitmaps (`REQ-ARCH-003`). Defaults to [`Self::face_confidence`].
    fn face_confidence_from_preview(
        &self,
        _rgb: &RgbPreview,
        fallback_image: &DynamicImage,
    ) -> ConfidenceScore {
        self.face_confidence(fallback_image)
    }

    /// Returns `true` iff `config.face_shield_enabled` is `true` and [`Self::face_confidence`]
    /// meets or exceeds `config.effective_face_shield_threshold()` (`REQ-MEME-002`).
    fn should_shield(&self, image: &DynamicImage, config: &ChaffConfig) -> bool {
        config.face_shield_enabled
            && self.face_confidence(image) >= config.effective_face_shield_threshold()
    }
}

/// Fast pure-Rust YCbCr central skin-tone portrait region heuristic (`REQ-MEME-002`).
#[derive(Debug, Clone, Copy, Default)]
pub struct HeuristicFaceDetector;

impl FaceDetector for HeuristicFaceDetector {
    fn face_confidence(&self, image: &DynamicImage) -> ConfidenceScore {
        let Some((w, h, rgb)) = downscale_rgb_max_edge(image, 96) else {
            return ConfidenceScore::ZERO;
        };
        score_face_skin_oval(w, h, &rgb)
    }

    fn face_confidence_from_preview(
        &self,
        rgb: &RgbPreview,
        _fallback_image: &DynamicImage,
    ) -> ConfidenceScore {
        let Ok(small) = resize_rgb_preview_max_edge(rgb, 96) else {
            return ConfidenceScore::ZERO;
        };
        score_face_skin_oval(small.width, small.height, &small.pixels)
    }
}

fn score_face_skin_oval(w: u32, h: u32, rgb: &[u8]) -> ConfidenceScore {
        if w < 8 || h < 8 {
            return ConfidenceScore::ZERO;
        }

        let x_center_min = (w * 20) / 100;
        let x_center_max = (w * 80) / 100;
        let y_center_min = (h * 15) / 100;
        let y_center_max = (h * 82) / 100;

        let x_border_min = (w * 10) / 100;
        let x_border_max = (w * 90) / 100;
        let y_border_min = (h * 8) / 100;
        let y_border_max = (h * 92) / 100;

        let mut center_total = 0u32;
        let mut center_skin = 0u32;
        let mut border_total = 0u32;
        let mut border_skin = 0u32;
        let mut center_luma_sum = 0.0f64;
        let mut center_luma_sq = 0.0f64;

        let pixels = rgb.as_chunks::<3>().0;
        let stride = w as usize;
        for y in 0..h {
            let row_off = (y as usize) * stride;
            for x in 0..w {
                let [r, g, b] = pixels[row_off + (x as usize)];
                let skin = is_skin_ycbcr(r, g, b);

                let in_center = x >= x_center_min
                    && x < x_center_max
                    && y >= y_center_min
                    && y < y_center_max;
                if in_center {
                    center_total += 1;
                    if skin {
                        center_skin += 1;
                    }
                    let luma = 0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b);
                    center_luma_sum += luma;
                    center_luma_sq += luma * luma;
                }

                let in_border = x < x_border_min
                    || x >= x_border_max
                    || y < y_border_min
                    || y >= y_border_max;
                if in_border {
                    border_total += 1;
                    if skin {
                        border_skin += 1;
                    }
                }
            }
        }

        if center_total == 0 {
            return ConfidenceScore::ZERO;
        }

        let center_skin_ratio = f64::from(center_skin) / f64::from(center_total);
        if center_skin_ratio < 0.08 {
            return ConfidenceScore::ZERO;
        }

        let border_skin_ratio = if border_total > 0 {
            f64::from(border_skin) / f64::from(border_total)
        } else {
            0.0
        };

        let n = f64::from(center_total);
        let mean_luma = center_luma_sum / n;
        let center_std_dev = ((center_luma_sq / n) - (mean_luma * mean_luma))
            .max(0.0)
            .sqrt();

        // Guard against solid 100%-canvas flat beige/peach backgrounds lacking portrait contrast
        if border_skin_ratio > 0.85 && center_std_dev < 4.0 {
            return ConfidenceScore::clamped(20);
        }

        let concentration = (center_skin_ratio - border_skin_ratio * 0.65).max(0.0);
        if concentration < 0.06 {
            return ConfidenceScore::clamped((concentration * 500.0).round() as u8);
        }

        let conc_factor = (concentration / 0.35).clamp(0.0, 1.0);
        let detail_factor = (center_std_dev / 25.0).clamp(0.0, 1.0);
        let raw_score = (52.0 + conc_factor * 40.0 + detail_factor * 6.0).round() as u8;
        ConfidenceScore::clamped(raw_score)
}

#[inline]
fn is_skin_ycbcr(r: u8, g: u8, b: u8) -> bool {
    let rf = f32::from(r);
    let gf = f32::from(g);
    let bf = f32::from(b);
    let y = 0.299 * rf + 0.587 * gf + 0.114 * bf;
    let cb = 128.0 - 0.168_736 * rf - 0.331_264 * gf + 0.500 * bf;
    let cr = 128.0 + 0.500 * rf - 0.418_688 * gf - 0.081_312 * bf;

    (35.0..=242.0).contains(&y)
        && (77.0..=127.0).contains(&cb)
        && (133.0..=173.0).contains(&cr)
        && r > g
        && r > b
        && (i32::from(r) - i32::from(b)) >= 15
}

/// Deterministic no-op face detector always returning `ConfidenceScore::ZERO` (`REQ-MEME-002`).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopFaceDetector;

impl FaceDetector for NoopFaceDetector {
    fn face_confidence(&self, _image: &DynamicImage) -> ConfidenceScore {
        ConfidenceScore::ZERO
    }

    fn face_confidence_from_preview(
        &self,
        _rgb: &RgbPreview,
        _fallback_image: &DynamicImage,
    ) -> ConfidenceScore {
        ConfidenceScore::ZERO
    }
}

/// Individual structural/metadata signals contributing to `MemeScore` (`REQ-MEME-001`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum MemeSignal {
    /// Optical camera EXIF tags (`Make`/`Model` + exposure optics) are absent (`+20`).
    MissingOpticalExif,
    /// Asset resides in `WhatsApp`/`Telegram`/`Downloads` or matches `IMG-YYYYMMDD-WA*` (`+25`).
    MessagingOrDownloadOrigin,
    /// Top and/or bottom horizontal caption bar with uniform background + sharp glyph stroke edges (`+25..=+30`).
    CaptionBarAnatomy,
    /// Posterized/synthetic palette concentration or messaging-clamped meme aspect ratio + text edges (`+10..=+15`).
    SyntheticPaletteOrMemeAspect,
    /// Asset appears multiple times across forwarded messaging/download clusters (`+15`).
    RepeatedForwardBoost,
}

/// Full multi-signal meme evaluation and Face Shield outcome for one [`MediaItem`] (`REQ-MEME-001..003`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemeAssessment {
    pub media_id: MediaId,
    pub meme_score: ConfidenceScore,
    pub face_confidence: ConfidenceScore,
    pub face_shield_triggered: bool,
    pub signals: Vec<MemeSignal>,
    pub recommended_disposition: Disposition,
}

fn downscale_rgb_max_edge(image: &DynamicImage, max_edge: u32) -> Option<(u32, u32, Vec<u8>)> {
    let (src_w, src_h) = image.dimensions();
    if src_w == 0 || src_h == 0 || max_edge == 0 {
        return None;
    }

    let longest = src_w.max(src_h);
    let (dst_w, dst_h) = if longest <= max_edge {
        (src_w, src_h)
    } else {
        let scale = f64::from(max_edge) / f64::from(longest);
        let w = ((f64::from(src_w) * scale).round() as u32).max(1);
        let h = ((f64::from(src_h) * scale).round() as u32).max(1);
        (w, h)
    };

    let mut resizer = Resizer::new();
    let options = ResizeOptions::new()
        .resize_alg(ResizeAlg::Convolution(FilterType::Bilinear))
        .use_alpha(false);

    let rgb_vec = match image {
        DynamicImage::ImageRgb8(rgb) => {
            let src = ImageRef::new(src_w, src_h, rgb.as_raw(), PixelType::U8x3).ok()?;
            let mut dst = Image::new(dst_w, dst_h, PixelType::U8x3);
            resizer.resize(&src, &mut dst, &options).ok()?;
            dst.into_vec()
        }
        DynamicImage::ImageRgba8(rgba) => {
            let src = ImageRef::new(src_w, src_h, rgba.as_raw(), PixelType::U8x4).ok()?;
            let mut dst = Image::new(dst_w, dst_h, PixelType::U8x4);
            resizer.resize(&src, &mut dst, &options).ok()?;
            let mut out = Vec::with_capacity((dst_w as usize) * (dst_h as usize) * 3);
            for &[r, g, b, _] in dst.buffer().as_chunks::<4>().0 {
                out.extend_from_slice(&[r, g, b]);
            }
            out
        }
        other => {
            let rgb = other.to_rgb8();
            let src = ImageRef::new(src_w, src_h, rgb.as_raw(), PixelType::U8x3).ok()?;
            let mut dst = Image::new(dst_w, dst_h, PixelType::U8x3);
            resizer.resize(&src, &mut dst, &options).ok()?;
            dst.into_vec()
        }
    };

    Some((dst_w, dst_h, rgb_vec))
}

fn has_whatsapp_forward_filename(path: &Path) -> bool {
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let lower = stem.to_ascii_lowercase();
    (lower.starts_with("img-") && lower.contains("-wa"))
        || (lower.starts_with("stk-") && lower.contains("-wa"))
}

/// Checks whether rows `[y_start..y_end)` form a solid light or dark caption bar containing
/// sharp horizontal glyph-stroke transitions (`REQ-MEME-001`).
fn band_is_caption_bar(preview: &GrayPreview, y_start: u32, y_end: u32) -> bool {
    if preview.width < 8 || y_end <= y_start || y_end > preview.height {
        return false;
    }

    let stride = preview.width as usize;
    let mut total_px = 0u64;
    let mut bright_count = 0u64;
    let mut bright_sum = 0.0f64;
    let mut bright_sq = 0.0f64;
    let mut dark_count = 0u64;
    let mut dark_sum = 0.0f64;
    let mut dark_sq = 0.0f64;
    let mut sharp_horiz_edges = 0u64;
    let mut horiz_steps = 0u64;

    for y in (y_start as usize)..(y_end as usize) {
        let row = &preview.pixels[y * stride..(y + 1) * stride];
        for (x, &px) in row.iter().enumerate() {
            total_px += 1;
            let pf = f64::from(px);
            if px >= 228 {
                bright_count += 1;
                bright_sum += pf;
                bright_sq += pf * pf;
            } else if px <= 28 {
                dark_count += 1;
                dark_sum += pf;
                dark_sq += pf * pf;
            }
            if x > 0 {
                horiz_steps += 1;
                if px.abs_diff(row[x - 1]) >= 80 {
                    sharp_horiz_edges += 1;
                }
            }
        }
    }

    if total_px == 0 || horiz_steps == 0 {
        return false;
    }

    let check_bg = |cnt: u64, sum: f64, sq: f64| -> bool {
        let ratio = (cnt as f64) / (total_px as f64);
        if ratio < 0.52 || cnt == 0 {
            return false;
        }
        let mean = sum / (cnt as f64);
        let std_dev = ((sq / (cnt as f64)) - (mean * mean)).max(0.0).sqrt();
        std_dev <= 8.5
    };

    let has_uniform_bar_bg =
        check_bg(bright_count, bright_sum, bright_sq) || check_bg(dark_count, dark_sum, dark_sq);
    let edge_density = (sharp_horiz_edges as f64) / (horiz_steps as f64);

    has_uniform_bar_bg && edge_density >= 0.015
}

fn detect_caption_bar_points(preview: &GrayPreview) -> u8 {
    let h = preview.height;
    if h < 16 {
        return 0;
    }

    // Check top 12%..=26% and bottom 12%..=26% candidate bar heights (within spec 10%..=28%)
    let top_has_bar = [14u32, 18, 24]
        .into_iter()
        .any(|pct| band_is_caption_bar(preview, 0, ((h * pct) / 100).max(2)));
    let bot_has_bar = [14u32, 18, 24].into_iter().any(|pct| {
        let bar_h = ((h * pct) / 100).max(2);
        band_is_caption_bar(preview, h.saturating_sub(bar_h), h)
    });

    match (top_has_bar, bot_has_bar) {
        (true, true) => 30,
        (true, false) | (false, true) => 25,
        (false, false) => 0,
    }
}

fn compute_sharp_edge_density(preview: &GrayPreview) -> f64 {
    if preview.width < 2 || preview.height < 2 {
        return 0.0;
    }
    let stride = preview.width as usize;
    let h = preview.height as usize;
    let mut sharp = 0u64;
    let mut total = 0u64;
    for y in 1..h {
        let row = y * stride;
        let prev = (y - 1) * stride;
        for x in 1..stride {
            let curr = preview.pixels[row + x];
            if curr.abs_diff(preview.pixels[row + x - 1]) >= 48
                || curr.abs_diff(preview.pixels[prev + x]) >= 48
            {
                sharp += 1;
            }
            total += 1;
        }
    }
    if total == 0 {
        0.0
    } else {
        (sharp as f64) / (total as f64)
    }
}

fn detect_synthetic_palette_or_aspect_from_rgb(
    orig_w: u32,
    orig_h: u32,
    rgb_preview: Option<(u32, u32, &[u8])>,
    gray_preview: Option<&GrayPreview>,
) -> u8 {
    let mut pts = 0u8;

    // 1. 9-bit quantized RGB palette concentration (top-8 of 512 color bins covering >= 65% of frame)
    if let Some((w, h, rgb)) = rgb_preview {
        let total_px = (w as usize) * (h as usize);
        if total_px > 0 {
            let mut bins = [0u32; 512];
            for &[r, g, b] in rgb.as_chunks::<3>().0 {
                let idx = (((r >> 5) as usize) << 6)
                    | (((g >> 5) as usize) << 3)
                    | ((b >> 5) as usize);
                bins[idx] += 1;
            }
            bins.sort_unstable_by(|a, b| b.cmp(a));
            let top8: u64 = bins[..8].iter().map(|&c| u64::from(c)).sum();
            if (top8 as f64) / (total_px as f64) >= 0.65 {
                pts = pts.saturating_add(10);
            }
        }
    }

    // 2. Canonical meme aspect ratio (1:1 or 4:5) at messaging-clamped width (<= 1080px) + sharp edges
    if orig_w > 0 && orig_h > 0 && orig_w <= 1080 {
        let ratio = (orig_w as f64) / (orig_h as f64);
        let is_meme_aspect = (0.94..=1.06).contains(&ratio) || (0.75..=0.85).contains(&ratio);
        let edge_dense = gray_preview.is_some_and(|g| compute_sharp_edge_density(g) >= 0.025);
        if is_meme_aspect && edge_dense {
            pts = pts.saturating_add(10);
        }
    }

    pts.min(15)
}

fn detect_synthetic_palette_or_aspect_points(
    image: &DynamicImage,
    gray_preview: Option<&GrayPreview>,
) -> u8 {
    let (orig_w, orig_h) = image.dimensions();
    let owned = downscale_rgb_max_edge(image, 64);
    let view = owned
        .as_ref()
        .map(|(w, h, px)| (*w, *h, px.as_slice()));
    detect_synthetic_palette_or_aspect_from_rgb(orig_w, orig_h, view, gray_preview)
}

/// Evaluates multi-signal `MemeScore` and `FaceDetector` strictly from a shared compact preview
/// buffer (`<= 256px`), avoiding any redundant resizes of full multi-megapixel bitmaps (`REQ-ARCH-003`).
pub(crate) fn evaluate_meme_from_preview(
    item: &mut MediaItem,
    shared: &SharedPreview,
    full_image: &DynamicImage,
    repeated_forward_count: usize,
    config: &ChaffConfig,
    face_detector: &dyn FaceDetector,
) -> MemeAssessment {
    let mut points: u16 = 0;
    let mut signals = Vec::with_capacity(5);

    if !item
        .exif
        .as_ref()
        .is_some_and(CameraExif::has_optical_signature)
    {
        points += 20;
        signals.push(MemeSignal::MissingOpticalExif);
    }

    if item.origin.is_messaging_or_downloads() || has_whatsapp_forward_filename(&item.path) {
        points += 25;
        signals.push(MemeSignal::MessagingOrDownloadOrigin);
    }

    let bar_pts = detect_caption_bar_points(&shared.gray);
    if bar_pts > 0 {
        points += u16::from(bar_pts);
        signals.push(MemeSignal::CaptionBarAnatomy);
    }

    let small_rgb = resize_rgb_preview_max_edge(&shared.rgb, 64).ok();
    let rgb_view = small_rgb
        .as_ref()
        .map(|p| (p.width, p.height, p.pixels.as_slice()));
    let synth_pts = detect_synthetic_palette_or_aspect_from_rgb(
        shared.orig_width,
        shared.orig_height,
        rgb_view,
        Some(&shared.gray),
    );
    if synth_pts > 0 {
        points += u16::from(synth_pts);
        signals.push(MemeSignal::SyntheticPaletteOrMemeAspect);
    }

    if repeated_forward_count > 1 {
        points += 15;
        signals.push(MemeSignal::RepeatedForwardBoost);
    }

    let meme_score = ConfidenceScore::clamped(points.min(100) as u8);

    let (face_confidence, face_shield_triggered) = if config.face_shield_enabled {
        let conf = face_detector.face_confidence_from_preview(&shared.rgb, full_image);
        let triggered = conf >= config.effective_face_shield_threshold();
        if triggered {
            item.add_protection_lock(ProtectionLock::FaceShieldProtected);
        }
        (conf, triggered)
    } else {
        (ConfidenceScore::ZERO, false)
    };

    let recommended_disposition =
        if item.is_protected() || meme_score < config.effective_meme_threshold() {
            Disposition::Keep
        } else if config.meme_auto_purge {
            Disposition::AutoPurge
        } else {
            Disposition::AutoTrash
        };

    MemeAssessment {
        media_id: item.id,
        meme_score,
        face_confidence,
        face_shield_triggered,
        signals,
        recommended_disposition,
    }
}

/// Computes multi-signal `MemeScore(0..=100)`, evaluates [`FaceDetector`] when `config.face_shield_enabled`
/// is active (attaching `ProtectionLock::FaceShieldProtected` on match), and determines the safe
/// [`Disposition`] (`REQ-MEME-001..003`).
pub fn evaluate_meme(
    item: &mut MediaItem,
    img: &DynamicImage,
    repeated_forward_count: usize,
    config: &ChaffConfig,
    face_detector: &dyn FaceDetector,
) -> MemeAssessment {
    let mut points: u16 = 0;
    let mut signals = Vec::with_capacity(5);

    // Signal 1: Missing optical camera EXIF (+20)
    if !item
        .exif
        .as_ref()
        .is_some_and(CameraExif::has_optical_signature)
    {
        points += 20;
        signals.push(MemeSignal::MissingOpticalExif);
    }

    // Signal 2: Messaging / Download origin or IMG-YYYYMMDD-WA* filename (+25)
    if item.origin.is_messaging_or_downloads() || has_whatsapp_forward_filename(&item.path) {
        points += 25;
        signals.push(MemeSignal::MessagingOrDownloadOrigin);
    }

    // Shared memory-bounded grayscale preview for Signal 3 & Signal 4
    let gray_preview = downscale_grayscale_max_edge(img, config.preview_max_edge).ok();

    // Signal 3: Top/bottom caption-bar anatomy (+25..=+30)
    if let Some(ref preview) = gray_preview {
        let bar_pts = detect_caption_bar_points(preview);
        if bar_pts > 0 {
            points += u16::from(bar_pts);
            signals.push(MemeSignal::CaptionBarAnatomy);
        }
    }

    // Signal 4: Synthetic palette / meme aspect ratio + text edges (+10..=+15)
    let synth_pts = detect_synthetic_palette_or_aspect_points(img, gray_preview.as_ref());
    if synth_pts > 0 {
        points += u16::from(synth_pts);
        signals.push(MemeSignal::SyntheticPaletteOrMemeAspect);
    }

    // Signal 5: Repeated forward boost (+15)
    if repeated_forward_count > 1 {
        points += 15;
        signals.push(MemeSignal::RepeatedForwardBoost);
    }

    let meme_score = ConfidenceScore::clamped(points.min(100) as u8);

    // REQ-MEME-002: Face Shield safety contract
    let (face_confidence, face_shield_triggered) = if config.face_shield_enabled {
        let conf = face_detector.face_confidence(img);
        let triggered = conf >= config.effective_face_shield_threshold();
        if triggered {
            item.add_protection_lock(ProtectionLock::FaceShieldProtected);
        }
        (conf, triggered)
    } else {
        (ConfidenceScore::ZERO, false)
    };

    let recommended_disposition = if item.is_protected() || meme_score < config.effective_meme_threshold() {
        Disposition::Keep
    } else if config.meme_auto_purge {
        Disposition::AutoPurge
    } else {
        Disposition::AutoTrash
    };

    MemeAssessment {
        media_id: item.id,
        meme_score,
        face_confidence,
        face_shield_triggered,
        signals,
        recommended_disposition,
    }
}

/// Applies the `+15` repeated-forward boost post-clustering without re-decoding the image (`REQ-ARCH-003`, `REQ-MEME-001`).
pub(crate) fn apply_repeated_forward_boost(
    assessment: &mut MemeAssessment,
    item: &MediaItem,
    repeated_forward_count: usize,
    config: &ChaffConfig,
) {
    if repeated_forward_count > 1 && !assessment.signals.contains(&MemeSignal::RepeatedForwardBoost)
    {
        assessment.signals.push(MemeSignal::RepeatedForwardBoost);
        let boosted = assessment.meme_score.get().saturating_add(15);
        assessment.meme_score = ConfidenceScore::clamped(boosted);
    }

    assessment.recommended_disposition =
        if item.is_protected() || assessment.meme_score < config.effective_meme_threshold() {
            Disposition::Keep
        } else if config.meme_auto_purge {
            Disposition::AutoPurge
        } else {
            Disposition::AutoTrash
        };
}

/// Records a single [`MemeAssessment`] into `plan`, honoring `config.meme_auto_purge` (`AutoPurge` vs.
/// `AutoTrash` default) while enforcing all [`ProtectionLock`] invariants (`REQ-MEME-002..003`).
pub fn record_meme_assessment(
    plan: &mut ActionPlan,
    item: &MediaItem,
    assessment: &MemeAssessment,
    config: &ChaffConfig,
) -> Result<Disposition, ChaffError> {
    if assessment.meme_score < config.effective_meme_threshold() {
        return Ok(Disposition::Keep);
    }

    let proposed = if config.meme_auto_purge {
        Disposition::AutoPurge
    } else {
        Disposition::AutoTrash
    };

    plan.evaluate_candidate(
        item,
        proposed,
        ClutterKind::Meme,
        assessment.meme_score,
        item.byte_size,
    )
}

/// Evaluates all `items` with available decoded images, attaches `ProtectionLock::FaceShieldProtected`
/// whenever `face_detector` triggers, and schedules unlocked memes exceeding `config.meme_threshold`
/// into `plan` (`REQ-MEME-001..003`).
pub fn plan_meme_cleanup(
    plan: &mut ActionPlan,
    items: &mut [MediaItem],
    images_by_id: &BTreeMap<MediaId, DynamicImage>,
    forward_counts: &BTreeMap<MediaId, usize>,
    config: &ChaffConfig,
    face_detector: &dyn FaceDetector,
) -> Result<Vec<MemeAssessment>, ChaffError> {
    let mut assessments = Vec::with_capacity(items.len());

    for item in items.iter_mut() {
        let Some(img) = images_by_id.get(&item.id) else {
            continue;
        };
        let forward_count = forward_counts.get(&item.id).copied().unwrap_or(1);
        let assessment = evaluate_meme(item, img, forward_count, config, face_detector);
        record_meme_assessment(plan, item, &assessment, config)?;
        assessments.push(assessment);
    }

    Ok(assessments)
}
