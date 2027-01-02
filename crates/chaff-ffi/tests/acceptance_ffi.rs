//! Milestone 7 Android FFI Acceptance & Edge-Case Tests (`REQ-AND-003..005`).

use std::collections::HashMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use chaff_core::{ActionKind, ClutterKind, ProtectionLock, hash_bytes_blake3};
use chaff_ffi::{
    AndroidMediaEntry, DiffCacheData, FfiResponse, FinalizeOptionsRequest, FinalizePlanRequest,
    IngestChunkData, IngestChunkRequest, IngestChunkToCacheData, ScanGalleryData, ScanRequest,
    ScanResponseDto, ShrinkImagesData, ShrinkImagesRequest, ShrinkTargetInput, VersionData,
    chaff_version_json, diff_cache_json, execute_in_ffi_envelope, finalize_from_cache_json,
    finalize_plan_json, ingest_chunk_json, ingest_chunk_to_cache_json, scan_gallery_json,
    shrink_images_json,
};

static FFI_COUNTER: AtomicU64 = AtomicU64::new(1);

struct FfiSandbox {
    root: PathBuf,
}

impl FfiSandbox {
    fn new(label: &str) -> Self {
        let id = FFI_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let root = std::env::temp_dir().join(format!("chaff_ffi_{label}_{pid}_{id}"));
        if root.exists() {
            let _ = fs::remove_dir_all(&root);
        }
        fs::create_dir_all(&root).unwrap();
        Self { root }
    }

    fn path(&self) -> &Path {
        &self.root
    }

    fn write_with_mtime(&self, rel: &str, bytes: &[u8], unix_secs: u64) -> PathBuf {
        let full = self.root.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&full, bytes).unwrap();
        File::options()
            .write(true)
            .open(&full)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(unix_secs))
            .unwrap();
        full
    }
}

impl Drop for FfiSandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

// ---------------------------------------------------------------------------
// Minimal Pure-Rust W3C Stored-DEFLATE 24-bit RGB PNG Encoder (zero extra deps)
// ---------------------------------------------------------------------------

fn crc32_ieee(tag: &[u8], payload: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in tag.iter().chain(payload.iter()) {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if (crc & 1) != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &b in data {
        s1 = (s1 + u32::from(b)) % 65_521;
        s2 = (s2 + s1) % 65_521;
    }
    (s2 << 16) | s1
}

fn write_png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc32_ieee(tag, data).to_be_bytes());
}

fn encode_stored_png<F>(w: u32, h: u32, mut pixel_fn: F) -> Vec<u8>
where
    F: FnMut(u32, u32) -> [u8; 3],
{
    let row_len = 1 + (w as usize) * 3;
    let mut raw = Vec::with_capacity(row_len * (h as usize));
    for y in 0..h {
        raw.push(0);
        for x in 0..w {
            raw.extend_from_slice(&pixel_fn(x, y));
        }
    }

    let mut zlib = Vec::with_capacity(raw.len() + (raw.len() / 65_535 + 2) * 8);
    zlib.extend_from_slice(&[0x78, 0x01]);
    let chunks: Vec<&[u8]> = if raw.is_empty() {
        vec![&[]]
    } else {
        raw.chunks(65_535).collect()
    };
    for (i, chunk) in chunks.iter().enumerate() {
        let bfinal = u8::from(i + 1 == chunks.len());
        let len = chunk.len() as u16;
        zlib.push(bfinal);
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(chunk);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &zlib);
    write_png_chunk(&mut png, b"IEND", &[]);
    png
}

fn synth_meme_png(w: u32, h: u32) -> Vec<u8> {
    let top_h = (h * 18) / 100;
    let bot_y = h - top_h;
    encode_stored_png(w, h, |x, y| {
        if y < top_h || y >= bot_y {
            let stroke = ((y > top_h / 4 && y < (top_h * 3) / 4)
                || (y > bot_y + top_h / 4 && y < bot_y + (top_h * 3) / 4))
                && x > w / 10
                && x < (w * 9) / 10
                && !((x / 28).is_multiple_of(5))
                && (x % 14) < 6;
            if stroke { [0, 0, 0] } else { [255, 255, 255] }
        } else if ((x / 80) + (y / 80)).is_multiple_of(2) {
            [33, 150, 243]
        } else {
            [255, 193, 7]
        }
    })
}

fn synth_skin_portrait_png(w: u32, h: u32) -> Vec<u8> {
    let cx = f64::from(w) * 0.50;
    let cy = f64::from(h) * 0.52;
    let rx = f64::from(w) * 0.25;
    let ry = f64::from(h) * 0.31;
    encode_stored_png(w, h, |x, y| {
        let nx = (f64::from(x) - cx) / rx;
        let ny = (f64::from(y) - cy) / ry;
        let r2 = nx * nx + ny * ny;
        if r2 <= 1.0 {
            let shade = (1.0 - 0.16 * r2).clamp(0.75, 1.0);
            let eyes = (ny > -0.22 && ny < -0.10) && (nx.abs() > 0.22 && nx.abs() < 0.52);
            if eyes {
                [48, 35, 30]
            } else {
                [
                    (218.0 * shade) as u8,
                    (164.0 * shade) as u8,
                    (132.0 * shade) as u8,
                ]
            }
        } else {
            [44, 68, 102]
        }
    })
}

// ===========================================================================
// Milestone 7 Acceptance Tests (`REQ-AND-003..005`)
// ===========================================================================

/// REQ-AND-003: Ultra-lean `chaff-ffi` version contract & dependency audit (zero uniffi/JNA/net).
#[test]
fn req_and_003_version_and_lean_ffi_dependency_tree() {
    let ffi_toml = include_str!("../Cargo.toml");
    assert!(!ffi_toml.contains("uniffi"));
    assert!(!ffi_toml.contains("jna"));
    assert!(!ffi_toml.contains("reqwest"));

    let raw = chaff_version_json();
    let parsed: FfiResponse<VersionData> = serde_json::from_str(&raw).unwrap();
    assert!(parsed.ok);
    let data = parsed.data.expect("version data");
    assert_eq!(data.version, "0.1.0");
    assert!(data.offline_only);
}

/// REQ-AND-004: MediaStore batch scan maps actions 1-to-1 back to `content_uri`, honors
/// thread-safe ML Kit `face_scores` (`>= 60` shielded even on grayscale/meme-styled photos!),
/// and falls back cleanly to `HeuristicFaceDetector` when `face_scores` is absent.
#[test]
fn req_and_004_mediastore_batch_scan_maps_content_uris_and_honors_face_scores_with_fallback() {
    let sandbox = FfiSandbox::new("and004");
    let now_secs = 1_800_000_000u64;

    // 1. Unlocked WhatsApp meme -> should appear in `trash_uris`
    let meme_bytes = synth_meme_png(600, 600);
    let meme_path =
        sandbox.write_with_mtime("WhatsApp Images/IMG-20261230-WA0001.png", &meme_bytes, now_secs - 500);
    let meme_uri = "content://media/external/images/media/101".to_owned();

    // 2. Monochrome/meme-styled WhatsApp family photo (no skin chroma, so only ML Kit score=88 knows it's a face!)
    let mono_family_bytes = {
        let top_h = 108u32;
        let bot_y = 600u32 - top_h;
        encode_stored_png(600, 600, |x, y| {
            if y < top_h || y >= bot_y {
                let stroke = ((y > top_h / 4 && y < (top_h * 3) / 4)
                    || (y > bot_y + top_h / 4 && y < bot_y + (top_h * 3) / 4))
                    && (60..540).contains(&x)
                    && !((x / 24).is_multiple_of(4))
                    && (x % 12) < 5;
                if stroke { [0, 0, 0] } else { [255, 255, 255] }
            } else {
                let nx = (f64::from(x) - 300.0) / 140.0;
                let ny = (f64::from(y) - 300.0) / 160.0;
                if nx * nx + ny * ny <= 1.0 {
                    [196, 196, 196]
                } else {
                    [62, 62, 62]
                }
            }
        })
    };
    let mono_family_path = sandbox.write_with_mtime(
        "WhatsApp Images/IMG-20261230-WA0002.png",
        &mono_family_bytes,
        now_secs - 400,
    );
    let mono_family_uri = "content://media/external/images/media/102".to_owned();

    // 3. Warm skin-tone WhatsApp portrait NOT in `face_scores` -> fallback HeuristicFaceDetector protects it!
    let portrait_bytes = synth_skin_portrait_png(480, 600);
    let heuristic_family_path = sandbox.write_with_mtime(
        "WhatsApp Images/IMG-20261230-WA0003.png",
        &portrait_bytes,
        now_secs - 300,
    );
    let heuristic_family_uri = "content://media/external/images/media/103".to_owned();

    // 4. Expired screenshot -> should appear in `trash_uris`
    let screen_bytes = encode_stored_png(360, 800, |_, _| [245, 246, 248]);
    let expired_screen_path = sandbox.write_with_mtime(
        "Screenshots/Screenshot_expired.png",
        &screen_bytes,
        now_secs - 36 * 3_600,
    );
    let expired_screen_uri = "content://media/external/images/media/104".to_owned();

    let mut face_scores = HashMap::new();
    face_scores.insert(meme_uri.clone(), 0u8);
    face_scores.insert(mono_family_uri.clone(), 88u8); // ML Kit detected face >= 60!

    let req = ScanRequest {
        entries: vec![
            AndroidMediaEntry {
                path: meme_path.to_string_lossy().into_owned(),
                content_uri: meme_uri.clone(),
                size_bytes: Some(meme_bytes.len() as u64),
                modified_epoch_secs: Some(now_secs - 500),
                date_taken_epoch_secs: None,
                needs_exact_hash: None,
            },
            AndroidMediaEntry {
                path: mono_family_path.to_string_lossy().into_owned(),
                content_uri: mono_family_uri.clone(),
                size_bytes: Some(mono_family_bytes.len() as u64),
                modified_epoch_secs: Some(now_secs - 400),
                date_taken_epoch_secs: None,
                needs_exact_hash: None,
            },
            AndroidMediaEntry {
                path: heuristic_family_path.to_string_lossy().into_owned(),
                content_uri: heuristic_family_uri.clone(),
                size_bytes: Some(portrait_bytes.len() as u64),
                modified_epoch_secs: Some(now_secs - 300),
                date_taken_epoch_secs: None,
                needs_exact_hash: None,
            },
            AndroidMediaEntry {
                path: expired_screen_path.to_string_lossy().into_owned(),
                content_uri: expired_screen_uri.clone(),
                size_bytes: Some(screen_bytes.len() as u64),
                modified_epoch_secs: Some(now_secs - 36 * 3_600),
                date_taken_epoch_secs: None,
                needs_exact_hash: None,
            },
        ],
        roots: Vec::new(),
        face_scores: Some(face_scores),
        now_epoch_secs: Some(now_secs),
        run_id: Some("android-scan-001".to_owned()),
        ..ScanRequest::default()
    };

    let raw_resp = scan_gallery_json(&serde_json::to_string(&req).unwrap());
    let resp: FfiResponse<ScanGalleryData> = serde_json::from_str(&raw_resp).unwrap();
    assert!(resp.ok, "unexpected scan error: {:?}", resp.error);
    let data = resp.data.unwrap();

    // Only unlocked meme (101) and expired screenshot (104) may be in `trash_uris`!
    assert_eq!(data.trash_uris.len(), 2);
    assert!(data.trash_uris.contains(&meme_uri));
    assert!(data.trash_uris.contains(&expired_screen_uri));
    assert!(!data.trash_uris.contains(&mono_family_uri));
    assert!(!data.trash_uris.contains(&heuristic_family_uri));

    // Verify per-item ProtectionLocks & MemeScores mapped 1-to-1 to content_uri
    let mlkit_item = data
        .items
        .iter()
        .find(|i| i.content_uri.as_deref() == Some(mono_family_uri.as_str()))
        .unwrap();
    assert!(
        mlkit_item
            .protection_locks
            .contains(&ProtectionLock::FaceShieldProtected)
    );
    assert!(mlkit_item.planned_action.is_none());

    let fallback_item = data
        .items
        .iter()
        .find(|i| i.content_uri.as_deref() == Some(heuristic_family_uri.as_str()))
        .unwrap();
    assert!(
        fallback_item
            .protection_locks
            .contains(&ProtectionLock::FaceShieldProtected),
        "absent entry in face_scores must fall back to HeuristicFaceDetector"
    );

    let meme_action = data
        .actions
        .iter()
        .find(|a| a.content_uri.as_deref() == Some(meme_uri.as_str()))
        .unwrap();
    assert_eq!(meme_action.action_kind, ActionKind::AutoTrash);
    assert_eq!(meme_action.clutter_kind, ClutterKind::Meme);
    assert!(meme_action.meme_score >= 70);
    assert!(!meme_action.reason.is_empty());

    // Scan is pure read-only planning for MediaStore.createTrashRequest(): all files still on disk!
    assert!(meme_path.exists() && expired_screen_path.exists());
}

