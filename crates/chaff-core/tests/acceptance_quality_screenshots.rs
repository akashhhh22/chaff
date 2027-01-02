//! Milestone 3 Acceptance & Edge-Case Tests (`REQ-BLUR-001..003`, `REQ-SHOT-001..002`).

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::PathBuf;

use chaff_core::{
    ActionKind, ActionPlan, CameraExif, ChaffConfig, ClutterKind, FolderOrigin, MediaId, MediaItem,
    ProtectionLock, classify_quality_defect, compute_flat_ui_ratio, compute_luma_stats,
    compute_perceptual_hash, evaluate_screenshot_expiration, hash_bytes_blake3, is_screenshot,
    parse_camera_exif_from_bytes, parse_camera_exif_from_reader, sweep_expired_screenshots,
    sweep_quality_defects,
};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};

// ---------------------------------------------------------------------------
// Procedural Synthetic Image & EXIF Generators (zero binary fixtures)
// ---------------------------------------------------------------------------

/// `synth_pocket_dark(w, h)` (`ACCEPTANCE_TESTS.md`): LCG noise in RGB `[2..=11]`.
fn synth_pocket_dark(w: u32, h: u32) -> RgbImage {
    let mut state: u32 = 0xDEAD_10CC;
    let mut img = RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let v = 2 + ((state >> 24) as u8 % 10);
            img.put_pixel(x, y, Rgb([v, v, v]));
        }
    }
    img
}

/// `synth_starry_night(w, h)` (`ACCEPTANCE_TESTS.md`): Dark sky `[4..=10]` with bright point stars/lights.
fn synth_starry_night(w: u32, h: u32) -> RgbImage {
    let mut state: u32 = 0x57A2_2026;
    let mut img = RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            // Place bright 4x4 point light clusters on ~3% of grid cells so downscaling preserves highlights
            let gx = x / 4;
            let gy = y / 4;
            let cell_hash = (gx.wrapping_mul(73_856_093)) ^ (gy.wrapping_mul(19_349_663));
            if cell_hash.is_multiple_of(31) {
                img.put_pixel(x, y, Rgb([245, 248, 255]));
            } else {
                let v = 4 + ((state >> 24) as u8 % 7);
                img.put_pixel(x, y, Rgb([v, v, v + 2]));
            }
        }
    }
    img
}

/// `synth_flash_blowout(w, h)` (`ACCEPTANCE_TESTS.md`): `~88%` saturated `[250..=255]`, soft corner wash `[235..=244]`.
fn synth_flash_blowout(w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let in_corner = (x < w / 5 && y < h / 5) || (x > (4 * w) / 5 && y > (4 * h) / 5);
            let v = if in_corner { 239 } else { 253 };
            img.put_pixel(x, y, Rgb([v, v, v]));
        }
    }
    img
}

/// `synth_checkerboard(w, h, cell_px, lo, hi)` (`ACCEPTANCE_TESTS.md`).
fn synth_checkerboard(w: u32, h: u32, cell_px: u32, lo: u8, hi: u8) -> RgbImage {
    let mut img = RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let is_hi = ((x / cell_px) + (y / cell_px)).is_multiple_of(2);
            let v = if is_hi { hi } else { lo };
            img.put_pixel(x, y, Rgb([v, v, v]));
        }
    }
    img
}

/// Separable box blur (`ACCEPTANCE_TESTS.md` `synth_box_blur`).
fn synth_box_blur(img: &RgbImage, radius: u32) -> RgbImage {
    let (w, h) = img.dimensions();
    let r = radius as i32;
    let mut horiz = RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let (mut sr, mut sg, mut sb, mut cnt) = (0u32, 0u32, 0u32, 0u32);
            for dx in -r..=r {
                let nx = (x as i32 + dx).clamp(0, w as i32 - 1) as u32;
                let p = img.get_pixel(nx, y).0;
                sr += u32::from(p[0]);
                sg += u32::from(p[1]);
                sb += u32::from(p[2]);
                cnt += 1;
            }
            horiz.put_pixel(
                x,
                y,
                Rgb([(sr / cnt) as u8, (sg / cnt) as u8, (sb / cnt) as u8]),
            );
        }
    }
    let mut out = RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let (mut sr, mut sg, mut sb, mut cnt) = (0u32, 0u32, 0u32, 0u32);
            for dy in -r..=r {
                let ny = (y as i32 + dy).clamp(0, h as i32 - 1) as u32;
                let p = horiz.get_pixel(x, ny).0;
                sr += u32::from(p[0]);
                sg += u32::from(p[1]);
                sb += u32::from(p[2]);
                cnt += 1;
            }
            out.put_pixel(
                x,
                y,
                Rgb([(sr / cnt) as u8, (sg / cnt) as u8, (sb / cnt) as u8]),
            );
        }
    }
    out
}

