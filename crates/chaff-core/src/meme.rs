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
        let mut center_neon_orange = 0u32;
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
                        // Hyper-saturated graphic orange/gold (rare in muted natural human skin).
                        if r >= 220 && g >= 110 && b <= 65 {
                            center_neon_orange += 1;
                        }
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

        // Graphic poster/flyer guard: reject warm orange/gold/red college event posters so they
        // are never falsely locked as family portraits (`REQ-MEME-002`).
        let gray_px: Vec<u8> = pixels
            .iter()
            .map(|&[r, g, b]| {
                (0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b)).round() as u8
            })
            .collect();
        let gray_preview = GrayPreview {
            width: w,
            height: h,
            pixels: gray_px,
        };
        let palette_dom = is_palette_dominant_9bit(w, h, rgb, 0.60);
        let text_bands = count_multiband_text_strokes(&gray_preview);
        let neon_orange_share = f64::from(center_neon_orange) / f64::from(center_skin.max(1));
        if (palette_dom && text_bands >= 2)
            || (palette_dom && neon_orange_share >= 0.45)
            || text_bands >= 3
        {
            return ConfidenceScore::clamped(30);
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
    /// Top and/or bottom horizontal caption bar with uniform background + sharp seam + periodic glyph strokes (`+25..=+30`).
    CaptionBarAnatomy,
    /// Digital graphic/text-card structure (dominant palette + flat fills + sharp edges, optional aspect bonus) (`+10..=+15`).
    SyntheticPaletteOrMemeAspect,
    /// Asset appears multiple times across forwarded messaging/download clusters (`+15`).
    RepeatedForwardBoost,
}

impl MemeSignal {
    /// Short plain-language label suitable for review UI badges (`REQ-MEME-003`).
    #[must_use]
    pub const fn plain_label(self) -> &'static str {
        match self {
            Self::MissingOpticalExif => "No camera EXIF",
            Self::MessagingOrDownloadOrigin => "WhatsApp / Downloads",
            Self::CaptionBarAnatomy => "Caption bar with text",
            Self::SyntheticPaletteOrMemeAspect => "Graphic / text card",
            Self::RepeatedForwardBoost => "Repeated forward",
        }
    }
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
    /// `true` when middle 60% looks like white/cream paper notes or a whiteboard (`REQ-MEME-001`).
    #[serde(default)]
    pub is_document_note: bool,
    /// `true` when image exhibits graphic poster/flyer anatomy (palette + multi-band text strokes).
    #[serde(default)]
    pub is_poster_or_flyer: bool,
}

fn is_palette_dominant_9bit(w: u32, h: u32, rgb: &[u8], min_top8_frac: f64) -> bool {
    let total_px = (w as usize) * (h as usize);
    if total_px == 0 {
        return false;
    }
    let mut bins = [0u32; 512];
    for &[r, g, b] in rgb.as_chunks::<3>().0 {
        let idx = (((r >> 5) as usize) << 6) | (((g >> 5) as usize) << 3) | ((b >> 5) as usize);
        bins[idx] += 1;
    }
    bins.sort_unstable_by(|a, b| b.cmp(a));
    let top8: u64 = bins[..8].iter().map(|&c| u64::from(c)).sum();
    (top8 as f64) / (total_px as f64) >= min_top8_frac
}

/// Counts how many of the 3 horizontal bands (top, middle, bottom) contain sharp text-stroke rows.
fn count_multiband_text_strokes(gray: &GrayPreview) -> u8 {
    let w = gray.width as usize;
    let h = gray.height as usize;
    if w < 16 || h < 24 {
        return 0;
    }

    let mut active_bands = 0u8;
    for band in 0..3usize {
        let y0 = (h * band) / 3;
        let y1 = if band == 2 { h } else { (h * (band + 1)) / 3 };
        let mut text_rows = 0usize;
        for y in y0..y1 {
            let row = &gray.pixels[y * w..(y + 1) * w];
            let mut transitions = 0usize;
            for x in 1..w {
                if row[x].abs_diff(row[x - 1]) >= 55 {
                    transitions += 1;
                }
            }
            if transitions >= 10 {
                text_rows += 1;
            }
        }
        if text_rows >= 2 {
            active_bands += 1;
        }
    }
    active_bands
}

