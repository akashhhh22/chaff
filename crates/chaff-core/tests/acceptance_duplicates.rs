//! Milestone 2 Acceptance & Edge-Case Tests (`REQ-DUP-001..003`).

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::PathBuf;

use chaff_core::{
    ActionKind, ActionPlan, BkTree, CameraExif, ChaffConfig, ClutterKind, ConfidenceScore,
    FolderOrigin, MediaId, MediaItem, PerceptualHash, ProtectionLock, cluster_and_judge_bursts,
    cluster_exact_duplicates, cluster_near_duplicates, compute_perceptual_hash,
    downscale_grayscale, evaluate_frame_signals, hash_bytes_blake3, hash_reader_blake3,
    laplacian_sharpness_variance, record_duplicate_and_burst_plan,
};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, GrayImage, ImageFormat, Luma, Rgb, RgbImage, Rgba, RgbaImage};

/// Procedurally generates a multi-frequency geometric + cosine landscape `RgbImage`.
fn synth_natural_scene(w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let fx = f64::from(x) / f64::from(w);
            let fy = f64::from(y) / f64::from(h);
            let wave_a = ((fx * std::f64::consts::TAU * 2.0).cos() * 0.5 + 0.5) * 140.0;
            let wave_b = ((fy * std::f64::consts::TAU * 3.0).sin() * 0.5 + 0.5) * 90.0;
            let quad_boost = if x > w / 3 && x < (2 * w) / 3 && y > h / 4 && y < (3 * h) / 4 {
                35.0
            } else {
                0.0
            };
            let r = (wave_a + quad_boost).clamp(10.0, 245.0) as u8;
            let g = ((wave_a * 0.5) + (wave_b * 0.7) + quad_boost).clamp(10.0, 245.0) as u8;
            let b = (wave_b + 30.0).clamp(10.0, 245.0) as u8;
            img.put_pixel(x, y, Rgb([r, g, b]));
        }
    }
    img
}

/// Procedurally generates a distinct concentric-ring + diagonal-stripe `RgbImage` orthogonal to `synth_natural_scene`.
fn synth_distinct_rings(w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::new(w, h);
    let cx = f64::from(w) * 0.5;
    let cy = f64::from(h) * 0.5;
    for y in 0..h {
        for x in 0..w {
            let dx = f64::from(x) - cx;
            let dy = f64::from(y) - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let ring_on = ((dist / 18.0) as u32).is_multiple_of(2);
            let stripe_on = ((x + h - 1 - y) / 24).is_multiple_of(2);
            let v = if ring_on ^ stripe_on { 235 } else { 20 };
            img.put_pixel(x, y, Rgb([v, 255 - v, v / 2]));
        }
    }
    img
}

/// Procedurally generates a sharp burst target with crisp center checkerboard + balanced mid-tone surroundings.
fn synth_sharp_burst_scene(w: u32, h: u32) -> RgbImage {
    let mut img = synth_natural_scene(w, h);
    let x0 = w / 4;
    let x1 = (3 * w) / 4;
    let y0 = h / 4;
    let y1 = (3 * h) / 4;
    for y in y0..y1 {
        for x in x0..x1 {
            // Embed fine high-frequency detail on top of the underlying scene structure
            // so perceptual hashes stay aligned across burst frames while sharpness diverges.
            let base = img.get_pixel(x, y).0;
            let fine = ((x / 2) + (y / 2)).is_multiple_of(2);
            let delta: i16 = if fine { 48 } else { -48 };
            let r = (i16::from(base[0]) + delta).clamp(16, 238) as u8;
            let g = (i16::from(base[1]) + delta).clamp(16, 238) as u8;
            let b = (i16::from(base[2]) + delta).clamp(16, 238) as u8;
            img.put_pixel(x, y, Rgb([r, g, b]));
        }
    }
    img
}

/// Pure-Rust separable box blur (`ACCEPTANCE_TESTS.md` `synth_box_blur`).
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