/// `synth_center_sharp_bokeh(w, h)` (`ACCEPTANCE_TESTS.md`): smooth radial bokeh background
/// with a razor-sharp high-contrast subject inside the central `40% x 40%`.
fn synth_center_sharp_bokeh(w: u32, h: u32) -> RgbImage {
    let mut bg = RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let fx = f64::from(x) / f64::from(w);
            let fy = f64::from(y) / f64::from(h);
            let v = (70.0 + fx * 60.0 + fy * 50.0) as u8;
            bg.put_pixel(x, y, Rgb([v, v.saturating_add(10), v.saturating_sub(10)]));
        }
    }
    let mut img = synth_box_blur(&bg, 8);
    let x0 = (w * 3) / 10;
    let x1 = (w * 7) / 10;
    let y0 = (h * 3) / 10;
    let y1 = (h * 7) / 10;
    for y in y0..y1 {
        for x in x0..x1 {
            let cell = ((x / 6) + (y / 6)).is_multiple_of(2);
            let v = if cell { 230 } else { 25 };
            img.put_pixel(x, y, Rgb([v, v, v]));
        }
    }
    img
}

/// Textured natural camera photo with continuous gradients + fine surface grain.
fn synth_textured_camera_photo(w: u32, h: u32) -> RgbImage {
    let mut state: u32 = 0xCAFE_7788;
    let mut img = RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let grain = ((state >> 24) as i16 % 55) - 27;
            let base = (50 + ((x * 140) / w.max(1)) + ((y * 40) / h.max(1))) as i16;
            let wave = if ((x / 8) ^ (y / 8)).is_multiple_of(2) {
                28
            } else {
                -28
            };
            let v = (base + grain + wave).clamp(15, 240) as u8;
            img.put_pixel(x, y, Rgb([v, v.saturating_sub(8), v.saturating_add(6)]));
        }
    }
    img
}

/// `synth_ui_screenshot(w, h)` (`ACCEPTANCE_TESTS.md`): tall mobile UI screenshot without EXIF
/// containing solid `#F8F9FA` surfaces, app/status bars, crisp `#1F2937` dividers, and glyph blocks.
fn synth_ui_screenshot(w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::from_pixel(w, h, Rgb([0xF8, 0xF9, 0xFA]));
    // Top status/app bar
    for y in 0..(h / 12) {
        for x in 0..w {
            img.put_pixel(x, y, Rgb([0x1F, 0x29, 0x37]));
        }
    }
    // Horizontal list dividers & crisp UI text glyph bars
    for row in 1..6 {
        let divider_y = (h * row) / 7;
        for x in (w / 12)..((11 * w) / 12) {
            if divider_y < h {
                img.put_pixel(x, divider_y, Rgb([0xD1, 0xD5, 0xDB]));
            }
        }
        let text_y0 = divider_y + (h / 40);
        let text_y1 = (text_y0 + (h / 60)).min(h);
        for y in text_y0..text_y1 {
            for x in (w / 8)..((5 * w) / 8) {
                if !((x / 10).is_multiple_of(5)) {
                    img.put_pixel(x, y, Rgb([0x1F, 0x29, 0x37]));
                }
            }
        }
    }
    img
}

fn encode_jpeg(img: &RgbImage, quality: u8) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = JpegEncoder::new_with_quality(&mut out, quality);
    enc.encode(
        img.as_raw(),
        img.width(),
        img.height(),
        image::ExtendedColorType::Rgb8,
    )
    .expect("JPEG encode");
    out
}

fn encode_png(img: &RgbImage) -> Vec<u8> {
    let mut cur = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(img.clone())
        .write_to(&mut cur, ImageFormat::Png)
        .expect("PNG encode");
    cur.into_inner()
}

