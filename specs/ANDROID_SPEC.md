# Chaff Phase 2 — Android Play Store Specification (`ANDROID_SPEC.md`)

> **"Separate your memories from the chaff — 100% on-device, zero internet, Play Store compliant."**

This specification extends [`SPEC.md`](./SPEC.md) for the Phase 2 native Android application and its ultra-lean Rust JNI bridge (`crates/chaff-ffi`).

---

## 1. Architecture Overview

```mermaid
flowchart LR
    UI["Jetpack Compose UI"] --> VM["GalleryViewModel (Kotlin)"]
    VM --> MS["Android MediaStore (READ_MEDIA_IMAGES)"]
    VM --> ML["Optional ML Kit Face Detection (On-Device)"]
    VM -->|"JSON Request"| JNI["ChaffNative JNI (crates/chaff-ffi)"]
    JNI -->|"catch_unwind + FfiResponse"| CORE["chaff-core (Rayon + SIMD + BK-Tree)"]
    JNI -->|"trash_uris (content://)"| TRASH["MediaStore.createTrashRequest() (30-Day OS Recycle Bin)"]
```

---

## 2. Numbered Android Requirements (`REQ-AND-001..006`)

### `REQ-AND-001` — Zero-Internet Privacy Guarantee
1. The Android application's merged `AndroidManifest.xml` MUST NEVER declare `android.permission.INTERNET` or `android.permission.ACCESS_NETWORK_STATE` in production builds (`tools:node="remove"` enforced on `android.permission.INTERNET` to block accidental transitive AAR manifest merging).
2. Neither Kotlin app modules nor native Rust libraries (`chaff-core`, `chaff-ffi`) may include HTTP, socket, analytics, crash-reporting, or ad-network SDKs.
3. Google Play Console's **Data Safety** declaration is therefore verifiably provable by OS permission enforcement: **zero data leaves the device**.

### `REQ-AND-002` — Play Store Scoped Storage & `MediaStore.createTrashRequest()`
1. **Permissions**:
   - API 33 requests `READ_MEDIA_IMAGES`. API 34+ requests both `READ_MEDIA_IMAGES` and `READ_MEDIA_VISUAL_USER_SELECTED` together. Offer **Update Selected Photos** only with partial access.
   - On resume, hide stale review data until access is verified. Reconcile removed URIs even when Auto-Fetch is disabled or the cache has no new entries. Denied access closes review and clears selection.
   - Android 11–12L (API 30–32): requests `android.permission.READ_EXTERNAL_STORAGE` with `android:maxSdkVersion="32"`.
   - **Hard prohibition**: The app MUST NEVER declare or request `android.permission.MANAGE_EXTERNAL_STORAGE` ("All files access"), complying strictly with Google Play's Photo and Video Permissions policy.
2. **Prominent In-App Disclosure**: Before triggering the runtime storage permission prompt, the app presents a clear single-screen disclosure stating that Chaff scans photos locally on-device solely to identify duplicates, memes, blurry/dark misfires, and expired screenshots.
3. **1-Tap OS Recycle Bin Deletion**:
   - Instead of raw POSIX `unlink()` on shared storage, Chaff collects planned `content://media/external/images/media/<id>` URIs from `chaff-ffi` (`trash_uris`) and invokes `MediaStore.createTrashRequest(contentResolver, uris, true)`.
   - Validate external MediaStore image item URIs and deduplicate them before requesting Trash or Write. Prompt sequentially for at most 1,500 items per dialog. Apply only approved batches. On denial or failure stop the sequence, retain approved changes and clear the busy state.

### `REQ-AND-003` — Ultra-Lean Pure-Rust JNI Bridge (`crates/chaff-ffi`)
1. `crates/chaff-ffi` builds as `crate-type = ["cdylib", "rlib"]` (`libchaff_ffi.so` for Android `aarch64-linux-android`, `rlib` for deterministic Rust integration testing on `x86_64-pc-windows-gnu`).
   - Use `compileSdk = 36` and `targetSdk = 36`. Before packaging, `verifyChaffNative` must reject a missing or empty ARM64 library and identify `scripts/build-android-rust.ps1` as the rebuild command. Keep `ChaffNative` and its native methods through R8. Verify the packaged release permissions with `aapt2 dump permissions`.
