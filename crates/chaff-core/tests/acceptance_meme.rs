//! Milestone 4 Acceptance & Edge-Case Tests (`REQ-MEME-001..003`).

use std::collections::BTreeMap;
use std::path::PathBuf;

use chaff_core::{
    ActionKind, ActionPlan, CameraExif, ChaffConfig, ClutterKind, ConfidenceScore, Disposition,
    FaceDetector, FolderOrigin, HeuristicFaceDetector, MediaId, MediaItem, MemeSignal,
    NoopFaceDetector, ProtectionLock, compute_perceptual_hash, evaluate_meme, hash_bytes_blake3,
    plan_meme_cleanup,
};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, Rgb, RgbImage};

// ---------------------------------------------------------------------------
// Procedural Synthetic Image Fixtures (zero binary files)
// ---------------------------------------------------------------------------

/// `synth_captioned_meme(w, h)` (`ACCEPTANCE_TESTS.md`):
/// `800x800` image without EXIF, top `18%` and bottom `18%` solid white (`#FFFFFF`) caption bands
/// stamped with high-contrast black (`#000000`) glyph stroke blocks, and a 6-color posterized center.
fn synth_captioned_meme(w: u32, h: u32) -> RgbImage {
    let palette = [
        Rgb([32, 148, 243]),
        Rgb([255, 193, 7]),
        Rgb([76, 175, 80]),
        Rgb([233, 30, 99]),
        Rgb([63, 81, 181]),
        Rgb([245, 245, 245]),
    ];

    let mut img = RgbImage::new(w, h);
    let top_bar_h = (h * 18) / 100;
    let bot_bar_y = h - ((h * 18) / 100);

    for y in 0..h {
        for x in 0..w {
            if y < top_bar_h || y >= bot_bar_y {
                img.put_pixel(x, y, Rgb([255, 255, 255]));
            } else {
                let idx = (((x / 96) + (y / 96)) as usize) % palette.len();
                img.put_pixel(x, y, palette[idx]);
            }
        }
    }

    // Stamp bold black synthetic "glyph" vertical strokes across both top and bottom white caption bars
    let stamp_glyphs = |img: &mut RgbImage, band_start: u32, band_height: u32| {
        let y0 = band_start + (band_height / 4);
        let y1 = band_start + ((band_height * 3) / 4);
        for y in y0..y1 {
            for x in (w / 10)..((w * 9) / 10) {
                // Alternating 6px black glyph strokes & 8px white inter-stroke gaps
                let in_char = !((x / 28).is_multiple_of(5));
                let in_stroke = ((x % 14) < 6) && (((y - y0) / 6) != 2 || (x % 28) < 14);
                if in_char && in_stroke {
                    img.put_pixel(x, y, Rgb([0, 0, 0]));
                }
            }
        }
    };

    stamp_glyphs(&mut img, 0, top_bar_h);
    stamp_glyphs(&mut img, bot_bar_y, h - bot_bar_y);
    img
}

/// Natural continuous-tone landscape camera photo with smooth sky, horizon, and fine surface texture.
fn synth_natural_vacation_photo(w: u32, h: u32) -> RgbImage {
    let mut state: u32 = 0x7ACA_7104;
    let mut img = RgbImage::new(w, h);
    for y in 0..h {
        let fy = f64::from(y) / f64::from(h.max(1));
        for x in 0..w {
            let fx = f64::from(x) / f64::from(w.max(1));
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let grain = f64::from((state >> 24) as i16 % 21 - 10);

            let (r, g, b) = if fy < 0.45 {
                // Continuous-tone blue sky gradient
                (
                    (55.0 + fy * 110.0 + fx * 25.0 + grain).clamp(15.0, 220.0) as u8,
                    (115.0 + fy * 105.0 + fx * 15.0 + grain).clamp(20.0, 225.0) as u8,
                    (195.0 + fy * 40.0 + grain).clamp(40.0, 240.0) as u8,
                )
            } else {
                // Continuous-tone rolling hills & foliage texture
                let wave = ((fx * std::f64::consts::TAU * 3.0).sin() * 22.0)
                    + ((fy * std::f64::consts::TAU * 4.0).cos() * 18.0);
                (
                    (60.0 + fy * 70.0 + wave + grain).clamp(15.0, 210.0) as u8,
                    (95.0 + (1.0 - fy) * 85.0 + wave + grain).clamp(20.0, 220.0) as u8,
                    (45.0 + fx * 55.0 + wave * 0.5 + grain).clamp(15.0, 190.0) as u8,
                )
            };
            img.put_pixel(x, y, Rgb([r, g, b]));
        }
    }
    img
}