/// Encodes `img` to JPEG and splices a valid minimal little-endian TIFF/Exif `APP1` segment
/// readable by `kamadak-exif` (`ACCEPTANCE_TESTS.md` `synth_jpeg_with_camera_exif`).
#[allow(clippy::too_many_arguments)]
fn synth_jpeg_with_camera_exif(
    img: &RgbImage,
    quality: u8,
    make: &str,
    model: &str,
    iso: u16,
    f_num_tenths: u32,
    exposure_num_den: (u32, u32),
    datetime_ascii: &str,
) -> Vec<u8> {
    let raw_jpeg = encode_jpeg(img, quality);
    assert!(raw_jpeg.len() > 2 && raw_jpeg[0] == 0xFF && raw_jpeg[1] == 0xD8);

    // Layout:
    // 0..8:   TIFF header ("II", 42u16, offset 8u32)
    // 8..62:  IFD0: u16 count (4) + 4 * 12B entries (48B) + u32 next_ifd (0) = 54 bytes
    // 62..128: ExifIFD: u16 count (5) + 5 * 12B entries (60B) + u32 next_ifd (0) = 66 bytes
    // 128..:  Data pool
    let exif_ifd_offset: u32 = 62;
    let pool_base: u32 = 128;
    let mut pool: Vec<u8> = Vec::new();
    let mut alloc_pool = |data: &[u8]| -> u32 {
        let offset = pool_base + (pool.len() as u32);
        pool.extend_from_slice(data);
        if !pool.len().is_multiple_of(2) {
            pool.push(0);
        }
        offset
    };

    let mut make_bytes = make.as_bytes().to_vec();
    make_bytes.push(0);
    let make_off = alloc_pool(&make_bytes);

    let mut model_bytes = model.as_bytes().to_vec();
    model_bytes.push(0);
    let model_off = alloc_pool(&model_bytes);

    let mut exp_bytes = Vec::with_capacity(8);
    exp_bytes.extend_from_slice(&exposure_num_den.0.to_le_bytes());
    exp_bytes.extend_from_slice(&exposure_num_den.1.to_le_bytes());
    let exp_off = alloc_pool(&exp_bytes);

    let mut fnum_bytes = Vec::with_capacity(8);
    fnum_bytes.extend_from_slice(&f_num_tenths.to_le_bytes());
    fnum_bytes.extend_from_slice(&10u32.to_le_bytes());
    let fnum_off = alloc_pool(&fnum_bytes);

    let mut dt_bytes = datetime_ascii.as_bytes().to_vec();
    dt_bytes.push(0);
    let dt_off = alloc_pool(&dt_bytes);

    let push_entry = |buf: &mut Vec<u8>, tag: u16, ty: u16, count: u32, val_or_off: [u8; 4]| {
        buf.extend_from_slice(&tag.to_le_bytes());
        buf.extend_from_slice(&ty.to_le_bytes());
        buf.extend_from_slice(&count.to_le_bytes());
        buf.extend_from_slice(&val_or_off);
    };
    let short_inline = |v: u16| -> [u8; 4] {
        let b = v.to_le_bytes();
        [b[0], b[1], 0, 0]
    };

    let mut tiff = Vec::with_capacity(128 + pool.len());
    // TIFF header
    tiff.extend_from_slice(b"II");
    tiff.extend_from_slice(&42u16.to_le_bytes());
    tiff.extend_from_slice(&8u32.to_le_bytes());

    // IFD0 (4 entries sorted by tag)
    tiff.extend_from_slice(&4u16.to_le_bytes());
    push_entry(&mut tiff, 0x010F, 2, make_bytes.len() as u32, make_off.to_le_bytes());
    push_entry(&mut tiff, 0x0110, 2, model_bytes.len() as u32, model_off.to_le_bytes());
    push_entry(&mut tiff, 0x0112, 3, 1, short_inline(1));
    push_entry(&mut tiff, 0x8769, 4, 1, exif_ifd_offset.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes());
    assert_eq!(tiff.len(), exif_ifd_offset as usize);

    // ExifIFD (5 entries sorted by tag)
    tiff.extend_from_slice(&5u16.to_le_bytes());
    push_entry(&mut tiff, 0x829A, 5, 1, exp_off.to_le_bytes());
    push_entry(&mut tiff, 0x829D, 5, 1, fnum_off.to_le_bytes());
    push_entry(&mut tiff, 0x8827, 3, 1, short_inline(iso));
    push_entry(&mut tiff, 0x9003, 2, dt_bytes.len() as u32, dt_off.to_le_bytes());
    push_entry(&mut tiff, 0x9209, 3, 1, short_inline(0));
    tiff.extend_from_slice(&0u32.to_le_bytes());
    assert_eq!(tiff.len(), pool_base as usize);

    tiff.extend_from_slice(&pool);

    let app1_len = (2 + 6 + tiff.len()) as u16;
    let mut out = Vec::with_capacity(raw_jpeg.len() + 4 + 6 + tiff.len());
    out.extend_from_slice(&raw_jpeg[..2]); // SOI
    out.extend_from_slice(&[0xFF, 0xE1]);
    out.extend_from_slice(&app1_len.to_be_bytes());
    out.extend_from_slice(b"Exif\0\0");
    out.extend_from_slice(&tiff);
    out.extend_from_slice(&raw_jpeg[2..]);
    out
}

fn build_item_from_encoded(
    path_str: &str,
    encoded: &[u8],
    dyn_img: &DynamicImage,
    modified_at_unix_secs: u64,
    exif: Option<CameraExif>,
) -> MediaItem {
    let path = PathBuf::from(path_str);
    let byte_size = encoded.len() as u64;
    let id = MediaId::from_path_and_size(&path, byte_size);
    let origin = FolderOrigin::from_path(&path);
    let blake3_hash = hash_bytes_blake3(encoded);
    let phash = compute_perceptual_hash(dyn_img).unwrap();
    MediaItem::new(
        id,
        path,
        byte_size,
        modified_at_unix_secs,
        (dyn_img.width(), dyn_img.height()),
        origin,
        exif,
        blake3_hash,
        phash,
    )
}

