# Chaff — Acceptance Test Specification (`ACCEPTANCE_TESTS.md`)

Every requirement ID (`REQ-*`) in [`SPEC.md`](./SPEC.md) maps **1-to-1** to an exact Rust acceptance test function name.

- **Zero binary fixtures in VCS**: All 26 tests generate deterministic synthetic images (`JPEG`, `PNG`, `WebP`, plus synthetic TIFF/EXIF byte segments where optical metadata is tested) procedurally in pure Rust at test runtime inside isolated temporary directories (`std::env::temp_dir()` unique per-test run folder).
- **Execution command**:
  ```powershell
  cargo +stable-x86_64-pc-windows-gnu test --workspace
  ```

---

## 1. 1-to-1 Requirement Traceability Matrix

| Requirement ID | Exact Rust Test Function Name | Target Suite |
| :--- | :--- | :--- |
| `REQ-ARCH-001` | `req_arch_001_offline_zero_network_crates_in_lockfile_and_scan` | `crates/chaff-core/tests/acceptance_arch.rs` |
| `REQ-ARCH-002` | `req_arch_002_pure_rust_no_c_sys_or_walkdir_std_fs_traversal` | `crates/chaff-core/tests/acceptance_arch.rs` |
| `REQ-ARCH-003` | `req_arch_003_streaming_downscale_drops_full_frame_buffers` | `crates/chaff-core/tests/acceptance_arch.rs` |
| `REQ-ARCH-004` | `req_arch_004_injectable_media_action_executor_mock_boundary` | `crates/chaff-core/tests/acceptance_arch.rs` |
| `REQ-TYPE-001` | `req_type_001_media_item_folder_origin_and_camera_exif_roundtrip` | `crates/chaff-core/tests/acceptance_types.rs` |
| `REQ-TYPE-002` | `req_type_002_confidence_score_enforces_0_to_100_bounds` | `crates/chaff-core/tests/acceptance_types.rs` |
| `REQ-TYPE-003` | `req_type_003_perceptual_hash_64bit_dhash_phash_hamming` | `crates/chaff-core/tests/acceptance_types.rs` |
| `REQ-TYPE-004` | `req_type_004_protection_lock_blocks_destructive_planning` | `crates/chaff-core/tests/acceptance_types.rs` |
| `REQ-TYPE-005` | `req_type_005_action_plan_execution_report_undo_manifest_serde` | `crates/chaff-core/tests/acceptance_types.rs` |
| `REQ-DUP-001` | `req_dup_001_blake3_exact_duplicate_prefers_camera_over_whatsapp` | `crates/chaff-core/tests/acceptance_dup.rs` |
| `REQ-DUP-002` | `req_dup_002_bktree_popcnt_clusters_recompressed_near_duplicates` | `crates/chaff-core/tests/acceptance_dup.rs` |
| `REQ-DUP-003` | `req_dup_003_burst_best_shot_judge_elects_sharpest_well_exposed_frame` | `crates/chaff-core/tests/acceptance_dup.rs` |
| `REQ-BLUR-001` | `req_blur_001_pocket_dark_detected_while_starry_night_preserved` | `crates/chaff-core/tests/acceptance_quality.rs` |
| `REQ-BLUR-002` | `req_blur_002_overexposed_flash_blowout_detected` | `crates/chaff-core/tests/acceptance_quality.rs` |
| `REQ-BLUR-003` | `req_blur_003_blurry_camera_shot_detected_while_bokeh_subject_preserved` | `crates/chaff-core/tests/acceptance_quality.rs` |
| `REQ-SHOT-001` | `req_shot_001_screenshot_classified_vs_real_camera_photo` | `crates/chaff-core/tests/acceptance_quality.rs` |
| `REQ-SHOT-002` | `req_shot_002_screenshot_ttl_24h_retains_fresh_trashes_expired` | `crates/chaff-core/tests/acceptance_quality.rs` |
| `REQ-MEME-001` | `req_meme_001_multisignal_meme_score_flags_captioned_forwarded_meme` | `crates/chaff-core/tests/acceptance_meme.rs` |
| `REQ-MEME-002` | `req_meme_002_face_detector_applies_face_shield_to_whatsapp_family_photo` | `crates/chaff-core/tests/acceptance_meme.rs` |
| `REQ-MEME-003` | `req_meme_003_meme_policy_stages_by_default_and_autopurges_only_unlocked` | `crates/chaff-core/tests/acceptance_meme.rs` |
| `REQ-DIET-001` | `req_diet_001_ghost_diet_reencodes_oversized_keeper_photo` | `crates/chaff-core/tests/acceptance_diet.rs` |
| `REQ-DIET-002` | `req_diet_002_ghost_diet_aborts_when_savings_below_25_percent` | `crates/chaff-core/tests/acceptance_diet.rs` |
| `REQ-DIET-003` | `req_diet_003_ghost_diet_uses_atomic_chaff_tmp_and_cleans_up_on_failure` | `crates/chaff-core/tests/acceptance_diet.rs` |
| `REQ-DEL-001` | `req_del_001_dry_run_produces_report_with_zero_filesystem_mutations` | `crates/chaff-cli/tests/acceptance_del.rs` |
| `REQ-DEL-002` | `req_del_002_stage_to_trash_writes_manifest_and_undo_restores_exact_bytes` | `crates/chaff-cli/tests/acceptance_del.rs` |
| `REQ-DEL-003` | `req_del_003_autopurge_rejects_protected_item_with_violation_error` | `crates/chaff-cli/tests/acceptance_del.rs` |