/// Synthetic portrait containing a centered warm human skin-tone oval with subtle facial shading
/// on a slate-blue background (and optional top white caption banner for Face Shield override testing).
fn synth_skin_portrait_oval(w: u32, h: u32, with_top_caption_bar: bool) -> RgbImage {
    let mut img = RgbImage::from_pixel(w, h, Rgb([48, 72, 108]));
    let cx = f64::from(w) * 0.50;
    let cy = f64::from(h) * 0.52;
    let rx = f64::from(w) * 0.24;
    let ry = f64::from(h) * 0.30;

    for y in 0..h {
        for x in 0..w {
            let nx = (f64::from(x) - cx) / rx;
            let ny = (f64::from(y) - cy) / ry;
            let r2 = nx * nx + ny * ny;
            if r2 <= 1.0 {
                // Realistic warm skin tone (R=218, G=164, B=132) with gentle radial shading & eyes/mouth cues
                let shade = (1.0 - 0.18 * r2).clamp(0.75, 1.0);
                let is_eye_band = (ny > -0.22 && ny < -0.10) && (nx.abs() > 0.22 && nx.abs() < 0.52);
                if is_eye_band {
                    img.put_pixel(x, y, Rgb([52, 38, 32]));
                } else {
                    let r = (218.0 * shade) as u8;
                    let g = (164.0 * shade) as u8;
                    let b = (132.0 * shade) as u8;
                    img.put_pixel(x, y, Rgb([r, g, b]));
                }
            }
        }
    }

    if with_top_caption_bar {
        let bar_h = (h * 18) / 100;
        for y in 0..bar_h {
            for x in 0..w {
                let stroke = y > bar_h / 4
                    && y < (bar_h * 3) / 4
                    && x > w / 8
                    && x < (w * 7) / 8
                    && (x % 14) < 6;
                let c = if stroke {
                    Rgb([0, 0, 0])
                } else {
                    Rgb([255, 255, 255])
                };
                img.put_pixel(x, y, c);
            }
        }
    }

    img
}

/// Deterministic stub `FaceDetector` recognizing images marked with a tiny top-left fiducial pixel
/// or explicit confidence (`REQ-MEME-002` `TestFaceDetector`).
struct StubFaceDetector {
    marker_rgb: Rgb<u8>,
    detected_confidence: ConfidenceScore,
}

impl FaceDetector for StubFaceDetector {
    fn face_confidence(&self, image: &DynamicImage) -> ConfidenceScore {
        let rgb = image.to_rgb8();
        if rgb.width() > 0 && rgb.height() > 0 && *rgb.get_pixel(0, 0) == self.marker_rgb {
            self.detected_confidence
        } else {
            ConfidenceScore::ZERO
        }
    }
}

fn encode_jpeg(img: &RgbImage, quality: u8) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut enc = JpegEncoder::new_with_quality(&mut buf, quality);
    enc.encode(
        img.as_raw(),
        img.width(),
        img.height(),
        image::ExtendedColorType::Rgb8,
    )
    .expect("JPEG encode");
    buf
}

fn optical_exif() -> CameraExif {
    CameraExif {
        make: Some("Google".to_owned()),
        model: Some("Pixel 9 Pro".to_owned()),
        captured_at_unix_secs: Some(1_800_000_000),
        exposure_time_num_den: Some((1, 500)),
        f_number_tenths: Some(17),
        iso: Some(64),
        flash_fired: Some(false),
        orientation: Some(1),
    }
}

fn make_media_item(path_str: &str, rgb: &RgbImage, exif: Option<CameraExif>) -> (MediaItem, DynamicImage) {
    let jpeg = encode_jpeg(rgb, 88);
    let dyn_img = DynamicImage::ImageRgb8(rgb.clone());
    let path = PathBuf::from(path_str);
    let byte_size = jpeg.len() as u64;
    let id = MediaId::from_path_and_size(&path, byte_size);
    let origin = FolderOrigin::from_path(&path);
    let blake3_hash = hash_bytes_blake3(&jpeg);
    let phash = compute_perceptual_hash(&dyn_img).unwrap();
    let item = MediaItem::new(
        id,
        path,
        byte_size,
        1_800_000_000,
        rgb.dimensions(),
        origin,
        exif,
        blake3_hash,
        phash,
    );
    (item, dyn_img)
}

// ===========================================================================
// Milestone 4 Acceptance Tests (1-to-1 with specs/ACCEPTANCE_TESTS.md)
// ===========================================================================

/// REQ-MEME-001: Multi-signal MemeScore flags captioned forwarded WhatsApp/Telegram meme (>= 80)
/// while authentic camera photo with optical EXIF scores <= 20 and is kept.
#[test]
fn req_meme_001_multisignal_meme_score_flags_captioned_forwarded_meme() {
    let config = ChaffConfig::default();
    let detector = NoopFaceDetector;

    let meme_rgb = synth_captioned_meme(800, 800);
    let (mut wa_meme, wa_dyn) =
        make_media_item("WhatsApp Images/IMG-20261229-WA0099.jpg", &meme_rgb, None);
    let (mut tg_meme, tg_dyn) =
        make_media_item("Telegram/meme_fwd.jpg", &meme_rgb, None);

    let vacation_rgb = synth_natural_vacation_photo(800, 600);
    let (mut vacation_item, vacation_dyn) =
        make_media_item("DCIM/Camera/vacation.jpg", &vacation_rgb, Some(optical_exif()));

    let wa_assess = evaluate_meme(&mut wa_meme, &wa_dyn, 2, &config, &detector);
    let tg_assess = evaluate_meme(&mut tg_meme, &tg_dyn, 2, &config, &detector);
    let vac_assess = evaluate_meme(&mut vacation_item, &vacation_dyn, 1, &config, &detector);

    assert!(
        wa_assess.meme_score.get() >= 80,
        "expected forwarded captioned WhatsApp meme >= 80, got {} ({:?})",
        wa_assess.meme_score.get(),
        wa_assess.signals
    );
    assert!(wa_assess.signals.contains(&MemeSignal::MissingOpticalExif));
    assert!(wa_assess.signals.contains(&MemeSignal::MessagingOrDownloadOrigin));
    assert!(wa_assess.signals.contains(&MemeSignal::CaptionBarAnatomy));
    assert!(wa_assess.signals.contains(&MemeSignal::RepeatedForwardBoost));
    assert_eq!(wa_assess.recommended_disposition, Disposition::AutoTrash);
    assert!(tg_assess.meme_score.get() >= 80);

    assert!(
        vac_assess.meme_score.get() <= 20,
        "expected authentic camera photo <= 20, got {} ({:?})",
        vac_assess.meme_score.get(),
        vac_assess.signals
    );
    assert_eq!(vac_assess.recommended_disposition, Disposition::Keep);
}