// ===========================================================================
// Milestone 3 Acceptance Tests (1-to-1 with specs/ACCEPTANCE_TESTS.md)
// ===========================================================================

/// REQ-BLUR-001: Pocket-dark frame is detected while starry night scene with point highlights is preserved.
#[test]
fn req_blur_001_pocket_dark_detected_while_starry_night_preserved() {
    let config = ChaffConfig::default();

    let pocket_rgb = synth_pocket_dark(640, 480);
    let pocket_bytes = encode_jpeg(&pocket_rgb, 90);
    let pocket_dyn = DynamicImage::ImageRgb8(pocket_rgb);
    let pocket_item = build_item_from_encoded(
        "DCIM/Camera/pocket.jpg",
        &pocket_bytes,
        &pocket_dyn,
        1_800_000_000,
        None,
    );
    let pocket_stats = compute_luma_stats(&pocket_dyn, config.preview_max_edge).unwrap();

    let starry_rgb = synth_starry_night(640, 480);
    let starry_bytes = encode_jpeg(&starry_rgb, 92);
    let starry_dyn = DynamicImage::ImageRgb8(starry_rgb);
    let starry_item = build_item_from_encoded(
        "DCIM/Camera/night_sky.jpg",
        &starry_bytes,
        &starry_dyn,
        1_800_000_010,
        None,
    );
    let starry_stats = compute_luma_stats(&starry_dyn, config.preview_max_edge).unwrap();

    let pocket_id = pocket_item.id;
    let mut stats_map = BTreeMap::new();
    stats_map.insert(pocket_id, pocket_stats);
    stats_map.insert(starry_item.id, starry_stats);

    let items = vec![pocket_item, starry_item];
    let mut plan = ActionPlan::new("run-blur-001", 1_800_000_100).unwrap();
    let flagged = sweep_quality_defects(&mut plan, &items, &stats_map, &config).unwrap();

    assert_eq!(flagged, vec![(pocket_id, ClutterKind::PocketDark)]);
    assert_eq!(plan.actions().len(), 1);
    assert_eq!(plan.actions()[0].media_id(), pocket_id);
    assert_eq!(plan.actions()[0].clutter(), ClutterKind::PocketDark);
    assert_eq!(plan.actions()[0].kind(), ActionKind::AutoTrash);
}

/// REQ-BLUR-002: Overexposed flash blowout is detected while normal mid-tone photo is preserved.
#[test]
fn req_blur_002_overexposed_flash_blowout_detected() {
    let config = ChaffConfig::default();

    let blowout_rgb = synth_flash_blowout(640, 480);
    let blowout_bytes = encode_jpeg(&blowout_rgb, 90);
    let blowout_dyn = DynamicImage::ImageRgb8(blowout_rgb);
    let blowout_item = build_item_from_encoded(
        "DCIM/Camera/flash_misfire.jpg",
        &blowout_bytes,
        &blowout_dyn,
        1_800_000_200,
        None,
    );
    let blowout_stats = compute_luma_stats(&blowout_dyn, config.preview_max_edge).unwrap();

    let normal_rgb = synth_checkerboard(640, 480, 16, 40, 210);
    let normal_bytes = encode_jpeg(&normal_rgb, 90);
    let normal_dyn = DynamicImage::ImageRgb8(normal_rgb);
    let normal_item = build_item_from_encoded(
        "DCIM/Camera/normal_photo.jpg",
        &normal_bytes,
        &normal_dyn,
        1_800_000_210,
        None,
    );
    let normal_stats = compute_luma_stats(&normal_dyn, config.preview_max_edge).unwrap();

    let blowout_id = blowout_item.id;
    let mut stats_map = BTreeMap::new();
    stats_map.insert(blowout_id, blowout_stats);
    stats_map.insert(normal_item.id, normal_stats);

    let items = vec![blowout_item, normal_item];
    let mut plan = ActionPlan::new("run-blur-002", 1_800_000_300).unwrap();
    let flagged = sweep_quality_defects(&mut plan, &items, &stats_map, &config).unwrap();

    assert_eq!(flagged, vec![(blowout_id, ClutterKind::Overexposed)]);
    assert_eq!(plan.actions().len(), 1);
    assert_eq!(plan.actions()[0].media_id(), blowout_id);
    assert_eq!(plan.actions()[0].clutter(), ClutterKind::Overexposed);
}