2. **Strict Dependency Budget**: `crates/chaff-ffi` depends **ONLY** on:
   - `chaff-core` (workspace core engine)
   - `jni = "0.21"` (default features only; no JVM `invocation` / `libloading`)
   - `serde = { version = "1", features = ["derive"] }`
   - `serde_json = "1"`
   - Zero `uniffi`, zero JNA, zero `cxx`/`bindgen` codegen bloat.
3. **JNI Entrypoints** (bound to Kotlin `package com.chaff.app.nativebridge`, `object ChaffNative`):
   - `Java_com_chaff_app_nativebridge_ChaffNative_nativeVersion(JNIEnv, JClass) -> jstring`
   - `Java_com_chaff_app_nativebridge_ChaffNative_nativeScanGallery(JNIEnv, JClass, JString) -> jstring`
   - `Java_com_chaff_app_nativebridge_ChaffNative_nativeIngestChunk(JNIEnv, JClass, JString) -> jstring`
   - `Java_com_chaff_app_nativebridge_ChaffNative_nativeFinalizePlan(JNIEnv, JClass, JString) -> jstring`
   - `Java_com_chaff_app_nativebridge_ChaffNative_nativeDiffCache(JNIEnv, JClass, JString, JString) -> jstring`
   - `Java_com_chaff_app_nativebridge_ChaffNative_nativeIngestChunkToCache(JNIEnv, JClass, JString, JString) -> jstring`
   - `Java_com_chaff_app_nativebridge_ChaffNative_nativeFinalizeFromCache(JNIEnv, JClass, JString, JString, JString) -> jstring`
   - `Java_com_chaff_app_nativebridge_ChaffNative_nativeShrinkImages(JNIEnv, JClass, JString) -> jstring`
   - All exports use Rust 2024 `#[unsafe(no_mangle)] pub extern "system"`.

### `REQ-AND-004` — Thread-Safe Face Shield Input & 1-to-1 `MediaStore` URI Mapping
1. **No Cross-Thread JNI Callbacks**: `rayon` worker threads inside `chaff-core` are native Rust threads not attached to the JVM. Calling back into Kotlin/Java from inside `rayon` is forbidden.
2. **Precomputed `face_scores` Map with Heuristic Fallback**:
   - `ScanRequest` accepts `face_scores: Option<HashMap<String, u8>>` keyed by `content_uri` (or file `path`), carrying on-device Android ML Kit face confidences (`0..=100`, clamped).
   - When `face_scores` contains an entry for an item, `chaff-core` uses that score deterministically to enforce `ProtectionLock::FaceShieldProtected` (`>= face_shield_threshold`, default `60`).
   - Whenever `face_scores` is `None` or omits an item, `chaff-core` falls back seamlessly to pure-Rust `HeuristicFaceDetector`.
3. **Dual Input Modes & 1-to-1 `content_uri` Traceability**:
   - `ScanRequest` accepts explicit `entries: Vec<AndroidMediaEntry>` (`path`, `content_uri`, optional `size_bytes`, optional `modified_epoch_secs`) queried from Android `MediaStore`, AND/OR directory `roots: Vec<String>`.
   - `ScanGalleryData` maps every scanned item and every `ActionPlan` decision 1-to-1 back to its `content_uri`, returning:
     - `trash_uris: Vec<String>` (exact `content://` URIs ready for `MediaStore.createTrashRequest()`),
     - `actions: Vec<PlannedUriAction>` (`content_uri`, `path`, `action_kind`, `clutter_kind`, `reason`, `confidence`, `meme_score`, `protection_locks`, `reclaimable_bytes`),
     - `items: Vec<ScannedItemSummary>` (full gallery transparency including shielded family portraits),
     - `report: ScanReport` and `warnings: Vec<ScanWarning>`.

#### Review and write safety