/// REQ-MEME-002: Pluggable FaceDetector applies ProtectionLock::FaceShieldProtected to WhatsApp
/// family photo so it is NEVER scheduled for AutoTrash or AutoPurge even with high meme signals.
#[test]
fn req_meme_002_face_detector_applies_face_shield_to_whatsapp_family_photo() {
    let marker = Rgb([254, 1, 253]);
    let detector = StubFaceDetector {
        marker_rgb: marker,
        detected_confidence: ConfidenceScore::new(92),
    };

    // Build an EXIF-stripped WhatsApp photo that even has meme-like signals (top caption banner + forward boost)
    let mut family_rgb = synth_captioned_meme(800, 800);
    family_rgb.put_pixel(0, 0, marker);
    let (family_base, family_dyn) =
        make_media_item("WhatsApp Images/family_dinner.jpg", &family_rgb, None);

    let pure_meme_rgb = synth_captioned_meme(800, 800);
    let (meme_base, meme_dyn) =
        make_media_item("WhatsApp Images/pure_meme.jpg", &pure_meme_rgb, None);

    // Test under BOTH StageToTrash (default) AND explicit AutoPurge meme policies
    for auto_purge in [false, true] {
        let config = ChaffConfig {
            meme_auto_purge: auto_purge,
            ..ChaffConfig::default()
        };

        let family_id = family_base.id;
        let meme_id = meme_base.id;
        let mut items = vec![family_base.clone(), meme_base.clone()];
        let mut images = BTreeMap::new();
        images.insert(family_id, family_dyn.clone());
        images.insert(meme_id, meme_dyn.clone());
        let mut forwards = BTreeMap::new();
        forwards.insert(family_id, 3);
        forwards.insert(meme_id, 3);

        let mut plan = ActionPlan::new("run-meme-002", 1_800_000_500).unwrap();
        let assessments =
            plan_meme_cleanup(&mut plan, &mut items, &images, &forwards, &config, &detector)
                .unwrap();

        let fam_after = items.iter().find(|i| i.id == family_id).unwrap();
        assert!(
            fam_after.has_protection_lock(ProtectionLock::FaceShieldProtected),
            "family photo must receive FaceShieldProtected"
        );
        let fam_assess = assessments.iter().find(|a| a.media_id == family_id).unwrap();
        assert!(fam_assess.meme_score.get() >= 85);
        assert!(fam_assess.face_shield_triggered);
        assert_eq!(fam_assess.recommended_disposition, Disposition::Keep);

        // Only pure_meme.jpg may be scheduled in ActionPlan; family_dinner.jpg is strictly protected
        assert_eq!(plan.actions().len(), 1);
        assert_eq!(plan.actions()[0].media_id(), meme_id);
        assert_eq!(plan.protected_skipped(), 1);
    }
}

/// REQ-MEME-003: Meme deletion policy defaults to AutoTrash (StageToTrash) and only emits
/// AutoPurge when explicitly configured, while still protecting FaceShieldProtected items.
#[test]
fn req_meme_003_meme_policy_stages_by_default_and_autopurges_only_unlocked() {
    let marker = Rgb([11, 222, 33]);
    let detector = StubFaceDetector {
        marker_rgb: marker,
        detected_confidence: ConfidenceScore::new(88),
    };

    let meme_rgb = synth_captioned_meme(800, 800);
    let (meme_a, dyn_a) = make_media_item("WhatsApp Images/meme_a.jpg", &meme_rgb, None);
    let (meme_b, dyn_b) = make_media_item("WhatsApp Images/meme_b.jpg", &meme_rgb, None);

    let mut family_rgb = synth_captioned_meme(800, 800);
    family_rgb.put_pixel(0, 0, marker);
    let (family, dyn_f) = make_media_item("WhatsApp Images/family.jpg", &family_rgb, None);

    let mut images = BTreeMap::new();
    images.insert(meme_a.id, dyn_a);
    images.insert(meme_b.id, dyn_b);
    images.insert(family.id, dyn_f);
    let forwards = BTreeMap::new();

    // 1. Default policy -> ActionKind::AutoTrash
    let default_cfg = ChaffConfig::default();
    let mut default_items = vec![meme_a.clone(), meme_b.clone(), family.clone()];
    let mut default_plan = ActionPlan::new("run-meme-default", 1_800_001_000).unwrap();
    plan_meme_cleanup(
        &mut default_plan,
        &mut default_items,
        &images,
        &forwards,
        &default_cfg,
        &detector,
    )
    .unwrap();

    assert_eq!(default_plan.actions().len(), 2);
    assert!(
        default_plan
            .actions()
            .iter()
            .all(|a| a.kind() == ActionKind::AutoTrash && a.clutter() == ClutterKind::Meme)
    );
    assert_eq!(default_plan.protected_skipped(), 1);

    // 2. Explicit opt-in meme_auto_purge -> ActionKind::AutoPurge on unlocked memes ONLY
    let purge_cfg = ChaffConfig {
        meme_auto_purge: true,
        ..ChaffConfig::default()
    };
    let mut purge_items = vec![meme_a, meme_b, family];
    let mut purge_plan = ActionPlan::new("run-meme-autopurge", 1_800_001_010).unwrap();
    plan_meme_cleanup(
        &mut purge_plan,
        &mut purge_items,
        &images,
        &forwards,
        &purge_cfg,
        &detector,
    )
    .unwrap();

    assert_eq!(purge_plan.actions().len(), 2);
    assert!(
        purge_plan
            .actions()
            .iter()
            .all(|a| a.kind() == ActionKind::AutoPurge && a.clutter() == ClutterKind::Meme)
    );
    assert_eq!(purge_plan.protected_skipped(), 1);
}