/// Scales RGB intensity by `factor` (`0.0..=2.0`) to simulate under- or over-exposure.
fn synth_scale_exposure(img: &RgbImage, factor: f32) -> RgbImage {
    let (w, h) = img.dimensions();
    let mut out = RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let p = img.get_pixel(x, y).0;
            let r = (f32::from(p[0]) * factor).clamp(0.0, 255.0) as u8;
            let g = (f32::from(p[1]) * factor).clamp(0.0, 255.0) as u8;
            let b = (f32::from(p[2]) * factor).clamp(0.0, 255.0) as u8;
            out.put_pixel(x, y, Rgb([r, g, b]));
        }
    }
    out
}

fn encode_jpeg_in_memory(img: &RgbImage, quality: u8) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut buf, quality);
    encoder
        .encode(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgb8,
        )
        .expect("in-memory JPEG encode failed");
    buf
}

fn encode_png_in_memory(img: &RgbImage) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(img.clone())
        .write_to(&mut cursor, ImageFormat::Png)
        .expect("in-memory PNG encode failed");
    cursor.into_inner()
}

fn camera_exif(timestamp: u64) -> CameraExif {
    CameraExif {
        make: Some("Google".to_owned()),
        model: Some("Pixel 9".to_owned()),
        captured_at_unix_secs: Some(timestamp),
        exposure_time_num_den: Some((1, 250)),
        f_number_tenths: Some(18),
        iso: Some(100),
        flash_fired: Some(false),
        orientation: Some(1),
    }
}

fn make_item(
    path_str: &str,
    encoded_bytes: &[u8],
    dimensions: (u32, u32),
    timestamp: u64,
    exif: Option<CameraExif>,
    phash: PerceptualHash,
) -> MediaItem {
    let path = PathBuf::from(path_str);
    let byte_size = encoded_bytes.len() as u64;
    let id = MediaId::from_path_and_size(&path, byte_size);
    let origin = FolderOrigin::from_path(&path);
    let blake3_hash = hash_bytes_blake3(encoded_bytes);
    MediaItem::new(
        id,
        path,
        byte_size,
        timestamp,
        dimensions,
        origin,
        exif,
        blake3_hash,
        phash,
    )
}

// ===========================================================================
// Milestone 2 Acceptance Tests (1-to-1 with specs/ACCEPTANCE_TESTS.md)
// ===========================================================================

/// REQ-DUP-001: Exact duplicate detection (blake3) prefers Camera over WhatsApp & Downloads,
/// with deterministic oldest-timestamp and shortest-path tie-breakers.
#[test]
fn req_dup_001_blake3_exact_duplicate_prefers_camera_over_whatsapp() {
    let scene = synth_natural_scene(320, 240);
    let jpeg_bytes = encode_jpeg_in_memory(&scene, 90);
    let dyn_img = image::load_from_memory(&jpeg_bytes).unwrap();
    let phash = compute_perceptual_hash(&dyn_img).unwrap();

    // Verify streaming reader digest matches direct byte digest
    let streamed_digest = hash_reader_blake3(Cursor::new(&jpeg_bytes)).unwrap();
    assert_eq!(streamed_digest, hash_bytes_blake3(&jpeg_bytes));

    let wa_item = make_item(
        "WhatsApp Images/IMG-20261229-WA001.jpg",
        &jpeg_bytes,
        (320, 240),
        1_800_000_010,
        None,
        phash,
    );
    let dl_item = make_item(
        "Downloads/copy.jpg",
        &jpeg_bytes,
        (320, 240),
        1_800_000_005,
        None,
        phash,
    );
    let cam_item = make_item(
        "DCIM/Camera/PXL_20261229.jpg",
        &jpeg_bytes,
        (320, 240),
        1_800_000_050, // even if modified later, Camera origin strictly beats Downloads & WhatsApp
        Some(camera_exif(1_800_000_000)),
        phash,
    );

    let cam_id = cam_item.id;
    let wa_id = wa_item.id;
    let dl_id = dl_item.id;

    let mut items = vec![wa_item, dl_item, cam_item];
    assert_eq!(items[0].blake3_hash, items[1].blake3_hash);
    assert_eq!(items[1].blake3_hash, items[2].blake3_hash);

    let clusters = cluster_exact_duplicates(&mut items);
    assert_eq!(clusters.len(), 1);
    assert_eq!(clusters[0].winner_id, cam_id);
    assert_eq!(clusters[0].duplicate_ids.len(), 2);
    assert!(clusters[0].duplicate_ids.contains(&wa_id));
    assert!(clusters[0].duplicate_ids.contains(&dl_id));

    let cam_after = items.iter().find(|i| i.id == cam_id).unwrap();
    assert!(cam_after.has_protection_lock(ProtectionLock::CameraOriginalProtected));

    let mut plan = ActionPlan::new("run-dup-001", 1_800_000_100).unwrap();
    record_duplicate_and_burst_plan(&mut plan, &items, &clusters, &[], &[]).unwrap();
    assert_eq!(plan.actions().len(), 2);
    for action in plan.actions() {
        assert_eq!(action.kind(), ActionKind::AutoTrash);
        assert_eq!(action.clutter(), ClutterKind::ExactDuplicate);
        assert_eq!(action.confidence(), ConfidenceScore::MAX);
    }
}