/// REQ-BLUR-003: Blurry camera shot is flagged while shallow-DOF portrait with sharp center subject is preserved.
#[test]
fn req_blur_003_blurry_camera_shot_detected_while_bokeh_subject_preserved() {
    let config = ChaffConfig::default();

    let portrait_bokeh_rgb = synth_center_sharp_bokeh(800, 600);
    let shaky_blur_rgb = synth_box_blur(&portrait_bokeh_rgb, 14);

    let blur_jpeg = synth_jpeg_with_camera_exif(
        &shaky_blur_rgb,
        90,
        "Google",
        "Pixel 9",
        100,
        17,
        (1, 30),
        "2026:12:29 14:00:00",
    );
    let bokeh_jpeg = synth_jpeg_with_camera_exif(
        &portrait_bokeh_rgb,
        92,
        "Google",
        "Pixel 9",
        100,
        17,
        (1, 250),
        "2026:12:29 14:00:05",
    );

    let blur_exif = parse_camera_exif_from_bytes(&blur_jpeg);
    let bokeh_exif = parse_camera_exif_from_bytes(&bokeh_jpeg);
    assert!(blur_exif.as_ref().is_some_and(CameraExif::has_optical_signature));
    assert!(bokeh_exif.as_ref().is_some_and(CameraExif::has_optical_signature));

    let blur_dyn = DynamicImage::ImageRgb8(shaky_blur_rgb);
    let bokeh_dyn = DynamicImage::ImageRgb8(portrait_bokeh_rgb);

    let blur_item = build_item_from_encoded(
        "DCIM/Camera/shaky_blur.jpg",
        &blur_jpeg,
        &blur_dyn,
        1_800_001_000,
        blur_exif,
    );
    let bokeh_item = build_item_from_encoded(
        "DCIM/Camera/portrait_bokeh.jpg",
        &bokeh_jpeg,
        &bokeh_dyn,
        1_800_001_005,
        bokeh_exif,
    );

    let blur_stats = compute_luma_stats(&blur_dyn, config.preview_max_edge).unwrap();
    let bokeh_stats = compute_luma_stats(&bokeh_dyn, config.preview_max_edge).unwrap();

    let blur_id = blur_item.id;
    let mut stats_map = BTreeMap::new();
    stats_map.insert(blur_id, blur_stats);
    stats_map.insert(bokeh_item.id, bokeh_stats);

    let items = vec![blur_item, bokeh_item];
    let mut plan = ActionPlan::new("run-blur-003", 1_800_001_100).unwrap();
    let flagged = sweep_quality_defects(&mut plan, &items, &stats_map, &config).unwrap();

    assert_eq!(flagged, vec![(blur_id, ClutterKind::Blurry)]);
    assert_eq!(plan.actions().len(), 1);
    assert_eq!(plan.actions()[0].media_id(), blur_id);
    assert_eq!(plan.actions()[0].clutter(), ClutterKind::Blurry);
}

// ===========================================================================
// 3x3 Max-Tile Blurry Detection Regression Tests (`REQ-BLUR-003`)
// ===========================================================================

#[test]
fn blur_3x3_off_center_bokeh_subject_is_kept() {
    let config = ChaffConfig::default();

    // Blurry soft background across 8 of 9 tiles, crisp high-contrast subject in top-right tile ONLY.
    let mut img = synth_box_blur(&synth_center_sharp_bokeh(768, 768), 14);
    for y in 40u32..200 {
        for x in 540u32..720 {
            let v = if ((x / 4) + (y / 4)).is_multiple_of(2) {
                235
            } else {
                25
            };
            img.put_pixel(x, y, Rgb([v, v, v]));
        }
    }
    let dyn_img = DynamicImage::ImageRgb8(img.clone());
    let jpeg = encode_jpeg(&img, 92);
    let item = build_item_from_encoded(
        "DCIM/Camera/rule_of_thirds_bokeh.jpg",
        &jpeg,
        &dyn_img,
        1_800_020_000,
        None,
    );
    let stats = compute_luma_stats(&dyn_img, config.preview_max_edge).unwrap();
    assert!(
        stats.best_tile_sharpness >= 55.0 || stats.p95_sobel_gradient >= 42.0,
        "off-center sharp tile must report crisp metrics: best_tile={}, p95_sobel={}",
        stats.best_tile_sharpness,
        stats.p95_sobel_gradient
    );
    assert_eq!(classify_quality_defect(&item, &stats, &config), None);
}

#[test]
fn blur_3x3_smooth_gradient_sky_is_kept() {
    let config = ChaffConfig::default();

    // Smooth blue sky gradient with zero harsh focus edges (luma_std_dev < 18.0).
    let mut img = RgbImage::new(640, 480);
    for y in 0..480u32 {
        let t = f64::from(y) / 480.0;
        let r = (120.0 + t * 42.0) as u8;
        let g = (158.0 + t * 40.0) as u8;
        let b = (210.0 + t * 25.0) as u8;
        for x in 0..640u32 {
            img.put_pixel(x, y, Rgb([r, g, b]));
        }
    }
    let dyn_img = DynamicImage::ImageRgb8(img.clone());
    let jpeg = encode_jpeg(&img, 92);
    let item = build_item_from_encoded(
        "DCIM/Camera/clear_sky.jpg",
        &jpeg,
        &dyn_img,
        1_800_020_010,
        None,
    );
    let stats = compute_luma_stats(&dyn_img, config.preview_max_edge).unwrap();
    assert!(
        stats.luma_std_dev < 18.0,
        "expected smooth gradient sky luma_std_dev < 18, got {}",
        stats.luma_std_dev
    );
    assert_eq!(classify_quality_defect(&item, &stats, &config), None);
}