/// Detects study notes, indoor notebooks (including warm yellow tungsten lighting, dim shadows,
/// ruled lines, and dark desk borders), and whiteboards (`REQ-MEME-001` Gate 5):
/// - Middle 65% has `>= 45%` paper-like pixels (`luma >= 115`, chroma `max(r,g,b) - min(r,g,b) <= 58`)
/// - AND horizontal handwriting/text strokes across `>= 3` vertical bands in the middle 65%.
#[must_use]
pub fn is_document_or_note_page(rgb: &RgbPreview, gray: &GrayPreview) -> bool {
    let w = rgb.width.min(gray.width) as usize;
    let h = rgb.height.min(gray.height) as usize;
    if w < 16 || h < 18 {
        return false;
    }

    // Middle 65% region (margins: ~17.5% on each side).
    let x0 = (w * 35) / 200;
    let x1 = (w * 165) / 200;
    let y0 = (h * 35) / 200;
    let y1 = (h * 165) / 200;
    if x1 <= x0 + 6 || y1 <= y0 + 9 {
        return false;
    }

    let rgb_stride = rgb.width as usize;
    let gray_stride = gray.width as usize;
    let rgb_pixels = rgb.pixels.as_chunks::<3>().0;

    let mut total_px = 0u64;
    let mut paper_px = 0u64;
    let mut paper_luma_sum = 0.0f64;

    for y in y0..y1 {
        let r_row = y * rgb_stride;
        let g_row = y * gray_stride;
        for x in x0..x1 {
            total_px += 1;
            let [r, g, b] = rgb_pixels[r_row + x];
            let luma = gray.pixels[g_row + x];
            let max_c = r.max(g).max(b);
            let min_c = r.min(g).min(b);
            if luma >= 115 && (max_c - min_c) <= 58 {
                paper_px += 1;
                paper_luma_sum += f64::from(luma);
            }
        }
    }

    if total_px == 0 || paper_px == 0 {
        return false;
    }
    if (paper_px as f64) / (total_px as f64) < 0.45 {
        return false;
    }

    let bg_mean = paper_luma_sum / (paper_px as f64);
    let ink_thresh = (bg_mean - 32.0).max(0.0) as u8;
    let mid_w = x1 - x0;
    let mid_h = y1 - y0;
    let mut active_bands = 0u8;

    for band in 0..3usize {
        let by0 = y0 + (mid_h * band) / 3;
        let by1 = if band == 2 {
            y1
        } else {
            y0 + (mid_h * (band + 1)) / 3
        };
        let mut band_text_rows = 0usize;
        for y in by0..by1 {
            let row = &gray.pixels[y * gray_stride..y * gray_stride + gray_stride];
            let mut ink_px = 0usize;
            let mut runs = 0usize;
            let mut in_ink = false;
            for &px in &row[x0..x1] {
                if px <= ink_thresh {
                    ink_px += 1;
                    if !in_ink {
                        runs += 1;
                        in_ink = true;
                    }
                } else {
                    in_ink = false;
                }
            }
            let ink_ratio = (ink_px as f64) / (mid_w as f64);
            if runs >= 4 && (0.015..=0.50).contains(&ink_ratio) {
                band_text_rows += 1;
            }
        }
        if band_text_rows >= 1 {
            active_bands += 1;
        }
    }

    active_bands >= 3
}

