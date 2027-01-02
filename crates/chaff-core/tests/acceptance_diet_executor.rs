//! Milestone 5 Acceptance & Edge-Case Tests (`REQ-ARCH-004`, `REQ-DIET-001..003`, `REQ-DEL-001..003`).

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use chaff_core::{
    ActionKind, ActionPlan, ChaffConfig, ChaffError, ClutterKind, ConfidenceScore, DietOutcome,
    ExecutionMode, FolderOrigin, LocalFsExecutor, MediaActionExecutor, MediaId, MediaItem,
    ProtectionLock, UndoEntry, UndoManifest, compute_perceptual_hash, execute_plan,
    hash_bytes_blake3, plan_diet_candidates, select_diet_candidates, shrink_image_atomic,
    sibling_temp_path, undo_run,
};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, GenericImageView, ImageFormat, Rgb, RgbImage};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// RAII isolated temporary directory under `std::env::temp_dir()` automatically removed on `Drop`.
struct TempSandbox {
    root: PathBuf,
}

impl TempSandbox {
    fn new(label: &str) -> Self {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let dir = std::env::temp_dir().join(format!("chaff_m5_{label}_{pid}_{id}"));
        if dir.exists() {
            let _ = fs::remove_dir_all(&dir);
        }
        fs::create_dir_all(&dir).expect("create temp sandbox");
        Self { root: dir }
    }

    fn path(&self) -> &Path {
        &self.root
    }

    fn write_file(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let full = self.root.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&full, bytes).expect("write fixture file");
        full
    }
}

impl Drop for TempSandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

// ---------------------------------------------------------------------------
// Procedural Synthetic Image Fixtures
// ---------------------------------------------------------------------------

/// Smooth sky-and-horizon gradient scene that bloats at JPEG Q=100 and shrinks >50% at Q=80.
fn synth_smooth_sky_horizon(w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::new(w, h);
    for y in 0..h {
        let fy = f64::from(y) / f64::from(h.max(1));
        for x in 0..w {
            let fx = f64::from(x) / f64::from(w.max(1));
            let r = (45.0 + fy * 140.0 + fx * 30.0) as u8;
            let g = (95.0 + fy * 110.0) as u8;
            let b = (210.0 - fy * 90.0 + fx * 20.0) as u8;
            img.put_pixel(x, y, Rgb([r, g, b]));
        }
    }
    img
}

