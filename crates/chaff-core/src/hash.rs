//! Streaming BLAKE3 hashing, SIMD grayscale downscaling, 64-bit `dHash`/`pHash`,
//! and reusable Laplacian sharpness math (`REQ-ARCH-003`, `REQ-DUP-001..003`).

use std::f64::consts::{FRAC_1_SQRT_2, PI};
use std::io::Read;
use std::sync::LazyLock;

use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::{DynamicImage, GenericImageView};

use crate::error::ChaffError;
use crate::model::PerceptualHash;

/// Precomputed `8 x 32` Type-II DCT cosine basis table for `32x32 -> 8x8` `pHash`.
static PHASH_COS_TABLE: LazyLock<[[f64; 32]; 8]> = LazyLock::new(|| {
    let mut table = [[0.0f64; 32]; 8];
    for (u, row) in table.iter_mut().enumerate() {
        for (x, cell) in row.iter_mut().enumerate() {
            *cell = (((2 * x + 1) as f64) * (u as f64) * PI / 64.0).cos();
        }
    }
    table
});

/// Compact 8-bit grayscale working buffer produced by SIMD downscaling (`REQ-ARCH-003`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrayPreview {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Compact 8-bit packed RGB24 working buffer produced by SIMD downscaling (`REQ-ARCH-003`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbPreview {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Shared single-pass SIMD downscaled preview holding both RGB and grayscale views (`REQ-ARCH-003`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedPreview {
    pub orig_width: u32,
    pub orig_height: u32,
    pub rgb: RgbPreview,
    pub gray: GrayPreview,
}

/// Downscales `image` once via `fast_image_resize` SIMD into a compact `<= max_edge` RGB +
/// grayscale preview pair so feature extraction never re-reads the full bitmap (`REQ-ARCH-003`).
pub fn downscale_shared_preview(
    image: &DynamicImage,
    max_edge: u32,
) -> Result<SharedPreview, ChaffError> {
    if max_edge == 0 {
        return Err(ChaffError::InvalidImageDimensions {
            width: 0,
            height: 0,
        });
    }
    let (src_w, src_h) = image.dimensions();
    if src_w == 0 || src_h == 0 {
        return Err(ChaffError::InvalidImageDimensions {
            width: src_w,
            height: src_h,
        });
    }

    let (dst_w, dst_h) = fit_within_max_edge(src_w, src_h, max_edge);
    let mut resizer = Resizer::new();
    let options = ResizeOptions::new()
        .resize_alg(ResizeAlg::Convolution(FilterType::Bilinear))
        .use_alpha(false);

    let (rgb_pixels, gray_pixels) = match image {
        DynamicImage::ImageLuma8(luma) => {
            let src = ImageRef::new(src_w, src_h, luma.as_raw(), PixelType::U8)
                .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
            let mut dst = Image::new(dst_w, dst_h, PixelType::U8);
            resizer
                .resize(&src, &mut dst, &options)
                .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
            let g = dst.into_vec();
            let mut r = Vec::with_capacity(g.len() * 3);
            for &px in &g {
                r.extend_from_slice(&[px, px, px]);
            }
            (r, g)
        }
        DynamicImage::ImageRgb8(rgb) => {
            let src = ImageRef::new(src_w, src_h, rgb.as_raw(), PixelType::U8x3)
                .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
            let mut dst = Image::new(dst_w, dst_h, PixelType::U8x3);
            resizer
                .resize(&src, &mut dst, &options)
                .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
            let r = dst.into_vec();
            let g = r
                .as_chunks::<3>()
                .0
                .iter()
                .map(|&[rr, gg, bb]| rgb_to_luma(rr, gg, bb))
                .collect();
            (r, g)
        }
        DynamicImage::ImageRgba8(rgba) => {
            let src = ImageRef::new(src_w, src_h, rgba.as_raw(), PixelType::U8x4)
                .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
            let mut dst = Image::new(dst_w, dst_h, PixelType::U8x4);
            resizer
                .resize(&src, &mut dst, &options)
                .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
            let px_count = (dst_w as usize) * (dst_h as usize);
            let mut r = Vec::with_capacity(px_count * 3);
            let mut g = Vec::with_capacity(px_count);
            for &[rr, gg, bb, _] in dst.buffer().as_chunks::<4>().0 {
                r.extend_from_slice(&[rr, gg, bb]);
                g.push(rgb_to_luma(rr, gg, bb));
            }
            (r, g)
        }
        other => {
            let owned_rgb = other.to_rgb8();
            let src = ImageRef::new(src_w, src_h, owned_rgb.as_raw(), PixelType::U8x3)
                .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
            let mut dst = Image::new(dst_w, dst_h, PixelType::U8x3);
            resizer
                .resize(&src, &mut dst, &options)
                .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
            let r = dst.into_vec();
            let g = r
                .as_chunks::<3>()
                .0
                .iter()
                .map(|&[rr, gg, bb]| rgb_to_luma(rr, gg, bb))
                .collect();
            (r, g)
        }
    };

    Ok(SharedPreview {
        orig_width: src_w,
        orig_height: src_h,
        rgb: RgbPreview {
            width: dst_w,
            height: dst_h,
            pixels: rgb_pixels,
        },
        gray: GrayPreview {
            width: dst_w,
            height: dst_h,
            pixels: gray_pixels,
        },
    })
}