---

## 2. Procedural Synthetic Image Generators (Shared Test Harness)

Tests build synthetic images deterministically in memory using `image::RgbImage` (zero external files):
1. **`synth_checkerboard(w, h, cell_px, lo, hi)`**: High-frequency alternating RGB blocks yielding high Laplacian variance and deterministic `dHash`/`pHash`.
2. **`synth_box_blur(img, radius)`**: Pure-Rust separable box-blur pass attenuating high-frequency edges to simulate camera motion/defocus blur.
3. **`synth_center_sharp_bokeh(w, h)`**: Smooth radial gradient background (`radius=8` blurred) with a crisp `1px`/`2px` high-contrast checkerboard target inside the central `40% x 40%` region.
4. **`synth_pocket_dark(w, h)`**: Deterministic LCG noise in RGB `[2..=11]` (`mean_luma ~ 6.5`, `p99_luma <= 12`).
5. **`synth_starry_night(w, h)`**: Dark sky base `[4..=10]` seeded with `2%` bright point stars/streetlights at RGB `[245, 248, 255]` (`p99_luma >= 245`).
6. **`synth_flash_blowout(w, h)`**: `88%` of pixels saturated in `[250..=255]` with faint low-contrast `[235..=244]` wash in corners.
7. **`synth_ui_screenshot(w, h)`**: `1080x2400` PNG without EXIF containing solid `#F8F9FA` status/app bars, crisp `#1F2937` horizontal dividers, and pixel-grid glyph boxes.
8. **`synth_captioned_meme(w, h)`**: `800x800` JPEG without EXIF, top `18%` and bottom `18%` solid white (`#FFFFFF`) caption bands stamped with high-contrast black (`#000000`) stroke glyph rectangles, and a 6-color flat posterized center panel.
9. **`synth_jpeg_with_camera_exif(img, quality, make, model, iso, f_num_tenths, timestamp)`**: Encodes `img` to JPEG and splices a valid minimal `APP1` (`Exif\0\0` + little-endian TIFF IFD0/ExifIFD) header readable by `kamadak-exif`.

---

## 3. Detailed Acceptance Test Specifications

### Architecture Suite (`crates/chaff-core/tests/acceptance_arch.rs`)

#### `REQ-ARCH-001` -> `req_arch_001_offline_zero_network_crates_in_lockfile_and_scan`
- **Synthetic Fixture**: Generate 3 `256x256` `synth_checkerboard` JPEGs in a temp gallery.
- **Verification**:
  1. Parse workspace `Cargo.lock` and assert zero forbidden network/TLS/HTTP packages exist (`reqwest`, `ureq`, `hyper`, `tokio`, `mio`, `curl`, `rustls`, `openssl-sys`, `winhttp`, `schannel`).
  2. Run a full gallery scan + plan over the synthetic JPEGs and assert deterministic offline completion.

