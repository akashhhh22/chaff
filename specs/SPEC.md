# Chaff — Technical Specification (`SPEC.md`)

> **"Separate your memories from the chaff."**
> Ultra-lightweight, 100% offline, pure-Rust photo, meme, screenshot, and WhatsApp gallery cleaner.

---

## 1. Scope & Workspace Overview

Chaff analyzes local photo and messaging media directories, identifies disposable clutter (exact/near duplicates, inferior burst frames, pocket-dark/overexposed/blurry misfires, expired screenshots, and forwarded memes), compacts oversized keepers in place ("Ghost Diet"), and executes reversible or opt-in destructive cleanup behind strict safety locks (`ProtectionLock`).

### Crate Layout & Allowed Dependencies
- **Toolchain & Edition**: Rust `edition = "2024"`, built and verified with `cargo +stable-x86_64-pc-windows-gnu`.
- **Release Profile**: `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `strip = true`, `panic = "abort"`. Android JNI uses `release-android`, which inherits these settings and overrides `panic = "unwind"` to support panic interception.
- **`crates/chaff-core`** (strictly limited to):
  - `blake3 = { version = "1", default-features = false, features = ["std", "pure"] }`
  - `fast_image_resize = "6"`
  - `image = { version = "0.25", default-features = false, features = ["jpeg", "png", "webp"] }`
  - `kamadak-exif = "0.6"`
  - `rayon = "1"`
  - `serde = { version = "1", features = ["derive"] }`
  - `thiserror = "2"`
- **`crates/chaff-cli`**:
  - `chaff-core` (workspace path dependency)
  - `serde_json = "1"`

---

## 2. Architecture Requirements (`REQ-ARCH-*`)

### `REQ-ARCH-001` — Zero Network Footprint
Chaff MUST operate 100% offline. Neither `chaff-core` nor `chaff-cli` (nor any transitive dependency in `Cargo.lock`) may link HTTP, TLS, DNS, socket-client, analytics, or telemetry crates, and runtime execution MUST perform zero network I/O (`std::net` connections, sockets, or remote calls are forbidden).

### `REQ-ARCH-002` — Pure Rust & Zero C/C++ Build Dependencies
The entire workspace MUST compile as 100% pure Rust without C/C++ compilers, assembly toolchains, `cc`/`cmake` build scripts, `-sys` FFI wrappers, or `dlltool.exe` on `x86_64-pc-windows-gnu`.
- `blake3` MUST keep `default-features = false` with `features = ["std", "pure"]` so no C/ASM build script runs.
- Recursive directory discovery MUST be implemented directly over `std::fs::read_dir` with explicit cycle/symlink guards (avoiding `walkdir` and `windows-sys`).

### `REQ-ARCH-003` — Streaming Memory-Bounded Decode
Scanning and signal extraction MUST keep per-worker heap memory bounded regardless of gallery file count:
1. Metadata (`std::fs::Metadata`), byte size, and EXIF headers (`kamadak-exif` over `BufReader`) are inspected prior to full pixel decoding.
2. When pixel analysis is required, a decoded frame is immediately downscaled via `fast_image_resize` into compact working buffers (e.g., `<= 256x256` luminance/RGB preview for sharpness, exposure, caption-bar, and perceptual hashing) and the full-resolution decoded buffer is dropped before processing the next file.
3. `rayon` worker threads retain only compact `MediaItem` summaries (`< 1 KiB` per item), never full-resolution pixel arrays across files.

### `REQ-ARCH-004` — Injectable `MediaActionExecutor` Trait Boundary
`chaff-core` MUST isolate planning/scoring from OS storage mutations via an injectable `MediaActionExecutor` trait:
```rust
pub trait MediaActionExecutor: Send + Sync {
    fn prepare_trash(&self, run_id: &str, index: usize, item: &MediaItem) -> Result<UndoEntry, ChaffError>;
    fn write_undo_manifest(&self, manifest: &UndoManifest) -> Result<PathBuf, ChaffError>;
    fn stage_to_trash(&self, run_id: &str, entry: &UndoEntry) -> Result<(), ChaffError>;
    fn purge_item(&self, item: &MediaItem) -> Result<u64, ChaffError>;
    fn shrink_item(&self, item: &MediaItem) -> Result<DietOutcome, ChaffError>;
}
```
- In `chaff-cli`, `execute_plan`, `LocalFsExecutor` and `undo_run` implement dry-run reporting, `.chaff-trash/<run-id>/` staging with JSON manifest undo, atomic `.chaff.tmp` Ghost Diet replacement, and explicit `AutoPurge`.
- The Android host consumes the mapped plan and review groups over JNI and requests user confirmation through `MediaStore.createTrashRequest()` or `MediaStore.createWriteRequest()`.

---

## 3. Domain Type Requirements (`REQ-TYPE-*`)

### `REQ-TYPE-001` — Core Identity, Asset & Origin Types (`MediaId`, `MediaItem`, `FolderOrigin`, `CameraExif`)
`chaff-core` MUST define serializable (`serde::Serialize`, `serde::Deserialize`) domain types:
- **`MediaId(pub u64)`** (or deterministic 64-bit hash of normalized path + size): Strongly typed, `Copy + Eq + Ord + Hash` identifier for an asset within a scan/plan.
- **`FolderOrigin`**: Enum classifying source directory semantics from path components:
  - `Camera` (`DCIM/Camera`, `Camera`)
  - `Screenshots` (`Screenshots`, `DCIM/Screenshots`, or `Screenshot_*` filename prefix)
  - `WhatsApp` (`WhatsApp Images`, `Android/media/com.whatsapp/...`)
  - `Telegram` (`Telegram`, `Telegram Images`, `Android/media/org.telegram.messenger/...`). Match this package before the generic Messenger substring in social classification.
  - `Downloads` (`Download`, `Downloads`)
  - `Other` (any unclassified directory)
  - Defines deterministic survivorship priority: `Camera > Other > Downloads > Telegram > WhatsApp`.
- **`CameraExif`**: Optional optical/capture metadata extracted via `kamadak-exif`:
  - `make: Option<String>`, `model: Option<String>`, `captured_at_unix_secs: Option<u64>`, `exposure_time_num_den: Option<(u32, u32)>`, `f_number_tenths: Option<u16>`, `iso: Option<u32>`, `flash_fired: Option<bool>`, `orientation: Option<u16>`.
  - `CameraExif::has_optical_signature(&self) -> bool` returns `true` iff authentic camera optical tags (`make`/`model` plus at least one of `exposure_time`, `f_number`, or `iso`) are present.
- **`MediaItem`**: Canonical scanned asset containing `id: MediaId`, `path: PathBuf`, `byte_size: u64`, `modified_at_unix_secs: u64`, `dimensions: (u32, u32)`, `origin: FolderOrigin`, `exif: Option<CameraExif>`, `blake3_hash: [u8; 32]`, `perceptual_hash: PerceptualHash`, quality/meme metrics, and `protection_locks: Vec<ProtectionLock>`.

### `REQ-TYPE-002` — Bounded `ConfidenceScore(0..=100)`
`ConfidenceScore` MUST wrap a `u8` constrained strictly to `0..=100`:
- `ConfidenceScore::try_new(raw: u8) -> Result<Self, ChaffError>` returns `Err(ChaffError::InvalidConfidenceScore(raw))` for `raw > 100`.
- `ConfidenceScore::clamped(raw: u8) -> Self` saturates at `100`.
- Custom or validated `serde::Deserialize` MUST reject out-of-range integer inputs (`> 100`) so deserialized plans cannot violate score invariants.

### `REQ-TYPE-003` — 64-Bit `PerceptualHash` (`dHash` + `pHash`)
`PerceptualHash` MUST store dual 64-bit structural signatures:
- `dhash: u64` — Horizontal gradient difference hash computed on a `9x8` grayscale resize (`each row yields 8 bits: pixel[x] > pixel[x + 1]`).
- `phash: u64` — Discrete Cosine Transform (DCT-II) perceptual hash computed on a `32x32` grayscale resize, taking the top-left `8x8` low-frequency AC/DC block relative to the median AC coefficient.
- Provides `dhash_distance(&self, other: &Self) -> u32` and `phash_distance(&self, other: &Self) -> u32` using `(a ^ b).count_ones()`.

### `REQ-TYPE-004` — `ProtectionLock` Safety Invariant
`ProtectionLock` MUST explicitly enumerate non-destructive retention locks:
- `FaceShieldProtected` (human face detected via `FaceDetector`)
- `UserPinned` (explicit user allowlist / lock marker)
- `CameraOriginalProtected` (canonical survivor of an exact or near-duplicate cluster, regardless of origin)
- `BurstWinner` (elected sharpest/best-exposed frame of a camera burst)
- **Safety Invariant**: Any `MediaItem` with `!item.protection_locks.is_empty()` (`item.is_protected() == true`) is ineligible for `Trash*` or `Purge*` actions during planning and MUST be hard-rejected by `MediaActionExecutor` if ever targeted.

### `REQ-TYPE-005` — Workflow Contracts (`ActionPlan`, `ExecutionReport`, `UndoManifest`)
All two-phase workflow payloads MUST be serializable (`serde`) and deterministic:
- **`ActionPlan`**: Contains `run_id: String`, `created_at_unix_secs: u64`, `actions: Vec<PlannedAction>` (each holding `media_id`, `path`, `kind: ActionKind`, `confidence: ConfidenceScore`, `reason: ActionReason`, `estimated_bytes_saved: u64`), `protected_skipped: usize`, and `total_estimated_bytes_saved: u64`.
- **`ExecutionReport`**: Contains `run_id: String`, `mode: DeletionMode`, `trashed_count: usize`, `purged_count: usize`, `shrunk_count: usize`, `skipped_count: usize`, `bytes_reclaimed: u64`, `manifest_path: Option<PathBuf>`, and `item_outcomes: Vec<ItemOutcome>`.
- **`UndoManifest`**: Stored at `.chaff-trash/<run-id>/manifest.json`, containing `run_id`, `created_at_unix_secs`, and `entries: Vec<UndoEntry>` (`media_id`, `staged_relative_path`, `original_path`, `blake3_hash`, `byte_size`, `modified_at_unix_secs`).

---

## 4. Duplicate & Burst Requirements (`REQ-DUP-*`)

### `REQ-DUP-001` — Exact Duplicate Detection (`blake3`) Preferring `Camera` Over `WhatsApp`
1. Partition scanned files by `byte_size`; unique file sizes skip full-file hashing unless required downstream.
2. Stream-hash candidate files in fixed chunks (e.g., `64 KiB`) with pure-Rust `blake3`.
3. Group identical 32-byte BLAKE3 digests into exact-duplicate clusters (`len >= 2`).
4. Elect exactly one survivor per cluster (`ProtectionLock::CameraOriginalProtected`) ordered by:
   1. Highest `FolderOrigin` priority (`Camera` strictly beats `WhatsApp`, `Telegram`, and `Downloads`);
   2. Presence of `CameraExif::has_optical_signature()`;
   3. Earliest capture/modification timestamp;
   4. Lexicographically smallest canonical path (for 100% determinism).
5. Schedule only unlocked remaining cluster members for `ActionKind::TrashDuplicate` with `ConfidenceScore(100)`.

### `REQ-DUP-002` — Ultra-Strict Anchor Near-Duplicate Clustering (`dHash`/`pHash`)
Core safety invariant: **"If unsure, keep both."**
1. Sort candidate items deterministically by survivor priority (highest pixel resolution, `FolderOrigin` priority, optical `CameraExif`, largest `byte_size`, oldest timestamp, shortest path) so the canonical original acts as the cluster anchor.
2. Replace transitive `UnionFind` chaining with **anchor-based grouping**: every member of a cluster MUST directly match the cluster anchor (no `A -> B -> C` drift).
3. Two items match ONLY when ALL four strict gates hold simultaneously:
   - `dhash_distance <= 3` (`near_dup_max_dhash_distance = 3` out of 64 bits);
   - `phash_distance <= 4` (`near_dup_max_phash_distance = 4` out of 64 bits);
   - Aspect ratio match: `|ratio_a - ratio_b| <= 0.04` (`near_dup_max_aspect_delta = 0.04`);
   - Mean luminance match: `|mean_luma_a - mean_luma_b| <= 12.0` (`near_dup_max_luma_delta = 12.0`, when luminance stats are supplied).
4. Each cluster attaches `ProtectionLock::CameraOriginalProtected` to its anchor winner and marks unlocked direct matches as near-duplicates.

Every exact and near-duplicate winner MUST retain `CameraOriginalProtected` through all downstream stages, including meme-only planning and permanent purge. A meme, expired screenshot or defective frame elected as the survivor cannot be removed from the same plan.

### `REQ-DUP-003` — Burst "Best-Shot" Judge
1. **Timestamp Precedence**: Determine each frame's capture timestamp strictly in order:
   1. `EXIF DateTimeOriginal` (`CameraExif::captured_at_unix_secs`);
   2. `MediaStore DATE_TAKEN` (`MediaItem::date_taken_at_unix_secs`, epoch seconds);
   3. `DATE_MODIFIED` (`MediaItem::modified_at_unix_secs`).
2. **Bounded Clustering (No Unbounded Chaining)**: Detect camera bursts among `FolderOrigin::Camera` or optical-EXIF frames requiring BOTH:
   - **Time proximity**: adjacent gap `<= 8s` (`burst_window_secs = 8`) AND total burst span `last_ts - first_ts <= 30s` (`burst_max_span_secs = 30`); AND
   - **Dual-hash visual similarity**: `dhash_distance <= 10` (`burst_max_dhash_distance = 10`) **AND** `phash_distance <= 10` (`burst_max_phash_distance = 10`) against the burst anchor frame.
3. **Scoring Weights**: Score each frame deterministically normalized against the burst cluster maxima:
   - **Center-crop Laplacian sharpness** (weight `0.60`): variance of 3x3 discrete Laplacian `[0, 1, 0; 1, -4, 1; 0, 1, 0]` over the central 50% width x 50% height region;
   - **Exposure balance** (weight `0.25`): mid-tone histogram balance penalizing dark underexposure (`mean_luma < 55`) and highlight/shadow clipping (`luma >= 248` / `luma <= 8`);
   - **Resolution score** (weight `0.15`): normalized `width * height` relative to the highest-resolution frame in the burst.
4. **Winner & Full Group Reporting**: Assign `ProtectionLock::BurstWinner` to the top-scoring frame, emit full burst group details (suggested winner + all siblings with scores and plain-language reasons such as `"Sharpest focus · Best exposure"`), and allow interactive user winner override in the dedicated Android **Bursts** review screen (with `0` items pre-selected for deletion by default).

---

## 5. Image Defect & Screenshot Requirements (`REQ-BLUR-*`, `REQ-SHOT-*`)

### `REQ-BLUR-001` — Pocket-Dark Shot Detection
Flag accidental pocket/bag/lens-covered captures as `ActionKind::TrashDefect(DefectKind::PocketDark)` when:
- Mean grayscale luminance `mean_luma <= 15.0` (on `0..=255`), AND
- 99th-percentile luminance `p99_luma <= 38` (ensuring intentional night-sky, concert, or candlelit photos with localized bright highlights are NOT misclassified as pocket-dark shots).

### `REQ-BLUR-002` — Overexposed Flash / Blown-Out Shot Detection
Flag severe flash blowout / sensor saturation as `ActionKind::TrashDefect(DefectKind::Overexposed)` when:
- Clipped highlight pixel fraction (`luma >= 248`) is `>= 0.80` (80% of frame), AND
- Structural Laplacian edge variance is below `min_blown_edge_variance` (confirming washed-out detail loss rather than a high-contrast line-art diagram or document scan).

### `REQ-BLUR-003` — Ultra-Strict Shaky-Camera-Only Blurry Detection
Designed for zero false positives on bokeh portraits, rule-of-thirds subjects, non-Camera albums, and naturally smooth scenes (blue skies, fog, blank walls):
1. **Camera-Folder-Only Scope**: `ClutterKind::Blurry` applies **strictly** to `item.origin == FolderOrigin::Camera` (never non-Camera albums even if optical EXIF is present).
2. Split the normalized `256px` max-edge grayscale preview into a **3×3 grid (9 tiles)** and compute:
   - `best_tile_sharpness`: maximum 3×3 discrete Laplacian variance across all 9 tiles;
   - `global_sharpness`: full-frame 3×3 discrete Laplacian variance;
   - `p95_sobel_gradient`: 95th-percentile normalized 3×3 Sobel gradient magnitude across interior pixels.
3. **In-focus keeper guard**: if ANY tile is crisp (`best_tile_sharpness >= 35.0` OR `p95_sobel_gradient >= 28.0`), KEEP the photo.
4. **Smooth-scene guard**: if `luma_std_dev < 22.0` (e.g., clear blue sky, fog, minimalist wall), KEEP the photo.
5. Flag `ClutterKind::Blurry` ONLY when ALL four conditions hold on a `FolderOrigin::Camera` frame:
   - `best_tile_sharpness < 18.0`, AND
   - `global_sharpness < 12.0`, AND
   - `p95_sobel_gradient < 20.0`, AND
   - `luma_std_dev >= 22.0`.

### `REQ-SHOT-001` — Screenshot Identification
Classify an item as a screenshot (`is_screenshot == true`) when:
1. `origin == FolderOrigin::Screenshots` (or filename matches `Screenshot*` / `Screen_Shot*` / `screen-*` case-insensitively) AND `exif` has no optical camera signature (`!has_optical_signature()`); OR
2. Optical EXIF is absent, format is lossless PNG/WebP matching standard mobile/desktop display aspect ratios, and bimodal UI background + crisp orthogonal horizontal/vertical gradient edge ratio exceeds the synthetic-UI threshold.

### `REQ-SHOT-002` — Screenshot TTL Decay (`24h` Default)
Screenshots are governed by an ephemeral Time-To-Live policy (`screenshot_ttl_secs`, default `86_400` = `24 hours`, evaluated against an explicit injectable `now_unix_secs: u64` clock for deterministic testing):
- If `now_unix_secs.saturating_sub(item_timestamp_secs) < screenshot_ttl_secs`, the screenshot is retained (`Keep`).
- If `age_secs >= screenshot_ttl_secs` and the item holds zero `ProtectionLock`s, schedule `ActionKind::TrashExpiredScreenshot` with `ConfidenceScore` scaling from `75` (at `24h`) up to `98` (`>= 7d`).

---

## 6. Meme Intelligence & Face Shield Requirements (`REQ-MEME-*`)

### `REQ-MEME-001` — Multi-Signal `MemeScore(0..=100)` & Multi-Gate Decision Rule
Core safety invariant: **"If unsure, keep the photo."**

Compute `MemeScore(pub ConfidenceScore)` (`0..=100`) by summing saturating weighted sub-signals:
1. **No Camera EXIF (`+20`)**: Missing optical `CameraExif` (`!has_optical_signature()`).
2. **Messaging / Download Origin (`+25`)**: `FolderOrigin` in `{WhatsApp, Telegram, Downloads}`.
3. **Top/Bottom Caption-Bar Anatomy (`0..=+30`)**: Presence of a solid white (`luma >= 232`, low background variance) or solid black (`luma <= 24`, low background variance) horizontal band in the top `10%..=28%` and/or bottom `10%..=28%` of the frame that MUST satisfy BOTH:
   - a **sharp horizontal seam** separating the uniform bar from the inner image across the frame width (preventing natural bright skies and dark ceilings from triggering); AND
   - **periodic glyph-like stroke transitions** inside the bar (multiple horizontal ink-stroke runs across multiple interior scanlines, preventing a single light fixture, shelf, or tree branch from triggering).
4. **Synthetic Graphic / Text-Card Structure (`0..=+15`)**: True digital graphic/text-card structure requiring strong quantized palette dominance AND sharp graphic/text edge density combined with flat/constant fill regions. Messaging-clamped aspect ratios (`1:1`, `4:5`) alone MUST NOT penalize normal portraits or minimalist photographs; aspect ratio may only contribute as a minor bonus when graphic/text-card characteristics are already present.
5. **Repeated Forward Boost (`+15`)**: Item belongs to an exact or near-duplicate cluster (`cluster_size >= 2`) appearing across `WhatsApp`/`Telegram`/`Downloads` (forwarded viral media).

Total score is clamped to `0..=100` via `ConfidenceScore::clamped`. Classification into `AutoTrash`/`AutoPurge` MUST satisfy ALL gates (even after `RepeatedForwardBoost` or lowered `meme_threshold`):
- **Gate 1 (Threshold)**: `MemeScore >= meme_threshold` (default `70`).
- **Gate 2 (No Metadata-Only Trigger)**: Metadata/origin signals (`MissingOpticalExif`, `MessagingOrDownloadOrigin`, `RepeatedForwardBoost`) MUST NEVER classify an image as a meme without at least one strong visual meme signal (`CaptionBarAnatomy` or `SyntheticPaletteOrMemeAspect`).
- **Gate 3 (Camera / Optical EXIF Hard Guard)**: Items with `FolderOrigin::Camera` OR optical `CameraExif::has_optical_signature()` are NEVER marked as memes unless strong visual meme proof exists (`CaptionBarAnatomy` AND `SyntheticPaletteOrMemeAspect`: explicit caption-bar boundary + high text-stroke density + non-natural graphic structure).
- **Gate 4 (Protection Locks)**: Any `ProtectionLock` (`FaceShieldProtected`, `UserPinned`, `CameraOriginalProtected`, `BurstWinner`) unconditionally overrides meme classification to `Keep`.
- **Gate 5 (Document / Indoor College Notes Protection)**: If `is_document_or_note_page` detects a paper/whiteboard background in the **middle 65%** of the frame (`>= 45%` pixels with `luma >= 115` and chroma `max(r,g,b) - min(r,g,b) <= 58`, covering warm yellow indoor lighting, dim desk shadows, and dark desk borders) AND multi-row horizontal text/handwriting strokes across `>= 3` vertical bands in the middle, the image is **NEVER** classified as a Meme (`Disposition::Keep`) and suppresses `CaptionBarAnatomy`.

### `REQ-MEME-002` — Pluggable `FaceDetector` Trait & `FaceShieldProtected` Lock
To guarantee real family/friend photos received over WhatsApp or Telegram (which strip EXIF) are **NEVER** mistaken for memes and auto-deleted:
1. `chaff-core` defines a pluggable, pure-Rust trait:
   ```rust
   pub struct FaceDetection {
       pub face_count: usize,
       pub max_confidence: ConfidenceScore,
   }

   pub trait FaceDetector: Send + Sync {
       fn detect_faces(&self, preview: &RgbPreview) -> Result<FaceDetection, ChaffError>;
   }
   ```
2. Whenever `FaceDetector::detect_faces` reports `face_count >= 1` with `max_confidence >= face_shield_min_confidence` (default `60`), the scanner attaches `ProtectionLock::FaceShieldProtected` to the `MediaItem` for every origin, including Camera and optical EXIF captures, when shielding is enabled.
3. `ProtectionLock::FaceShieldProtected` unconditionally overrides `MemeScore` (even `MemeScore == 100`), preventing any `TrashMeme` or `PurgeMeme` action from being planned or executed.
4. **Graphic Poster/Flyer Guard**: `HeuristicFaceDetector` MUST cap heuristic confidence below `face_shield_threshold` on graphic posters/flyers (high posterized palette concentration `>= 60%` top-8 9-bit bins combined with multi-band sharp text strokes across the canvas, or the same palette concentration combined with hyper-saturated poster orange/gold fills), preventing college event posters from being falsely locked as portraits. Edge bands alone MUST NOT suppress confidence on a patterned portrait.

### `REQ-MEME-003` — Automatic Meme Deletion Policy (`StageToTrash` Default, Opt-In `AutoPurge`)
Unlocked items (`protection_locks.is_empty()`) that pass all multi-gate rules in `REQ-MEME-001` (`MemeScore >= meme_threshold`, strong visual proof, and Camera/EXIF hard guard):
- Under default policy (`MemePolicy::StageToTrash` / `DeletionMode::StageToTrash`), are scheduled as `ActionKind::TrashMeme` and moved reversibly to `.chaff-trash/<run-id>/` with full `UndoManifest` recovery.
- Under explicit opt-in (`MemePolicy::AutoPurge` combined with `DeletionMode::AutoPurge`), are scheduled as `ActionKind::PurgeMeme` for permanent removal—while STILL enforcing `ProtectionLock` (`FaceShieldProtected` items remain untouched).
- Review UIs MUST surface the exact triggered meme signals as plain-language tags on each flagged meme item for user transparency.

---

## 6b. Social Media Mode Requirements (`REQ-SOC-*`)

### `REQ-SOC-001` — Reliable `SocialApp` & `SocialSubGroup` Classification
Social mode groups non-camera media strictly from reliable folder segments, OEM Android `MediaStore` `relative_path` conventions, explicit filename prefixes, and duplicate/near-duplicate cluster membership (never guessing from visual style alone):
- **`SocialApp`**: `WhatsApp`, `Instagram`, `Telegram`, `Snapchat`, `Reddit`, `TwitterX`, `Facebook`, `Messenger`, `Discord`, `OtherSocial`.
- **`SocialSubGroup`**: `Received`, `Sent`, `RepeatedForward`, `StatusOrStorySave`, `ChatScreenshot`, `PosterOrFlyer`, `Other`.
  - Reliable folder cues: e.g., `WhatsApp Images/Sent/` → `WhatsApp` + `Sent`; `WhatsApp Images/.Statuses/` or `Status`/`Story` folder → `StatusOrStorySave`; `Android/media/com.whatsapp/...`, `Pictures/Instagram/`, `DCIM/Snapchat/`, `Pictures/Telegram/`, `Pictures/Reddit/`, `Pictures/Twitter/`, `Pictures/Facebook/`, `Pictures/Messenger/`, `Pictures/Discord/`.
  - Reliable filename cues: `IMG-YYYYMMDD-WA*`/`STK-*-WA*` → `WhatsApp`, `FB_IMG_*` → `Facebook`, `Snapchat-*` → `Snapchat`, `RDT_*` → `Reddit`, and OEM Samsung/Pixel app-tagged screenshots (`Screenshot_*_<AppName>`) → `<App>` + `ChatScreenshot`.
  - Poster/flyer cue: non-camera social-app images (not a white-paper study note and not Face-Shielded) with high posterized palette concentration + sharp text strokes across multiple horizontal bands classify as `PosterOrFlyer` (`"Posters & Flyers"` chip in Social mode, `0` pre-selected).
  - Cluster cue: items belonging to an exact-duplicate or near-duplicate cluster (`cluster_size >= 2`) inside a social app classify as `RepeatedForward` (unless more specific `ChatScreenshot`, `Sent`, `StatusOrStorySave`, or `PosterOrFlyer` applies) and carry an explicit duplicate/repeated-forward badge.

### `REQ-SOC-002` — Camera & Optical-EXIF Hard Exclusion Invariant
Items with `FolderOrigin::Camera` OR authentic optical `CameraExif::has_optical_signature()` MUST NEVER appear in Social mode, regardless of filename, subfolder hints, or duplicate cluster membership.

### `REQ-SOC-003` — Distinct Social vs. Memes Modes & Platform Transparency
1. Dashboard exposes 7 distinct modes: **Social**, **Memes**, **Bursts**, **Duplicates**, **Expired Screenshots**, **Blurry & Pocket**, and **Ghost Diet**.
2. **Social** mode is separate from **Memes** mode (which strictly lists multi-gate visual meme candidates).
3. Inside **Social**, the review UI provides per-app filter chips (count + total size), sub-group filters, duplicate/repeated-forward badges, empty default selection (`0` selected), and an **"Apps Chaff can't access"** info card explaining scoped-storage limits (Snapchat private Memories, WhatsApp `.Statuses`/hidden chats, Telegram internal cache, Instagram in-app saves, Signal).

---

## 7. "Ghost Diet" Compaction Requirements (`REQ-DIET-*`)

### `REQ-DIET-001` — Ghost Diet Eligibility & Pure-Rust Re-Encoding
Only unlocked keeper photos retained in the gallery whose `byte_size >= diet_min_bytes` (default `1_500_000` bytes / configurable in tests) are eligible for `ActionKind::GhostDiet`:
- Decode via `image`, optionally cap ultra-large dimensions to `diet_max_edge` (e.g., `2560px` or preserve dimensions when `diet_max_edge == None`) via `fast_image_resize`, and re-encode using pure-Rust `image` JPEG encoder (configurable quality, default `80`) while preserving original modification timestamp (`File::set_modified`).

### `REQ-DIET-002` — Minimum 25% Size-Reduction Gate (`>= 25%` Smaller)
Ghost Diet replacement MUST execute ONLY when the re-encoded output saves at least `25%` of the original file size:
$$\text{new\_size} \times 4 \le \text{original\_size} \times 3 \quad \Longleftrightarrow \quad \frac{\text{original\_size} - \text{new\_size}}{\text{original\_size}} \ge 0.25$$
If `new_size * 4 > original_size * 3`, the temporary file MUST be deleted immediately, the original file MUST remain byte-for-byte identical, and the outcome is recorded as `DietSkippedInsufficientSavings`.

### `REQ-DIET-003` — Crash-Safe Atomic Temp-File Replacement (`.chaff.tmp`)
Ghost Diet MUST NEVER truncate or overwrite an original image directly in place:
1. Preserve EXIF (including orientation) and ICC metadata when re-encoding still JPEG, PNG and WebP images. Return `SkippedAnimation` for animated WebP, APNG and all GIF inputs without modifying them. Exclusively create and write encoded output to `<original_file_name>.chaff.tmp` in the exact same parent directory as the original file.
2. Flush buffers and call `File::sync_all()` on `.chaff.tmp`.
3. Fully decode `.chaff.tmp`, verify the expected pixel dimensions and require that it satisfies `REQ-DIET-002` (`>= 25%` smaller).
4. Atomically replace the target via `std::fs::rename(&tmp_path, &original_path)`.
5. On any error at steps 1–4, clean up only the temporary file created by this operation. An existing temporary file belongs to another operation and MUST remain untouched.

---

## 8. Two-Phase Deletion, Staging & Safety Requirements (`REQ-DEL-*`)

### `REQ-DEL-001` — Two-Phase `Plan -> Execute` & Zero-Mutation `DryRun`
1. **Phase 1 (`plan_gallery`)**: Pure read-only scan + scoring returning an `ActionPlan`. Phase 1 MUST NOT create directories, write temp files, move files, or mutate mtimes.
2. **Phase 2** uses `execute_plan` with the plan, scanned items, execution mode and an injected `MediaActionExecutor`.
   - `DeletionMode::DryRun` MUST return a complete projected `ExecutionReport` while performing **zero** filesystem writes, renames, or deletions (no `.chaff-trash` folder created).

### `REQ-DEL-002` — `StageToTrash` with `.chaff-trash/<run-id>/manifest.json` & Lossless Undo
In `DeletionMode::StageToTrash` (the default active mode):
1. Create `.chaff-trash/<run-id>/` inside the gallery root (or configured trash root).
2. Prepare every unlocked trash entry without moving files. Publish the full write-ahead `UndoManifest` by flushing and syncing a temporary file and renaming it to `manifest.json` before the first move. Refuse to reuse an existing run directory.
3. Move each target into `.chaff-trash/<run-id>/<index>_<filename>` via rename. Only a cross-device error allows copy, sync, BLAKE3 verification and unlink.
4. `undo_run(trash_root, run_id)` accepts a partially completed run. It verifies an entry already at its original location against the recorded hash and skips it if the staged copy is absent. It verifies each staged file's `blake3_hash`, restores every file back to `original_path` (creating missing parent folders if needed), refuses to silently clobber an unexpected conflicting file at `original_path`, and removes the empty `.chaff-trash/<run-id>/` directory upon clean completion.

### `REQ-DEL-003` — Explicit `AutoPurge` & Hard `ProtectionLock` Rejection (`ChaffError::ProtectedItemViolation`)
1. Permanent deletion (`std::fs::remove_file`) is executed ONLY when `DeletionMode::AutoPurge` is explicitly passed.
2. Both `StageToTrash` and `AutoPurge` MUST enforce the `ProtectionLock` invariant at execution time (defense-in-depth):
   - Every `PlannedAction` carries or resolves the target `MediaItem`'s `protection_locks`.
   - If a destructive action (`Trash*` or `Purge*`) targets any item with `!protection_locks.is_empty()`, execution MUST immediately refuse to touch that file and return `Err(ChaffError::ProtectedItemViolation { media_id, path, locks })`.
   - No flag, CLI switch, or `AutoPurge` setting can bypass `ChaffError::ProtectedItemViolation`.