fn fit_within_max_edge(src_w: u32, src_h: u32, max_edge: u32) -> (u32, u32) {
    let longest = src_w.max(src_h);
    if longest <= max_edge {
        (src_w, src_h)
    } else {
        let scale = f64::from(max_edge) / f64::from(longest);
        let w = ((f64::from(src_w) * scale).round() as u32).max(1);
        let h = ((f64::from(src_h) * scale).round() as u32).max(1);
        (w, h)
    }
}

/// Resizes an existing compact [`GrayPreview`] to `(dst_width, dst_height)` (`REQ-ARCH-003`).
pub fn resize_gray_preview(
    preview: &GrayPreview,
    dst_width: u32,
    dst_height: u32,
) -> Result<GrayPreview, ChaffError> {
    if preview.width == 0 || preview.height == 0 {
        return Err(ChaffError::InvalidImageDimensions {
            width: preview.width,
            height: preview.height,
        });
    }
    if dst_width == 0 || dst_height == 0 {
        return Err(ChaffError::InvalidImageDimensions {
            width: dst_width,
            height: dst_height,
        });
    }
    if preview.width == dst_width && preview.height == dst_height {
        return Ok(preview.clone());
    }

    let src = ImageRef::new(preview.width, preview.height, &preview.pixels, PixelType::U8)
        .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
    let mut dst = Image::new(dst_width, dst_height, PixelType::U8);
    let mut resizer = Resizer::new();
    let options = ResizeOptions::new()
        .resize_alg(ResizeAlg::Convolution(FilterType::Bilinear))
        .use_alpha(false);
    resizer
        .resize(&src, &mut dst, &options)
        .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;

    Ok(GrayPreview {
        width: dst_width,
        height: dst_height,
        pixels: dst.into_vec(),
    })
}

/// Resizes an existing compact [`RgbPreview`] preserving aspect ratio with longest side `<= max_edge`.
pub fn resize_rgb_preview_max_edge(
    preview: &RgbPreview,
    max_edge: u32,
) -> Result<RgbPreview, ChaffError> {
    if max_edge == 0 || preview.width == 0 || preview.height == 0 {
        return Err(ChaffError::InvalidImageDimensions {
            width: preview.width,
            height: preview.height,
        });
    }
    let (dst_w, dst_h) = fit_within_max_edge(preview.width, preview.height, max_edge);
    if preview.width == dst_w && preview.height == dst_h {
        return Ok(preview.clone());
    }

    let src = ImageRef::new(
        preview.width,
        preview.height,
        &preview.pixels,
        PixelType::U8x3,
    )
    .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
    let mut dst = Image::new(dst_w, dst_h, PixelType::U8x3);
    let mut resizer = Resizer::new();
    let options = ResizeOptions::new()
        .resize_alg(ResizeAlg::Convolution(FilterType::Bilinear))
        .use_alpha(false);
    resizer
        .resize(&src, &mut dst, &options)
        .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;

    Ok(RgbPreview {
        width: dst_w,
        height: dst_h,
        pixels: dst.into_vec(),
    })
}

/// Computes both 64-bit `dHash` and `pHash` from a compact [`GrayPreview`] (`REQ-DUP-002`).
pub fn compute_perceptual_hash_from_gray(
    preview: &GrayPreview,
) -> Result<PerceptualHash, ChaffError> {
    let g_9x8 = resize_gray_preview(preview, 9, 8)?;
    let g_32x32 = resize_gray_preview(preview, 32, 32)?;
    Ok(PerceptualHash::new(
        dhash_from_9x8(&g_9x8.pixels),
        phash_from_32x32(&g_32x32.pixels),
    ))
}