#### `REQ-ARCH-002` -> `req_arch_002_pure_rust_no_c_sys_or_walkdir_std_fs_traversal`
- **Synthetic Fixture**: Nested directory tree (`DCIM/Camera/2026/12/`, `WhatsApp Images/Sent/`) populated with 6 synthetic PNG/JPEG/WebP images plus non-image `.txt` files that must be ignored.
- **Verification**:
  1. Assert workspace `Cargo.toml` and `Cargo.lock` contain zero `walkdir`, `windows-sys`, `winapi`, `cmake`, or `-sys` C-FFI crates, and confirm `blake3` is configured with `default-features = false, features = ["std", "pure"]` (producing zero compiled C/ASM `.o`/`.a`/`.lib` artifacts in `target/`).
  2. Traverse the nested tree using `chaff-core`'s `std::fs::read_dir` scanner and assert all 6 synthetic media files are discovered in deterministic order while `.txt` files are skipped.

#### `REQ-ARCH-003` -> `req_arch_003_streaming_downscale_drops_full_frame_buffers`
- **Synthetic Fixture**: Generate 12 `2048x1536` synthetic gradient+checkerboard JPEGs (`~12 MiB` raw RGB uncompressed each, `~144 MiB` if all retained simultaneously).
- **Verification**:
  1. Scan all 12 images through the bounded decode + `fast_image_resize` pipeline using an instrumented preview hook / buffer size assertion.
  2. Assert every working preview buffer passed to signal analyzers is downscaled to `<= 256x256` (`<= 196 KiB` RGB / `<= 64 KiB` Luma) and resulting `MediaItem` structs hold zero pixel buffers.

#### `REQ-ARCH-004` -> `req_arch_004_injectable_media_action_executor_mock_boundary`
- **Synthetic Fixture**: Two identical `320x240` `synth_checkerboard` JPEGs (`DCIM/Camera/a.jpg` and `WhatsApp Images/b.jpg`).
- **Verification**:
  1. Implement an in-memory `MockAndroidMediaStoreExecutor` implementing `MediaActionExecutor` that records incoming `ActionPlan` items instead of touching `std::fs`.
  2. Pass the planned duplicate removal into `MockAndroidMediaStoreExecutor::execute` and assert the mock receives `b.jpg` for trashing while both files on disk remain untouched.

---

### Domain Types Suite (`crates/chaff-core/tests/acceptance_types.rs`)

#### `REQ-TYPE-001` -> `req_type_001_media_item_folder_origin_and_camera_exif_roundtrip`
- **Synthetic Fixture**: Generate a `640x480` `synth_jpeg_with_camera_exif` (`Make="Pixel"`, `Model="Pixel 9"`, `ISO=100`, `FNumber=1.7`) under `DCIM/Camera/IMG_001.jpg` and an EXIF-stripped JPEG under `WhatsApp Images/IMG-WA0001.jpg`.
- **Verification**:
  1. Scan both files into `MediaItem` records.
  2. Assert `FolderOrigin::Camera` vs `FolderOrigin::WhatsApp`, verify `CameraExif::has_optical_signature()` is `true` for `IMG_001.jpg` and `false` for `IMG-WA0001.jpg`, and verify `FolderOrigin::Camera` ranks strictly higher than `FolderOrigin::WhatsApp`.

#### `REQ-TYPE-002` -> `req_type_002_confidence_score_enforces_0_to_100_bounds`
- **Synthetic Fixture**: Score a synthetic `synth_pocket_dark(256, 256)` PNG to obtain a live `ConfidenceScore`, plus direct boundary inputs `0`, `100`, `101`, and `255`.
- **Verification**:
  1. Assert `ConfidenceScore::try_new(0)` and `try_new(100)` succeed, while `try_new(101)` and `try_new(255)` return `Err(ChaffError::InvalidConfidenceScore(_))`.
  2. Assert `serde_json::from_str::<ConfidenceScore>("101")` fails deserialization, and the live synthetic image score lies within `0..=100`.