- Duplicate frames include a required `protection_locks` array. Keep protected copies visible for comparison, disable selection and exclude them when constructing a Trash request.
- A newly published scan generation clears selections and winner overrides. At confirmation, reject stale generations, protected burst frames and the effective winner, including any user override.
- Native actions and persisted candidates carry `protection_locks`, `expected_size_bytes` and `expected_modified_epoch_secs` (whole Unix seconds). Dashboard schema 2 invalidates older snapshots without these fields.
- Ghost Diet requires structured `items` with the reviewed path, locks, size and modification time. Reject bare paths and missing safety fields. After Android write consent, verify the current generation and candidate. Rust skips locked targets and checks regular-file identity, size and mtime before processing and before atomic replacement.

### `REQ-AND-005` — Panic-Safe FFI Envelope (`FfiResponse<T>`)
1. Unwinding a Rust panic across `extern "system"` into the Android ART/JVM runtime is Undefined Behavior. Build the Android library with `--profile release-android` so Rust can intercept panics. If a Java exception is pending, return null without allocating another JNI string or clearing the exception.
2. Every JNI entrypoint and contract boundary MUST execute inside `std::panic::catch_unwind(AssertUnwindSafe(|| ...))` and perform zero `.unwrap()`/`.expect()` on untrusted inputs (including null `JString` pointers, malformed UTF-8, invalid JSON, out-of-range thresholds, or unreadable media files).
3. Every call returns a UTF-8 JSON `FfiResponse<T>` envelope:
   - **Success**:
     ```json
     { "ok": true, "data": { ... } }
     ```
   - **Error or Intercepted Panic**:
     ```json
     { "ok": false, "error": "descriptive error message" }
     ```

### `REQ-AND-006` — Live Scan Progress Meter, Chunked Ingestion & Incremental Cache
1. **Two-Stage Chunked JNI Pipeline (`nativeIngestChunk` + `nativeFinalizePlan`)**:
   - Large mobile galleries (2,000–20,000+ photos) MUST NOT block the UI behind an opaque single-call spinner.
   - `nativeIngestChunk(requestJson)` ingests small batches (~32–40 `MediaStore` entries per chunk) on a bounded `rayon` worker pool (`min(4, available_parallelism)` threads) with strict `image::Limits` (`max_image_width = 16384`, `max_image_height = 16384`, `max_alloc = 256 MiB`), extracting EXIF, `PerceptualHash`, `QualityScore`, `LumaStats`, flat-UI ratio, and meme/face signals, immediately dropping decoded frames, and returning serializable `IngestedRecord`s + `ScanWarning`s.
   - **Size-Gated `blake3` Optimization (`needs_exact_hash: bool`)**: Because two files of unequal byte size can never be byte-for-byte identical, callers pass `needs_exact_hash = true` ONLY when an entry's `size_bytes` occurs more than once in the gallery. When `needs_exact_hash == false`, `chaff-core` streams EXIF and image decode without full-file `blake3` hashing and assigns a unique per-file metadata sentinel digest (`exact_hash_computed = false`).
   - `nativeFinalizePlan(requestJson)` accepts the combined `Vec<IngestedRecord>` (cached + newly ingested) and `Vec<ScanWarning>`, running the deterministic 6-stage Chaff planner in `< 50 ms` and returning the exact same `ScanGalleryData` (`ScanResponseDto`) as single-shot `nativeScanGallery`.
2. **JSON FFI 64-Bit Integer-Safety Invariant**:
   - Android's built-in `org.json.JSONObject` lacks an unsigned 64-bit integer type and coerces unquoted JSON numbers exceeding `i64::MAX` (`9,223,372,036,854,775,807`) into IEEE-754 `Double` (`1.0718489977818155e+19`), losing the bottom 11 bits of precision and breaking Rust `u64` deserialization.
   - Therefore, ALL full-range unsigned 64-bit identifiers and perceptual hashes crossing the JNI JSON boundary (`MediaItemDto.id`, `MemeAssessmentDto.media_id`, `PerceptualHashDto.dhash`, `PerceptualHashDto.phash`, `PlannedUriAction.media_id`, and `ScannedItemSummary.media_id`) MUST be serialized as lossless decimal strings (e.g., `"18446744073709551615"`) and parsed from strings without precision loss.