#[test]
fn blur_3x3_uniformly_out_of_focus_camera_photo_is_flagged() {
    let config = ChaffConfig::default();

    // High-contrast scene heavily blurred across all 9 tiles (luma_std_dev >= 18.0, all tiles soft).
    let mut sharp = RgbImage::new(640, 480);
    for y in 0..480u32 {
        for x in 0..640u32 {
            let block = ((x / 160) + (y / 120)).is_multiple_of(2);
            let c = if block { Rgb([210, 185, 160]) } else { Rgb([55, 70, 95]) };
            sharp.put_pixel(x, y, c);
        }
    }
    let out_of_focus = synth_box_blur(&sharp, 18);
    let dyn_img = DynamicImage::ImageRgb8(out_of_focus.clone());
    let jpeg = encode_jpeg(&out_of_focus, 90);
    let item = build_item_from_encoded(
        "DCIM/Camera/out_of_focus.jpg",
        &jpeg,
        &dyn_img,
        1_800_020_020,
        None,
    );
    let stats = compute_luma_stats(&dyn_img, config.preview_max_edge).unwrap();
    assert!(stats.luma_std_dev >= 22.0, "std_dev={}", stats.luma_std_dev);
    assert!(stats.best_tile_sharpness < 18.0, "best_tile={}", stats.best_tile_sharpness);
    assert!(stats.global_sharpness < 12.0, "global={}", stats.global_sharpness);
    assert!(stats.p95_sobel_gradient < 20.0, "p95_sobel={}", stats.p95_sobel_gradient);

    let verdict = classify_quality_defect(&item, &stats, &config);
    assert_eq!(verdict.map(|(k, _)| k), Some(ClutterKind::Blurry));

    // Non-Camera album with identical soft stats + optical EXIF MUST NEVER be flagged Blurry!
    let wa_exif = CameraExif {
        make: Some("Samsung".to_owned()),
        model: Some("SM-A556E".to_owned()),
        captured_at_unix_secs: Some(1_800_020_020),
        exposure_time_num_den: Some((1, 30)),
        f_number_tenths: Some(18),
        iso: Some(800),
        flash_fired: Some(false),
        orientation: Some(1),
    };
    let wa_item = build_item_from_encoded(
        "WhatsApp Images/soft_memory.jpg",
        &jpeg,
        &dyn_img,
        1_800_020_020,
        Some(wa_exif),
    );
    assert_eq!(
        classify_quality_defect(&wa_item, &stats, &config),
        None,
        "non-Camera album must NEVER be flagged Blurry even with optical EXIF"
    );
}

/// REQ-SHOT-001: Screenshot without optical EXIF is identified while real camera photo with EXIF is not.
#[test]
fn req_shot_001_screenshot_classified_vs_real_camera_photo() {
    let config = ChaffConfig::default();

    let ui_rgb = synth_ui_screenshot(540, 1200);
    let ui_png = encode_png(&ui_rgb);
    assert!(parse_camera_exif_from_bytes(&ui_png).is_none());
    let ui_dyn = DynamicImage::ImageRgb8(ui_rgb);
    let ui_ratio = compute_flat_ui_ratio(&ui_dyn, config.preview_max_edge).unwrap();
    let ui_item = build_item_from_encoded(
        "Screenshots/Screenshot_20261229-120000.png",
        &ui_png,
        &ui_dyn,
        1_800_002_000,
        None,
    );

    let cam_rgb = synth_textured_camera_photo(540, 1200);
    let cam_jpeg = synth_jpeg_with_camera_exif(
        &cam_rgb,
        92,
        "Samsung",
        "Galaxy S25",
        64,
        18,
        (1, 500),
        "2026:12:29 12:05:00",
    );
    let cam_exif = parse_camera_exif_from_bytes(&cam_jpeg);
    assert!(cam_exif.as_ref().is_some_and(CameraExif::has_optical_signature));
    let cam_dyn = DynamicImage::ImageRgb8(cam_rgb);
    let cam_ratio = compute_flat_ui_ratio(&cam_dyn, config.preview_max_edge).unwrap();
    let cam_item = build_item_from_encoded(
        "DCIM/Camera/IMG_20261229.jpg",
        &cam_jpeg,
        &cam_dyn,
        1_800_002_300,
        cam_exif,
    );

    assert!(is_screenshot(&ui_item, Some(ui_ratio), &config));
    assert!(!is_screenshot(&cam_item, Some(cam_ratio), &config));
}