#### `REQ-TYPE-003` -> `req_type_003_perceptual_hash_64bit_dhash_phash_hamming`
- **Synthetic Fixture**: Generate Image A (`512x512` asymmetric diagonal gradient + quadrant pattern), Image B (Image A resized to `256x256` and JPEG-recompressed at Q=70), and Image C (horizontally inverted orthogonal checkerboard).
- **Verification**:
  1. Compute `PerceptualHash { dhash: u64, phash: u64 }` for A, B, and C.
  2. Assert `hash_a.dhash_distance(&hash_b) <= 4` and `hash_a.phash_distance(&hash_b) <= 6`, while `hash_a.dhash_distance(&hash_c) >= 24`.

#### `REQ-TYPE-004` -> `req_type_004_protection_lock_blocks_destructive_planning`
- **Synthetic Fixture**: Four synthetic defective/duplicate `256x256` pocket-dark PNGs, each tagged with one `ProtectionLock` variant (`FaceShieldProtected`, `UserPinned`, `CanonicalOriginal`, `BurstWinner`).
- **Verification**:
  1. Run `Planner` over the four locked items.
  2. Assert `item.is_protected()` is `true` for all four and **zero** destructive (`Trash*` / `Purge*`) actions are emitted in `ActionPlan`.

#### `REQ-TYPE-005` -> `req_type_005_action_plan_execution_report_undo_manifest_serde`
- **Synthetic Fixture**: Pair of identical `256x256` synthetic WebP images producing an `ActionPlan`, `ExecutionReport`, and `UndoManifest`.
- **Verification**:
  1. Serialize `ActionPlan`, `ExecutionReport`, and `UndoManifest` to JSON via `serde_json::to_string_pretty` and deserialize back.
  2. Assert full structural equality (`PartialEq`) across round-tripped structs, including `blake3_hash`, `ConfidenceScore`, and `MediaId`.

---

### Duplicate & Burst Suite (`crates/chaff-core/tests/acceptance_dup.rs`)

#### `REQ-DUP-001` -> `req_dup_001_blake3_exact_duplicate_prefers_camera_over_whatsapp`
- **Synthetic Fixture**: Generate one `640x480` synthetic landscape RGB JPEG byte buffer and write identical bytes to `WhatsApp Images/IMG-20261229-WA001.jpg`, `Downloads/copy.jpg`, and `DCIM/Camera/PXL_20261229.jpg`.
- **Verification**:
  1. Run exact-duplicate detection.
  2. Assert all three share the same 32-byte `blake3` digest, `DCIM/Camera/PXL_20261229.jpg` receives `ProtectionLock::CanonicalOriginal`, and both `WhatsApp` and `Downloads` copies are scheduled for `TrashDuplicate` with `ConfidenceScore(100)`.

#### `REQ-DUP-002` -> `req_dup_002_bktree_popcnt_clusters_recompressed_near_duplicates`
- **Synthetic Fixture**:
  - Original: `1200x900` synthetic multi-frequency cosine + geometric scene encoded at JPEG Q=95 in `DCIM/Camera/orig.jpg`.
  - Transcoded copy: Downscaled via `fast_image_resize` to `800x600` and re-encoded at JPEG Q=60 without EXIF in `WhatsApp Images/wa_recompressed.jpg`.
  - Distinct control: `1200x900` orthogonal concentric ring scene in `DCIM/Camera/distinct.jpg`.
- **Verification**:
  1. Index all three in the `PerceptualHash` BK-Tree and run near-duplicate clustering.
  2. Assert `orig.jpg` and `wa_recompressed.jpg` cluster together with `orig.jpg` elected as `CanonicalOriginal` and `wa_recompressed.jpg` marked `TrashDuplicate`, while `distinct.jpg` forms a singleton cluster (`Keep`).