// ===========================================================================
// Edge-Case Tests
// ===========================================================================

#[test]
fn edge_heuristic_face_detector_distinguishes_skin_portrait_oval_from_flat_graphic() {
    let config = ChaffConfig::default();
    let heuristic = HeuristicFaceDetector;
    let noop = NoopFaceDetector;

    let portrait_dyn = DynamicImage::ImageRgb8(synth_skin_portrait_oval(512, 640, false));
    let flat_blue_white = DynamicImage::ImageRgb8({
        let mut img = RgbImage::from_pixel(512, 512, Rgb([255, 255, 255]));
        for y in 128..384 {
            for x in 128..384 {
                img.put_pixel(x, y, Rgb([30, 136, 229]));
            }
        }
        img
    });

    let portrait_conf = heuristic.face_confidence(&portrait_dyn);
    let graphic_conf = heuristic.face_confidence(&flat_blue_white);

    assert!(
        portrait_conf >= config.face_shield_threshold,
        "expected skin-tone portrait oval confidence >= {}, got {}",
        config.face_shield_threshold.get(),
        portrait_conf.get()
    );
    assert!(heuristic.should_shield(&portrait_dyn, &config));

    assert_eq!(graphic_conf.get(), 0);
    assert!(!heuristic.should_shield(&flat_blue_white, &config));
    assert_eq!(noop.face_confidence(&portrait_dyn).get(), 0);

    // End-to-end: WhatsApp portrait with top caption bar protected by real HeuristicFaceDetector!
    let captioned_portrait = synth_skin_portrait_oval(640, 800, true);
    let (mut wa_portrait_item, wa_portrait_dyn) = make_media_item(
        "WhatsApp Images/IMG-20261230-WA0007.jpg",
        &captioned_portrait,
        None,
    );
    let assess = evaluate_meme(&mut wa_portrait_item, &wa_portrait_dyn, 2, &config, &heuristic);
    assert!(assess.face_shield_triggered);
    assert!(wa_portrait_item.has_protection_lock(ProtectionLock::FaceShieldProtected));
    assert_eq!(assess.recommended_disposition, Disposition::Keep);
}

#[test]
fn edge_wa_filename_pattern_in_other_folder_and_pre_existing_locks_preserved() {
    let config = ChaffConfig {
        meme_auto_purge: true,
        ..ChaffConfig::default()
    };
    let noop = NoopFaceDetector;

    // File moved to Pictures/ (FolderOrigin::Other), but retains IMG-YYYYMMDD-WA* pattern
    let meme_rgb = synth_captioned_meme(720, 720);
    let (wa_named_in_pictures, dyn_pic) =
        make_media_item("Pictures/IMG-20261230-WA0042.jpg", &meme_rgb, None);
    assert_eq!(wa_named_in_pictures.origin, FolderOrigin::Other);

    // Pre-locked meme carrying ProtectionLock::UserPinned must never be AutoPurged
    let (pinned_meme, dyn_pinned) =
        make_media_item("WhatsApp Images/favorite_meme.jpg", &meme_rgb, None);
    let pinned_meme = pinned_meme.with_protection_lock(ProtectionLock::UserPinned);

    let pic_id = wa_named_in_pictures.id;
    let pinned_id = pinned_meme.id;

    let mut items = vec![wa_named_in_pictures, pinned_meme];
    let mut images = BTreeMap::new();
    images.insert(pic_id, dyn_pic);
    images.insert(pinned_id, dyn_pinned);
    let forwards = BTreeMap::new();

    let mut plan = ActionPlan::new("run-meme-edge", 1_800_002_000).unwrap();
    let assessments =
        plan_meme_cleanup(&mut plan, &mut items, &images, &forwards, &config, &noop).unwrap();

    let pic_assess = assessments.iter().find(|a| a.media_id == pic_id).unwrap();
    assert!(pic_assess.signals.contains(&MemeSignal::MessagingOrDownloadOrigin));
    assert!(pic_assess.meme_score >= config.meme_threshold);

    assert_eq!(plan.actions().len(), 1);
    assert_eq!(plan.actions()[0].media_id(), pic_id);
    assert_eq!(plan.actions()[0].kind(), ActionKind::AutoPurge);
    assert_eq!(plan.protected_skipped(), 1);
}

// ===========================================================================
// Step 4 False-Positive Regression Tests (`REQ-MEME-001..003`)
// ===========================================================================