/// REQ-SHOT-002: Screenshot 24h TTL retains fresh (< 24h) screenshot and trashes expired (>= 24h) screenshot.
#[test]
fn req_shot_002_screenshot_ttl_24h_retains_fresh_trashes_expired() {
    let config = ChaffConfig::default();
    let now_epoch_secs: u64 = 1_800_000_000;

    let ui_rgb = synth_ui_screenshot(540, 1200);
    let ui_png = encode_png(&ui_rgb);
    let ui_dyn = DynamicImage::ImageRgb8(ui_rgb);
    let ui_ratio = compute_flat_ui_ratio(&ui_dyn, config.preview_max_edge).unwrap();

    let fresh_item = build_item_from_encoded(
        "Screenshots/Screenshot_fresh.png",
        &ui_png,
        &ui_dyn,
        now_epoch_secs - 6 * 3_600, // 6h old (< 24h TTL)
        None,
    );
    let stale_item = build_item_from_encoded(
        "Screenshots/Screenshot_stale.png",
        &ui_png,
        &ui_dyn,
        now_epoch_secs - 30 * 3_600, // 30h old (>= 24h TTL)
        None,
    );

    assert!(
        evaluate_screenshot_expiration(&fresh_item, Some(ui_ratio), now_epoch_secs, &config)
            .is_none()
    );
    assert!(
        evaluate_screenshot_expiration(&stale_item, Some(ui_ratio), now_epoch_secs, &config)
            .is_some()
    );

    let stale_id = stale_item.id;
    let mut ratios = BTreeMap::new();
    ratios.insert(fresh_item.id, ui_ratio);
    ratios.insert(stale_id, ui_ratio);

    let items = vec![fresh_item, stale_item];
    let mut plan = ActionPlan::new("run-shot-002", now_epoch_secs).unwrap();
    let expired_ids =
        sweep_expired_screenshots(&mut plan, &items, &ratios, now_epoch_secs, &config).unwrap();

    assert_eq!(expired_ids, vec![stale_id]);
    assert_eq!(plan.actions().len(), 1);
    assert_eq!(plan.actions()[0].media_id(), stale_id);
    assert_eq!(plan.actions()[0].clutter(), ClutterKind::ExpiredScreenshot);
    assert_eq!(plan.actions()[0].kind(), ActionKind::AutoTrash);
}

// ===========================================================================
// Edge-Case Tests
// ===========================================================================

#[test]
fn edge_exif_parses_optical_fields_and_gracefully_returns_none_on_missing_or_corrupt() {
    let rgb = synth_checkerboard(64, 64, 8, 30, 220);
    let exif_jpeg = synth_jpeg_with_camera_exif(
        &rgb,
        85,
        "Canon",
        "EOS R6",
        400,
        28,
        (1, 1000),
        "2026:12:29 09:15:30",
    );

    let parsed_bytes = parse_camera_exif_from_bytes(&exif_jpeg).expect("expected valid EXIF");
    let parsed_reader =
        parse_camera_exif_from_reader(&mut Cursor::new(&exif_jpeg)).expect("reader EXIF");
    assert_eq!(parsed_bytes, parsed_reader);
    assert_eq!(parsed_bytes.make.as_deref(), Some("Canon"));
    assert_eq!(parsed_bytes.model.as_deref(), Some("EOS R6"));
    assert_eq!(parsed_bytes.iso, Some(400));
    assert_eq!(parsed_bytes.f_number_tenths, Some(28));
    assert_eq!(parsed_bytes.exposure_time_num_den, Some((1, 1000)));
    assert_eq!(parsed_bytes.flash_fired, Some(false));
    assert_eq!(parsed_bytes.orientation, Some(1));
    assert!(parsed_bytes.captured_at_unix_secs.is_some());
    assert!(parsed_bytes.has_optical_signature());

    // Resilience: plain JPEG without EXIF, PNG, WebP, empty slice, and corrupted APP1 TIFF bytes
    let plain_jpeg = encode_jpeg(&rgb, 85);
    let plain_png = encode_png(&rgb);
    let mut webp_cur = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(rgb)
        .write_to(&mut webp_cur, ImageFormat::WebP)
        .expect("WebP encode");
    let plain_webp = webp_cur.into_inner();

    let corrupt_app1 = vec![
        0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x10, b'E', b'x', b'i', b'f', 0, 0, 0xDE, 0xAD, 0xBE, 0xEF,
        0xFF, 0xD9,
    ];

    assert!(parse_camera_exif_from_bytes(&plain_jpeg).is_none());
    assert!(parse_camera_exif_from_bytes(&plain_png).is_none());
    assert!(parse_camera_exif_from_bytes(&plain_webp).is_none());
    assert!(parse_camera_exif_from_bytes(&[]).is_none());
    assert!(parse_camera_exif_from_bytes(&corrupt_app1).is_none());
}