/// REQ-DUP-002: BK-Tree perceptual hashing clusters PNG original and resized/re-encoded
/// WhatsApp JPEG copy while keeping distinct scenes isolated.
#[test]
fn req_dup_002_bktree_popcnt_clusters_recompressed_near_duplicates() {
    let config = ChaffConfig::default();

    // Original 640x480 lossless PNG in DCIM/Camera
    let orig_rgb = synth_natural_scene(640, 480);
    let orig_png_bytes = encode_png_in_memory(&orig_rgb);
    let orig_dyn = image::load_from_memory(&orig_png_bytes).unwrap();
    let orig_hash = compute_perceptual_hash(&orig_dyn).unwrap();

    // Downscaled 400x300 lossy Q=55 JPEG copy in WhatsApp Images
    let resized_dyn = orig_dyn.resize_exact(400, 300, image::imageops::FilterType::Triangle);
    let wa_jpeg_bytes = encode_jpeg_in_memory(&resized_dyn.to_rgb8(), 55);
    let wa_dyn = image::load_from_memory(&wa_jpeg_bytes).unwrap();
    let wa_hash = compute_perceptual_hash(&wa_dyn).unwrap();

    // Unrelated distinct 640x480 scene in DCIM/Camera
    let distinct_rgb = synth_distinct_rings(640, 480);
    let distinct_jpeg_bytes = encode_jpeg_in_memory(&distinct_rgb, 92);
    let distinct_dyn = image::load_from_memory(&distinct_jpeg_bytes).unwrap();
    let distinct_hash = compute_perceptual_hash(&distinct_dyn).unwrap();

    assert!(
        orig_hash.dhash_distance(&wa_hash) <= config.near_dup_max_dhash_distance,
        "expected dhash distance <= {}, got {}",
        config.near_dup_max_dhash_distance,
        orig_hash.dhash_distance(&wa_hash)
    );
    assert!(
        orig_hash.phash_distance(&wa_hash) <= config.near_dup_max_phash_distance,
        "expected phash distance <= {}, got {}",
        config.near_dup_max_phash_distance,
        orig_hash.phash_distance(&wa_hash)
    );
    assert!(
        orig_hash.dhash_distance(&distinct_hash) > config.near_dup_max_dhash_distance
            || orig_hash.phash_distance(&distinct_hash) > config.near_dup_max_phash_distance,
        "distinct pattern must not collide within near-duplicate thresholds"
    );

    let orig_item = make_item(
        "DCIM/Camera/orig.png",
        &orig_png_bytes,
        (640, 480),
        1_800_001_000,
        Some(camera_exif(1_800_001_000)),
        orig_hash,
    );
    let wa_item = make_item(
        "WhatsApp Images/wa_recompressed.jpg",
        &wa_jpeg_bytes,
        (400, 300),
        1_800_001_120,
        None,
        wa_hash,
    );
    let distinct_item = make_item(
        "DCIM/Camera/distinct.jpg",
        &distinct_jpeg_bytes,
        (640, 480),
        1_800_001_200,
        Some(camera_exif(1_800_001_200)),
        distinct_hash,
    );

    let orig_id = orig_item.id;
    let wa_id = wa_item.id;
    let distinct_id = distinct_item.id;

    let mut items = vec![wa_item, orig_item, distinct_item];
    let clusters = cluster_near_duplicates(&mut items, &config);

    assert_eq!(clusters.len(), 1, "only the near-duplicate pair may cluster");
    assert_eq!(clusters[0].winner_id, orig_id);
    assert_eq!(clusters[0].duplicate_ids, vec![wa_id]);

    let orig_after = items.iter().find(|i| i.id == orig_id).unwrap();
    let distinct_after = items.iter().find(|i| i.id == distinct_id).unwrap();
    assert!(orig_after.has_protection_lock(ProtectionLock::CameraOriginalProtected));
    assert!(!distinct_after.is_protected());
}