#### `REQ-DUP-003` -> `req_dup_003_burst_best_shot_judge_elects_sharpest_well_exposed_frame`
- **Synthetic Fixture**: Three `1024x768` synthetic camera burst JPEGs with optical `CameraExif` timestamps `T+0s`, `T+1s`, `T+2s` of the same scene:
  - `burst_1_blurry.jpg`: `synth_box_blur(..., radius=6)` (motion blur).
  - `burst_2_underexposed.jpg`: Sharp scene with pixel intensities scaled by `0.22` (dark exposure).
  - `burst_3_sharp_balanced.jpg`: Unblurred high-frequency center subject with balanced mid-tone luminance (`mean_luma ~ 128`).
- **Verification**:
  1. Run the Burst "Best-Shot" Judge.
  2. Assert `burst_3_sharp_balanced.jpg` scores highest, receives `ProtectionLock::BurstWinner`, and `burst_1_blurry.jpg` + `burst_2_underexposed.jpg` are scheduled for `TrashBurstInferior`.

---

### Defect & Screenshot Suite (`crates/chaff-core/tests/acceptance_quality.rs`)

#### `REQ-BLUR-001` -> `req_blur_001_pocket_dark_detected_while_starry_night_preserved`
- **Synthetic Fixture**: `pocket.jpg` generated via `synth_pocket_dark(640, 480)` and `night_sky.jpg` generated via `synth_starry_night(640, 480)`.
- **Verification**:
  1. Plan gallery over both files.
  2. Assert `pocket.jpg` is scheduled for `TrashDefect(DefectKind::PocketDark)`, whereas `night_sky.jpg` (high `p99_luma` point highlights) is retained (`Keep`).

#### `REQ-BLUR-002` -> `req_blur_002_overexposed_flash_blowout_detected`
- **Synthetic Fixture**: `flash_misfire.jpg` generated via `synth_flash_blowout(640, 480)` vs `normal_photo.jpg` (`synth_checkerboard` with mid-tone contrast).
- **Verification**:
  1. Plan gallery over both files.
  2. Assert `flash_misfire.jpg` (`>= 80%` clipped pixels + collapsed edge variance) is scheduled for `TrashDefect(DefectKind::Overexposed)` and `normal_photo.jpg` is retained.

#### `REQ-BLUR-003` -> `req_blur_003_blurry_camera_shot_detected_while_bokeh_subject_preserved`
- **Synthetic Fixture**: Two `800x600` JPEGs with optical `CameraExif` in `DCIM/Camera/`:
  - `shaky_blur.jpg`: Full-frame `synth_box_blur(..., radius=7)`.
  - `portrait_bokeh.jpg`: `synth_center_sharp_bokeh(800, 600)` (blurred background, razor-sharp center subject).
- **Verification**:
  1. Plan gallery over both files.
  2. Assert `shaky_blur.jpg` fails both global and center-crop Laplacian thresholds (`TrashDefect(DefectKind::Blurry)`), while `portrait_bokeh.jpg` passes center-crop sharpness and is retained (`Keep`).

#### `REQ-SHOT-001` -> `req_shot_001_screenshot_classified_vs_real_camera_photo`
- **Synthetic Fixture**:
  - `Screenshots/Screenshot_20261229-120000.png`: `synth_ui_screenshot(1080, 2400)` without EXIF.
  - `DCIM/Camera/IMG_20261229.jpg`: `synth_jpeg_with_camera_exif` natural gradient+texture photo.
- **Verification**:
  1. Scan both assets.
  2. Assert `Screenshot_20261229-120000.png` is classified as a screenshot (`is_screenshot == true`) and `IMG_20261229.jpg` is classified as a camera photo (`is_screenshot == false`).

#### `REQ-SHOT-002` -> `req_shot_002_screenshot_ttl_24h_retains_fresh_trashes_expired`
- **Synthetic Fixture**: Two `synth_ui_screenshot(540, 1200)` PNGs in `Screenshots/` with `now_unix_secs = 1_800_000_000`:
  - `Screenshot_fresh.png` with mtime `now - 6 * 3600` (`6h` old).
  - `Screenshot_stale.png` with mtime `now - 30 * 3600` (`30h` old, exceeding default `24h` TTL).