#[test]
fn edge_quality_defects_precedence_and_protection_lock_preservation() {
    let config = ChaffConfig::default();

    // Even on a Camera item with optical EXIF (eligible for Blurry), pitch-black & white blowout
    // MUST classify as PocketDark / Overexposed rather than Blurry.
    let dark_rgb = synth_pocket_dark(256, 256);
    let dark_jpeg = synth_jpeg_with_camera_exif(
        &dark_rgb,
        85,
        "Google",
        "Pixel 9",
        800,
        17,
        (1, 15),
        "2026:12:29 22:00:00",
    );
    let dark_exif = parse_camera_exif_from_bytes(&dark_jpeg);
    let dark_dyn = DynamicImage::ImageRgb8(dark_rgb);
    let dark_stats = compute_luma_stats(&dark_dyn, config.preview_max_edge).unwrap();
    let locked_dark = build_item_from_encoded(
        "DCIM/Camera/locked_pocket.jpg",
        &dark_jpeg,
        &dark_dyn,
        1_800_010_000,
        dark_exif.clone(),
    )
    .with_protection_lock(ProtectionLock::UserPinned);

    let white_rgb = synth_flash_blowout(256, 256);
    let white_dyn = DynamicImage::ImageRgb8(white_rgb.clone());
    let white_stats = compute_luma_stats(&white_dyn, config.preview_max_edge).unwrap();
    let locked_white = build_item_from_encoded(
        "DCIM/Camera/locked_white.jpg",
        &encode_jpeg(&white_rgb, 85),
        &white_dyn,
        1_800_010_005,
        dark_exif,
    )
    .with_protection_lock(ProtectionLock::FaceShieldProtected);

    assert_eq!(
        classify_quality_defect(&locked_dark, &dark_stats, &config)
            .map(|(kind, _)| kind),
        Some(ClutterKind::PocketDark)
    );
    assert_eq!(
        classify_quality_defect(&locked_white, &white_stats, &config)
            .map(|(kind, _)| kind),
        Some(ClutterKind::Overexposed)
    );

    let mut stats_map = BTreeMap::new();
    stats_map.insert(locked_dark.id, dark_stats);
    stats_map.insert(locked_white.id, white_stats);

    let items = vec![locked_dark, locked_white];
    let mut plan = ActionPlan::new("run-locked-defects", 1_800_010_100).unwrap();
    let scheduled = sweep_quality_defects(&mut plan, &items, &stats_map, &config).unwrap();

    assert!(
        scheduled.is_empty() && plan.actions().is_empty(),
        "protected items must never be scheduled for removal"
    );
    assert_eq!(plan.protected_skipped(), 2);
}

#[test]
fn edge_screenshot_tall_flat_ui_heuristic_custom_ttl_hours_and_protection_lock() {
    let mut config = ChaffConfig {
        screenshot_ttl_hours: 48,
        ..ChaffConfig::default()
    };
    let now_epoch_secs: u64 = 1_800_100_000;

    let ui_rgb = synth_ui_screenshot(540, 1200); // 1200 / 540 = 2.22 >= 1.9
    let ui_png = encode_png(&ui_rgb);
    let ui_dyn = DynamicImage::ImageRgb8(ui_rgb);
    let ui_ratio = compute_flat_ui_ratio(&ui_dyn, config.preview_max_edge).unwrap();
    assert!(ui_ratio >= config.screenshot_min_flat_ui_ratio);

    // Renamed file in Downloads/ (not FolderOrigin::Screenshots, no Screenshot_ prefix)
    // detected purely via tall aspect ratio (>= 1.9) + missing optical EXIF + flat UI color ratio!
    let renamed_36h = build_item_from_encoded(
        "Downloads/receipt_7721.png",
        &ui_png,
        &ui_dyn,
        now_epoch_secs - 36 * 3_600,
        None,
    );
    let locked_72h = build_item_from_encoded(
        "Screenshots/screen_important.png",
        &ui_png,
        &ui_dyn,
        now_epoch_secs - 72 * 3_600,
        None,
    )
    .with_protection_lock(ProtectionLock::UserPinned);

    assert!(is_screenshot(&renamed_36h, Some(ui_ratio), &config));
    // Under 48h TTL, 36h-old screenshot is still fresh
    assert!(
        evaluate_screenshot_expiration(&renamed_36h, Some(ui_ratio), now_epoch_secs, &config)
            .is_none()
    );

    // Tighten TTL to 12 hours -> 36h screenshot expires, while 72h UserPinned screenshot stays safe
    config.screenshot_ttl_hours = 12;
    let renamed_id = renamed_36h.id;
    let mut ratios = BTreeMap::new();
    ratios.insert(renamed_id, ui_ratio);
    ratios.insert(locked_72h.id, ui_ratio);

    let items = vec![renamed_36h, locked_72h];
    let mut plan = ActionPlan::new("run-shot-edge", now_epoch_secs).unwrap();
    let expired =
        sweep_expired_screenshots(&mut plan, &items, &ratios, now_epoch_secs, &config).unwrap();

    assert_eq!(expired, vec![renamed_id]);
    assert_eq!(plan.actions().len(), 1);
    assert_eq!(plan.actions()[0].media_id(), renamed_id);
    assert_eq!(plan.protected_skipped(), 1);
}