/// Computes a 256-bit pure-Rust BLAKE3 digest over an in-memory byte slice (`REQ-DUP-001`).
pub fn hash_bytes_blake3(bytes: &[u8]) -> [u8; 32] {
    *blake3::hash(bytes).as_bytes()
}

/// Stream-hashes any [`Read`] source in bounded 64 KiB chunks using pure-Rust BLAKE3 (`REQ-DUP-001`).
pub fn hash_reader_blake3<R: Read>(mut reader: R) -> Result<[u8; 32], ChaffError> {
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(*hasher.finalize().as_bytes())
}

#[inline]
const fn rgb_to_luma(r: u8, g: u8, b: u8) -> u8 {
    ((77u32 * (r as u32) + 150u32 * (g as u32) + 29u32 * (b as u32) + 128) >> 8) as u8
}

/// Downscales `image` directly to `(dst_width, dst_height)` 8-bit grayscale using
/// `fast_image_resize` SIMD convolution without allocating a full-resolution copy (`REQ-ARCH-003`).
pub fn downscale_grayscale(
    image: &DynamicImage,
    dst_width: u32,
    dst_height: u32,
) -> Result<GrayPreview, ChaffError> {
    let (src_width, src_height) = image.dimensions();
    if src_width == 0 || src_height == 0 {
        return Err(ChaffError::InvalidImageDimensions {
            width: src_width,
            height: src_height,
        });
    }
    if dst_width == 0 || dst_height == 0 {
        return Err(ChaffError::InvalidImageDimensions {
            width: dst_width,
            height: dst_height,
        });
    }

    let mut resizer = Resizer::new();
    let options = ResizeOptions::new()
        .resize_alg(ResizeAlg::Convolution(FilterType::Bilinear))
        .use_alpha(false);

    let pixels = match image {
        DynamicImage::ImageLuma8(gray) => {
            let src = ImageRef::new(src_width, src_height, gray.as_raw(), PixelType::U8)
                .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
            let mut dst = Image::new(dst_width, dst_height, PixelType::U8);
            resizer
                .resize(&src, &mut dst, &options)
                .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
            dst.into_vec()
        }
        DynamicImage::ImageRgb8(rgb) => {
            let src = ImageRef::new(src_width, src_height, rgb.as_raw(), PixelType::U8x3)
                .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
            let mut dst = Image::new(dst_width, dst_height, PixelType::U8x3);
            resizer
                .resize(&src, &mut dst, &options)
                .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
            dst.buffer()
                .as_chunks::<3>()
                .0
                .iter()
                .map(|&[r, g, b]| rgb_to_luma(r, g, b))
                .collect()
        }
        DynamicImage::ImageRgba8(rgba) => {
            let src = ImageRef::new(src_width, src_height, rgba.as_raw(), PixelType::U8x4)
                .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
            let mut dst = Image::new(dst_width, dst_height, PixelType::U8x4);
            resizer
                .resize(&src, &mut dst, &options)
                .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
            dst.buffer()
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&[r, g, b, _]| rgb_to_luma(r, g, b))
                .collect()
        }
        other => {
            let luma = other.to_luma8();
            let src = ImageRef::new(src_width, src_height, luma.as_raw(), PixelType::U8)
                .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
            let mut dst = Image::new(dst_width, dst_height, PixelType::U8);
            resizer
                .resize(&src, &mut dst, &options)
                .map_err(|e| ChaffError::ResizeFailed(e.to_string()))?;
            dst.into_vec()
        }
    };

    Ok(GrayPreview {
        width: dst_width,
        height: dst_height,
        pixels,
    })
}