/// High-entropy pseudo-random LCG noise image that resists further Q=80 compression when saved at Q=65.
fn synth_high_entropy_noise(w: u32, h: u32) -> RgbImage {
    let mut state: u32 = 0x9E37_79B9;
    let mut img = RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let r = (state >> 24) as u8;
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let g = (state >> 24) as u8;
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let b = (state >> 24) as u8;
            img.put_pixel(x, y, Rgb([r, g, b]));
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

fn disk_media_item(path: &Path) -> MediaItem {
    let bytes = fs::read(path).expect("read disk item");
    let dyn_img = image::load_from_memory(&bytes).expect("decode disk item");
    let byte_size = bytes.len() as u64;
    let id = MediaId::from_path_and_size(path, byte_size);
    let origin = FolderOrigin::from_path(path);
    let blake3_hash = hash_bytes_blake3(&bytes);
    let phash = compute_perceptual_hash(&dyn_img).expect("phash");
    let mtime = fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(1_800_000_000, |d| d.as_secs());
    MediaItem::new(
        id,
        path.to_path_buf(),
        byte_size,
        mtime,
        dyn_img.dimensions(),
        origin,
        None,
        blake3_hash,
        phash,
    )
}

// ===========================================================================
// Milestone 5 Acceptance Tests (1-to-1 with specs/ACCEPTANCE_TESTS.md)
// ===========================================================================

/// REQ-DIET-001: Ghost Diet re-encodes oversized keeper photo (>= 50% savings), preserves valid
/// image decodability and original modification timestamp, and leaves no `.chaff.tmp`.
#[test]
fn req_diet_001_ghost_diet_reencodes_oversized_keeper_photo() {
    let sandbox = TempSandbox::new("diet001");
    let bloated_rgb = synth_smooth_sky_horizon(1200, 900);
    let q100_bytes = encode_jpeg(&bloated_rgb, 100);
    let keeper_path = sandbox.write_file("DCIM/Camera/heavy_keeper.jpg", &q100_bytes);

    // Pin a deterministic known modification timestamp
    let fixed_time = UNIX_EPOCH + Duration::from_secs(1_795_000_000);
    File::options()
        .write(true)
        .open(&keeper_path)
        .unwrap()
        .set_modified(fixed_time)
        .unwrap();

    let orig_len = fs::metadata(&keeper_path).unwrap().len();
    let config = ChaffConfig {
        diet_min_bytes: 10_000,
        ghost_diet_max_edge: None, // keep exact dimensions 1200x900
        ghost_diet_jpeg_quality: 80,
        ..ChaffConfig::default()
    };

    let item = disk_media_item(&keeper_path);
    let mut plan = ActionPlan::new("run-diet-001", 1_800_000_000).unwrap();
    let planned_ids = plan_diet_candidates(&mut plan, std::slice::from_ref(&item), &config).unwrap();
    assert_eq!(planned_ids, vec![item.id]);
    assert_eq!(plan.actions()[0].kind(), ActionKind::ShrinkInPlace);

    let executor = LocalFsExecutor::new(sandbox.path(), config);
    let report = execute_plan(
        &plan,
        std::slice::from_ref(&item),
        ExecutionMode::StageToTrash,
        &executor,
    )
    .unwrap();

    assert_eq!(report.shrunk_count, 1);
    assert!(report.bytes_reclaimed >= orig_len / 2, "expected >= 50% savings");

    let new_len = fs::metadata(&keeper_path).unwrap().len();
    assert!(new_len <= orig_len / 2);
    assert!(!sibling_temp_path(&keeper_path).unwrap().exists());

    // Must remain validly decodable with exact dimensions and preserved mtime
    let reopened = image::open(&keeper_path).expect("shrunk JPEG must decode cleanly");
    assert_eq!(reopened.dimensions(), (1200, 900));
    let after_mtime = fs::metadata(&keeper_path).unwrap().modified().unwrap();
    assert_eq!(
        after_mtime.duration_since(UNIX_EPOCH).unwrap().as_secs(),
        1_795_000_000
    );
}

/// REQ-DIET-002: Ghost Diet aborts replacement when savings < 25%, removes `.chaff.tmp`,
/// and leaves the original file bit-for-bit identical.
#[test]
fn req_diet_002_ghost_diet_aborts_when_savings_below_25_percent() {
    let sandbox = TempSandbox::new("diet002");
    let noise_rgb = synth_high_entropy_noise(320, 320);
    let compact_q65 = encode_jpeg(&noise_rgb, 65);
    let compact_path = sandbox.write_file("DCIM/Camera/already_compact.jpg", &compact_q65);
    let digest_before = hash_bytes_blake3(&fs::read(&compact_path).unwrap());

    let config = ChaffConfig {
        diet_min_bytes: 1_000,
        ghost_diet_max_edge: None,
        ghost_diet_jpeg_quality: 80, // Q=80 re-encode of Q=65 noise saves < 25% (actually grows)
        ghost_diet_min_savings_pct: 25,
        ..ChaffConfig::default()
    };

    let outcome = shrink_image_atomic(&compact_path, &config).unwrap();
    assert!(
        matches!(outcome, DietOutcome::SkippedInsufficientSavings { .. }),
        "expected SkippedInsufficientSavings, got {outcome:?}"
    );
    assert!(!sibling_temp_path(&compact_path).unwrap().exists());

    let digest_after = hash_bytes_blake3(&fs::read(&compact_path).unwrap());
    assert_eq!(
        digest_after, digest_before,
        "original file must remain bit-for-bit untouched"
    );
}

/// REQ-DIET-003: Ghost Diet writes to `<filename>.chaff.tmp` in the same directory and cleans up
/// any temporary artifact on failure without corrupting the original file.
#[test]
fn req_diet_003_ghost_diet_uses_atomic_chaff_tmp_and_cleans_up_on_failure() {
    let sandbox = TempSandbox::new("diet003");
    let config = ChaffConfig {
        diet_min_bytes: 1_000,
        ..ChaffConfig::default()
    };

    // Case A: verify exact `<filename>.chaff.tmp` sibling path & clean atomic replacement
    let ok_bytes = encode_jpeg(&synth_smooth_sky_horizon(800, 600), 100);
    let ok_path = sandbox.write_file("DCIM/Camera/atomic_ok.jpg", &ok_bytes);
    let expected_ok_tmp = sandbox.path().join("DCIM/Camera/atomic_ok.jpg.chaff.tmp");
    assert_eq!(sibling_temp_path(&ok_path).unwrap(), expected_ok_tmp);

    let outcome = shrink_image_atomic(&ok_path, &config).unwrap();
    assert!(outcome.was_shrunk());
    assert!(!expected_ok_tmp.exists());

    // Case B: corrupt/unreadable payload paired with pre-existing stale `.chaff.tmp` artifact
    // must leave both the original and an unowned temporary file untouched.
    let bad_payload = b"corrupt-non-jpeg-bytes-must-never-be-truncated";
    let fail_path = sandbox.write_file("DCIM/Camera/atomic_fail.jpg", bad_payload);
    let fail_tmp = sibling_temp_path(&fail_path).unwrap();
    fs::write(&fail_tmp, b"stale_partial_tmp").unwrap();
    let digest_before = hash_bytes_blake3(&fs::read(&fail_path).unwrap());

    let res = shrink_image_atomic(&fail_path, &config);
    assert!(res.is_err());
    assert_eq!(fs::read(&fail_tmp).unwrap(), b"stale_partial_tmp");
    assert_eq!(
        hash_bytes_blake3(&fs::read(&fail_path).unwrap()),
        digest_before,
        "original file bytes must remain untouched on error"
    );
}

/// REQ-DEL-001: DryRun produces an accurate ExecutionReport with zero filesystem mutations.
#[test]
fn req_del_001_dry_run_produces_report_with_zero_filesystem_mutations() {
    let sandbox = TempSandbox::new("del001");
    let img_bytes = encode_jpeg(&synth_smooth_sky_horizon(320, 240), 88);

    let cam_orig = sandbox.write_file("DCIM/Camera/a.jpg", &img_bytes);
    let wa_dup = sandbox.write_file("WhatsApp Images/a_dup.jpg", &img_bytes);
    let dark_shot = sandbox.write_file("DCIM/Camera/dark.jpg", &img_bytes);
    let old_screen = sandbox.write_file("Screenshots/old.jpg", &img_bytes);

    let item_orig =
        disk_media_item(&cam_orig).with_protection_lock(ProtectionLock::CameraOriginalProtected);
    let item_dup = disk_media_item(&wa_dup);
    let item_dark = disk_media_item(&dark_shot);
    let item_screen = disk_media_item(&old_screen);

    let expected_bytes = item_dup.byte_size + item_dark.byte_size + item_screen.byte_size;

    let mut plan = ActionPlan::new("run-del-001", 1_800_000_000).unwrap();
    plan.try_add_action(
        &item_dup,
        ActionKind::AutoTrash,
        ClutterKind::ExactDuplicate,
        ConfidenceScore::MAX,
        item_dup.byte_size,
    )
    .unwrap();
    plan.try_add_action(
        &item_dark,
        ActionKind::AutoTrash,
        ClutterKind::PocketDark,
        ConfidenceScore::new(92),
        item_dark.byte_size,
    )
    .unwrap();
    plan.try_add_action(
        &item_screen,
        ActionKind::AutoTrash,
        ClutterKind::ExpiredScreenshot,
        ConfidenceScore::new(85),
        item_screen.byte_size,
    )
    .unwrap();

    let items = vec![item_orig, item_dup, item_dark, item_screen];
    let executor = LocalFsExecutor::new(sandbox.path(), ChaffConfig::default());
    let report = execute_plan(&plan, &items, ExecutionMode::DryRun, &executor).unwrap();

    assert_eq!(report.mode, ExecutionMode::DryRun);
    assert_eq!(report.trashed_count, 3);
    assert_eq!(report.bytes_reclaimed, expected_bytes);
    assert!(report.manifest_path.is_none());

    // Zero filesystem mutations: no `.chaff-trash`, and all 4 files remain intact
    assert!(!sandbox.path().join(".chaff-trash").exists());
    for p in [&cam_orig, &wa_dup, &dark_shot, &old_screen] {
        assert!(p.exists());
        assert_eq!(fs::read(p).unwrap(), img_bytes);
    }
}

/// REQ-DEL-002: StageToTrash moves flagged items into `.chaff-trash/<run-id>/` with `manifest.json`,
/// and `undo_run` restores every file to its exact original path and bytes.
#[test]
fn req_del_002_stage_to_trash_writes_manifest_and_undo_restores_exact_bytes() {
    let sandbox = TempSandbox::new("del002");
    let bytes_a = encode_jpeg(&synth_smooth_sky_horizon(320, 240), 90);
    let bytes_b = encode_jpeg(&synth_high_entropy_noise(200, 200), 85);
    let bytes_c = encode_jpeg(&synth_smooth_sky_horizon(240, 240), 75);

    let cam_orig = sandbox.write_file("DCIM/Camera/a.jpg", &bytes_a);
    let wa_dup = sandbox.write_file("WhatsApp Images/a_dup.jpg", &bytes_a);
    let dark_shot = sandbox.write_file("DCIM/Camera/dark.jpg", &bytes_b);
    let old_screen = sandbox.write_file("Screenshots/old.jpg", &bytes_c);

    let digest_dup = hash_bytes_blake3(&bytes_a);
    let digest_dark = hash_bytes_blake3(&bytes_b);
    let digest_screen = hash_bytes_blake3(&bytes_c);

    let item_orig =
        disk_media_item(&cam_orig).with_protection_lock(ProtectionLock::CameraOriginalProtected);
    let item_dup = disk_media_item(&wa_dup);
    let item_dark = disk_media_item(&dark_shot);
    let item_screen = disk_media_item(&old_screen);

    let mut plan = ActionPlan::new("run-del-002", 1_800_000_200).unwrap();
    for (it, kind) in [
        (&item_dup, ClutterKind::ExactDuplicate),
        (&item_dark, ClutterKind::PocketDark),
        (&item_screen, ClutterKind::ExpiredScreenshot),
    ] {
        plan.try_add_action(it, ActionKind::AutoTrash, kind, ConfidenceScore::new(95), it.byte_size)
            .unwrap();
    }

    let items = vec![item_orig, item_dup, item_dark, item_screen];
    let executor = LocalFsExecutor::new(sandbox.path(), ChaffConfig::default());
    let report = execute_plan(&plan, &items, ExecutionMode::StageToTrash, &executor).unwrap();

    assert_eq!(report.trashed_count, 3);
    assert!(cam_orig.exists());
    assert!(!wa_dup.exists());
    assert!(!dark_shot.exists());
    assert!(!old_screen.exists());

    let manifest_path = report.manifest_path.expect("manifest_path must be set");
    assert_eq!(
        manifest_path,
        sandbox
            .path()
            .join(".chaff-trash")
            .join("run-del-002")
            .join("manifest.json")
    );
    let manifest: UndoManifest =
        serde_json::from_slice(&fs::read(&manifest_path).unwrap()).expect("valid UndoManifest JSON");
    assert_eq!(manifest.entries.len(), 3);

    // Even if original parent subdirectories were deleted after staging, undo_run recreates them!
    fs::remove_dir_all(sandbox.path().join("WhatsApp Images")).unwrap();
    fs::remove_dir_all(sandbox.path().join("Screenshots")).unwrap();

    let undo_report = undo_run(sandbox.path(), "run-del-002").unwrap();
    assert_eq!(undo_report.restored_count, 3);
    assert!(wa_dup.exists());
    assert!(dark_shot.exists());
    assert!(old_screen.exists());
    assert_eq!(hash_bytes_blake3(&fs::read(&wa_dup).unwrap()), digest_dup);
    assert_eq!(hash_bytes_blake3(&fs::read(&dark_shot).unwrap()), digest_dark);
    assert_eq!(
        hash_bytes_blake3(&fs::read(&old_screen).unwrap()),
        digest_screen
    );
    assert!(!sandbox.path().join(".chaff-trash").join("run-del-002").exists());
}

/// REQ-DEL-003: Defense-in-depth rejects AutoPurge with ChaffError::ProtectedItemViolation when the
/// live MediaItem holds a ProtectionLock (even if the ActionPlan was tampered/stale), touching zero files.
#[test]
fn req_del_003_autopurge_rejects_protected_item_with_violation_error() {
    let sandbox = TempSandbox::new("del003");
    let fam_bytes = encode_jpeg(&synth_smooth_sky_horizon(320, 320), 90);
    let meme_bytes = encode_jpeg(&synth_high_entropy_noise(256, 256), 85);

    let fam_path = sandbox.write_file("WhatsApp Images/protected_family.jpg", &fam_bytes);
    let meme_path = sandbox.write_file("WhatsApp Images/unlocked_meme.jpg", &meme_bytes);
    let fam_digest = hash_bytes_blake3(&fam_bytes);

    let unlocked_at_plan_time = disk_media_item(&fam_path);
    let unlocked_meme = disk_media_item(&meme_path);

    // Build an ActionPlan while unlocked (simulating a stale or deserialized/tampered plan)
    let mut tampered_plan = ActionPlan::new("run-del-003", 1_800_000_300).unwrap();
    tampered_plan
        .try_add_action(
            &unlocked_at_plan_time,
            ActionKind::AutoPurge,
            ClutterKind::Meme,
            ConfidenceScore::new(96),
            unlocked_at_plan_time.byte_size,
        )
        .unwrap();
    tampered_plan
        .try_add_action(
            &unlocked_meme,
            ActionKind::AutoPurge,
            ClutterKind::Meme,
            ConfidenceScore::new(96),
            unlocked_meme.byte_size,
        )
        .unwrap();

    // Live MediaItem now holds ProtectionLock::FaceShieldProtected!
    let live_protected_family =
        unlocked_at_plan_time.with_protection_lock(ProtectionLock::FaceShieldProtected);
    let live_items = vec![live_protected_family, unlocked_meme];

    let executor = LocalFsExecutor::new(sandbox.path(), ChaffConfig::default());
    let err = execute_plan(
        &tampered_plan,
        &live_items,
        ExecutionMode::AutoPurge,
        &executor,
    )
    .expect_err("AutoPurge must fail closed on ProtectedItemViolation");

    assert!(matches!(err, ChaffError::ProtectedItemViolation { .. }));
    assert!(fam_path.exists());
    assert_eq!(hash_bytes_blake3(&fs::read(&fam_path).unwrap()), fam_digest);
    // Pre-flight verification aborts before mutating any file in the invalid plan
    assert!(meme_path.exists());
}

/// REQ-ARCH-004: Injectable MediaActionExecutor trait boundary allows an Android MediaStore mock
/// adapter to intercept planned trash requests without touching `std::fs`.
#[test]
fn req_arch_004_injectable_media_action_executor_mock_boundary() {
    struct MockAndroidMediaStoreExecutor {
        trashed_paths: Mutex<Vec<PathBuf>>,
    }

    impl MediaActionExecutor for MockAndroidMediaStoreExecutor {
        fn prepare_trash(
            &self,
            _run_id: &str,
            index: usize,
            item: &MediaItem,
        ) -> Result<UndoEntry, ChaffError> {
            Ok(UndoEntry {
                media_id: item.id,
                staged_relative_path: PathBuf::from(format!("mediastore_{index}")),
                original_path: item.path.clone(),
                blake3_hash: item.blake3_hash,
                byte_size: item.byte_size,
                modified_at_unix_secs: item.modified_at_unix_secs,
            })
        }

        fn stage_to_trash(&self, _run_id: &str, entry: &UndoEntry) -> Result<(), ChaffError> {
            self.trashed_paths.lock().unwrap().push(entry.original_path.clone());
            Ok(())
        }

        fn write_undo_manifest(&self, manifest: &UndoManifest) -> Result<PathBuf, ChaffError> {
            Ok(PathBuf::from(format!(
                "content://media/external/trash/{}",
                manifest.run_id
            )))
        }

        fn purge_item(&self, item: &MediaItem) -> Result<u64, ChaffError> {
            Ok(item.byte_size)
        }

        fn shrink_item(&self, item: &MediaItem) -> Result<DietOutcome, ChaffError> {
            Ok(DietOutcome::SkippedInsufficientSavings {
                original_bytes: item.byte_size,
                candidate_bytes: item.byte_size,
            })
        }
    }

    let sandbox = TempSandbox::new("arch004");
    let bytes = encode_jpeg(&synth_smooth_sky_horizon(200, 200), 85);
    let cam_path = sandbox.write_file("DCIM/Camera/a.jpg", &bytes);
    let wa_path = sandbox.write_file("WhatsApp Images/b.jpg", &bytes);

    let cam_item =
        disk_media_item(&cam_path).with_protection_lock(ProtectionLock::CameraOriginalProtected);
    let wa_item = disk_media_item(&wa_path);

    let mut plan = ActionPlan::new("run-android-mock", 1_800_000_400).unwrap();
    plan.try_add_action(
        &wa_item,
        ActionKind::AutoTrash,
        ClutterKind::ExactDuplicate,
        ConfidenceScore::MAX,
        wa_item.byte_size,
    )
    .unwrap();

    let mock = MockAndroidMediaStoreExecutor {
        trashed_paths: Mutex::new(Vec::new()),
    };
    let report = execute_plan(
        &plan,
        &[cam_item, wa_item],
        ExecutionMode::StageToTrash,
        &mock,
    )
    .unwrap();

    assert_eq!(report.trashed_count, 1);
    assert_eq!(*mock.trashed_paths.lock().unwrap(), vec![wa_path.clone()]);
    assert!(cam_path.exists() && wa_path.exists());
}

// ===========================================================================
// Edge-Case Tests
// ===========================================================================

#[test]
fn edge_autopurge_permanently_deletes_unprotected_memes_and_reports_freed_bytes() {
    let sandbox = TempSandbox::new("autopurge_ok");
    let bytes_1 = encode_jpeg(&synth_smooth_sky_horizon(256, 256), 88);
    let bytes_2 = encode_jpeg(&synth_high_entropy_noise(200, 200), 82);

    let p1 = sandbox.write_file("WhatsApp Images/meme_1.jpg", &bytes_1);
    let p2 = sandbox.write_file("WhatsApp Images/meme_2.jpg", &bytes_2);

    let item_1 = disk_media_item(&p1);
    let item_2 = disk_media_item(&p2);
    let expected_freed = item_1.byte_size + item_2.byte_size;

    let mut plan = ActionPlan::new("run-autopurge", 1_800_001_000).unwrap();
    plan.try_add_action(
        &item_1,
        ActionKind::AutoPurge,
        ClutterKind::Meme,
        ConfidenceScore::new(92),
        item_1.byte_size,
    )
    .unwrap();
    plan.try_add_action(
        &item_2,
        ActionKind::AutoPurge,
        ClutterKind::Meme,
        ConfidenceScore::new(90),
        item_2.byte_size,
    )
    .unwrap();

    let executor = LocalFsExecutor::new(sandbox.path(), ChaffConfig::default());
    let report = execute_plan(
        &plan,
        &[item_1, item_2],
        ExecutionMode::AutoPurge,
        &executor,
    )
    .unwrap();

    assert_eq!(report.purged_count, 2);
    assert_eq!(report.trashed_count, 0);
    assert_eq!(report.bytes_reclaimed, expected_freed);
    assert!(!p1.exists() && !p2.exists());
}

#[test]
fn edge_select_diet_candidates_filters_protected_and_small_and_shrinks_oversized_png_with_max_edge() {
    let sandbox = TempSandbox::new("diet_edge");

    // Oversized 1600x1200 smooth PNG -> capped to max_edge=640 + Best PNG compression shrinks >75%
    let big_rgb = synth_smooth_sky_horizon(1600, 1200);
    let big_png_path = sandbox.path().join("DCIM/Camera/huge_photo.png");
    fs::create_dir_all(big_png_path.parent().unwrap()).unwrap();
    DynamicImage::ImageRgb8(big_rgb)
        .save_with_format(&big_png_path, ImageFormat::Png)
        .unwrap();

    let tiny_jpeg_path = sandbox.write_file(
        "DCIM/Camera/tiny.jpg",
        &encode_jpeg(&synth_smooth_sky_horizon(64, 64), 75),
    );
    let locked_big_path = sandbox.write_file(
        "DCIM/Camera/locked_big.jpg",
        &encode_jpeg(&synth_smooth_sky_horizon(1200, 900), 100),
    );

    let big_png_item = disk_media_item(&big_png_path);
    let tiny_item = disk_media_item(&tiny_jpeg_path);
    let locked_item =
        disk_media_item(&locked_big_path).with_protection_lock(ProtectionLock::UserPinned);

    let config = ChaffConfig {
        diet_min_bytes: 5_000,
        ghost_diet_max_edge: Some(640),
        ..ChaffConfig::default()
    };

    let all_items = vec![big_png_item.clone(), tiny_item, locked_item];
    let candidates = select_diet_candidates(&all_items, &config);
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].id, big_png_item.id);

    let outcome = shrink_image_atomic(&big_png_path, &config).unwrap();
    assert!(outcome.was_shrunk());
    let decoded = image::open(&big_png_path).expect("shrunk PNG must decode");
    assert_eq!(decoded.dimensions(), (640, 480));
}

