//! Milestone 7 Android FFI Acceptance & Edge-Case Tests (`REQ-AND-003..005`).

use std::collections::HashMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use chaff_core::{ActionKind, ClutterKind, ProtectionLock, hash_bytes_blake3};
use chaff_ffi::{
    AndroidMediaEntry, FfiResponse, ScanGalleryData, ScanRequest, ShrinkImagesData,
    ShrinkImagesRequest, ShrinkTargetInput, VersionData, chaff_version_json,
    execute_in_ffi_envelope, scan_gallery_json, shrink_images_json,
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
            },
            AndroidMediaEntry {
                path: mono_family_path.to_string_lossy().into_owned(),
                content_uri: mono_family_uri.clone(),
                size_bytes: Some(mono_family_bytes.len() as u64),
                modified_epoch_secs: Some(now_secs - 400),
            },
            AndroidMediaEntry {
                path: heuristic_family_path.to_string_lossy().into_owned(),
                content_uri: heuristic_family_uri.clone(),
                size_bytes: Some(portrait_bytes.len() as u64),
                modified_epoch_secs: Some(now_secs - 300),
            },
            AndroidMediaEntry {
                path: expired_screen_path.to_string_lossy().into_owned(),
                content_uri: expired_screen_uri.clone(),
                size_bytes: Some(screen_bytes.len() as u64),
                modified_epoch_secs: Some(now_secs - 36 * 3_600),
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
                path: unlocked_path.to_string_lossy().into_owned(),
                content_uri: Some("content://media/external/images/media/201".to_owned()),
                protection_locks: Vec::new(),
            },
            ShrinkTargetInput {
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