3. **Equivalence Invariant**:
   - Partitioning any gallery into arbitrary chunks for `ingest_chunk_json` followed by `finalize_plan_json` MUST produce the exact same `ActionPlan` and `ScanGalleryData` as single-shot `scan_gallery_json`.
4. **Rust-Owned Incremental On-Device Cache (`cache_path`, e.g., `filesDir/chaff_ingest_cache.v3.json`, `schema_version = 4` with clean `v3` fallback)**:
   - Stream exact BLAKE3 hashes. Allow one large decode at a time across ingestion workers (encoded size >=16 MiB or decoded size >=32 MiB), holding the permit until the frame is released. Retry legacy cache skips caused by the old allocation limit.
   - Serialize complete service, worker and observer sessions by cache path. Diff must preserve dirty Rust slots. All `LastScanStore` instances share a process lock. Publish post-Trash and post-Diet summaries through `ScanForegroundService.publishSummary` in the same session as persistence.
   - Rust (`crates/chaff-ffi`) owns reading, merging, pruning, and atomically checkpointing the incremental ingestion cache directly at `cache_path` passed by Kotlin. Kotlin MUST NOT load or pass multi-megabyte cached `IngestedRecord` JSON strings through `org.json.JSONObject`.
   - Cache v4 stores `face_heuristic_version = 2`. Re-ingest older records with confidence 30 because the prior poster rule could cap patterned portraits at that score.
   - Records unchanged unreadable/unsupported files (`ScanWarning`) inside `skipped: Vec<SkippedCacheEntry>` (`path`, `size_bytes`, `modified_epoch_secs`, `reason`) so repeat scans treat them as cache hits instead of re-decoding them.
   - `nativeDiffCache(cachePath, entriesJson)` computes size-multiplicity `needs_exact_hash` flags and returns ONLY uncached/changed entry indices, `cache_hits`, and `cache_load_ms`.
   - `nativeIngestChunkToCache(cachePath, chunkJson)` ingests a batch on the bounded `rayon` pool, merges results into the Rust-managed cache, checkpoints atomically (`<cache_path>.tmp` → rename), and returns ONLY counts, warnings, and timing telemetry (`io_exif_ms`, `decode_ms`, `resize_and_features_ms`, `cache_save_ms`).

### `REQ-AND-007` — Foreground Scan Service & Android 15/16/17 Lifecycle Compliance
1. **Manifest Permissions & Service Declaration**:
   - Declares `android.permission.FOREGROUND_SERVICE`, `android.permission.FOREGROUND_SERVICE_DATA_SYNC`, and `android.permission.POST_NOTIFICATIONS`.
   - Still MUST NEVER declare `INTERNET`, `ACCESS_NETWORK_STATE`, `MANAGE_EXTERNAL_STORAGE`, or `REQUEST_IGNORE_BATTERY_OPTIMIZATIONS`.
   - Registers `.service.ScanForegroundService` with `android:exported="false"` and `android:foregroundServiceType="dataSync"`.
2. **Seamless Reconnect & Live Notifications**:
   - Runs the chunked Rust-cached scan so scanning continues with the app minimized or screen off.
   - Publishes `ScanProgressState` and latest `DashboardSummary` via a shared `StateFlow` so `MainActivity` reconnects immediately when reopened.
   - Posts an ongoing progress notification (`Scanned X / Y photos` + `Cancel` action) and a completion notification.
3. **Android 15+ Timeout Safety (`onTimeout`)**:
   - Overrides `onTimeout(startId: Int, fgsType: Int)` to invalidate the scan generation, cancel active work, stop foreground mode and call `stopSelf()` immediately. Checkpoint interrupted chunks on the IO dispatcher without blocking the main thread. Only the current generation may update progress, post notifications or finish the service.
4. **Samsung One UI Battery Guidance**:
   - Provides a subtle, non-intrusive, dismissible tip card linking to standard `Settings.ACTION_APPLICATION_DETAILS_SETTINGS` (never restricted `ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS`) so Samsung users can manually select **Battery → Unrestricted**.