/// REQ-DUP-003: Burst "Best-Shot" Judge elects the sharpest, best-exposed frame
/// and marks inferior burst siblings for removal.
#[test]
fn req_dup_003_burst_best_shot_judge_elects_sharpest_well_exposed_frame() {
    let config = ChaffConfig::default();

    let sharp_rgb = synth_sharp_burst_scene(512, 384);
    let blurry_rgb = synth_box_blur(&sharp_rgb, 5);
    let underexposed_rgb = synth_scale_exposure(&sharp_rgb, 0.22);

    let blurry_bytes = encode_jpeg_in_memory(&blurry_rgb, 92);
    let dark_bytes = encode_jpeg_in_memory(&underexposed_rgb, 92);
    let sharp_bytes = encode_jpeg_in_memory(&sharp_rgb, 92);

    let blurry_dyn = DynamicImage::ImageRgb8(blurry_rgb);
    let dark_dyn = DynamicImage::ImageRgb8(underexposed_rgb);
    let sharp_dyn = DynamicImage::ImageRgb8(sharp_rgb);

    let (blurry_hash, blurry_q) = evaluate_frame_signals(&blurry_dyn, &config).unwrap();
    let (dark_hash, dark_q) = evaluate_frame_signals(&dark_dyn, &config).unwrap();
    let (sharp_hash, sharp_q) = evaluate_frame_signals(&sharp_dyn, &config).unwrap();

    assert!(
        sharp_q.center_sharpness > blurry_q.center_sharpness * 3.0,
        "sharp burst frame ({}) must vastly exceed blurred frame ({})",
        sharp_q.center_sharpness,
        blurry_q.center_sharpness
    );
    assert!(
        sharp_q.exposure_score > dark_q.exposure_score,
        "balanced frame exposure ({}) must exceed underexposed frame ({})",
        sharp_q.exposure_score,
        dark_q.exposure_score
    );

    let item_blurry = make_item(
        "DCIM/Camera/burst_1_blurry.jpg",
        &blurry_bytes,
        (512, 384),
        1_800_005_000,
        Some(camera_exif(1_800_005_000)),
        blurry_hash,
    );
    let item_dark = make_item(
        "DCIM/Camera/burst_2_underexposed.jpg",
        &dark_bytes,
        (512, 384),
        1_800_005_001,
        Some(camera_exif(1_800_005_001)),
        dark_hash,
    );
    let item_sharp = make_item(
        "DCIM/Camera/burst_3_sharp_balanced.jpg",
        &sharp_bytes,
        (512, 384),
        1_800_005_002,
        Some(camera_exif(1_800_005_002)),
        sharp_hash,
    );

    let blurry_id = item_blurry.id;
    let dark_id = item_dark.id;
    let sharp_id = item_sharp.id;

    let mut scores = BTreeMap::new();
    scores.insert(blurry_id, blurry_q);
    scores.insert(dark_id, dark_q);
    scores.insert(sharp_id, sharp_q);

    let mut items = vec![item_blurry, item_dark, item_sharp];
    let bursts = cluster_and_judge_bursts(&mut items, &scores, &config);

    assert_eq!(bursts.len(), 1);
    assert_eq!(bursts[0].winner_id, sharp_id);
    assert_eq!(bursts[0].rejected_ids.len(), 2);
    assert!(bursts[0].rejected_ids.contains(&blurry_id));
    assert!(bursts[0].rejected_ids.contains(&dark_id));

    let sharp_after = items.iter().find(|i| i.id == sharp_id).unwrap();
    assert!(sharp_after.has_protection_lock(ProtectionLock::BurstWinner));

    let mut plan = ActionPlan::new("run-dup-003", 1_800_005_100).unwrap();
    record_duplicate_and_burst_plan(&mut plan, &items, &[], &[], &bursts).unwrap();
    assert_eq!(plan.actions().len(), 2);
    for action in plan.actions() {
        assert_eq!(action.clutter(), ClutterKind::BurstInferior);
        assert_eq!(action.kind(), ActionKind::AutoTrash);
    }
}