#[test]
fn edge_undo_run_rejects_traversal_and_missing_manifest() {
    let sandbox = TempSandbox::new("undo_edge");
    assert!(matches!(
        undo_run(sandbox.path(), "../escape"),
        Err(ChaffError::InvalidUndoRunId(_))
    ));
    assert!(matches!(
        undo_run(sandbox.path(), "nonexistent-run"),
        Err(ChaffError::UndoManifestNotFound(_))
    ));
}

#[test]
fn wave1_diet_respects_another_writers_temp() {
    let dir = TempSandbox::new("exclusive");
    let bytes = encode_jpeg(&synth_smooth_sky_horizon(800, 600), 100);
    let path = dir.write_file("image.jpg", &bytes);
    let tmp = dir.write_file("image.jpg.chaff.tmp", b"another writer");
    assert!(shrink_image_atomic(&path, &ChaffConfig::default()).is_err());
    assert_eq!(fs::read(tmp).unwrap(), b"another writer");
    assert!(fs::read(path).unwrap() == bytes);
}

#[test]
fn wave1_diet_preserves_portrait_orientation() {
    let dir = TempSandbox::new("orientation");
    let mut bytes = encode_jpeg(&synth_smooth_sky_horizon(800, 600), 100);
    let app1 = b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    bytes.splice(2..2, app1.iter().copied());
    let path = dir.write_file("portrait.jpg", &bytes);
    assert!(
        shrink_image_atomic(&path, &ChaffConfig::default())
            .unwrap()
            .was_shrunk()
    );
    let mut decoder = image::ImageReader::open(path)
        .unwrap()
        .into_decoder()
        .unwrap();
    let orientation = image::ImageDecoder::orientation(&mut decoder).unwrap();
    let mut image = DynamicImage::from_decoder(decoder).unwrap();
    image.apply_orientation(orientation);
    assert_eq!(image.dimensions(), (600, 800));
}