/// (a) WhatsApp outdoor photo with bright overcast white sky + dark green/brown trees
/// poking into the upper band: MUST stay Keep (no false CaptionBarAnatomy or synthetic penalty).
fn synth_whatsapp_outdoor_white_sky_trees(w: u32, h: u32) -> RgbImage {
    let mut state: u32 = 0x5EED_0001;
    let mut img = RgbImage::new(w, h);
    for y in 0..h {
        let fy = f64::from(y) / f64::from(h.max(1));
        for x in 0..w {
            let fx = f64::from(x) / f64::from(w.max(1));
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let grain = i32::from((state >> 24) as u8 % 7) - 3;

            // Jagged treeline poking into bottom of top 22% sky band (classic bright-sky false positive)
            let treeline = 0.21
                + 0.055 * (fx * 19.0).sin()
                + 0.035 * (fx * 47.0).cos()
                + 0.025 * (fx * 89.0).sin();

            // Sparse thin dark tree branches poking upward inside top white sky
            let branch = y > (h * 11) / 100
                && y < (h * 28) / 100
                && (x % 48 < 5)
                && ((x / 48) % 3 != 0);

            let rgb = if fy < treeline && !branch {
                // Uniform bright overcast white sky (~242-252)
                let v = (244 + grain).clamp(236, 255) as u8;
                Rgb([v, v, (v.saturating_add(1))])
            } else if fy < 0.68 {
                // Dark green/brown foliage & branches with natural texture
                let tex = ((fx * 37.0).sin() * 18.0 + (fy * 53.0).cos() * 14.0) as i32;
                let r = (38 + tex + grain).clamp(12, 110) as u8;
                let g = (74 + tex + grain).clamp(24, 150) as u8;
                let b = (30 + tex / 2 + grain).clamp(10, 90) as u8;
                Rgb([r, g, b])
            } else {
                // Ground/grass continuous gradient
                let tex = ((fx * 23.0).cos() * 15.0 + (fy * 31.0).sin() * 12.0) as i32;
                let r = (68 + tex + grain).clamp(25, 160) as u8;
                let g = (98 + tex + grain).clamp(35, 185) as u8;
                let b = (42 + tex / 2 + grain).clamp(15, 120) as u8;
                Rgb([r, g, b])
            };
            img.put_pixel(x, y, rgb);
        }
    }
    img
}

/// (b) WhatsApp night indoor photo with dark ceiling/top band + warm lamp highlight & doorway edges.
fn synth_whatsapp_night_indoor_dark_top(w: u32, h: u32) -> RgbImage {
    let mut state: u32 = 0x5EED_0002;
    let mut img = RgbImage::new(w, h);
    for y in 0..h {
        let fy = f64::from(y) / f64::from(h.max(1));
        for x in 0..w {
            let fx = f64::from(x) / f64::from(w.max(1));
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let grain = i32::from((state >> 24) as u8 % 9) - 4;

            // Single ceiling lamp fixture & tiny hanging cord in dark upper band
            let lamp_dx = (fx - 0.50) * f64::from(w);
            let lamp_dy = (fy - 0.14) * f64::from(h);
            let in_lamp = lamp_dx * lamp_dx + lamp_dy * lamp_dy < (f64::from(w) * 0.04).powi(2);

            let rgb = if in_lamp {
                Rgb([245, 224, 175])
            } else if fy < 0.24 {
                // Dark indoor ceiling
                let r = (14 + grain).clamp(4, 26) as u8;
                let g = (13 + grain).clamp(4, 24) as u8;
                let b = (16 + grain).clamp(5, 28) as u8;
                Rgb([r, g, b])
            } else {
                // Dimly lit indoor wall & furniture with soft warm gradient
                let warm = ((1.0 - (fx - 0.5).abs() * 1.4) * 55.0).max(0.0) as i32;
                let r = (58 + warm + grain).clamp(20, 170) as u8;
                let g = (44 + warm / 2 + grain).clamp(15, 130) as u8;
                let b = (36 + warm / 3 + grain).clamp(12, 110) as u8;
                Rgb([r, g, b])
            };
            img.put_pixel(x, y, rgb);
        }
    }
    img
}

/// (c) 4:5 Instagram portrait (800x1000) without camera EXIF and with textured clothing/background
/// (NO Face Shield used in test, verifying aspect ratio + textured edges alone never trigger Meme).
fn synth_instagram_4x5_portrait(w: u32, h: u32) -> RgbImage {
    let mut state: u32 = 0x5EED_0003;
    let mut img = RgbImage::new(w, h);
    for y in 0..h {
        let fy = f64::from(y) / f64::from(h.max(1));
        for x in 0..w {
            let fx = f64::from(x) / f64::from(w.max(1));
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let grain = i32::from((state >> 24) as u8 % 15) - 7;

            // Fine textured scarf/jacket/bokeh background (cool neutral tones, non-graphic continuous tone)
            let dx = fx - 0.5;
            let dy = fy - 0.42;
            let dist = (dx * dx * 1.4 + dy * dy).sqrt();
            let weave = if y > (h * 58) / 100 && ((x / 3) + (y / 3)).is_multiple_of(2) {
                26
            } else {
                -18
            };
            let bg = ((1.0 - dist.min(1.0)) * 95.0) as i32;
            let r = (72 + bg + weave + grain).clamp(18, 225) as u8;
            let g = (84 + bg / 2 + weave + grain).clamp(22, 225) as u8;
            let b = (98 + bg / 2 + weave + grain).clamp(25, 235) as u8;
            img.put_pixel(x, y, Rgb([r, g, b]));
        }
    }
    img
}

