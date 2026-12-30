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

## 2. Numbered Android Requirements (`REQ-AND-001..005`)

### `REQ-AND-001` — Zero-Internet Privacy Guarantee
1. The Android application's merged `AndroidManifest.xml` MUST NEVER declare `android.permission.INTERNET` or `android.permission.ACCESS_NETWORK_STATE` in production builds (`tools:node="remove"` enforced on `android.permission.INTERNET` to block accidental transitive AAR manifest merging).
2. Neither Kotlin app modules nor native Rust libraries (`chaff-core`, `chaff-ffi`) may include HTTP, socket, analytics, crash-reporting, or ad-network SDKs.
3. Google Play Console's **Data Safety** declaration is therefore verifiably provable by OS permission enforcement: **zero data leaves the device**.

### `REQ-AND-002` — Play Store Scoped Storage & `MediaStore.createTrashRequest()`
1. **Permissions**:
   - Android 13+ (API 33+): requests `android.permission.READ_MEDIA_IMAGES` (and supports Android 14+ `READ_MEDIA_VISUAL_USER_SELECTED` partial gallery grants).
   - Android 11–12L (API 30–32): requests `android.permission.READ_EXTERNAL_STORAGE` with `android:maxSdkVersion="32"`.
   - **Hard prohibition**: The app MUST NEVER declare or request `android.permission.MANAGE_EXTERNAL_STORAGE` ("All files access"), complying strictly with Google Play's Photo and Video Permissions policy.
2. **Prominent In-App Disclosure**: Before triggering the runtime storage permission prompt, the app presents a clear single-screen disclosure stating that Chaff scans photos locally on-device solely to identify duplicates, memes, blurry/dark misfires, and expired screenshots.
3. **1-Tap OS Recycle Bin Deletion**:
   - Instead of raw POSIX `unlink()` on shared storage, Chaff collects planned `content://media/external/images/media/<id>` URIs from `chaff-ffi` (`trash_uris`) and invokes `MediaStore.createTrashRequest(contentResolver, uris, true)`.
   - The user confirms once via the official Android system dialog, moving items safely into Android's 30-day OS Recycle Bin.

### `REQ-AND-003` — Ultra-Lean Pure-Rust JNI Bridge (`crates/chaff-ffi`)
1. `crates/chaff-ffi` builds as `crate-type = ["cdylib", "rlib"]` (`libchaff_ffi.so` for Android `aarch64-linux-android`, `rlib` for deterministic Rust integration testing on `x86_64-pc-windows-gnu`).
2. **Strict Dependency Budget**: `crates/chaff-ffi` depends **ONLY** on:
   - `chaff-core` (workspace core engine)
   - `jni = "0.21"` (default features only; no JVM `invocation` / `libloading`)
   - `serde = { version = "1", features = ["derive"] }`
   - `serde_json = "1"`
   - Zero `uniffi`, zero JNA, zero `cxx`/`bindgen` codegen bloat.
3. **JNI Entrypoints** (bound to Kotlin `package com.chaff.app.nativebridge`, `object ChaffNative`):
   - `Java_com_chaff_app_nativebridge_ChaffNative_nativeVersion(JNIEnv, JClass) -> jstring`
   - `Java_com_chaff_app_nativebridge_ChaffNative_nativeScanGallery(JNIEnv, JClass, JString) -> jstring`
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

### `REQ-AND-005` — Panic-Safe FFI Envelope (`FfiResponse<T>`)
1. Unwinding a Rust panic across `extern "system"` into the Android ART/JVM runtime is Undefined Behavior.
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

---

## 3. Requirement-to-Test Traceability (`crates/chaff-ffi/tests/acceptance_ffi.rs`)

| Requirement ID | Verification Target |
| :--- | :--- |
| `REQ-AND-001` | Manifest permission audit (Android app milestone) + lockfile zero-network verification |
| `REQ-AND-002` | `MediaStore` `content_uri` batch `trash_uris` emission without raw deletion during scan |
| `REQ-AND-003` | `req_and_003_version_and_lean_ffi_dependency_tree` |
| `REQ-AND-004` | `req_and_004_mediastore_batch_scan_maps_content_uris_and_honors_face_scores_with_fallback` |
| `REQ-AND-005` | `req_and_005_invalid_json_and_intercepted_panics_return_safe_error_envelope` |
| `REQ-DIET` over FFI | `req_and_diet_shrink_images_json_compacts_unlocked_and_skips_protected` |