/// REQ-AND-005: Malformed JSON, out-of-range thresholds, and caught panics return `{ "ok": false, "error": ... }`
/// instead of unwinding across FFI.
#[test]
fn req_and_005_invalid_json_and_intercepted_panics_return_safe_error_envelope() {
    // 1. Malformed JSON into scan & shrink
    let bad_scan: FfiResponse<ScanGalleryData> =
        serde_json::from_str(&scan_gallery_json("{not valid json")).unwrap();
    assert!(!bad_scan.ok);
    assert!(bad_scan.data.is_none());
    assert!(bad_scan.error.is_some());

    let bad_shrink: FfiResponse<ShrinkImagesData> =
        serde_json::from_str(&shrink_images_json("<<<broken>>>")).unwrap();
    assert!(!bad_shrink.ok);
    assert!(bad_shrink.error.is_some());

    // 2. Out-of-range threshold (> 100) returns ok:false cleanly
    let bad_thresh: FfiResponse<ScanGalleryData> =
        serde_json::from_str(&scan_gallery_json(r#"{"meme_threshold": 150}"#)).unwrap();
    assert!(!bad_thresh.ok);
    assert!(bad_thresh.error.unwrap().contains("100"));

    // 3. Simulated internal panic inside FFI boundary is caught by `catch_unwind`
    let panic_json = execute_in_ffi_envelope::<VersionData, _>(|| {
        panic!("simulated unexpected panic inside FFI worker");
    });
    let panic_resp: FfiResponse<VersionData> = serde_json::from_str(&panic_json).unwrap();
    assert!(!panic_resp.ok);
    assert!(
        panic_resp
            .error
            .unwrap()
            .contains("simulated unexpected panic")
    );
}

/// Ghost Diet FFI contract compacts unlocked bloated images (`>= 25%`) and refuses to touch
/// items carrying a `ProtectionLock`.
#[test]
fn req_and_diet_shrink_images_json_compacts_unlocked_and_skips_protected() {
    let sandbox = FfiSandbox::new("diet");

    // Stored-DEFLATE PNG compresses >90% when re-encoded by Ghost Diet
    let bloated_bytes = encode_stored_png(600, 450, |x, y| {
        [(x % 200) as u8, (y % 200) as u8, 160]
    });
    let unlocked_path = sandbox.write_with_mtime("DCIM/Camera/keeper.png", &bloated_bytes, 1_800_000_000);
    let locked_path = sandbox.write_with_mtime("DCIM/Camera/locked.png", &bloated_bytes, 1_800_000_000);
    let locked_digest_before = hash_bytes_blake3(&bloated_bytes);

    let req = ShrinkImagesRequest {
        items: vec![
            ShrinkTargetInput {
                expected_size_bytes: bloated_bytes.len() as u64,
                expected_modified_epoch_secs: 1_800_000_000,
                path: unlocked_path.to_string_lossy().into_owned(),
                content_uri: Some("content://media/external/images/media/201".to_owned()),
                protection_locks: Vec::new(),
            },
            ShrinkTargetInput {
                expected_size_bytes: bloated_bytes.len() as u64,
                expected_modified_epoch_secs: 1_800_000_000,
                path: locked_path.to_string_lossy().into_owned(),
                content_uri: Some("content://media/external/images/media/202".to_owned()),
                protection_locks: vec![ProtectionLock::FaceShieldProtected],
            },
        ],
        paths: Vec::new(),
        jpeg_quality: Some(80),
        max_edge: Some(600),
        min_savings_pct: Some(25),
    };

    let raw = shrink_images_json(&serde_json::to_string(&req).unwrap());
    let resp: FfiResponse<ShrinkImagesData> = serde_json::from_str(&raw).unwrap();
    assert!(resp.ok, "shrink error: {:?}", resp.error);
    let data = resp.data.unwrap();

    assert_eq!(data.shrunk_count, 1);
    assert_eq!(data.skipped_protected_count, 1);
    assert!(data.total_saved_bytes > (bloated_bytes.len() as u64) / 2);

    assert!(fs::metadata(&unlocked_path).unwrap().len() < (bloated_bytes.len() as u64) / 2);
    assert_eq!(
        hash_bytes_blake3(&fs::read(&locked_path).unwrap()),
        locked_digest_before,
        "protected item must remain bit-for-bit untouched"
    );
}

/// Directory-root `ScanRequest` mode also works end-to-end when `roots` is passed instead of `entries`.
#[test]
fn edge_scan_gallery_json_supports_directory_roots_and_empty_gallery() {
    let sandbox = FfiSandbox::new("roots");
    let meme_bytes = synth_meme_png(500, 500);
    sandbox.write_with_mtime(
        "WhatsApp Images/IMG-20261230-WA0099.png",
        &meme_bytes,
        1_800_000_000,
    );

    let root_req = ScanRequest {
        roots: vec![sandbox.path().to_string_lossy().into_owned()],
        now_epoch_secs: Some(1_800_000_500),
        ..ScanRequest::default()
    };
    let root_resp: FfiResponse<ScanGalleryData> =
        serde_json::from_str(&scan_gallery_json(&serde_json::to_string(&root_req).unwrap()))
            .unwrap();
    assert!(root_resp.ok);
    assert_eq!(root_resp.data.unwrap().report.memes, 1);

    // Empty gallery (0 entries, 0 roots) succeeds cleanly with 0 scanned files
    let empty_resp: FfiResponse<ScanGalleryData> =
        serde_json::from_str(&scan_gallery_json("{}")).unwrap();
    assert!(empty_resp.ok);
    assert_eq!(empty_resp.data.unwrap().report.scanned_files, 0);
}

/// REQ-AND-006: Chunked `ingest_chunk_json` (with `needs_exact_hash` size-multiplicity gating)
/// followed by `finalize_plan_json` produces the exact same `ScanResponseDto` / `ActionPlan`
/// as single-shot `scan_gallery_json`.
#[test]
fn req_and_006_chunked_ingest_and_finalize_matches_single_shot_scan_plan() {
    let sandbox = FfiSandbox::new("and006_equiv");
    let now_secs = 1_800_100_000u64;

    // 1. Camera original + exact WhatsApp duplicate (identical byte size -> needs_exact_hash = true)
    let cam_landscape = encode_stored_png(320, 240, |x, y| {
        [
            ((x * 3 + y) % 210 + 25) as u8,
            ((x + y * 5) % 190 + 35) as u8,
            ((x ^ y) % 180 + 40) as u8,
        ]
    });
    let cam_path = sandbox.write_with_mtime("DCIM/Camera/IMG_0001.png", &cam_landscape, now_secs - 9_000);
    let wa_exact_path = sandbox.write_with_mtime(
        "WhatsApp Images/IMG-20261230-WA0010.png",
        &cam_landscape,
        now_secs - 8_000,
    );

    // 2. Unlocked WhatsApp meme (unique size -> needs_exact_hash = false)
    let meme_bytes = synth_meme_png(540, 540);
    let meme_path = sandbox.write_with_mtime(
        "WhatsApp Images/IMG-20261230-WA0011.png",
        &meme_bytes,
        now_secs - 5_000,
    );

    // 3. Heuristic face-shielded WhatsApp family portrait (unique size -> needs_exact_hash = false)
    let portrait_bytes = synth_skin_portrait_png(440, 560);
    let portrait_path = sandbox.write_with_mtime(
        "WhatsApp Images/IMG-20261230-WA0012.png",
        &portrait_bytes,
        now_secs - 4_000,
    );

    // 4. Pitch-black pocket shot (unique size -> needs_exact_hash = false)
    let pocket_bytes = encode_stored_png(300, 220, |x, y| {
        let v = 2 + (((x * 17 + y * 31) % 6) as u8);
        [v, v, v]
    });
    let pocket_path = sandbox.write_with_mtime("DCIM/Camera/IMG_DARK.png", &pocket_bytes, now_secs - 3_000);

    // 5. Expired screenshot (unique size -> needs_exact_hash = false)
    let screen_bytes = encode_stored_png(360, 800, |_, y| {
        if y < 60 { [30, 40, 52] } else { [245, 246, 248] }
    });
    let screen_path = sandbox.write_with_mtime(
        "Screenshots/Screenshot_old.png",
        &screen_bytes,
        now_secs - 48 * 3_600,
    );

    // 6. Oversized Ghost Diet keeper (unique size >= diet_min_bytes -> needs_exact_hash = false)
    let bloated_bytes = encode_stored_png(420, 320, |x, y| {
        [
            ((x * 7) % 200 + 30) as u8,
            ((y * 11) % 180 + 40) as u8,
            (((x + y) * 3) % 170 + 50) as u8,
        ]
    });
    let bloated_path = sandbox.write_with_mtime("Pictures/keeper_large.png", &bloated_bytes, now_secs - 2_000);

    // 7. Corrupt unreadable image -> recorded in warnings without aborting chunk
    let corrupt_bytes = b"CORRUPT_NOT_AN_IMAGE_PAYLOAD";
    let corrupt_path = sandbox.write_with_mtime("Downloads/corrupt.jpg", corrupt_bytes, now_secs - 1_000);

    let base_entries = vec![
        AndroidMediaEntry {
            path: cam_path.to_string_lossy().into_owned(),
            content_uri: "content://media/external/images/media/601".to_owned(),
            size_bytes: Some(cam_landscape.len() as u64),
            modified_epoch_secs: Some(now_secs - 9_000),
            date_taken_epoch_secs: None,
                needs_exact_hash: None,
        },
        AndroidMediaEntry {
            path: wa_exact_path.to_string_lossy().into_owned(),
            content_uri: "content://media/external/images/media/602".to_owned(),
            size_bytes: Some(cam_landscape.len() as u64),
            modified_epoch_secs: Some(now_secs - 8_000),
            date_taken_epoch_secs: None,
                needs_exact_hash: None,
        },
        AndroidMediaEntry {
            path: meme_path.to_string_lossy().into_owned(),
            content_uri: "content://media/external/images/media/603".to_owned(),
            size_bytes: Some(meme_bytes.len() as u64),
            modified_epoch_secs: Some(now_secs - 5_000),
            date_taken_epoch_secs: None,
                needs_exact_hash: None,
        },
        AndroidMediaEntry {
            path: portrait_path.to_string_lossy().into_owned(),
            content_uri: "content://media/external/images/media/604".to_owned(),
            size_bytes: Some(portrait_bytes.len() as u64),
            modified_epoch_secs: Some(now_secs - 4_000),
            date_taken_epoch_secs: None,
                needs_exact_hash: None,
        },
        AndroidMediaEntry {
            path: pocket_path.to_string_lossy().into_owned(),
            content_uri: "content://media/external/images/media/605".to_owned(),
            size_bytes: Some(pocket_bytes.len() as u64),
            modified_epoch_secs: Some(now_secs - 3_000),
            date_taken_epoch_secs: None,
                needs_exact_hash: None,
        },
        AndroidMediaEntry {
            path: screen_path.to_string_lossy().into_owned(),
            content_uri: "content://media/external/images/media/606".to_owned(),
            size_bytes: Some(screen_bytes.len() as u64),
            modified_epoch_secs: Some(now_secs - 48 * 3_600),
            date_taken_epoch_secs: None,
                needs_exact_hash: None,
        },
        AndroidMediaEntry {
            path: bloated_path.to_string_lossy().into_owned(),
            content_uri: "content://media/external/images/media/607".to_owned(),
            size_bytes: Some(bloated_bytes.len() as u64),
            modified_epoch_secs: Some(now_secs - 2_000),
            date_taken_epoch_secs: None,
                needs_exact_hash: None,
        },
        AndroidMediaEntry {
            path: corrupt_path.to_string_lossy().into_owned(),
            content_uri: "content://media/external/images/media/608".to_owned(),
            size_bytes: Some(corrupt_bytes.len() as u64),
            modified_epoch_secs: Some(now_secs - 1_000),
            date_taken_epoch_secs: None,
                needs_exact_hash: None,
        },
    ];

    // A. Single-shot reference scan
    let single_req = ScanRequest {
        entries: base_entries.clone(),
        now_epoch_secs: Some(now_secs),
        run_id: Some("equiv-run-006".to_owned()),
        enable_ghost_diet: Some(true),
        diet_min_bytes: Some(100_000),
        ..ScanRequest::default()
    };
    let single_resp: FfiResponse<ScanResponseDto> =
        serde_json::from_str(&scan_gallery_json(&serde_json::to_string(&single_req).unwrap()))
            .unwrap();
    assert!(single_resp.ok, "single-shot error: {:?}", single_resp.error);
    let single_data = single_resp.data.unwrap();

    // B. Chunked ingestion (batch size = 3) with `needs_exact_hash` true ONLY when size_bytes repeats
    let mut size_counts: HashMap<u64, usize> = HashMap::new();
    for entry in &base_entries {
        if let Some(sz) = entry.size_bytes {
            *size_counts.entry(sz).or_insert(0) += 1;
        }
    }

    let chunk_entries: Vec<AndroidMediaEntry> = base_entries
        .iter()
        .cloned()
        .map(|mut e| {
            let repeated_size = e
                .size_bytes
                .is_some_and(|sz| size_counts.get(&sz).copied().unwrap_or(0) > 1);
            e.needs_exact_hash = Some(repeated_size);
            e
        })
        .collect();

    let mut all_records = Vec::new();
    let mut all_warnings = Vec::new();
    for chunk in chunk_entries.chunks(3) {
        let chunk_req = IngestChunkRequest {
            entries: chunk.to_vec(),
            ..IngestChunkRequest::default()
        };
        let raw_chunk = ingest_chunk_json(&serde_json::to_string(&chunk_req).unwrap());
        let parsed_chunk: FfiResponse<IngestChunkData> = serde_json::from_str(&raw_chunk).unwrap();
        assert!(parsed_chunk.ok, "chunk ingest error: {:?}", parsed_chunk.error);
        let cdata = parsed_chunk.data.unwrap();
        all_records.extend(cdata.records);
        all_warnings.extend(cdata.warnings);
    }

    assert_eq!(all_records.len(), 7);
    assert_eq!(all_warnings.len(), 1);
    // Only the 2 exact-size-matching files computed full-file BLAKE3; the other 5 skipped full-file hashing!
    assert_eq!(
        all_records.iter().filter(|r| r.exact_hash_computed).count(),
        2
    );
    assert_eq!(
        all_records.iter().filter(|r| !r.exact_hash_computed).count(),
        5
    );

    // C. Finalize plan over all ingested records
    let fin_req = FinalizePlanRequest {
        records: all_records,
        warnings: all_warnings,
        now_epoch_secs: Some(now_secs),
        run_id: Some("equiv-run-006".to_owned()),
        enable_ghost_diet: Some(true),
        diet_min_bytes: Some(100_000),
        ..FinalizePlanRequest::default()
    };
    let raw_fin = finalize_plan_json(&serde_json::to_string(&fin_req).unwrap());
    let fin_resp: FfiResponse<ScanResponseDto> = serde_json::from_str(&raw_fin).unwrap();
    assert!(fin_resp.ok, "finalize error: {:?}", fin_resp.error);
    let fin_data = fin_resp.data.unwrap();

    // Exact 1-to-1 equivalence between single-shot and chunked ingest -> finalize!
    assert_eq!(fin_data.run_id, single_data.run_id);
    assert_eq!(fin_data.trash_uris, single_data.trash_uris);
    assert_eq!(fin_data.diet_paths, single_data.diet_paths);
    assert_eq!(fin_data.actions, single_data.actions);
    assert_eq!(fin_data.report, single_data.report);
    assert_eq!(fin_data.warnings, single_data.warnings);
    assert_eq!(fin_data.items, single_data.items);
}

/// REQ-AND-006: Cached `IngestedRecord`s dynamically honor changed options (`face_shield_enabled`,
/// `screenshot_ttl_hours`, `meme_threshold`) during `finalize_plan_json`, and malformed payloads
/// return panic-safe `{ "ok": false }` envelopes.
#[test]
fn req_and_006_cached_records_dynamically_adapt_to_updated_options_and_error_envelopes() {
    let bad_chunk: FfiResponse<IngestChunkData> =
        serde_json::from_str(&ingest_chunk_json("{broken-json")).unwrap();
    assert!(!bad_chunk.ok);

    let bad_fin: FfiResponse<ScanResponseDto> =
        serde_json::from_str(&finalize_plan_json("{broken-json")).unwrap();
    assert!(!bad_fin.ok);

    let sandbox = FfiSandbox::new("and006_cache_opts");
    let now_secs = 1_800_200_000u64;
    let portrait_bytes = synth_skin_portrait_png(480, 600);
    let portrait_path = sandbox.write_with_mtime(
        "WhatsApp Images/IMG-20261230-WA0055.png",
        &portrait_bytes,
        now_secs - 48 * 3_600,
    );
    let screen_bytes = encode_stored_png(360, 800, |_, _| [246, 247, 249]);
    let screen_path = sandbox.write_with_mtime(
        "Screenshots/Screenshot_2d_old.png",
        &screen_bytes,
        now_secs - 48 * 3_600,
    );

    let chunk_req = IngestChunkRequest {
        entries: vec![
            AndroidMediaEntry {
                path: portrait_path.to_string_lossy().into_owned(),
                content_uri: "content://media/external/images/media/701".to_owned(),
                size_bytes: Some(portrait_bytes.len() as u64),
                modified_epoch_secs: Some(now_secs - 48 * 3_600),
                date_taken_epoch_secs: None,
                needs_exact_hash: Some(false),
            },
            AndroidMediaEntry {
                path: screen_path.to_string_lossy().into_owned(),
                content_uri: "content://media/external/images/media/702".to_owned(),
                size_bytes: Some(screen_bytes.len() as u64),
                modified_epoch_secs: Some(now_secs - 48 * 3_600),
                date_taken_epoch_secs: None,
                needs_exact_hash: Some(false),
            },
        ],
        ..IngestChunkRequest::default()
    };
    let ingested: FfiResponse<IngestChunkData> =
        serde_json::from_str(&ingest_chunk_json(&serde_json::to_string(&chunk_req).unwrap()))
            .unwrap();
    let cached_records = ingested.data.unwrap().records;

    // 1. With 24h TTL + Face Shield ON: screenshot (48h old) trashed, portrait shielded
    let fin_24h: FfiResponse<ScanResponseDto> = serde_json::from_str(&finalize_plan_json(
        &serde_json::to_string(&FinalizePlanRequest {
            records: cached_records.clone(),
            now_epoch_secs: Some(now_secs),
            screenshot_ttl_hours: Some(24),
            face_shield_enabled: Some(true),
            ..FinalizePlanRequest::default()
        })
        .unwrap(),
    ))
    .unwrap();
    let data_24h = fin_24h.data.unwrap();
    assert_eq!(data_24h.report.expired_screenshots, 1);
    assert_eq!(data_24h.report.face_shielded_items, 1);

    // 2. Re-finalizing SAME cached records with 7-day (168h) TTL + Face Shield OFF: 0 expired screenshots, 0 face-shielded!
    let fin_7d: FfiResponse<ScanResponseDto> = serde_json::from_str(&finalize_plan_json(
        &serde_json::to_string(&FinalizePlanRequest {
            records: cached_records,
            now_epoch_secs: Some(now_secs),
            screenshot_ttl_hours: Some(168),
            face_shield_enabled: Some(false),
            ..FinalizePlanRequest::default()
        })
        .unwrap(),
    ))
    .unwrap();
    let data_7d = fin_7d.data.unwrap();
    assert_eq!(data_7d.report.expired_screenshots, 0);
    assert_eq!(data_7d.report.face_shielded_items, 0);
}

/// Simulates Android `org.json.JSONObject`'s lack of unsigned 64-bit integer support:
/// any unquoted JSON integer exceeding `i64::MAX` (`9_223_372_036_854_775_807`) is silently
/// parsed by `org.json.JSONTokener` into IEEE-754 `Double`, losing the bottom 11 bits.
fn simulate_android_org_json_roundtrip(val: &serde_json::Value) -> serde_json::Value {
    match val {
        serde_json::Value::Number(n) => {
            if n.as_i64().is_some() {
                serde_json::Value::Number(n.clone())
            } else if let Some(u) = n.as_u64() {
                // Coerce u64 > i64::MAX into f64 (reproducing `1.0718489977818155e+19`)
                serde_json::Value::Number(serde_json::Number::from_f64(u as f64).unwrap())
            } else {
                serde_json::Value::Number(n.clone())
            }
        }
        serde_json::Value::Array(arr) => {
            serde_json::Value::Array(arr.iter().map(simulate_android_org_json_roundtrip).collect())
        }
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), simulate_android_org_json_roundtrip(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// REQ-AND-006 Regression (Samsung Galaxy A55 live bug):
/// All 64-bit unsigned IDs and perceptual hashes (`id`, `media_id`, `dhash`, `phash`) MUST
/// cross JNI JSON as lossless decimal strings so values > `i64::MAX` (`10_718_489_977_818_155_123`
/// and `u64::MAX`) survive Android `org.json.JSONObject` round-trips with zero float coercion
/// or precision loss.
#[test]
fn req_and_006_u64_ids_and_perceptual_hashes_serialize_as_lossless_strings_across_org_json() {
    const A55_LARGE_ID: u64 = 10_718_489_977_818_155_123;
    const MAX_U64_ID: u64 = u64::MAX;

    let sandbox = FfiSandbox::new("and006_u64_str");
    let now_secs = 1_800_300_000u64;
    let meme_bytes = synth_meme_png(520, 520);
    let meme_path = sandbox.write_with_mtime(
        "WhatsApp Images/IMG-20261230-WA0777.png",
        &meme_bytes,
        now_secs - 600,
    );
    let portrait_bytes = synth_skin_portrait_png(460, 580);
    let portrait_path = sandbox.write_with_mtime(
        "WhatsApp Images/IMG-20261230-WA0778.png",
        &portrait_bytes,
        now_secs - 500,
    );

    let chunk_req = IngestChunkRequest {
        entries: vec![
            AndroidMediaEntry {
                path: meme_path.to_string_lossy().into_owned(),
                content_uri: "content://media/external/images/media/801".to_owned(),
                size_bytes: Some(meme_bytes.len() as u64),
                modified_epoch_secs: Some(now_secs - 600),
                date_taken_epoch_secs: None,
                needs_exact_hash: Some(false),
            },
            AndroidMediaEntry {
                path: portrait_path.to_string_lossy().into_owned(),
                content_uri: "content://media/external/images/media/802".to_owned(),
                size_bytes: Some(portrait_bytes.len() as u64),
                modified_epoch_secs: Some(now_secs - 500),
                date_taken_epoch_secs: None,
                needs_exact_hash: Some(false),
            },
        ],
        ..IngestChunkRequest::default()
    };

    let raw_chunk_json = ingest_chunk_json(&serde_json::to_string(&chunk_req).unwrap());
    let mut chunk_val: serde_json::Value = serde_json::from_str(&raw_chunk_json).unwrap();
    assert_eq!(chunk_val["ok"], serde_json::Value::Bool(true));

    // 1. Every `id`, `media_id`, `dhash`, and `phash` emitted by `ingest_chunk_json` MUST be a JSON String!
    let records_arr = chunk_val["data"]["records"].as_array_mut().unwrap();
    assert_eq!(records_arr.len(), 2);
    for rec in records_arr.iter() {
        assert!(
            rec["item"]["id"].is_string(),
            "MediaItem.id must be serialized as a JSON string, got: {}",
            rec["item"]["id"]
        );
        assert!(
            rec["item"]["perceptual_hash"]["dhash"].is_string(),
            "PerceptualHash.dhash must be serialized as a JSON string, got: {}",
            rec["item"]["perceptual_hash"]["dhash"]
        );
        assert!(
            rec["item"]["perceptual_hash"]["phash"].is_string(),
            "PerceptualHash.phash must be serialized as a JSON string, got: {}",
            rec["item"]["perceptual_hash"]["phash"]
        );
        assert!(
            rec["meme_assessment"]["media_id"].is_string(),
            "MemeAssessment.media_id must be serialized as a JSON string, got: {}",
            rec["meme_assessment"]["media_id"]
        );
    }

    // 2. Inject exact Galaxy A55 > i64::MAX value and u64::MAX, then pass through simulated Android org.json!
    let a55_str = A55_LARGE_ID.to_string();
    let max_str = MAX_U64_ID.to_string();

    records_arr[0]["item"]["id"] = serde_json::Value::String(a55_str.clone());
    records_arr[0]["meme_assessment"]["media_id"] = serde_json::Value::String(a55_str.clone());
    records_arr[0]["item"]["perceptual_hash"]["dhash"] = serde_json::Value::String(max_str.clone());
    records_arr[0]["item"]["perceptual_hash"]["phash"] = serde_json::Value::String(a55_str.clone());

    records_arr[1]["item"]["id"] = serde_json::Value::String(max_str.clone());
    records_arr[1]["meme_assessment"]["media_id"] = serde_json::Value::String(max_str.clone());
    records_arr[1]["item"]["perceptual_hash"]["dhash"] = serde_json::Value::String(a55_str.clone());
    records_arr[1]["item"]["perceptual_hash"]["phash"] = serde_json::Value::String(max_str.clone());

    let org_json_records = simulate_android_org_json_roundtrip(&chunk_val["data"]["records"]);
    let fin_payload = serde_json::json!({
        "records": org_json_records,
        "warnings": [],
        "now_epoch_secs": now_secs,
        "run_id": "a55-u64-regression"
    });

    let raw_fin_json = finalize_plan_json(&fin_payload.to_string());

    // Confirm raw finalize JSON never contains unquoted large integers (> i64::MAX)
    assert!(
        !raw_fin_json.contains(&format!(":{a55_str}"))
            && !raw_fin_json.contains(&format!(": {a55_str}"))
            && !raw_fin_json.contains(&format!(":{max_str}"))
            && !raw_fin_json.contains(&format!(": {max_str}")),
        "raw response JSON must never emit unquoted 64-bit IDs: {raw_fin_json}"
    );
    assert!(raw_fin_json.contains(&format!("\"{a55_str}\"")));
    assert!(raw_fin_json.contains(&format!("\"{max_str}\"")));

    // Pass response JSON through simulated Android org.json and deserialize back to verify 0-bit loss!
    let fin_val: serde_json::Value = serde_json::from_str(&raw_fin_json).unwrap();
    let fin_after_org_json = simulate_android_org_json_roundtrip(&fin_val);
    let fin_resp: FfiResponse<ScanResponseDto> =
        serde_json::from_value(fin_after_org_json).unwrap();
    assert!(fin_resp.ok, "finalize failed: {:?}", fin_resp.error);
    let data = fin_resp.data.unwrap();

    // Exact bit-for-bit preservation of bottom bits (`...155123` and `u64::MAX`)!
    assert_eq!(data.actions.len(), 1);
    assert_eq!(data.actions[0].media_id, A55_LARGE_ID);
    assert!(data.items.iter().any(|i| i.media_id == A55_LARGE_ID));
    assert!(data.items.iter().any(|i| i.media_id == MAX_U64_ID));
}

/// Step 1 telemetry: `ingest_chunk_json` reports per-phase `io_exif_ms`, `decode_ms`, and
/// `resize_and_features_ms` inside `data.timings` for both `needs_exact_hash = true` and `false`.
#[test]
fn step1_ingest_chunk_reports_phase_timing_telemetry() {
    let sandbox = FfiSandbox::new("step1_timings");
    let now_secs = 1_800_400_000u64;

    let meme_bytes = synth_meme_png(640, 640);
    let portrait_bytes = synth_skin_portrait_png(640, 800);
    let mut entries = Vec::new();
    for i in 0..4u64 {
        let bytes = if i % 2 == 0 {
            &meme_bytes
        } else {
            &portrait_bytes
        };
        let path = sandbox.write_with_mtime(
            &format!("WhatsApp Images/IMG-20270102-WA000{i}.png"),
            bytes,
            now_secs - i * 10,
        );
        entries.push(AndroidMediaEntry {
            path: path.to_string_lossy().into_owned(),
            content_uri: format!("content://media/external/images/media/{}", 900 + i),
            size_bytes: Some(bytes.len() as u64),
            modified_epoch_secs: Some(now_secs - i * 10),
            date_taken_epoch_secs: None,
            needs_exact_hash: Some(i % 2 == 0),
        });
    }

    let req = IngestChunkRequest {
        entries,
        ..IngestChunkRequest::default()
    };
    let raw = ingest_chunk_json(&serde_json::to_string(&req).unwrap());
    let val: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(val["ok"], serde_json::Value::Bool(true));

    let timings = val["data"]["timings"]
        .as_object()
        .expect("data.timings object must be present");
    let io_ms = timings
        .get("io_exif_ms")
        .and_then(serde_json::Value::as_u64)
        .expect("io_exif_ms must be present as u64");
    let decode_ms = timings
        .get("decode_ms")
        .and_then(serde_json::Value::as_u64)
        .expect("decode_ms must be present as u64");
    let feat_ms = timings
        .get("resize_and_features_ms")
        .and_then(serde_json::Value::as_u64)
        .expect("resize_and_features_ms must be present as u64");

    assert!(
        io_ms + decode_ms + feat_ms > 0,
        "expected non-zero measured chunk timing telemetry, got io={io_ms}ms decode={decode_ms}ms features={feat_ms}ms"
    );
}

/// REQ-AND-006 (Step 2): Rust-owned `chaff_ingest_cache.v3.json` pipeline
/// (`diff_cache_json` -> `ingest_chunk_to_cache_json` -> `finalize_from_cache_json`)
/// never sends cached record JSON back to Kotlin, produces the exact same `ActionPlan`
/// as single-shot `scan_gallery_json`, hits 100% cache on rescan, and upgrades cached
/// entries when a same-size twin appears.
#[test]
fn req_and_006_step2_rust_owned_cache_diff_ingest_finalize_equivalence() {
    let sandbox = FfiSandbox::new("step2_rust_cache");
    let cache_path = sandbox.path().join("chaff_ingest_cache.v3.json");
    let cache_path_str = cache_path.to_string_lossy().into_owned();
    let now_secs = 1_800_500_000u64;

    // Seed a legacy v2 cache file — Rust MUST safely ignore it and rebuild v3
    fs::write(&cache_path, r#"{"schema_version":2,"entries":[]}"#).unwrap();

    // Cool blue/teal landscape tones (distinct from skin chroma so Face Shield targets portrait_bytes only)
    let cam_bytes = encode_stored_png(320, 240, |x, y| {
        [
            ((x + y) % 50 + 15) as u8,
            ((x * 2 + y) % 90 + 70) as u8,
            ((x ^ y) % 100 + 130) as u8,
        ]
    });
    let meme_bytes = synth_meme_png(520, 520);
    let portrait_bytes = synth_skin_portrait_png(460, 580);
    let screen_bytes = encode_stored_png(360, 800, |_, y| {
        if y < 60 { [25, 35, 45] } else { [248, 248, 250] }
    });
    let corrupt_bytes = b"NOT_AN_IMAGE";

    let cam_path = sandbox.write_with_mtime("DCIM/Camera/IMG_10.png", &cam_bytes, now_secs - 9_000);
    let meme_path = sandbox.write_with_mtime("WhatsApp Images/IMG-WA10.png", &meme_bytes, now_secs - 5_000);
    let portrait_path = sandbox.write_with_mtime("WhatsApp Images/IMG-WA11.png", &portrait_bytes, now_secs - 4_000);
    let screen_path = sandbox.write_with_mtime("Screenshots/Screenshot_old.png", &screen_bytes, now_secs - 48 * 3_600);
    let corrupt_path = sandbox.write_with_mtime("Downloads/bad.jpg", corrupt_bytes, now_secs - 1_000);

    let initial_entries = vec![
        AndroidMediaEntry {
            path: cam_path.to_string_lossy().into_owned(),
            content_uri: "content://media/external/images/media/1001".to_owned(),
            size_bytes: Some(cam_bytes.len() as u64),
            modified_epoch_secs: Some(now_secs - 9_000),
            date_taken_epoch_secs: None,
                needs_exact_hash: None,
        },
        AndroidMediaEntry {
            path: meme_path.to_string_lossy().into_owned(),
            content_uri: "content://media/external/images/media/1002".to_owned(),
            size_bytes: Some(meme_bytes.len() as u64),
            modified_epoch_secs: Some(now_secs - 5_000),
            date_taken_epoch_secs: None,
                needs_exact_hash: None,
        },
        AndroidMediaEntry {
            path: portrait_path.to_string_lossy().into_owned(),
            content_uri: "content://media/external/images/media/1003".to_owned(),
            size_bytes: Some(portrait_bytes.len() as u64),
            modified_epoch_secs: Some(now_secs - 4_000),
            date_taken_epoch_secs: None,
                needs_exact_hash: None,
        },
        AndroidMediaEntry {
            path: screen_path.to_string_lossy().into_owned(),
            content_uri: "content://media/external/images/media/1004".to_owned(),
            size_bytes: Some(screen_bytes.len() as u64),
            modified_epoch_secs: Some(now_secs - 48 * 3_600),
            date_taken_epoch_secs: None,
                needs_exact_hash: None,
        },
        AndroidMediaEntry {
            path: corrupt_path.to_string_lossy().into_owned(),
            content_uri: "content://media/external/images/media/1005".to_owned(),
            size_bytes: Some(corrupt_bytes.len() as u64),
            modified_epoch_secs: Some(now_secs - 1_000),
            date_taken_epoch_secs: None,
                needs_exact_hash: None,
        },
    ];

    let entries_json = serde_json::to_string(&initial_entries).unwrap();

    // 1. Diff on cold/legacy cache -> all 5 entries missing, 0 cache hits, unique sizes -> needs_exact_hash = false
    let diff1_raw = diff_cache_json(&cache_path_str, &entries_json);
    let diff1: FfiResponse<DiffCacheData> = serde_json::from_str(&diff1_raw).unwrap();
    assert!(diff1.ok, "diff1 error: {:?}", diff1.error);
    let diff1_data = diff1.data.unwrap();
    assert_eq!(diff1_data.total_entries, 5);
    assert_eq!(diff1_data.cache_hits, 0);
    assert_eq!(diff1_data.missing.len(), 5);
    assert!(diff1_data.missing.iter().all(|m| !m.needs_exact_hash));

    // 2. Chunked ingest directly into Rust-managed cache (chunks of 2)
    let mut warnings = Vec::new();
    for chunk in diff1_data.missing.chunks(2) {
        let batch_entries: Vec<AndroidMediaEntry> = chunk
            .iter()
            .map(|m| {
                let mut e = initial_entries[m.index].clone();
                e.needs_exact_hash = Some(m.needs_exact_hash);
                e
            })
            .collect();
        let req = IngestChunkRequest {
            entries: batch_entries,
            ..IngestChunkRequest::default()
        };
        let raw_chunk = ingest_chunk_to_cache_json(&cache_path_str, &serde_json::to_string(&req).unwrap());
        let parsed: FfiResponse<IngestChunkToCacheData> = serde_json::from_str(&raw_chunk).unwrap();
        assert!(parsed.ok, "ingest_chunk_to_cache error: {:?}", parsed.error);
        // Lean response MUST NOT contain a `records` array
        let v: serde_json::Value = serde_json::from_str(&raw_chunk).unwrap();
        assert!(v["data"].get("records").is_none());
        warnings.extend(parsed.data.unwrap().warnings);
    }
    assert_eq!(warnings.len(), 1);
    assert!(cache_path.exists());
    let cache_disk_val: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&cache_path).unwrap()).unwrap();
    assert_eq!(cache_disk_val["schema_version"], 4);
    assert!(!cache_path.with_extension("v3.json.tmp").exists());

    // 3. Finalize directly from Rust cache and verify 1-to-1 equivalence with single-shot scan
    let opts = FinalizeOptionsRequest {
        warnings: warnings.clone(),
        now_epoch_secs: Some(now_secs),
        run_id: Some("step2-equiv".to_owned()),
        screenshot_ttl_hours: Some(24),
        face_shield_enabled: Some(true),
        ..FinalizeOptionsRequest::default()
    };
    let fin_raw = finalize_from_cache_json(
        &cache_path_str,
        &entries_json,
        &serde_json::to_string(&opts).unwrap(),
    );
    let fin_resp: FfiResponse<ScanResponseDto> = serde_json::from_str(&fin_raw).unwrap();
    assert!(fin_resp.ok, "finalize_from_cache error: {:?}", fin_resp.error);
    let fin_data = fin_resp.data.unwrap();

    let single_req = ScanRequest {
        entries: initial_entries.clone(),
        now_epoch_secs: Some(now_secs),
        run_id: Some("step2-equiv".to_owned()),
        screenshot_ttl_hours: Some(24),
        face_shield_enabled: Some(true),
        ..ScanRequest::default()
    };
    let single_resp: FfiResponse<ScanResponseDto> =
        serde_json::from_str(&scan_gallery_json(&serde_json::to_string(&single_req).unwrap()))
            .unwrap();
    let single_data = single_resp.data.unwrap();

    assert_eq!(fin_data.trash_uris, single_data.trash_uris);
    assert_eq!(fin_data.actions, single_data.actions);
    assert_eq!(fin_data.report, single_data.report);
    assert_eq!(fin_data.items, single_data.items);
    assert_eq!(fin_data.warnings, single_data.warnings);

    // 4. Repeat diff on valid 4 images -> 100% cache hit!
    let valid_entries: Vec<AndroidMediaEntry> = initial_entries[..4].to_vec();
    let diff2_raw = diff_cache_json(&cache_path_str, &serde_json::to_string(&valid_entries).unwrap());
    let diff2: FfiResponse<DiffCacheData> = serde_json::from_str(&diff2_raw).unwrap();
    assert_eq!(diff2.data.as_ref().unwrap().cache_hits, 4);
    assert!(diff2.data.as_ref().unwrap().missing.is_empty());

    // 5. Add a same-size WhatsApp duplicate of camera photo -> BOTH cam (index 0) and twin (index 4)
    // must be returned in `missing` with `needs_exact_hash = true`!
    let wa_dup_path = sandbox.write_with_mtime("WhatsApp Images/IMG-WA-DUP.png", &cam_bytes, now_secs - 300);
    let mut expanded_entries = valid_entries;
    expanded_entries.push(AndroidMediaEntry {
        path: wa_dup_path.to_string_lossy().into_owned(),
        content_uri: "content://media/external/images/media/1006".to_owned(),
        size_bytes: Some(cam_bytes.len() as u64),
        modified_epoch_secs: Some(now_secs - 300),
        date_taken_epoch_secs: None,
                needs_exact_hash: None,
    });
    let diff3_raw = diff_cache_json(&cache_path_str, &serde_json::to_string(&expanded_entries).unwrap());
    let diff3: FfiResponse<DiffCacheData> = serde_json::from_str(&diff3_raw).unwrap();
    let diff3_data = diff3.data.unwrap();
    assert_eq!(diff3_data.cache_hits, 3);
    assert_eq!(diff3_data.missing.len(), 2);
    assert!(diff3_data.missing.iter().all(|m| m.needs_exact_hash));

    // Ingest those 2 upgraded entries and confirm exact duplicate is caught with Camera kept
    let upgrade_req = IngestChunkRequest {
        entries: diff3_data
            .missing
            .iter()
            .map(|m| {
                let mut e = expanded_entries[m.index].clone();
                e.needs_exact_hash = Some(m.needs_exact_hash);
                e
            })
            .collect(),
        ..IngestChunkRequest::default()
    };
    let upgrade_resp: FfiResponse<IngestChunkToCacheData> = serde_json::from_str(
        &ingest_chunk_to_cache_json(&cache_path_str, &serde_json::to_string(&upgrade_req).unwrap()),
    )
    .unwrap();
    assert!(upgrade_resp.ok);

    let fin2_resp: FfiResponse<ScanResponseDto> = serde_json::from_str(&finalize_from_cache_json(
        &cache_path_str,
        &serde_json::to_string(&expanded_entries).unwrap(),
        &serde_json::to_string(&FinalizeOptionsRequest {
            now_epoch_secs: Some(now_secs),
            screenshot_ttl_hours: Some(168), // dynamic option change: 7-day TTL -> 0 expired screenshots
            face_shield_enabled: Some(true),
            ..FinalizeOptionsRequest::default()
        })
        .unwrap(),
    ))
    .unwrap();
    let fin2 = fin2_resp.data.unwrap();
    assert_eq!(fin2.report.exact_duplicates, 1);
    assert_eq!(fin2.report.expired_screenshots, 0);
    assert!(fin2.trash_uris.contains(&"content://media/external/images/media/1006".to_owned()));
    assert!(!fin2.trash_uris.contains(&"content://media/external/images/media/1001".to_owned()));

    // 6. Malformed JSON returns panic-safe ok:false envelope
    let bad: FfiResponse<DiffCacheData> =
        serde_json::from_str(&diff_cache_json(&cache_path_str, "{not-json")).unwrap();
    assert!(!bad.ok);
}

/// Step 3: `flush_to_disk: false` keeps ingested chunks in memory without rewriting
/// `chaff_ingest_cache.v3.json` until an explicit `flush_to_disk: true` (or finalize) runs.
#[test]
fn step3_ingest_chunk_to_cache_batches_disk_flushes_until_flush_true() {
    let sandbox = FfiSandbox::new("step3_flush_batch");
    let cache_path = sandbox.path().join("chaff_ingest_cache.v3.json");
    let cache_path_str = cache_path.to_string_lossy().into_owned();
    let now_secs = 1_800_600_000u64;

    let meme_bytes = synth_meme_png(480, 480);
    let portrait_bytes = synth_skin_portrait_png(440, 560);
    let p1 = sandbox.write_with_mtime("WhatsApp Images/IMG-F1.png", &meme_bytes, now_secs - 200);
    let p2 = sandbox.write_with_mtime("WhatsApp Images/IMG-F2.png", &portrait_bytes, now_secs - 100);

    let e1 = AndroidMediaEntry {
        path: p1.to_string_lossy().into_owned(),
        content_uri: "content://media/external/images/media/2001".to_owned(),
        size_bytes: Some(meme_bytes.len() as u64),
        modified_epoch_secs: Some(now_secs - 200),
        date_taken_epoch_secs: None,
                needs_exact_hash: Some(false),
    };
    let e2 = AndroidMediaEntry {
        path: p2.to_string_lossy().into_owned(),
        content_uri: "content://media/external/images/media/2002".to_owned(),
        size_bytes: Some(portrait_bytes.len() as u64),
        modified_epoch_secs: Some(now_secs - 100),
        date_taken_epoch_secs: None,
                needs_exact_hash: Some(false),
    };

    // 1. Chunk 1 with flush_to_disk = false -> file MUST NOT exist on disk yet
    let req1 = IngestChunkRequest {
        entries: vec![e1.clone()],
        flush_to_disk: Some(false),
        ..IngestChunkRequest::default()
    };
    let r1: FfiResponse<IngestChunkToCacheData> = serde_json::from_str(
        &ingest_chunk_to_cache_json(&cache_path_str, &serde_json::to_string(&req1).unwrap()),
    )
    .unwrap();
    assert!(r1.ok);
    assert_eq!(r1.data.unwrap().ingested_count, 1);
    assert!(
        !cache_path.exists(),
        "flush_to_disk=false must defer writing chaff_ingest_cache.v3.json"
    );

    let diff: FfiResponse<DiffCacheData> = serde_json::from_str(&diff_cache_json(
        &cache_path_str,
        &serde_json::to_string(&req1.entries).unwrap(),
    )).unwrap();
    assert_eq!(diff.data.unwrap().cache_hits, 1, "a concurrent diff must see dirty records");
    assert!(!cache_path.exists());

    // 2. Chunk 2 with flush_to_disk = true -> both entries persisted atomically
    let req2 = IngestChunkRequest {
        entries: vec![e2.clone()],
        flush_to_disk: Some(true),
        ..IngestChunkRequest::default()
    };
    let r2: FfiResponse<IngestChunkToCacheData> = serde_json::from_str(
        &ingest_chunk_to_cache_json(&cache_path_str, &serde_json::to_string(&req2).unwrap()),
    )
    .unwrap();
    assert!(r2.ok);
    assert!(cache_path.exists());
    let disk_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&cache_path).unwrap()).unwrap();
    assert_eq!(disk_json["schema_version"], 4);
    assert_eq!(disk_json["entries"].as_array().unwrap().len(), 2);

    // 3. Finalize sees both cached entries and surfaces plain-language meme signal tags
    let fin: FfiResponse<ScanResponseDto> = serde_json::from_str(&finalize_from_cache_json(
        &cache_path_str,
        &serde_json::to_string(&vec![e1, e2]).unwrap(),
        "{}",
    ))
    .unwrap();
    assert!(fin.ok);
    let data = fin.data.unwrap();
    assert_eq!(data.report.scanned_files, 2);
    let meme_act = data
        .actions
        .iter()
        .find(|a| a.clutter_kind == ClutterKind::Meme)
        .expect("expected flagged meme action");
    assert!(
        meme_act.signals.iter().any(|s| s == "Caption bar with text"),
        "expected plain-language caption bar tag, got {:?}",
        meme_act.signals
    );
    assert!(
        meme_act.signals.iter().any(|s| s == "WhatsApp / Downloads"),
        "expected plain-language origin tag, got {:?}",
        meme_act.signals
    );

    // 4. Empty entries with flush_to_disk = true (cancel checkpoint) succeeds cleanly
    let cancel_flush: FfiResponse<IngestChunkToCacheData> = serde_json::from_str(
        &ingest_chunk_to_cache_json(&cache_path_str, r#"{"entries":[],"flush_to_disk":true}"#),
    )
    .unwrap();
    assert!(cancel_flush.ok);
}

/// Step 5: `ScanGalleryData` exposes dedicated `social_items` separated from `Memes`, classifies
/// `Sent` and `RepeatedForward` sub-groups, keeps lossless string `media_id`, and NEVER includes
/// `DCIM/Camera` originals (`REQ-SOC-001..003`).
#[test]
fn step5_ffi_social_items_separated_from_memes_and_excludes_camera() {
    let sandbox = FfiSandbox::new("step5_social_ffi");
    let now_secs = 1_800_700_000u64;

    let meme_bytes = synth_meme_png(480, 480);
    let cam_bytes = encode_stored_png(400, 300, |x, y| {
        [
            ((x * 120) / 400) as u8,
            (90 + (y * 100) / 300) as u8,
            (180 + (x * 60) / 400) as u8,
        ]
    });

    let wa_recv = sandbox.write_with_mtime("WhatsApp Images/IMG-20261231-WA0101.png", &meme_bytes, now_secs - 500);
    let wa_sent = sandbox.write_with_mtime("WhatsApp Images/Sent/IMG-20261231-WA0102.png", &meme_bytes, now_secs - 400);
    let ig_pic = sandbox.write_with_mtime("Pictures/Instagram/post_01.png", &cam_bytes, now_secs - 300);
    let camera_orig = sandbox.write_with_mtime("DCIM/Camera/IMG-20261231-WA9999.png", &cam_bytes, now_secs - 200);

    let req = ScanRequest {
        entries: vec![
            AndroidMediaEntry {
                path: wa_recv.to_string_lossy().into_owned(),
                content_uri: "content://media/external/images/media/5001".to_owned(),
                size_bytes: Some(meme_bytes.len() as u64),
                modified_epoch_secs: Some(now_secs - 500),
                date_taken_epoch_secs: None,
                needs_exact_hash: Some(true),
            },
            AndroidMediaEntry {
                path: wa_sent.to_string_lossy().into_owned(),
                content_uri: "content://media/external/images/media/5002".to_owned(),
                size_bytes: Some(meme_bytes.len() as u64),
                modified_epoch_secs: Some(now_secs - 400),
                date_taken_epoch_secs: None,
                needs_exact_hash: Some(true),
            },
            AndroidMediaEntry {
                path: ig_pic.to_string_lossy().into_owned(),
                content_uri: "content://media/external/images/media/5003".to_owned(),
                size_bytes: Some(cam_bytes.len() as u64),
                modified_epoch_secs: Some(now_secs - 300),
                date_taken_epoch_secs: None,
                needs_exact_hash: Some(true),
            },
            AndroidMediaEntry {
                path: camera_orig.to_string_lossy().into_owned(),
                content_uri: "content://media/external/images/media/5004".to_owned(),
                size_bytes: Some(cam_bytes.len() as u64),
                modified_epoch_secs: Some(now_secs - 200),
                date_taken_epoch_secs: None,
                needs_exact_hash: Some(true),
            },
        ],
        now_epoch_secs: Some(now_secs),
        ..ScanRequest::default()
    };

    let raw = scan_gallery_json(&serde_json::to_string(&req).unwrap());
    let resp: FfiResponse<ScanResponseDto> = serde_json::from_str(&raw).unwrap();
    assert!(resp.ok, "unexpected error: {:?}", resp.error);
    let data = resp.data.unwrap();

    // Camera original MUST NEVER appear in social_items
    assert!(
        data.social_items.iter().all(|s| !s.path.contains("DCIM/Camera") && !s.path.contains("DCIM\\Camera")),
        "DCIM/Camera original leaked into social_items: {:?}",
        data.social_items
    );
    assert_eq!(data.report.social_items, 3);
    assert_eq!(data.social_items.len(), 3);

    let recv = data
        .social_items
        .iter()
        .find(|s| s.content_uri.as_deref() == Some("content://media/external/images/media/5001"))
        .unwrap();
    assert_eq!(recv.app, chaff_core::SocialApp::WhatsApp);
    assert_eq!(recv.sub_group, chaff_core::SocialSubGroup::RepeatedForward);
    assert!(recv.is_duplicate_or_forward);
    assert!(recv.duplicate_badge.is_some());

    let sent = data
        .social_items
        .iter()
        .find(|s| s.content_uri.as_deref() == Some("content://media/external/images/media/5002"))
        .unwrap();
    assert_eq!(sent.app, chaff_core::SocialApp::WhatsApp);
    assert_eq!(sent.sub_group, chaff_core::SocialSubGroup::Sent);

    let ig = data
        .social_items
        .iter()
        .find(|s| s.content_uri.as_deref() == Some("content://media/external/images/media/5003"))
        .unwrap();
    assert_eq!(ig.app, chaff_core::SocialApp::Instagram);
}

/// Step 6: `ScanGalleryData` exposes full `burst_groups` with suggested winner + all siblings,
/// plain-language winner reason, `span_secs <= 30`, and `MediaStore DATE_TAKEN` precedence (`REQ-DUP-003`).
#[test]
fn step6_ffi_emits_burst_groups_with_scores_and_reasons() {
    let sandbox = FfiSandbox::new("step6_burst_ffi");
    let now_secs = 1_800_800_000u64;

    let sharp_bytes = encode_stored_png(320, 240, |x, y| {
        let base_r = (30 + (x * 190) / 320) as u8;
        let base_g = (30 + (y * 190) / 240) as u8;
        let base_b = (200 - (x * 120) / 320) as u8;
        let in_center = x > 80 && x < 240 && y > 60 && y < 180;
        let detail: i16 = if in_center && ((x / 2) + (y / 2)).is_multiple_of(2) {
            24
        } else if in_center {
            -24
        } else {
            0
        };
        [
            (i16::from(base_r) + detail).clamp(16, 238) as u8,
            (i16::from(base_g) + detail).clamp(16, 238) as u8,
            (i16::from(base_b) + detail).clamp(16, 238) as u8,
        ]
    });
    let soft_bytes = encode_stored_png(320, 240, |x, y| {
        [
            (30 + (x * 190) / 320) as u8,
            (30 + (y * 190) / 240) as u8,
            (200 - (x * 120) / 320) as u8,
        ]
    });

    let p_soft = sandbox.write_with_mtime("DCIM/Camera/BURST_1.png", &soft_bytes, now_secs - 5000);
    let p_sharp = sandbox.write_with_mtime("DCIM/Camera/BURST_2.png", &sharp_bytes, now_secs - 5);

    // Wildly separated DATE_MODIFIED, but DATE_TAKEN places them 3s apart -> MUST burst!
    let req = ScanRequest {
        entries: vec![
            AndroidMediaEntry {
                path: p_soft.to_string_lossy().into_owned(),
                content_uri: "content://media/external/images/media/6001".to_owned(),
                size_bytes: Some(soft_bytes.len() as u64),
                modified_epoch_secs: Some(now_secs - 5000),
                date_taken_epoch_secs: Some(now_secs - 100),
                needs_exact_hash: Some(false),
            },
            AndroidMediaEntry {
                path: p_sharp.to_string_lossy().into_owned(),
                content_uri: "content://media/external/images/media/6002".to_owned(),
                size_bytes: Some(sharp_bytes.len() as u64),
                modified_epoch_secs: Some(now_secs - 5),
                date_taken_epoch_secs: Some(now_secs - 97),
                needs_exact_hash: Some(false),
            },
        ],
        now_epoch_secs: Some(now_secs),
        ..ScanRequest::default()
    };

    let raw = scan_gallery_json(&serde_json::to_string(&req).unwrap());
    let resp: FfiResponse<ScanResponseDto> = serde_json::from_str(&raw).unwrap();
    assert!(resp.ok, "unexpected error: {:?}", resp.error);
    let data = resp.data.unwrap();

    assert_eq!(data.burst_groups.len(), 1, "DATE_TAKEN must pair both frames into 1 burst");
    let burst = &data.burst_groups[0];
    assert_eq!(burst.span_secs, 3);
    assert_eq!(burst.frames.len(), 2);
    assert_eq!(
        burst.suggested_winner_uri.as_deref(),
        Some("content://media/external/images/media/6002")
    );
    assert!(
        burst.reason.contains("Sharpest focus"),
        "expected plain-language sharpness reason, got {:?}",
        burst.reason
    );
    assert_eq!(burst.frames.iter().filter(|f| f.is_suggested_winner).count(), 1);
}

/// Regression: Unchanged corrupt/unsupported files emitting `ScanWarning` MUST be recorded in
/// cache `schema_version = 4` `skipped` list so repeat `diff_cache_json` treats them as cache hits
/// instead of re-ingesting them on every scan, while changed mtimes/sizes retry cleanly.
#[test]
fn fix_skipped_cache_v4_prevents_rescanning_unchanged_corrupt_files() {
    let sandbox = FfiSandbox::new("fix_skipped_v4");
    let cache_path = sandbox.path().join("chaff_ingest_cache.v3.json");
    let cache_path_str = cache_path.to_string_lossy().into_owned();
    let now_secs = 1_800_900_000u64;

    let valid_bytes = synth_meme_png(480, 480);
    let corrupt_bytes = b"not-a-valid-image-payload-at-all".to_vec();
    let p_valid = sandbox.write_with_mtime("WhatsApp Images/ok.png", &valid_bytes, now_secs - 200);
    let p_corrupt =
        sandbox.write_with_mtime("DCIM/Camera/bad_heic_stub.jpg", &corrupt_bytes, now_secs - 100);

    let e_valid = AndroidMediaEntry {
        path: p_valid.to_string_lossy().into_owned(),
        content_uri: "content://media/external/images/media/8001".to_owned(),
        size_bytes: Some(valid_bytes.len() as u64),
        modified_epoch_secs: Some(now_secs - 200),
        date_taken_epoch_secs: None,
        needs_exact_hash: Some(false),
    };
    let e_corrupt = AndroidMediaEntry {
        path: p_corrupt.to_string_lossy().into_owned(),
        content_uri: "content://media/external/images/media/8002".to_owned(),
        size_bytes: Some(corrupt_bytes.len() as u64),
        modified_epoch_secs: Some(now_secs - 100),
        date_taken_epoch_secs: None,
        needs_exact_hash: Some(false),
    };

    let entries = vec![e_valid.clone(), e_corrupt.clone()];
    let entries_json = serde_json::to_string(&entries).unwrap();

    // 1. Cold scan: both missing
    let diff1: FfiResponse<DiffCacheData> =
        serde_json::from_str(&diff_cache_json(&cache_path_str, &entries_json)).unwrap();
    assert!(diff1.ok);
    assert_eq!(diff1.data.unwrap().missing.len(), 2);

    // 2. Ingest chunk: 1 valid record + 1 warning -> cache v4 records skipped entry on disk
    let chunk_req = IngestChunkRequest {
        entries: entries.clone(),
        flush_to_disk: Some(true),
        ..IngestChunkRequest::default()
    };
    let ing: FfiResponse<IngestChunkToCacheData> = serde_json::from_str(
        &ingest_chunk_to_cache_json(&cache_path_str, &serde_json::to_string(&chunk_req).unwrap()),
    )
    .unwrap();
    assert!(ing.ok);
    let ing_data = ing.data.unwrap();
    assert_eq!(ing_data.ingested_count, 1);
    assert_eq!(ing_data.warnings.len(), 1);

    let disk_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&cache_path).unwrap()).unwrap();
    assert_eq!(disk_json["schema_version"], 4);
    assert_eq!(disk_json["entries"].as_array().unwrap().len(), 1);
    assert_eq!(disk_json["skipped"].as_array().unwrap().len(), 1);
    assert_eq!(
        disk_json["skipped"][0]["path"].as_str(),
        Some(e_corrupt.path.as_str())
    );
    assert_eq!(
        disk_json["skipped"][0]["size_bytes"].as_u64(),
        Some(corrupt_bytes.len() as u64)
    );
    assert_eq!(
        disk_json["skipped"][0]["modified_epoch_secs"].as_u64(),
        Some(now_secs - 100)
    );

    // 3. Repeat diff with unchanged files: BOTH are cache hits, missing is EMPTY!
    let diff2: FfiResponse<DiffCacheData> =
        serde_json::from_str(&diff_cache_json(&cache_path_str, &entries_json)).unwrap();
    assert!(diff2.ok);
    let d2 = diff2.data.unwrap();
    assert_eq!(d2.cache_hits, 2);
    assert!(
        d2.missing.is_empty(),
        "unchanged unreadable file must not be re-ingested: {:?}",
        d2.missing
    );

    // 4. Changing mtime of previously skipped file puts ONLY that file back in missing
    let mut e_corrupt_updated = e_corrupt.clone();
    e_corrupt_updated.modified_epoch_secs = Some(now_secs - 50);
    let updated_entries_json =
        serde_json::to_string(&vec![e_valid.clone(), e_corrupt_updated]).unwrap();
    let diff3: FfiResponse<DiffCacheData> =
        serde_json::from_str(&diff_cache_json(&cache_path_str, &updated_entries_json)).unwrap();
    assert!(diff3.ok);
    let d3 = diff3.data.unwrap();
    assert_eq!(d3.cache_hits, 1);
    assert_eq!(d3.missing.len(), 1);
    assert_eq!(d3.missing[0].index, 1);

    // 5. Fallback compatibility: schema_version = 3 cache file still migrates valid entries
    let mut v3_json = disk_json.clone();
    v3_json["schema_version"] = serde_json::json!(3);
    v3_json.as_object_mut().unwrap().remove("skipped");
    fs::write(&cache_path, serde_json::to_string(&v3_json).unwrap()).unwrap();
    let diff_v3: FfiResponse<DiffCacheData> =
        serde_json::from_str(&diff_cache_json(&cache_path_str, &entries_json)).unwrap();
    assert!(diff_v3.ok);
    let dv3 = diff_v3.data.unwrap();
    assert_eq!(dv3.cache_hits, 1, "valid v3 entry must migrate without re-decode");
    assert_eq!(dv3.missing.len(), 1, "corrupt entry retries once to enter v4 skipped list");
}