/// (d) Camera original photo showing a bright white minimalist wall with subtle lighting falloff
/// and dark baseboard/frame edge at the bottom.
fn synth_camera_white_wall(w: u32, h: u32) -> RgbImage {
    let mut state: u32 = 0x5EED_0004;
    let mut img = RgbImage::new(w, h);
    for y in 0..h {
        let fy = f64::from(y) / f64::from(h.max(1));
        for x in 0..w {
            let fx = f64::from(x) / f64::from(w.max(1));
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let grain = i32::from((state >> 24) as u8 % 5) - 2;
            let falloff = (fy * 14.0 + (fx - 0.5).abs() * 10.0) as i32;
            let rgb = if fy > 0.88 {
                let v = (48 + grain).clamp(28, 70) as u8;
                Rgb([v, v.saturating_sub(4), v.saturating_sub(8)])
            } else {
                let v = (248 - falloff + grain).clamp(220, 255) as u8;
                Rgb([v, v.saturating_sub(2), v.saturating_sub(5)])
            };
            img.put_pixel(x, y, rgb);
        }
    }
    img
}

#[test]
fn step4_whatsapp_outdoor_white_sky_trees_stays_keep() {
    // Lower threshold to 45 too, verifying metadata + forward boost alone STILL cannot trigger Keep->Trash!
    let config = ChaffConfig {
        meme_threshold: ConfidenceScore::new(45),
        meme_score_threshold: ConfidenceScore::new(45),
        ..ChaffConfig::default()
    };
    let rgb = synth_whatsapp_outdoor_white_sky_trees(800, 1000);
    let (mut item, dyn_img) =
        make_media_item("WhatsApp Images/IMG-20261231-WA0101.jpg", &rgb, None);
    let assess = evaluate_meme(&mut item, &dyn_img, 2, &config, &NoopFaceDetector);

    assert!(
        !assess.signals.contains(&MemeSignal::CaptionBarAnatomy),
        "bright white sky with trees must NOT trigger CaptionBarAnatomy ({:?})",
        assess.signals
    );
    assert_eq!(
        assess.recommended_disposition,
        Disposition::Keep,
        "WhatsApp outdoor bright-sky photo must stay Keep even with repeated forward (score={}, signals={:?})",
        assess.meme_score.get(),
        assess.signals
    );
}

#[test]
fn step4_whatsapp_night_indoor_dark_top_stays_keep() {
    let config = ChaffConfig {
        meme_threshold: ConfidenceScore::new(45),
        meme_score_threshold: ConfidenceScore::new(45),
        ..ChaffConfig::default()
    };
    let rgb = synth_whatsapp_night_indoor_dark_top(800, 1000);
    let (mut item, dyn_img) =
        make_media_item("WhatsApp Images/IMG-20261231-WA0102.jpg", &rgb, None);
    let assess = evaluate_meme(&mut item, &dyn_img, 2, &config, &NoopFaceDetector);

    assert!(
        !assess.signals.contains(&MemeSignal::CaptionBarAnatomy),
        "night indoor dark ceiling with single lamp must NOT trigger CaptionBarAnatomy ({:?})",
        assess.signals
    );
    assert_eq!(
        assess.recommended_disposition,
        Disposition::Keep,
        "WhatsApp night indoor dark-top photo must stay Keep (score={}, signals={:?})",
        assess.meme_score.get(),
        assess.signals
    );
}

#[test]
fn step4_instagram_4x5_portrait_stays_keep() {
    let config = ChaffConfig {
        meme_threshold: ConfidenceScore::new(50),
        meme_score_threshold: ConfidenceScore::new(50),
        ..ChaffConfig::default()
    };
    let rgb = synth_instagram_4x5_portrait(800, 1000);
    let (mut item, dyn_img) = make_media_item("Downloads/insta_portrait_4x5.jpg", &rgb, None);
    let assess = evaluate_meme(&mut item, &dyn_img, 2, &config, &NoopFaceDetector);

    assert!(
        !assess
            .signals
            .contains(&MemeSignal::SyntheticPaletteOrMemeAspect),
        "4:5 natural portrait must NOT trigger SyntheticPaletteOrMemeAspect ({:?})",
        assess.signals
    );
    assert_eq!(
        assess.recommended_disposition,
        Disposition::Keep,
        "4:5 Instagram portrait must stay Keep (score={}, signals={:?})",
        assess.meme_score.get(),
        assess.signals
    );
}

#[test]
fn step4_camera_original_white_wall_stays_keep() {
    let config = ChaffConfig::default();
    let rgb = synth_camera_white_wall(1080, 1350);
    let (mut item, dyn_img) =
        make_media_item("DCIM/Camera/IMG_20261231_WHITE_WALL.jpg", &rgb, Some(optical_exif()));
    let assess = evaluate_meme(&mut item, &dyn_img, 3, &config, &NoopFaceDetector);

    assert_eq!(
        assess.recommended_disposition,
        Disposition::Keep,
        "Camera original with white wall must stay Keep (score={}, signals={:?})",
        assess.meme_score.get(),
        assess.signals
    );

    // Even if a Camera photo gets a low user threshold and has ONLY a caption bar (no synthetic graphic structure),
    // the Camera/optical-EXIF hard guard keeps it safe.
    let aggressive_cfg = ChaffConfig {
        meme_threshold: ConfidenceScore::new(30),
        meme_score_threshold: ConfidenceScore::new(30),
        ..ChaffConfig::default()
    };
    let mut cam_bar = synth_natural_vacation_photo(800, 1000);
    let bar_h = 180u32;
    for y in 0..bar_h {
        for x in 0..800 {
            let stroke = y > bar_h / 4 && y < (bar_h * 3) / 4 && x > 80 && x < 720 && (x % 14) < 6;
            cam_bar.put_pixel(x, y, if stroke { Rgb([0, 0, 0]) } else { Rgb([255, 255, 255]) });
        }
    }
    let (mut cam_bar_item, cam_bar_dyn) =
        make_media_item("DCIM/Camera/IMG_20261231_CAM_CAP.jpg", &cam_bar, Some(optical_exif()));
    let cam_bar_assess =
        evaluate_meme(&mut cam_bar_item, &cam_bar_dyn, 2, &aggressive_cfg, &NoopFaceDetector);
    assert_eq!(
        cam_bar_assess.recommended_disposition,
        Disposition::Keep,
        "Camera original with optical EXIF must require full visual meme proof (score={}, signals={:?})",
        cam_bar_assess.meme_score.get(),
        cam_bar_assess.signals
    );
}