### `REQ-AND-008` — Opt-In Auto-Fetch Incremental Scanning (`WorkManager >= 2.10.0`)
1. Uses `androidx.work:work-runtime-ktx:2.10.0` (Android 15 timeout-safe) with `tools:node="remove"` blocking transitive `INTERNET` and `ACCESS_NETWORK_STATE` permissions so `REQ-AND-001` stays airtight.
2. `IncrementalScanWorker` is **opt-in (OFF by default)** and scheduled strictly with:
   - `addContentUriTrigger(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, true)`
   - `setRequiresBatteryNotLow(true)` (background scheduled runs only; manual `"Test Now"` runs execute immediately with `Constraints.NONE` so they work even with Battery Saver ON).
   - Append the next trigger only after successful scheduled work. Preserve WorkManager backoff on retry and propagate cancellation. On permission restoration, rearm enabled auto-fetch with `KEEP` to preserve existing work.
3. Execution calls `nativeDiffCache` via `GalleryRepository.scanDeviceGalleryIncrementally`, ingests ONLY newly added/modified photos, updates `chaff_last_scan.json`, immediately publishes the updated `DashboardSummary` via `ScanForegroundService.publishSummary(summary)`, and emits the new `AutoFetchStatus` (including exact `lastNewPhotosCount` and `lastTotalPhotosCount`, e.g., `"Last auto-fetch: just now · +1 new photo (total 9,111)"`) via `AutoFetchScheduler.statusFlow`.
4. **Live Foreground Detection on Samsung One UI**: While Auto-Fetch is ON and Chaff is alive, `MainActivity` registers a debounced (~1.5s) `MediaStore.Images.Media.EXTERNAL_CONTENT_URI` `ContentObserver` AND executes a fast delta-only check (`nativeDiffCache` → ingest new items and finalize on additions, changes or removals) on `Lifecycle.Event.ON_RESUME`, so taking a screenshot or receiving a photo updates the UI immediately regardless of Battery Saver state.
5. **Never deletes anything automatically**; posts a quiet summary notification ONLY when newly detected clutter exceeds the user-configured threshold (default `50 MB`) and `POST_NOTIFICATIONS` is granted.
   - `nativeFinalizeFromCache(cachePath, activeEntriesJson, optionsJson)` reads cached records directly inside Rust, refreshes `content_uri` bindings 1-to-1, runs the 6-stage planner, and returns ONLY the lean `ScanResponseDto`.
   - Legacy cache files lacking `"schema_version": 3` (or corrupt JSON) are safely ignored and rebuilt cleanly.
5. **Material 3 Live Scan Meter & Cooperative Cancellation**:
   - While scanning, the dashboard displays a determinate progress bar (`0% -> 100%`), exact processed/total photo count (`processed / total`, plus `Cached` vs. `New` breakdown), live throughput (`photos/sec`) + elapsed seconds, current pipeline stage label (`Querying gallery...` -> `Scanning chunks...` -> `Clustering & building plan...`), and a working **Cancel** button (`Job.cancel()`) wrapped in `try / finally` so UI state always resets cleanly.

---

## 3. Requirement-to-Test Traceability (`crates/chaff-ffi/tests/acceptance_ffi.rs`)

| Requirement ID | Verification Target |
| :--- | :--- |
| `REQ-AND-001` | Manifest permission audit (Android app milestone) + lockfile zero-network verification |
| `REQ-AND-002` | `MediaStore` `content_uri` batch `trash_uris` emission without raw deletion during scan |
| `REQ-AND-003` | `req_and_003_version_and_lean_ffi_dependency_tree` |
| `REQ-AND-004` | `req_and_004_mediastore_batch_scan_maps_content_uris_and_honors_face_scores_with_fallback` |
| `REQ-AND-005` | `req_and_005_invalid_json_and_intercepted_panics_return_safe_error_envelope` |
| `REQ-AND-006` | `req_and_006_chunked_ingest_and_finalize_matches_single_shot_scan_plan`, `req_and_006_cached_records_dynamically_adapt_to_updated_options_and_error_envelopes`, `req_and_006_u64_ids_and_perceptual_hashes_serialize_as_lossless_strings_across_org_json`, & `req_and_006_step2_rust_owned_cache_diff_ingest_finalize_equivalence` |
| `REQ-DIET` over FFI | `req_and_diet_shrink_images_json_compacts_unlocked_and_skips_protected` |