// ===========================================================================
// Edge-Case Tests
// ===========================================================================

#[test]
fn edge_bktree_duplicate_keys_bucket_and_sublinear_radius_lookup() {
    let mut tree: BkTree<u64, &'static str> = BkTree::new(|a: &u64, b: &u64| (*a ^ *b).count_ones());
    assert!(tree.is_empty());

    // Distance-0 duplicate keys must append to the node bucket instead of overwriting
    tree.insert(0xDEAD_BEEF_CAFE_BABE, "first");
    tree.insert(0xDEAD_BEEF_CAFE_BABE, "second");
    tree.insert(0xDEAD_BEEF_CAFE_BABE, "third");
    assert_eq!(tree.len(), 3);
    assert_eq!(tree.node_count(), 1);

    let exact_hits = tree.search_within(&0xDEAD_BEEF_CAFE_BABE, 0);
    assert_eq!(exact_hits.len(), 3);

    // Populate diverse 64-bit hashes via SplitMix64 mixing so metric distances spread across 0..=64
    let mut state = 0x1234_5678_9ABC_DEF0u64;
    for _ in 0..200 {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        let key = z ^ (z >> 31);
        tree.insert(key, "noise");
    }

    // Insert a neighbor at exact Hamming distance 2 from 0xDEAD_BEEF_CAFE_BABE
    let near_key = 0xDEAD_BEEF_CAFE_BABE ^ 0b0101;
    tree.insert(near_key, "near_neighbor");

    let (matches, visited) = tree.search_within_stats(&0xDEAD_BEEF_CAFE_BABE, 2);
    assert!(
        matches.iter().any(|m| *m.value == "near_neighbor" && m.distance == 2),
        "must find neighbor within radius 2"
    );
    assert!(
        visited < tree.node_count(),
        "BK-Tree radius-2 search must prune nodes sub-linearly (visited {visited} of {})",
        tree.node_count()
    );
}

#[test]
fn edge_exact_duplicate_tiebreakers_oldest_timestamp_then_shortest_path() {
    let img = synth_natural_scene(128, 96);
    let bytes = encode_jpeg_in_memory(&img, 85);
    let phash = PerceptualHash::new(42, 84);

    // Same FolderOrigin::Downloads; item_old wins by older timestamp
    let newer = make_item("Downloads/a.jpg", &bytes, (128, 96), 2_000, None, phash);
    let older = make_item(
        "Downloads/much_longer_filename.jpg",
        &bytes,
        (128, 96),
        1_000,
        None,
        phash,
    );
    let older_id = older.id;
    let mut pair_time = vec![newer, older];
    let res_time = cluster_exact_duplicates(&mut pair_time);
    assert_eq!(res_time[0].winner_id, older_id);

    // Same FolderOrigin::Downloads AND identical timestamp; shorter path wins
    let long_path = make_item(
        "Downloads/nested/very_long_duplicate_name.jpg",
        &bytes,
        (128, 96),
        1_500,
        None,
        phash,
    );
    let short_path = make_item("Downloads/s.jpg", &bytes, (128, 96), 1_500, None, phash);
    let short_id = short_path.id;
    let mut pair_path = vec![long_path, short_path];
    let res_path = cluster_exact_duplicates(&mut pair_path);
    assert_eq!(res_path[0].winner_id, short_id);
}