#[test]
fn step4_real_white_bar_captioned_meme_is_still_flagged() {
    let config = ChaffConfig::default();
    let rgb = synth_captioned_meme(800, 800);
    let (mut item, dyn_img) =
        make_media_item("WhatsApp Images/IMG-20261231-WA0999.jpg", &rgb, None);
    let assess = evaluate_meme(&mut item, &dyn_img, 1, &config, &NoopFaceDetector);

    assert!(assess.signals.contains(&MemeSignal::CaptionBarAnatomy));
    assert!(assess.signals.contains(&MemeSignal::SyntheticPaletteOrMemeAspect));
    assert_eq!(assess.recommended_disposition, Disposition::AutoTrash);
    assert!(assess.meme_score >= config.effective_meme_threshold());
}

// ===========================================================================
// Real College Gallery Regression Tests (Notes & Event Posters)
// ===========================================================================

/// White/cream college notes page with dark handwriting strokes across top, middle, and bottom.
fn synth_college_notes_page(w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::from_pixel(w, h, Rgb([246, 241, 228])); // warm cream paper
    // Faint notebook horizontal rule lines
    for y in (40..h).step_by(42) {
        for x in 0..w {
            img.put_pixel(x, y, Rgb([208, 214, 226]));
        }
    }
    // Periodic dark ink handwriting strokes across top, middle, and bottom lines
    for line_idx in 0..((h.saturating_sub(60)) / 42) {
        let base_y = 32 + line_idx * 42;
        for x in (w / 10)..((w * 9) / 10) {
            let word_gap = (x / 52).is_multiple_of(5);
            let stroke = !word_gap && ((x % 13) < 4);
            if stroke {
                for dy in 0..10u32 {
                    let y = (base_y + dy).min(h - 1);
                    img.put_pixel(x, y, Rgb([34, 38, 48]));
                }
            }
        }
    }
    img
}

/// Warm orange/gold WhatsApp college event poster with bold text bands across top, middle, and bottom.
fn synth_orange_college_poster(w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::from_pixel(w, h, Rgb([236, 134, 36])); // warm orange background
    // Gold/amber central banner shape (triggers naive YCbCr skin-tone detector!)
    for y in (h * 18 / 100)..(h * 82 / 100) {
        for x in (w * 12 / 100)..(w * 88 / 100) {
            img.put_pixel(x, y, Rgb([242, 168, 52]));
        }
    }
    // Deep maroon footer ribbon
    for y in (h * 84 / 100)..h {
        for x in 0..w {
            img.put_pixel(x, y, Rgb([108, 24, 24]));
        }
    }
    // Bold text blocks in top, middle, and bottom bands
    let stamp_text_band = |img: &mut RgbImage, y0: u32, y1: u32, color: Rgb<u8>| {
        for y in y0..y1 {
            for x in (w / 8)..((w * 7) / 8) {
                if !((x / 30).is_multiple_of(5)) && (x % 14) < 6 {
                    img.put_pixel(x, y, color);
                }
            }
        }
    };
    stamp_text_band(&mut img, h * 6 / 100, h * 14 / 100, Rgb([255, 255, 255]));
    stamp_text_band(&mut img, h * 40 / 100, h * 52 / 100, Rgb([32, 18, 12]));
    stamp_text_band(&mut img, h * 62 / 100, h * 70 / 100, Rgb([255, 255, 255]));
    stamp_text_band(&mut img, h * 88 / 100, h * 94 / 100, Rgb([255, 232, 160]));
    img
}

#[test]
fn college_notes_page_in_whatsapp_is_never_flagged_as_meme() {
    let config = ChaffConfig {
        meme_threshold: ConfidenceScore::new(40),
        meme_score_threshold: ConfidenceScore::new(40),
        ..ChaffConfig::default()
    };
    let notes_rgb = synth_college_notes_page(800, 1000);
    let (mut item, dyn_img) =
        make_media_item("WhatsApp Images/IMG-20270102-WA0201.jpg", &notes_rgb, None);
    let assess = evaluate_meme(&mut item, &dyn_img, 2, &config, &NoopFaceDetector);

    assert!(assess.is_document_note, "cream handwritten notes page must detect as document/note");
    assert_eq!(
        assess.recommended_disposition,
        Disposition::Keep,
        "college notes page must NEVER be flagged as Meme (score={}, signals={:?})",
        assess.meme_score.get(),
        assess.signals
    );
}