/// Regression: `ScanGalleryData` emits `duplicate_groups` pairing the kept Original with its
/// exact/near copies including folder labels, dimensions, sizes, URIs, and hash distances.
#[test]
fn ffi_emits_duplicate_groups_with_winner_and_copies() {
    let sandbox = FfiSandbox::new("dup_groups_ffi");
    let now_secs = 1_801_000_000u64;
    let bytes = encode_stored_png(320, 240, |x, y| {
        [((x * 180) / 320) as u8, ((y * 160) / 240) as u8, 128u8]
    });
    let orig = sandbox.write_with_mtime("DCIM/Camera/PXL_ORIG.png", &bytes, now_secs - 500);
    let copy = sandbox.write_with_mtime("WhatsApp Images/IMG-DUP.png", &bytes, now_secs - 100);

    let req = ScanRequest {
        entries: vec![
            AndroidMediaEntry {
                path: orig.to_string_lossy().into_owned(),
                content_uri: "content://media/external/images/media/9101".to_owned(),
                size_bytes: Some(bytes.len() as u64),
                modified_epoch_secs: Some(now_secs - 500),
                date_taken_epoch_secs: None,
                needs_exact_hash: Some(true),
            },
            AndroidMediaEntry {
                path: copy.to_string_lossy().into_owned(),
                content_uri: "content://media/external/images/media/9102".to_owned(),
                size_bytes: Some(bytes.len() as u64),
                modified_epoch_secs: Some(now_secs - 100),
                date_taken_epoch_secs: None,
                needs_exact_hash: Some(true),
            },
        ],
        now_epoch_secs: Some(now_secs),
        ..ScanRequest::default()
    };

    let raw = scan_gallery_json(&serde_json::to_string(&req).unwrap());
    let resp: FfiResponse<ScanResponseDto> = serde_json::from_str(&raw).unwrap();
    assert!(resp.ok, "unexpected error: {:?}", resp.error);
    let data = resp.data.unwrap();

    assert_eq!(data.duplicate_groups.len(), 1);
    let grp = &data.duplicate_groups[0];
    assert!(grp.is_exact);
    assert_eq!(grp.winner.content_uri.as_deref(), Some("content://media/external/images/media/9101"));
    assert_eq!(grp.winner.folder_label, "Camera");
    assert_eq!(grp.winner.width, 320);
    assert_eq!(grp.winner.height, 240);
    assert_eq!(grp.copies.len(), 1);
    assert_eq!(grp.copies[0].content_uri.as_deref(), Some("content://media/external/images/media/9102"));
    assert_eq!(grp.copies[0].folder_label, "WhatsApp Images");
    assert_eq!(grp.copies[0].dhash_distance, 0);
    assert_eq!(grp.copies[0].phash_distance, 0);
}