#[test]
fn edge_burst_judge_preserves_pre_protected_non_winner_and_reusable_laplacian() {
    let config = ChaffConfig::default();
    let sharp_rgb = synth_sharp_burst_scene(256, 256);
    let blurry_rgb = synth_box_blur(&sharp_rgb, 6);

    // Verify reusable laplacian_sharpness_variance helper across sharp, blurred, flat, and tiny frames
    let sharp_gray = downscale_grayscale(&DynamicImage::ImageRgb8(sharp_rgb.clone()), 128, 128).unwrap();
    let blur_gray = downscale_grayscale(&DynamicImage::ImageRgb8(blurry_rgb.clone()), 128, 128).unwrap();
    let sharp_var = laplacian_sharpness_variance(&sharp_gray.pixels, sharp_gray.width, sharp_gray.height);
    let blur_var = laplacian_sharpness_variance(&blur_gray.pixels, blur_gray.width, blur_gray.height);
    assert!(sharp_var > blur_var * 3.0);
    assert_eq!(laplacian_sharpness_variance(&[128; 64], 8, 8), 0.0);
    assert_eq!(laplacian_sharpness_variance(&[10, 20, 30, 40], 2, 2), 0.0);

    // Also verify Luma8 and Rgba8 DynamicImage inputs downscale cleanly
    let luma_dyn = DynamicImage::ImageLuma8(GrayImage::from_pixel(64, 64, Luma([200])));
    let rgba_dyn = DynamicImage::ImageRgba8(RgbaImage::from_pixel(64, 64, Rgba([100, 150, 200, 255])));
    assert_eq!(downscale_grayscale(&luma_dyn, 16, 16).unwrap().pixels.len(), 256);
    assert_eq!(downscale_grayscale(&rgba_dyn, 16, 16).unwrap().pixels.len(), 256);

    // Burst where the blurry frame is already UserPinned: must NOT be rejected or trashed
    let b_bytes = encode_jpeg_in_memory(&blurry_rgb, 90);
    let s_bytes = encode_jpeg_in_memory(&sharp_rgb, 90);
    let (b_hash, b_q) = evaluate_frame_signals(&DynamicImage::ImageRgb8(blurry_rgb), &config).unwrap();
    let (s_hash, s_q) = evaluate_frame_signals(&DynamicImage::ImageRgb8(sharp_rgb), &config).unwrap();

    let pinned_blurry = make_item(
        "DCIM/Camera/burst_pinned.jpg",
        &b_bytes,
        (256, 256),
        1_800_010_000,
        Some(camera_exif(1_800_010_000)),
        b_hash,
    )
    .with_protection_lock(ProtectionLock::UserPinned);
    let sharp_winner = make_item(
        "DCIM/Camera/burst_sharp.jpg",
        &s_bytes,
        (256, 256),
        1_800_010_001,
        Some(camera_exif(1_800_010_001)),
        s_hash,
    );

    let pinned_id = pinned_blurry.id;
    let sharp_id = sharp_winner.id;

    let mut scores = BTreeMap::new();
    scores.insert(pinned_id, b_q);
    scores.insert(sharp_id, s_q);

    let mut items = vec![pinned_blurry, sharp_winner];
    let bursts = cluster_and_judge_bursts(&mut items, &scores, &config);
    assert_eq!(bursts.len(), 1);
    assert_eq!(bursts[0].winner_id, sharp_id);
    assert!(bursts[0].rejected_ids.is_empty());
    assert_eq!(bursts[0].protected_retained_ids, vec![pinned_id]);

    let mut plan = ActionPlan::new("run-burst-lock", 1_800_010_050).unwrap();
    record_duplicate_and_burst_plan(&mut plan, &items, &[], &[], &bursts).unwrap();
    assert!(plan.actions().is_empty());
    assert_eq!(plan.protected_skipped(), 1);
}