#[test]
fn warm_orange_college_poster_not_face_shielded_while_real_portrait_is_protected() {
    let config = ChaffConfig::default();
    let heuristic = HeuristicFaceDetector;

    // 1. Warm orange/gold event poster MUST NOT be falsely locked by Face Shield
    let poster_rgb = synth_orange_college_poster(800, 1000);
    let (mut poster_item, poster_dyn) =
        make_media_item("WhatsApp Images/IMG-20270102-WA0202.jpg", &poster_rgb, None);
    let poster_assess = evaluate_meme(&mut poster_item, &poster_dyn, 1, &config, &heuristic);
    assert!(
        poster_assess.face_confidence < config.face_shield_threshold,
        "warm orange poster must not trigger Face Shield (got face_confidence={})",
        poster_assess.face_confidence.get()
    );
    assert!(!poster_assess.face_shield_triggered);
    assert!(!poster_item.has_protection_lock(ProtectionLock::FaceShieldProtected));
    assert!(poster_assess.is_poster_or_flyer, "orange multi-band poster should classify as PosterOrFlyer");

    // 2. Real WhatsApp human skin-tone portrait MUST STILL be protected by Face Shield
    let portrait_rgb = synth_skin_portrait_oval(640, 800, false);
    let (mut portrait_item, portrait_dyn) =
        make_media_item("WhatsApp Images/IMG-20270102-WA0203.jpg", &portrait_rgb, None);
    let portrait_assess = evaluate_meme(&mut portrait_item, &portrait_dyn, 1, &config, &heuristic);
    assert!(
        portrait_assess.face_shield_triggered,
        "real skin-tone portrait must remain protected (face_confidence={})",
        portrait_assess.face_confidence.get()
    );
    assert!(portrait_item.has_protection_lock(ProtectionLock::FaceShieldProtected));
    assert!(!portrait_assess.is_poster_or_flyer);
}

#[test]
fn warm_indoor_yellow_notebook_notes_stay_keep() {
    let config = ChaffConfig {
        meme_threshold: ConfidenceScore::new(40),
        meme_score_threshold: ConfidenceScore::new(40),
        ..ChaffConfig::default()
    };

    // Warm yellow tungsten indoor lighting (luma ~165-185, chroma ~45-52) with slight left-to-right shadow gradient
    let (w, h) = (800u32, 1000u32);
    let mut img = RgbImage::new(w, h);
    for y in 0..h {
        let shadow = ((f64::from(y) / f64::from(h)) * 28.0) as u8;
        for x in 0..w {
            let r = 212u8.saturating_sub(shadow);
            let g = 192u8.saturating_sub(shadow);
            let b = 158u8.saturating_sub(shadow); // chroma = 54 <= 58, luma ~175 >= 115
            img.put_pixel(x, y, Rgb([r, g, b]));
        }
    }
    // Ruled lines + dark ink handwriting across top, middle, and bottom bands
    for line_idx in 0..22u32 {
        let base_y = 48 + line_idx * 42;
        if base_y + 14 >= h {
            break;
        }
        for x in (w / 10)..((w * 9) / 10) {
            if !((x / 46).is_multiple_of(5)) && (x % 12) < 4 {
                for dy in 0..9u32 {
                    img.put_pixel(x, base_y + dy, Rgb([42, 36, 30]));
                }
            }
        }
    }

    let (mut item, dyn_img) =
        make_media_item("WhatsApp Images/IMG-20270102-WA0301.jpg", &img, None);
    let assess = evaluate_meme(&mut item, &dyn_img, 2, &config, &NoopFaceDetector);
    assert!(assess.is_document_note, "warm-lit indoor notebook must detect as note page");
    assert!(!assess.signals.contains(&MemeSignal::CaptionBarAnatomy));
    assert_eq!(assess.recommended_disposition, Disposition::Keep);
}

#[test]
fn notebook_page_with_dark_desk_border_stays_keep() {
    let config = ChaffConfig {
        meme_threshold: ConfidenceScore::new(40),
        meme_score_threshold: ConfidenceScore::new(40),
        ..ChaffConfig::default()
    };

    // Dark brown wooden desk surrounding a dimmer off-white notebook page occupying ~70% width/height
    let (w, h) = (800u32, 1000u32);
    let mut img = RgbImage::from_pixel(w, h, Rgb([36, 26, 18]));
    let px0 = (w * 14) / 100;
    let px1 = (w * 86) / 100;
    let py0 = (h * 12) / 100;
    let py1 = (h * 88) / 100;
    for y in py0..py1 {
        for x in px0..px1 {
            img.put_pixel(x, y, Rgb([178, 170, 148])); // dim indoor paper (luma ~168, chroma 30)
        }
    }
    for line_idx in 0..16u32 {
        let base_y = py0 + 36 + line_idx * 42;
        if base_y + 12 >= py1 {
            break;
        }
        for x in (px0 + 32)..(px1 - 32) {
            if !((x / 44).is_multiple_of(4)) && (x % 13) < 4 {
                for dy in 0..8u32 {
                    img.put_pixel(x, base_y + dy, Rgb([45, 42, 38]));
                }
            }
        }
    }

    let (mut item, dyn_img) =
        make_media_item("WhatsApp Images/IMG-20270102-WA0302.jpg", &img, None);
    let assess = evaluate_meme(&mut item, &dyn_img, 2, &config, &NoopFaceDetector);
    assert!(assess.is_document_note, "notebook with dark desk border must detect as note page");
    assert!(!assess.signals.contains(&MemeSignal::CaptionBarAnatomy));
    assert_eq!(assess.recommended_disposition, Disposition::Keep);
}