#[test]
fn wave1_diet_skips_animation() {
    let dir = TempSandbox::new("animated");
    let mut still = std::io::Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(synth_smooth_sky_horizon(32, 32))
        .write_to(&mut still, ImageFormat::WebP)
        .unwrap();
    let mut bytes =
        b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x02\0\0\0\x1f\0\0\x1f\0\0ANIM\x06\0\0\0\0\0\0\0\0\0"
            .to_vec();
    let payload = &still.get_ref()[12..];
    for _ in 0..3 {
        bytes.extend_from_slice(b"ANMF");
        bytes.extend_from_slice(&(16 + payload.len() as u32).to_le_bytes());
        bytes.extend_from_slice(b"\0\0\0\0\0\0\x1f\0\0\x1f\0\0\x64\0\0\0");
        bytes.extend_from_slice(payload);
    }
    let len = bytes.len() as u32 - 8;
    bytes[4..8].copy_from_slice(&len.to_le_bytes());
    assert!(image::load_from_memory(&bytes).is_ok());
    for (name, data) in [
        ("animated.webp", bytes.as_slice()),
        ("image.gif", b"GIF89a".as_slice()),
    ] {
        let path = dir.write_file(name, data);
        assert!(
            !shrink_image_atomic(&path, &ChaffConfig::default())
                .unwrap()
                .was_shrunk()
        );
        assert!(fs::read(path).unwrap() == data);
    }
}