#[test]
fn wave1_duplicate_and_camera_face_locks_survive_wire_mapping() {
    let dir = FfiSandbox::new("locked");
    let bytes = encode_stored_png(64, 64, |_, _| [0; 3]);
    let camera = dir.write_with_mtime("Camera/a.png", &bytes, 100);
    let copy = dir.write_with_mtime("WhatsApp Images/b.png", &bytes, 100);
    let request = serde_json::json!({
        "entries":[{"path":camera,"content_uri":"content://a"},{"path":copy,"content_uri":"content://b"}],
        "face_scores":{"content://a":95,"content://b":91}
    });
    let out: serde_json::Value =
        serde_json::from_str(&scan_gallery_json(&request.to_string())).unwrap();
    let group = &out["data"]["duplicate_groups"][0];
    assert_eq!(
        group["copies"][0]["protection_locks"],
        serde_json::json!(["FaceShieldProtected"])
    );
    assert!(
        group["winner"]["protection_locks"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("FaceShieldProtected"))
    );
}

#[test]
fn wave1_diet_rejects_stale_or_missing_identity() {
    let dir = FfiSandbox::new("stale");
    let bytes = encode_stored_png(128, 128, |_, _| [120; 3]);
    for (size, mtime) in [(bytes.len() + 1, 100), (bytes.len(), 101), (0, 0)] {
        let path = dir.write_with_mtime("a.png", &bytes, 100);
        let mut item = serde_json::json!({"path":path, "protection_locks":[]});
        if size > 0 {
            item["expected_size_bytes"] = size.into();
            item["expected_modified_epoch_secs"] = mtime.into();
        }
        let req = serde_json::json!({"items":[item]});
        let raw = shrink_images_json(&req.to_string());
        assert!(fs::read(&path).unwrap() == bytes, "{raw}");
    }
}