fn is_graphic_poster_or_flyer(rgb: &RgbPreview, gray: &GrayPreview, is_doc: bool) -> bool {
    if is_doc {
        return false;
    }
    is_palette_dominant_9bit(rgb.width, rgb.height, &rgb.pixels, 0.60)
        && count_multiband_text_strokes(gray) >= 2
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

/// Checks whether a horizontal boundary at `seam_y` cleanly separates a uniform light or dark
/// caption bar from a distinct inner image across the width of the frame (`REQ-MEME-001`).
fn has_sharp_horizontal_seam(preview: &GrayPreview, seam_y: usize, is_top: bool, bg_mean: f64) -> bool {
    let w = preview.width as usize;
    let h = preview.height as usize;
    if w < 8 || seam_y < 2 || seam_y + 2 >= h {
        return false;
    }

    // Step across 1px bilinear/JPEG edge blending when comparing bar interior row vs inner image row.
    let inside_row_y = if is_top { seam_y - 1 } else { seam_y };
    let outside_rows: [usize; 2] = if is_top {
        [seam_y, seam_y + 1]
    } else {
        [seam_y - 1, seam_y - 2]
    };

    let inside_row = &preview.pixels[inside_row_y * w..(inside_row_y + 1) * w];
    let uniform_bar_cols = inside_row
        .iter()
        .filter(|&&px| (f64::from(px) - bg_mean).abs() <= 20.0)
        .count();
    if (uniform_bar_cols as f64) / (w as f64) < 0.85 {
        return false;
    }

    outside_rows.into_iter().any(|out_y| {
        let out_row = &preview.pixels[out_y * w..(out_y + 1) * w];
        let mut jumped_cols = 0usize;
        let mut diff_sum = 0.0f64;
        for (&in_px, &out_px) in inside_row.iter().zip(out_row.iter()) {
            let d = f64::from(in_px.abs_diff(out_px));
            diff_sum += d;
            if d >= 28.0 {
                jumped_cols += 1;
            }
        }
        let jump_frac = (jumped_cols as f64) / (w as f64);
        let mean_diff = diff_sum / (w as f64);
        jump_frac >= 0.55 && mean_diff >= 30.0
    })
}

/// Checks whether interior scanlines of `[y_start..y_end)` contain periodic glyph-like ink stroke
/// runs against `bg_mean` (rejecting single lamps, frames, or smooth sky/ceiling gradients).
fn has_periodic_text_strokes(
    preview: &GrayPreview,
    y_start: usize,
    y_end: usize,
    bg_mean: f64,
) -> bool {
    let w = preview.width as usize;
    let inner_start = y_start + 2;
    let inner_end = y_end.saturating_sub(2);
    if w < 16 || inner_end <= inner_start {
        return false;
    }

    let mut text_like_rows = 0usize;
    for y in inner_start..inner_end {
        let row = &preview.pixels[y * w..(y + 1) * w];
        let mut ink_px = 0usize;
        let mut stroke_runs = 0usize;
        let mut in_ink = false;

        for &px in row {
            let is_ink = (f64::from(px) - bg_mean).abs() >= 80.0;
            if is_ink {
                ink_px += 1;
                if !in_ink {
                    stroke_runs += 1;
                    in_ink = true;
                }
            } else {
                in_ink = false;
            }
        }

        let ink_ratio = (ink_px as f64) / (w as f64);
        if stroke_runs >= 6 && (0.05..=0.55).contains(&ink_ratio) {
            text_like_rows += 1;
        }
    }

    text_like_rows >= 2
}

/// Checks whether rows `[y_start..y_end)` form a solid light or dark caption bar separated from
/// the inner image by a sharp horizontal seam and containing periodic glyph strokes (`REQ-MEME-001`).
fn band_is_caption_bar(preview: &GrayPreview, y_start: u32, y_end: u32, is_top: bool) -> bool {
    if preview.width < 16 || y_end <= y_start + 4 || y_end > preview.height {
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

    for y in (y_start as usize)..(y_end as usize) {
        let row = &preview.pixels[y * stride..(y + 1) * stride];
        for &px in row {
            total_px += 1;
            let pf = f64::from(px);
            if px >= 232 {
                bright_count += 1;
                bright_sum += pf;
                bright_sq += pf * pf;
            } else if px <= 24 {
                dark_count += 1;
                dark_sum += pf;
                dark_sq += pf * pf;
            }
        }
    }

    if total_px == 0 {
        return false;
    }

    let uniform_bg_mean = |cnt: u64, sum: f64, sq: f64| -> Option<f64> {
        let ratio = (cnt as f64) / (total_px as f64);
        if ratio < 0.55 || cnt == 0 {
            return None;
        }
        let mean = sum / (cnt as f64);
        let std_dev = ((sq / (cnt as f64)) - (mean * mean)).max(0.0).sqrt();
        (std_dev <= 8.0).then_some(mean)
    };

    let Some(bg_mean) = uniform_bg_mean(bright_count, bright_sum, bright_sq)
        .or_else(|| uniform_bg_mean(dark_count, dark_sum, dark_sq))
    else {
        return false;
    };

    let seam_y = if is_top {
        y_end as usize
    } else {
        y_start as usize
    };
    has_sharp_horizontal_seam(preview, seam_y, is_top, bg_mean)
        && has_periodic_text_strokes(preview, y_start as usize, y_end as usize, bg_mean)
}

fn detect_caption_bar_points(preview: &GrayPreview) -> u8 {
    let h = preview.height;
    if h < 24 {
        return 0;
    }

    // Scan candidate bar heights across 10%..=28% (exact spec range) in 1-row steps on the <=256px preview.
    let min_bar = ((h * 10) / 100).max(5);
    let max_bar = ((h * 28) / 100).min(h.saturating_sub(4));
    let step = if h > 160 { 2 } else { 1 };

    let mut top_has_bar = false;
    let mut bot_has_bar = false;
    let mut bar_h = min_bar;
    while bar_h <= max_bar {
        if !top_has_bar && band_is_caption_bar(preview, 0, bar_h, true) {
            top_has_bar = true;
        }
        if !bot_has_bar && band_is_caption_bar(preview, h.saturating_sub(bar_h), h, false) {
            bot_has_bar = true;
        }
        if top_has_bar && bot_has_bar {
            break;
        }
        bar_h += step;
    }

    match (top_has_bar, bot_has_bar) {
        (true, true) => 30,
        (true, false) | (false, true) => 25,
        (false, false) => 0,
    }
}

/// Returns `(sharp_edge_density, flat_pixel_ratio)` over `preview`.
/// Digital graphics/memes combine high flat-fill area with crisp high-contrast edges.
fn compute_graphic_edge_and_flat_ratios(preview: &GrayPreview) -> (f64, f64) {
    if preview.width < 2 || preview.height < 2 {
        return (0.0, 0.0);
    }
    let stride = preview.width as usize;
    let h = preview.height as usize;
    let mut sharp = 0u64;
    let mut flat = 0u64;
    let mut total = 0u64;
    for y in 1..h {
        let row = y * stride;
        let prev = (y - 1) * stride;
        for x in 1..stride {
            let curr = preview.pixels[row + x];
            let dx = curr.abs_diff(preview.pixels[row + x - 1]);
            let dy = curr.abs_diff(preview.pixels[prev + x]);
            if dx >= 60 || dy >= 60 {
                sharp += 1;
            } else if dx <= 3 && dy <= 3 {
                flat += 1;
            }
            total += 1;
        }
    }
    if total == 0 {
        (0.0, 0.0)
    } else {
        ((sharp as f64) / (total as f64), (flat as f64) / (total as f64))
    }
}

fn detect_synthetic_palette_or_aspect_from_rgb(
    orig_w: u32,
    orig_h: u32,
    rgb_preview: Option<(u32, u32, &[u8])>,
    gray_preview: Option<&GrayPreview>,
) -> u8 {
    let Some((w, h, rgb)) = rgb_preview else {
        return 0;
    };
    let Some(gray) = gray_preview else {
        return 0;
    };

    let total_px = (w as usize) * (h as usize);
    if total_px == 0 {
        return 0;
    }

    // 1. Require strong quantized 9-bit RGB palette concentration (top-8 of 512 bins >= 72%).
    let mut bins = [0u32; 512];
    for &[r, g, b] in rgb.as_chunks::<3>().0 {
        let idx = (((r >> 5) as usize) << 6) | (((g >> 5) as usize) << 3) | ((b >> 5) as usize);
        bins[idx] += 1;
    }
    bins.sort_unstable_by(|a, b| b.cmp(a));
    let top8: u64 = bins[..8].iter().map(|&c| u64::from(c)).sum();
    let palette_dominant = (top8 as f64) / (total_px as f64) >= 0.72;

    // 2. Require true digital graphic/text-card structure: flat solid fills AND sharp high-contrast edges.
    // Natural 1:1 / 4:5 portraits, white walls, skies, and dark rooms MUST NOT trigger here.
    let (sharp_edge_density, flat_ratio) = compute_graphic_edge_and_flat_ratios(gray);
    let has_graphic_structure =
        palette_dominant && flat_ratio >= 0.60 && sharp_edge_density >= 0.035;

    if !has_graphic_structure {
        return 0;
    }

    // 3. Aspect ratio only adds a secondary bonus when genuine graphic/text-card proof already exists.
    let mut pts = 10u8;
    if orig_w > 0 && orig_h > 0 && orig_w <= 1080 {
        let ratio = (orig_w as f64) / (orig_h as f64);
        let is_meme_aspect = (0.94..=1.06).contains(&ratio) || (0.75..=0.85).contains(&ratio);
        if is_meme_aspect {
            pts = pts.saturating_add(5);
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

/// Shared multi-gate meme decision rule enforcing "if unsure, keep the photo" (`REQ-MEME-001..003`).
///
/// - Gate 1: `meme_score >= config.effective_meme_threshold()`.
/// - Gate 2: At least one strong visual signal (`CaptionBarAnatomy` or `SyntheticPaletteOrMemeAspect`)
///   MUST be present (metadata/origin/forward boost alone never triggers).
/// - Gate 3: `FolderOrigin::Camera` or optical `CameraExif` requires BOTH strong visual signals
///   (`CaptionBarAnatomy` AND `SyntheticPaletteOrMemeAspect`).
/// - Gate 4: Any `ProtectionLock` unconditionally forces `Disposition::Keep`.
pub(crate) fn compute_meme_disposition(
    item: &MediaItem,
    signals: &[MemeSignal],
    meme_score: ConfidenceScore,
    config: &ChaffConfig,
) -> Disposition {
    if item.is_protected() || meme_score < config.effective_meme_threshold() {
        return Disposition::Keep;
    }

    let has_caption_bar = signals.contains(&MemeSignal::CaptionBarAnatomy);
    let has_synth_graphic = signals.contains(&MemeSignal::SyntheticPaletteOrMemeAspect);

    if !has_caption_bar && !has_synth_graphic {
        return Disposition::Keep;
    }

    let is_camera_or_optical = item.origin == crate::model::FolderOrigin::Camera
        || item
            .exif
            .as_ref()
            .is_some_and(CameraExif::has_optical_signature);
    if is_camera_or_optical && !(has_caption_bar && has_synth_graphic) {
        return Disposition::Keep;
    }

    if config.meme_auto_purge {
        Disposition::AutoPurge
    } else {
        Disposition::AutoTrash
    }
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

    let is_document_note = is_document_or_note_page(&shared.rgb, &shared.gray);
    let bar_pts = if is_document_note {
        0
    } else {
        detect_caption_bar_points(&shared.gray)
    };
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

    let is_poster_or_flyer =
        !face_shield_triggered && is_graphic_poster_or_flyer(&shared.rgb, &shared.gray, is_document_note);

    let recommended_disposition = if is_document_note {
        Disposition::Keep
    } else {
        compute_meme_disposition(item, &signals, meme_score, config)
    };

    MemeAssessment {
        media_id: item.id,
        meme_score,
        face_confidence,
        face_shield_triggered,
        signals,
        recommended_disposition,
        is_document_note,
        is_poster_or_flyer,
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

    // Shared memory-bounded grayscale preview for Signal 3, Signal 4, and Gate 5 document protection
    let gray_preview = downscale_grayscale_max_edge(img, config.preview_max_edge).ok();
    let (is_document_note, raw_is_poster) = match (
        gray_preview.as_ref(),
        downscale_rgb_max_edge(img, config.preview_max_edge),
    ) {
        (Some(g), Some((rw, rh, rpx))) => {
            let rgb_prev = RgbPreview {
                width: rw,
                height: rh,
                pixels: rpx,
            };
            let is_doc = is_document_or_note_page(&rgb_prev, g);
            let is_poster = is_graphic_poster_or_flyer(&rgb_prev, g, is_doc);
            (is_doc, is_poster)
        }
        _ => (false, false),
    };

    // Signal 3: Top/bottom caption-bar anatomy (+25..=+30), suppressed on paper/document notes
    if !is_document_note && let Some(ref preview) = gray_preview {
        let bar_pts = detect_caption_bar_points(preview);
        if bar_pts > 0 {
            points += u16::from(bar_pts);
            signals.push(MemeSignal::CaptionBarAnatomy);
        }
    }

    // Signal 4: Synthetic graphic / text-card structure (+10..=+15)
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

    let is_poster_or_flyer = !face_shield_triggered && raw_is_poster;

    let recommended_disposition = if is_document_note {
        Disposition::Keep
    } else {
        compute_meme_disposition(item, &signals, meme_score, config)
    };

    MemeAssessment {
        media_id: item.id,
        meme_score,
        face_confidence,
        face_shield_triggered,
        signals,
        recommended_disposition,
        is_document_note,
        is_poster_or_flyer,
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

    assessment.recommended_disposition = if assessment.is_document_note {
        Disposition::Keep
    } else {
        compute_meme_disposition(item, &assessment.signals, assessment.meme_score, config)
    };
}

/// Records a single [`MemeAssessment`] into `plan`, honoring `config.meme_auto_purge` (`AutoPurge` vs.
/// `AutoTrash` default) while enforcing all multi-gate rules and [`ProtectionLock`] invariants (`REQ-MEME-001..003`).
pub fn record_meme_assessment(
    plan: &mut ActionPlan,
    item: &MediaItem,
    assessment: &MemeAssessment,
    config: &ChaffConfig,
) -> Result<Disposition, ChaffError> {
    if assessment.is_document_note {
        return Ok(Disposition::Keep);
    }
    let proposed =
        compute_meme_disposition(item, &assessment.signals, assessment.meme_score, config);
    if proposed == Disposition::Keep {
        // Still allow ActionPlan to track protected_skipped when an item would have passed every
        // meme gate except for its ProtectionLock.
        if item.is_protected() {
            let has_caption_bar = assessment.signals.contains(&MemeSignal::CaptionBarAnatomy);
            let has_synth_graphic = assessment
                .signals
                .contains(&MemeSignal::SyntheticPaletteOrMemeAspect);
            let is_camera_or_optical = item.origin == crate::model::FolderOrigin::Camera
                || item
                    .exif
                    .as_ref()
                    .is_some_and(CameraExif::has_optical_signature);
            let passes_visual_gates = (has_caption_bar || has_synth_graphic)
                && (!is_camera_or_optical || (has_caption_bar && has_synth_graphic));
            if assessment.meme_score >= config.effective_meme_threshold() && passes_visual_gates {
                let target_disp = if config.meme_auto_purge {
                    Disposition::AutoPurge
                } else {
                    Disposition::AutoTrash
                };
                return plan.evaluate_candidate(
                    item,
                    target_disp,
                    ClutterKind::Meme,
                    assessment.meme_score,
                    item.byte_size,
                );
            }
        }
        return Ok(Disposition::Keep);
    }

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