- **Verification**:
  1. Run planner with default `24h` (`86_400s`) Screenshot TTL at `now_unix_secs`.
  2. Assert `Screenshot_fresh.png` is `Keep` and `Screenshot_stale.png` is scheduled for `TrashExpiredScreenshot`.

---

### Meme & Face Shield Suite (`crates/chaff-core/tests/acceptance_meme.rs`)

#### `REQ-MEME-001` -> `req_meme_001_multisignal_meme_score_flags_captioned_forwarded_meme`
- **Synthetic Fixture**:
  - Write `synth_captioned_meme(800, 800)` (no EXIF, white top/bottom caption bars with black glyph edges, 6-color synthetic palette) to `WhatsApp Images/IMG-WA0099.jpg` and a near-duplicate copy to `Telegram/meme_fwd.jpg` (triggering repeated-forward boost).
  - Write `synth_jpeg_with_camera_exif` continuous-tone landscape to `DCIM/Camera/vacation.jpg`.
- **Verification**:
  1. Compute `MemeScore` across the gallery.
  2. Assert the forwarded WhatsApp/Telegram meme scores `>= 80` (`ConfidenceScore` within `0..=100`) and is flagged as a meme, while `vacation.jpg` scores `<= 20`.

#### `REQ-MEME-002` -> `req_meme_002_face_detector_applies_face_shield_to_whatsapp_family_photo`
- **Synthetic Fixture**:
  - `WhatsApp Images/family_dinner.jpg`: EXIF-stripped `800x800` synthetic portrait containing a distinct skin-tone oval / fiducial marker recognized by an injected deterministic `TestFaceDetector` (`face_count: 2, max_confidence: ConfidenceScore(92)`), even with a top white banner that would otherwise push `MemeScore >= 70`.
  - `WhatsApp Images/pure_meme.jpg`: `synth_captioned_meme(800, 800)` where `TestFaceDetector` returns `face_count: 0`.
- **Verification**:
  1. Scan and plan with `TestFaceDetector` injected (testing both `StageToTrash` and `AutoPurge` meme policies).
  2. Assert `family_dinner.jpg` receives `ProtectionLock::FaceShieldProtected` and is **NEVER** scheduled for deletion, whereas `pure_meme.jpg` is scheduled as meme chaff.

#### `REQ-MEME-003` -> `req_meme_003_meme_policy_stages_by_default_and_autopurges_only_unlocked`
- **Synthetic Fixture**: Two unlocked `synth_captioned_meme(800, 800)` files (`WhatsApp Images/meme_a.jpg`, `WhatsApp Images/meme_b.jpg`) and one `FaceShieldProtected` WhatsApp photo (`WhatsApp Images/family.jpg`).
- **Verification**:
  1. Run with default meme policy -> assert `meme_a.jpg` and `meme_b.jpg` emit `ActionKind::TrashMeme` and stage reversibly to `.chaff-trash/<run-id>/`.
  2. Restore/re-run with explicit `MemePolicy::AutoPurge` + `DeletionMode::AutoPurge` -> assert `meme_a.jpg` and `meme_b.jpg` are permanently unlinked (`PurgeMeme`), while `family.jpg` (`FaceShieldProtected`) survives untouched on disk.

---

### Ghost Diet Suite (`crates/chaff-core/tests/acceptance_diet.rs`)

#### `REQ-DIET-001` -> `req_diet_001_ghost_diet_reencodes_oversized_keeper_photo`
- **Synthetic Fixture**: Generate a `2400x1800` smooth synthetic sky-and-horizon RGB image encoded as an uncompressed/low-compression Q=100 JPEG (`> 1.6 MiB`) in `DCIM/Camera/heavy_keeper.jpg` with a known modification timestamp.
- **Verification**:
  1. Plan and execute `GhostDiet` (Q=80).
  2. Assert `heavy_keeper.jpg` shrinks by `>= 50%`, decodes cleanly via `image::open` with expected dimensions, and preserves its original modification timestamp.