#[test]
fn wave1_old_poster_cap_requires_fresh_face_detection() {
    let dir = FfiSandbox::new("old_cap");
    let cache = dir.path().join("cache.json");
    let bytes = encode_stored_png(64, 64, |_, _| [150; 3]);
    let path = dir.write_with_mtime("a.png", &bytes, 100);
    let entries = serde_json::json!([{"path":path,"size_bytes":bytes.len(),
        "modified_epoch_secs":100,"content_uri":"content://a"}]);
    let request = serde_json::json!({"entries": entries, "face_scores":{"content://a":30}});
    let cache_path = cache.to_str().unwrap();
    ingest_chunk_to_cache_json(cache_path, &request.to_string());
    let mut disk: serde_json::Value = serde_json::from_slice(&fs::read(&cache).unwrap()).unwrap();
    disk.as_object_mut()
        .unwrap()
        .remove("face_heuristic_version");
    fs::write(&cache, disk.to_string()).unwrap();
    let out: FfiResponse<DiffCacheData> =
        serde_json::from_str(&diff_cache_json(cache_path, &entries.to_string())).unwrap();
    assert_eq!(out.data.unwrap().missing.len(), 1);
}

#[test]
fn wave2_retry_previously_over_limit_images() {
    let dir = FfiSandbox::new("memory_skip");
    let cache = dir.path().join("cache.json");
    let entries = serde_json::json!([{"path":"photo.jpg","size_bytes":123,
        "modified_epoch_secs":100,"content_uri":"content://a",
        "reason":"Memory limit exceeded"}]);
    let disk = serde_json::json!({"schema_version":4,"entries":[],"skipped":entries});
    fs::write(&cache, disk.to_string()).unwrap();
    let out: FfiResponse<DiffCacheData> =
        serde_json::from_str(&diff_cache_json(cache.to_str().unwrap(), &entries.to_string())).unwrap();
    assert_eq!(out.data.unwrap().missing.len(), 1);
}
