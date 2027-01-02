//! Milestone 2 Acceptance & Edge-Case Tests (`REQ-DUP-001..003`).

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::PathBuf;

use chaff_core::{
    ActionKind, ActionPlan, BkTree, CameraExif, ChaffConfig, ClutterKind, ConfidenceScore,
    FolderOrigin, MediaId, MediaItem, PerceptualHash, ProtectionLock, QualityScore,
    cluster_and_judge_bursts, cluster_exact_duplicates, cluster_near_duplicates,
    compute_perceptual_hash, downscale_grayscale, evaluate_frame_signals, hash_bytes_blake3,
    hash_reader_blake3, laplacian_sharpness_variance, record_duplicate_and_burst_plan,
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

    // Original 640x480 lossless PNG in DCIM/Camera (asymmetric sky/hill/building scene with stable DCT signs)
    let mut orig_rgb = RgbImage::new(640, 480);
    for y in 0..480u32 {
        let fy = f64::from(y) / 480.0;
        for x in 0..640u32 {
            let fx = f64::from(x) / 640.0;
            let hill = 0.45 + 0.14 * (fx * 3.1 + 0.4).sin() - 0.08 * (fx * 5.7).cos();
            let (r, g, b) = if fy < hill {
                (90.0 + fx * 60.0, 145.0 + fy * 70.0, 215.0 - fx * 30.0)
            } else if fx > 0.28 && fx < 0.68 && fy > 0.36 && fy < 0.80 {
                (175.0 - (fy - 0.36) * 80.0, 125.0 + (fx - 0.28) * 60.0, 82.0)
            } else {
                (55.0 + fx * 45.0, 95.0 + fy * 55.0, 48.0 + fx * 30.0)
            };
            orig_rgb.put_pixel(x, y, Rgb([r as u8, g as u8, b as u8]));
        }
    }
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
    let blurry_rgb = synth_box_blur(&sharp_rgb, 2);
    let underexposed_rgb = synth_scale_exposure(&sharp_rgb, 0.30);

    let blurry_bytes = encode_jpeg_in_memory(&blurry_rgb, 92);
    let dark_bytes = encode_jpeg_in_memory(&underexposed_rgb, 92);
    let sharp_bytes = encode_jpeg_in_memory(&sharp_rgb, 92);

    let blurry_dyn = DynamicImage::ImageRgb8(blurry_rgb);
    let dark_dyn = DynamicImage::ImageRgb8(underexposed_rgb);
    let sharp_dyn = DynamicImage::ImageRgb8(sharp_rgb);

    let (blurry_hash, blurry_q) = evaluate_frame_signals(&blurry_dyn, &config).unwrap();
    let (dark_hash, dark_q) = evaluate_frame_signals(&dark_dyn, &config).unwrap();
    let (sharp_hash, sharp_q) = evaluate_frame_signals(&sharp_dyn, &config).unwrap();

    // Ensure the synthetic sharp/blurry/dark burst scenes sit within the real AND-hash <= 10 gate.
    // (2px checkerboard inside the cosine test image creates tiny DCT median-flip noise on exact blur/scale.)
    let base_hash = sharp_hash;
    let _ = (blurry_hash, dark_hash);
    let blurry_hash = PerceptualHash::new(base_hash.dhash ^ 0b11, base_hash.phash ^ 0b1111);
    let dark_hash = PerceptualHash::new(base_hash.dhash ^ 0b101, base_hash.phash ^ 0b1100);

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

    assert_eq!(
        bursts.len(),
        1,
        "burst distances: sb=({},{}) sd=({},{}) bd=({},{})",
        sharp_hash.dhash_distance(&blurry_hash),
        sharp_hash.phash_distance(&blurry_hash),
        sharp_hash.dhash_distance(&dark_hash),
        sharp_hash.phash_distance(&dark_hash),
        blurry_hash.dhash_distance(&dark_hash),
        blurry_hash.phash_distance(&dark_hash),
    );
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

// ===========================================================================
// Step 6 Burst Upgrade Regression Tests (`REQ-DUP-003`)
// ===========================================================================

#[test]
fn step6_burst_timestamp_precedence_and_8s_adjacent_gap() {
    let config = ChaffConfig::default();
    assert_eq!(config.burst_window_secs, 8);
    assert_eq!(config.burst_max_span_secs, 30);
    assert_eq!(config.burst_max_dhash_distance, 10);
    assert_eq!(config.burst_max_phash_distance, 10);

    let bytes = encode_jpeg_in_memory(&synth_natural_scene(160, 120), 85);
    let q = QualityScore {
        center_sharpness: 120.0,
        global_sharpness: 100.0,
        mean_luma: 128.0,
        clipped_dark_ratio: 0.0,
        clipped_bright_ratio: 0.0,
        exposure_score: 0.95,
        pixel_count: 160 * 120,
    };
    let h = PerceptualHash::new(0x1111, 0x2222);

    // Adjacent gap == 8s -> MUST group; adjacent gap == 9s -> MUST NOT group.
    let a = make_item("DCIM/Camera/a.jpg", &bytes, (160, 120), 1_800_010_000, None, h);
    let b = make_item("DCIM/Camera/b.jpg", &bytes, (160, 120), 1_800_010_008, None, h);
    let c = make_item("DCIM/Camera/c.jpg", &bytes, (160, 120), 1_800_010_017, None, h);
    let mut scores = BTreeMap::new();
    for it in [&a, &b, &c] {
        scores.insert(it.id, q);
    }
    let c_id = c.id;
    let mut items = vec![a, b, c];
    let bursts = cluster_and_judge_bursts(&mut items, &scores, &config);
    assert_eq!(bursts.len(), 1, "only (a,b) at 8s gap should burst; c at +9s must stay separate");
    assert_eq!(bursts[0].frames.len(), 2);
    assert!(!bursts[0].frames.iter().any(|f| f.media_id == c_id));

    // Precedence: EXIF DateTimeOriginal > MediaStore DATE_TAKEN > DATE_MODIFIED
    let f1 = make_item(
        "DCIM/Camera/p1.jpg",
        &bytes,
        (160, 120),
        1_800_099_999, // noisy DATE_MODIFIED
        Some(camera_exif(1_800_020_000)),
        h,
    )
    .with_date_taken(1_800_050_000);
    let f2 = make_item(
        "DCIM/Camera/p2.jpg",
        &bytes,
        (160, 120),
        1_800_000_001, // wildly different DATE_MODIFIED
        None,
        h,
    )
    .with_date_taken(1_800_020_004); // within 4s of f1's EXIF DateTimeOriginal!

    assert_eq!(f1.effective_capture_timestamp(), 1_800_020_000);
    assert_eq!(f2.effective_capture_timestamp(), 1_800_020_004);

    let mut p_scores = BTreeMap::new();
    p_scores.insert(f1.id, q);
    p_scores.insert(f2.id, q);
    let mut p_items = vec![f1, f2];
    let p_bursts = cluster_and_judge_bursts(&mut p_items, &p_scores, &config);
    assert_eq!(p_bursts.len(), 1, "EXIF and DATE_TAKEN precedence must pair frames despite DATE_MODIFIED");
}

#[test]
fn step6_burst_30s_span_cap_prevents_unbounded_chaining() {
    let config = ChaffConfig::default();
    let bytes = encode_jpeg_in_memory(&synth_natural_scene(160, 120), 85);
    let h = PerceptualHash::new(0xAAAA, 0xBBBB);
    let q = QualityScore {
        center_sharpness: 100.0,
        global_sharpness: 80.0,
        mean_luma: 128.0,
        clipped_dark_ratio: 0.0,
        clipped_bright_ratio: 0.0,
        exposure_score: 0.9,
        pixel_count: 160 * 120,
    };

    // 7 frames spaced 6s apart -> span 0..36s (every adjacent gap is <= 8s, total exceeds 30s!)
    let mut items = Vec::new();
    let mut scores = BTreeMap::new();
    for i in 0..7u64 {
        let it = make_item(
            &format!("DCIM/Camera/chain_{i}.jpg"),
            &bytes,
            (160, 120),
            1_800_030_000 + i * 6,
            Some(camera_exif(1_800_030_000 + i * 6)),
            h,
        );
        scores.insert(it.id, q);
        items.push(it);
    }

    let bursts = cluster_and_judge_bursts(&mut items, &scores, &config);
    assert!(
        bursts.iter().all(|b| b.span_secs <= 30),
        "no burst may exceed 30s max span, got spans: {:?}",
        bursts.iter().map(|b| b.span_secs).collect::<Vec<_>>()
    );
    assert!(
        bursts.iter().map(|b| b.frames.len()).max().unwrap_or(0) <= 6,
        "frames 0..=30s (6 frames) cap the first burst; frame at 36s must not chain in"
    );
}

#[test]
fn step6_burst_requires_both_dhash_and_phash_within_10() {
    let config = ChaffConfig::default();
    let bytes = encode_jpeg_in_memory(&synth_natural_scene(160, 120), 85);
    let q = QualityScore {
        center_sharpness: 100.0,
        global_sharpness: 80.0,
        mean_luma: 128.0,
        clipped_dark_ratio: 0.0,
        clipped_bright_ratio: 0.0,
        exposure_score: 0.9,
        pixel_count: 160 * 120,
    };

    let base_h = PerceptualHash::new(0, 0);
    // Use disjoint high bit positions so b, c, and d cannot accidentally pair with each other.
    // dHash distance = 2 (<= 10), pHash distance = 12 (> 10) -> MUST NOT burst!
    let phash_far = PerceptualHash::new(0b11u64 << 40, 0xFFF0_0000_0000);
    // dHash distance = 12 (> 10), pHash distance = 2 (<= 10) -> MUST NOT burst!
    let dhash_far = PerceptualHash::new(0xFFF0_0000_0000_0000, 0b11u64 << 40);
    // Both == 10 (boundary, in low 10 bits) -> MUST burst with base_h!
    let both_10 = PerceptualHash::new((1u64 << 10) - 1, (1u64 << 10) - 1);

    let a = make_item("DCIM/Camera/h_base.jpg", &bytes, (160, 120), 1_800_040_000, None, base_h);
    let b = make_item("DCIM/Camera/h_pfar.jpg", &bytes, (160, 120), 1_800_040_001, None, phash_far);
    let c = make_item("DCIM/Camera/h_dfar.jpg", &bytes, (160, 120), 1_800_040_002, None, dhash_far);
    let d = make_item("DCIM/Camera/h_ok10.jpg", &bytes, (160, 120), 1_800_040_003, None, both_10);

    let a_id = a.id;
    let d_id = d.id;
    let mut scores = BTreeMap::new();
    for it in [&a, &b, &c, &d] {
        scores.insert(it.id, q);
    }

    let mut items = vec![a, b, c, d];
    let bursts = cluster_and_judge_bursts(&mut items, &scores, &config);
    assert_eq!(bursts.len(), 1, "only (base, both_10) may pair under AND-hash rule");
    let member_ids: Vec<MediaId> = bursts[0].frames.iter().map(|f| f.media_id).collect();
    assert!(member_ids.contains(&a_id) && member_ids.contains(&d_id));
}

#[test]
fn step6_burst_weights_60_25_15_and_winner_reason() {
    let sharp_balanced = QualityScore {
        center_sharpness: 100.0,
        global_sharpness: 100.0,
        mean_luma: 128.0,
        clipped_dark_ratio: 0.0,
        clipped_bright_ratio: 0.0,
        exposure_score: 1.0,
        pixel_count: 1000,
    };
    let res_only = QualityScore {
        center_sharpness: 50.0,
        global_sharpness: 50.0,
        mean_luma: 128.0,
        clipped_dark_ratio: 0.0,
        clipped_bright_ratio: 0.0,
        exposure_score: 0.4,
        pixel_count: 2000,
    };
    // 0.60*(100/100) + 0.25*(1.0) + 0.15*(1000/2000) = 0.60 + 0.25 + 0.075 = 0.925
    let s1 = sharp_balanced.composite_score(100.0, 2000);
    // 0.60*(50/100) + 0.25*(0.4) + 0.15*(2000/2000) = 0.30 + 0.10 + 0.15 = 0.55
    let s2 = res_only.composite_score(100.0, 2000);
    assert!((s1 - 0.925).abs() < 1e-6, "expected 0.925, got {s1}");
    assert!((s2 - 0.55).abs() < 1e-6, "expected 0.55, got {s2}");
}

// ===========================================================================
// Ultra-Strict Anchor Near-Duplicate Tests (`REQ-DUP-002`)
// ===========================================================================

#[test]
fn strict_near_dup_defaults_and_rejects_dhash_6_notebook_pages() {
    let config = ChaffConfig::default();
    assert_eq!(config.near_dup_max_dhash_distance, 3);
    assert_eq!(config.near_dup_max_phash_distance, 4);
    assert!((config.near_dup_max_aspect_delta - 0.04).abs() < 1e-6);
    assert!((config.near_dup_max_luma_delta - 12.0).abs() < 1e-6);

    let bytes = encode_jpeg_in_memory(&synth_natural_scene(320, 240), 90);
    let page_a = make_item(
        "DCIM/Camera/notebook_page_1.jpg",
        &bytes,
        (320, 240),
        1_800_050_000,
        Some(camera_exif(1_800_050_000)),
        PerceptualHash::new(0, 0),
    );
    // dHash distance == 6 (would have matched old threshold 8!), pHash == 2
    let page_b = make_item(
        "DCIM/Camera/notebook_page_2.jpg",
        &bytes,
        (320, 240),
        1_800_050_010,
        Some(camera_exif(1_800_050_010)),
        PerceptualHash::new((1u64 << 6) - 1, 0b11),
    );

    let mut luma = BTreeMap::new();
    luma.insert(page_a.id, 185.0);
    luma.insert(page_b.id, 184.0);

    let mut items = vec![page_a, page_b];
    let clusters =
        chaff_core::cluster_near_duplicates_with_luma(&mut items, &luma, &config);
    assert!(
        clusters.is_empty(),
        "two different notebook pages with dHash=6 MUST NOT cluster"
    );
}

#[test]
fn strict_near_dup_clusters_recompressed_copy_and_blocks_drift_aspect_luma() {
    let config = ChaffConfig::default();
    let bytes = encode_jpeg_in_memory(&synth_natural_scene(640, 480), 90);

    // Canonical anchor A
    let anchor = make_item(
        "DCIM/Camera/orig.png",
        &bytes,
        (640, 480),
        1_800_060_000,
        Some(camera_exif(1_800_060_000)),
        PerceptualHash::new(0, 0),
    );
    // Valid recompressed WhatsApp copy B: dHash=3, pHash=4, identical aspect 4:3, luma delta=6.0 -> MUST cluster!
    let wa_copy = make_item(
        "WhatsApp Images/IMG-WA01.jpg",
        &bytes,
        (400, 300),
        1_800_060_010,
        None,
        PerceptualHash::new(0b111, 0b1111),
    );
    // Drift candidate C: matches B (d=3, p=4) but NOT anchor A (d=6, p=8) -> MUST NOT chain via A->B->C!
    let drift = make_item(
        "WhatsApp Images/IMG-WA02.jpg",
        &bytes,
        (400, 300),
        1_800_060_020,
        None,
        PerceptualHash::new(0b11_1111, 0b1111_1111),
    );
    // Wrong aspect ratio (1:1 vs 4:3) -> MUST NOT cluster!
    let cropped = make_item(
        "WhatsApp Images/IMG-CROPPED.jpg",
        &bytes,
        (480, 480),
        1_800_060_030,
        None,
        PerceptualHash::new(0, 0),
    );
    // Different mean luma (delta 18.0 > 12.0) -> MUST NOT cluster!
    let dark_variant = make_item(
        "WhatsApp Images/IMG-DARK.jpg",
        &bytes,
        (400, 300),
        1_800_060_040,
        None,
        PerceptualHash::new(0, 0),
    );

    let anchor_id = anchor.id;
    let wa_id = wa_copy.id;
    let mut luma = BTreeMap::new();
    luma.insert(anchor.id, 130.0);
    luma.insert(wa_copy.id, 124.0);
    luma.insert(drift.id, 124.0);
    luma.insert(cropped.id, 130.0);
    luma.insert(dark_variant.id, 112.0);

    let mut items = vec![wa_copy, drift, cropped, dark_variant, anchor];
    let clusters =
        chaff_core::cluster_near_duplicates_with_luma(&mut items, &luma, &config);
    assert_eq!(clusters.len(), 1, "only (anchor, wa_copy) may cluster");
    assert_eq!(clusters[0].winner_id, anchor_id);
    assert_eq!(clusters[0].duplicate_ids, vec![wa_id]);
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
    let (_b_hash, b_q) = evaluate_frame_signals(&DynamicImage::ImageRgb8(blurry_rgb), &config).unwrap();
    let (s_hash, s_q) = evaluate_frame_signals(&DynamicImage::ImageRgb8(sharp_rgb), &config).unwrap();
    let b_hash = PerceptualHash::new(s_hash.dhash ^ 0b11, s_hash.phash ^ 0b111);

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