#### `REQ-DIET-002` -> `req_diet_002_ghost_diet_aborts_when_savings_below_25_percent`
- **Synthetic Fixture**: Generate a high-entropy `1024x1024` pseudo-random LCG noise image already encoded at JPEG Q=72 in `DCIM/Camera/already_compact.jpg` (where Q=80 re-encode is larger or saves `< 25%`), recording its exact pre-run `blake3` digest.
- **Verification**:
  1. Attempt `GhostDiet` execution with `diet_min_bytes` lowered below the fixture's size.
  2. Assert the `>= 25%` gate triggers `DietSkippedInsufficientSavings`, no `.chaff.tmp` remains, and `already_compact.jpg`'s `blake3` digest on disk is **100% identical** to before execution.

#### `REQ-DIET-003` -> `req_diet_003_ghost_diet_uses_atomic_chaff_tmp_and_cleans_up_on_failure`
- **Synthetic Fixture**:
  - Case A (success): Oversized Q=100 synthetic gradient `DCIM/Camera/atomic_ok.jpg`.
  - Case B (simulated encode/IO fault): Valid synthetic `DCIM/Camera/atomic_fail.jpg` paired with a fault-injected Ghost Diet hook failing mid-write after creating `atomic_fail.jpg.chaff.tmp`.
- **Verification**:
  1. Verify temp path naming `<filename>.chaff.tmp` during write and atomic rename on Case A.
  2. On Case B failure, assert `atomic_fail.jpg.chaff.tmp` is cleaned up (`!tmp_path.exists()`) and `atomic_fail.jpg` retains its exact original `blake3` bytes.

---

### Two-Phase Deletion & Undo Suite (`crates/chaff-cli/tests/acceptance_del.rs`)

#### `REQ-DEL-001` -> `req_del_001_dry_run_produces_report_with_zero_filesystem_mutations`
- **Synthetic Fixture**: Temp gallery containing an exact duplicate (`Camera/a.jpg` + `WhatsApp Images/a_dup.jpg`), a `synth_pocket_dark` shot (`Camera/dark.jpg`), and an expired `synth_ui_screenshot` (`Screenshots/old.png`). Snapshot every file's path, size, mtime, and `blake3` digest.
- **Verification**:
  1. Run `plan_gallery` followed by `FsMediaActionExecutor::execute(&plan, DeletionMode::DryRun)`.
  2. Assert `ExecutionReport` accurately reports `3` planned removals and exact projected `bytes_reclaimed > 0`, `.chaff-trash` does **not** exist, and every file's path, mtime, and `blake3` digest matches the pre-run snapshot.

#### `REQ-DEL-002` -> `req_del_002_stage_to_trash_writes_manifest_and_undo_restores_exact_bytes`
- **Synthetic Fixture**: Same 4-image synthetic gallery as `REQ-DEL-001`, recording pre-run `blake3` digests for all files.
- **Verification**:
  1. Execute `DeletionMode::StageToTrash` -> assert `a_dup.jpg`, `dark.jpg`, and `old.png` are moved out of their original folders into `.chaff-trash/<run-id>/`, `Camera/a.jpg` remains in place, and `.chaff-trash/<run-id>/manifest.json` deserializes cleanly as `UndoManifest`.
  2. Execute `FsMediaActionExecutor::undo(&trash_root, &report.run_id)` -> assert all 3 trashed files are restored to their exact original paths with identical `blake3` digests and `.chaff-trash/<run-id>/` is removed.

#### `REQ-DEL-003` -> `req_del_003_autopurge_rejects_protected_item_with_violation_error`
- **Synthetic Fixture**: Generate a synthetic family photo `WhatsApp Images/protected_family.jpg` carrying `ProtectionLock::FaceShieldProtected` (recording its `blake3` digest) alongside an unlocked meme `WhatsApp Images/unlocked_meme.jpg`.
- **Verification**:
  1. Construct a tampered `ActionPlan` that forcibly schedules `ActionKind::PurgeMeme` against `protected_family.jpg` (`ProtectionLock::FaceShieldProtected`).
  2. Invoke `FsMediaActionExecutor::execute(&tampered_plan, DeletionMode::AutoPurge)`.
  3. Assert execution returns `Err(ChaffError::ProtectedItemViolation { .. })` and `WhatsApp Images/protected_family.jpg` still exists on disk with its exact original `blake3` digest.