#[test]
fn wave1_manifest_failure_prevents_first_move() {
    let dir = TempSandbox::new("wal");
    let path = dir.write_file("a.jpg", &encode_jpeg(&synth_smooth_sky_horizon(64, 64), 90));
    let item = disk_media_item(&path);
    let mut plan = ActionPlan::new("run", 100).unwrap();
    plan.try_add_action(
        &item,
        ActionKind::AutoTrash,
        ClutterKind::PocketDark,
        ConfidenceScore::MAX,
        item.byte_size,
    )
    .unwrap();
    fs::create_dir_all(dir.path().join(".chaff-trash/run/manifest.json")).unwrap();
    let exec = LocalFsExecutor::new(dir.path(), ChaffConfig::default());
    assert!(execute_plan(&plan, &[item], ExecutionMode::StageToTrash, &exec).is_err());
    assert!(path.exists());
}

#[test]
fn wave1_undo_recovers_partial_staging() {
    let dir = TempSandbox::new("partial");
    let exec = LocalFsExecutor::new(dir.path(), ChaffConfig::default());
    let mut entries = Vec::new();
    for name in ["a.jpg", "b.jpg"] {
        let path = dir.write_file(name, &encode_jpeg(&synth_smooth_sky_horizon(64, 64), 90));
        let item = disk_media_item(&path);
        entries.push(UndoEntry {
            media_id: item.id,
            original_path: path,
            staged_relative_path: name.into(),
            blake3_hash: item.blake3_hash,
            byte_size: item.byte_size,
            modified_at_unix_secs: item.modified_at_unix_secs,
        });
    }
    exec.write_undo_manifest(&UndoManifest {
        run_id: "partial".into(),
        created_at_unix_secs: 10,
        entries,
    })
    .unwrap();
    fs::rename(
        dir.path().join("a.jpg"),
        dir.path().join(".chaff-trash/partial/a.jpg"),
    )
    .unwrap();
    assert_eq!(exec.undo("partial").unwrap().restored_count, 1);
    assert_eq!(
        fs::read(dir.path().join("a.jpg")).unwrap(),
        fs::read(dir.path().join("b.jpg")).unwrap()
    );
}