/// Downscales `image` to 8-bit grayscale preserving aspect ratio with longest side `<= max_edge`.
pub fn downscale_grayscale_max_edge(
    image: &DynamicImage,
    max_edge: u32,
) -> Result<GrayPreview, ChaffError> {
    if max_edge == 0 {
        return Err(ChaffError::InvalidImageDimensions {
            width: 0,
            height: 0,
        });
    }
    let (src_w, src_h) = image.dimensions();
    if src_w == 0 || src_h == 0 {
        return Err(ChaffError::InvalidImageDimensions {
            width: src_w,
            height: src_h,
        });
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

    downscale_grayscale(image, dst_w, dst_h)
}

/// Computes the 64-bit horizontal gradient difference hash (`9x8` grayscale) (`REQ-DUP-002`).
pub fn compute_dhash(image: &DynamicImage) -> Result<u64, ChaffError> {
    let gray = downscale_grayscale(image, 9, 8)?;
    Ok(dhash_from_9x8(&gray.pixels))
}

fn dhash_from_9x8(pixels: &[u8]) -> u64 {
    debug_assert_eq!(pixels.len(), 9 * 8);
    let mut hash = 0u64;
    for row in 0..8 {
        let row_offset = row * 9;
        for col in 0..8 {
            if pixels[row_offset + col] > pixels[row_offset + col + 1] {
                hash |= 1u64 << (row * 8 + col);
            }
        }
    }
    hash
}

/// Computes the 64-bit DCT perceptual hash (`32x32` grayscale -> `8x8` low-frequency 2D DCT
/// excluding DC term, median-thresholded) (`REQ-DUP-002`).
pub fn compute_phash(image: &DynamicImage) -> Result<u64, ChaffError> {
    let gray = downscale_grayscale(image, 32, 32)?;
    Ok(phash_from_32x32(&gray.pixels))
}

fn phash_from_32x32(pixels: &[u8]) -> u64 {
    debug_assert_eq!(pixels.len(), 32 * 32);
    let cos_table = &*PHASH_COS_TABLE;

    // Step 1: 1D horizontal DCT across all 32 rows for the lowest 8 horizontal frequencies `u`.
    let mut row_dct = [[0.0f64; 8]; 32];
    for y in 0..32 {
        let row_slice = &pixels[y * 32..(y + 1) * 32];
        for u in 0..8 {
            let mut sum = 0.0f64;
            for x in 0..32 {
                sum += f64::from(row_slice[x]) * cos_table[u][x];
            }
            let scale_u = if u == 0 { FRAC_1_SQRT_2 } else { 1.0 };
            row_dct[y][u] = sum * scale_u;
        }
    }

    // Step 2: 1D vertical DCT across the 8 columns for the lowest 8 vertical frequencies `v`.
    let mut dct_8x8 = [0.0f64; 64];
    for v in 0..8 {
        let scale_v = if v == 0 { FRAC_1_SQRT_2 } else { 1.0 };
        for u in 0..8 {
            let mut sum = 0.0f64;
            for (y, row_vals) in row_dct.iter().enumerate() {
                sum += row_vals[u] * cos_table[v][y];
            }
            dct_8x8[v * 8 + u] = sum * scale_v;
        }
    }

    // Step 3: Median threshold over the 63 AC coefficients (indices 1..64, excluding DC at 0).
    let mut ac_sorted = [0.0f64; 63];
    ac_sorted.copy_from_slice(&dct_8x8[1..64]);
    ac_sorted.sort_by(f64::total_cmp);
    let median = ac_sorted[31];

    let mut hash = 0u64;
    for (idx, &coeff) in dct_8x8.iter().enumerate().skip(1) {
        if coeff > median {
            hash |= 1u64 << idx;
        }
    }
    hash
}

/// Computes both 64-bit `dHash` and `pHash` for `image` (`REQ-DUP-002`).
pub fn compute_perceptual_hash(image: &DynamicImage) -> Result<PerceptualHash, ChaffError> {
    let dhash = compute_dhash(image)?;
    let phash = compute_phash(image)?;
    Ok(PerceptualHash::new(dhash, phash))
}

/// Computes variance of the 3x3 discrete Laplacian (`[0, 1, 0; 1, -4, 1; 0, 1, 0]`) over an
/// 8-bit grayscale buffer (`REQ-DUP-003`, reusable by Milestone 3 `REQ-BLUR-003`).
pub fn laplacian_sharpness_variance(pixels: &[u8], width: u32, height: u32) -> f64 {
    laplacian_variance_rect(pixels, width, height, 0, 0, width, height)
}

/// Computes 3x3 discrete Laplacian sharpness variance over the central 50% width x 50% height
/// region of `preview` (`REQ-DUP-003`, reusable by Milestone 3 `REQ-BLUR-003`).
pub fn center_crop_laplacian_variance(preview: &GrayPreview) -> f64 {
    let x0 = preview.width / 4;
    let y0 = preview.height / 4;
    let crop_w = (preview.width / 2).max(preview.width.min(3));
    let crop_h = (preview.height / 2).max(preview.height.min(3));
    let bounded_w = crop_w.min(preview.width.saturating_sub(x0));
    let bounded_h = crop_h.min(preview.height.saturating_sub(y0));
    laplacian_variance_rect(
        &preview.pixels,
        preview.width,
        preview.height,
        x0,
        y0,
        bounded_w,
        bounded_h,
    )
}

/// Splits `preview` into a 3x3 grid (9 tiles) returning `(best_tile_sharpness, p95_sobel_gradient)`
/// (`REQ-BLUR-003`).
pub(crate) fn grid_3x3_sharpness_and_p95_sobel(preview: &GrayPreview) -> (f64, f64) {
    let w = preview.width;
    let h = preview.height;
    let stride = w as usize;
    if w < 3 || h < 3 || preview.pixels.len() < stride.saturating_mul(h as usize) {
        return (0.0, 0.0);
    }

    let mut best_tile_sharpness = 0.0f64;
    for ty in 0..3u32 {
        let y0 = (h * ty) / 3;
        let y1 = if ty == 2 { h } else { (h * (ty + 1)) / 3 };
        let th = y1.saturating_sub(y0);
        for tx in 0..3u32 {
            let x0 = (w * tx) / 3;
            let x1 = if tx == 2 { w } else { (w * (tx + 1)) / 3 };
            let tw = x1.saturating_sub(x0);
            let var = laplacian_variance_rect(&preview.pixels, w, h, x0, y0, tw, th);
            if var > best_tile_sharpness {
                best_tile_sharpness = var;
            }
        }
    }

    // Normalized 3x3 Sobel gradient magnitude histogram (divide by 4.0 so step edge H -> ~H).
    let mut hist = [0u32; 512];
    let mut total_samples = 0u64;
    let h_usize = h as usize;
    for y in 1..(h_usize - 1) {
        let row_t = (y - 1) * stride;
        let row_m = y * stride;
        let row_b = (y + 1) * stride;
        for x in 1..(stride - 1) {
            let tl = i32::from(preview.pixels[row_t + x - 1]);
            let t = i32::from(preview.pixels[row_t + x]);
            let tr = i32::from(preview.pixels[row_t + x + 1]);
            let l = i32::from(preview.pixels[row_m + x - 1]);
            let r = i32::from(preview.pixels[row_m + x + 1]);
            let bl = i32::from(preview.pixels[row_b + x - 1]);
            let b = i32::from(preview.pixels[row_b + x]);
            let br = i32::from(preview.pixels[row_b + x + 1]);

            let gx = -tl + tr - 2 * l + 2 * r - bl + br;
            let gy = -tl - 2 * t - tr + bl + 2 * b + br;
            let mag = (((gx * gx + gy * gy) as f64).sqrt() * 0.25).round() as usize;
            hist[mag.min(511)] += 1;
            total_samples += 1;
        }
    }

    let p95_sobel = if total_samples == 0 {
        0.0
    } else {
        let target = ((total_samples * 95).div_ceil(100)).max(1);
        let mut cumulative = 0u64;
        let mut found = 0usize;
        for (bin, &count) in hist.iter().enumerate() {
            cumulative += u64::from(count);
            if cumulative >= target {
                found = bin;
                break;
            }
        }
        found as f64
    };

    (best_tile_sharpness, p95_sobel)
}

fn laplacian_variance_rect(
    pixels: &[u8],
    stride_width: u32,
    total_height: u32,
    x0: u32,
    y0: u32,
    rect_w: u32,
    rect_h: u32,
) -> f64 {
    let stride = stride_width as usize;
    let expected_len = stride.saturating_mul(total_height as usize);
    if rect_w < 3 || rect_h < 3 || pixels.len() < expected_len {
        return 0.0;
    }
    if x0.saturating_add(rect_w) > stride_width || y0.saturating_add(rect_h) > total_height {
        return 0.0;
    }

    let x_start = (x0 + 1) as usize;
    let x_end = (x0 + rect_w - 1) as usize;
    let y_start = (y0 + 1) as usize;
    let y_end = (y0 + rect_h - 1) as usize;

    let mut count = 0u64;
    let mut sum = 0.0f64;
    let mut sum_sq = 0.0f64;

    for y in y_start..y_end {
        let row_prev = (y - 1) * stride;
        let row_curr = y * stride;
        let row_next = (y + 1) * stride;
        for x in x_start..x_end {
            let center = i32::from(pixels[row_curr + x]);
            let lap = i32::from(pixels[row_prev + x])
                + i32::from(pixels[row_next + x])
                + i32::from(pixels[row_curr + x - 1])
                + i32::from(pixels[row_curr + x + 1])
                - 4 * center;
            let lf = f64::from(lap);
            sum += lf;
            sum_sq += lf * lf;
            count += 1;
        }
    }

    if count == 0 {
        return 0.0;
    }

    let n = count as f64;
    let mean = sum / n;
    ((sum_sq / n) - (mean * mean)).max(0.0)
}
