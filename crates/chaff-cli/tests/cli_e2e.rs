//! End-to-End CLI Integration Tests (`chaff scan`, `chaff clean`, `chaff undo`).
//!
//! Uses a self-contained pure-Rust W3C stored-DEFLATE PNG encoder so `chaff-cli/Cargo.toml`
//! requires zero extra dependencies beyond `chaff-core` and `serde_json`.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chaff_core::hash_bytes_blake3;

static CLI_COUNTER: AtomicU64 = AtomicU64::new(1);

struct CliSandbox {
    root: PathBuf,
}

impl CliSandbox {
    fn new(label: &str) -> Self {
        let id = CLI_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let root = std::env::temp_dir().join(format!("chaff_cli_{label}_{pid}_{id}"));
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

impl Drop for CliSandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn chaff_bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_chaff-cli"))
}

// ---------------------------------------------------------------------------
// Minimal Pure-Rust W3C Stored-DEFLATE 24-bit RGB PNG Encoder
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
        raw.push(0); // Filter type 0 (None)
        for x in 0..w {
            raw.extend_from_slice(&pixel_fn(x, y));
        }
    }

    let mut zlib = Vec::with_capacity(raw.len() + (raw.len() / 65_535 + 2) * 8);
    zlib.extend_from_slice(&[0x78, 0x01]); // Zlib header (no/low compression)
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
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB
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

fn synth_portrait_png(w: u32, h: u32) -> Vec<u8> {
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

fn synth_camera_png(w: u32, h: u32) -> Vec<u8> {
    encode_stored_png(w, h, |x, y| {
        let r = (30 + (x * 180) / w.max(1)) as u8;
        let g = (40 + (y * 160) / h.max(1)) as u8;
        let b = if ((x / 8) + (y / 8)).is_multiple_of(2) {
            200
        } else {
            80
        };
        [r, g, b]
    })
}

#[test]
fn cli_help_and_version_flags_succeed() {
    let help = chaff_bin().arg("--help").output().unwrap();
    assert!(help.status.success());
    let help_out = String::from_utf8_lossy(&help.stdout);
    assert!(help_out.contains("scan") && help_out.contains("clean") && help_out.contains("undo"));

    let ver = chaff_bin().arg("--version").output().unwrap();
    assert!(ver.status.success());
    assert!(String::from_utf8_lossy(&ver.stdout).contains("0.1.0"));
}

#[test]
fn cli_full_lifecycle_scan_stage_undo_purge_memes_only_and_diet() {
    let sandbox = CliSandbox::new("lifecycle");
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();

    let cam_bytes = synth_camera_png(320, 240);
    let cam_orig = sandbox.write_with_mtime("DCIM/Camera/orig.png", &cam_bytes, now_secs - 3_600);
    let wa_dup = sandbox.write_with_mtime(
        "WhatsApp Images/IMG-20261230-WA0001.png",
        &cam_bytes,
        now_secs - 1_800,
    );

    let meme_bytes = synth_meme_png(600, 600);
    let meme_digest = hash_bytes_blake3(&meme_bytes);
    let wa_meme = sandbox.write_with_mtime(
        "WhatsApp Images/IMG-20261230-WA0002.png",
        &meme_bytes,
        now_secs - 1_200,
    );

    let portrait_bytes = synth_portrait_png(480, 600);
    let portrait_digest = hash_bytes_blake3(&portrait_bytes);
    let wa_portrait = sandbox.write_with_mtime(
        "WhatsApp Images/IMG-20261230-WA0003.png",
        &portrait_bytes,
        now_secs - 1_000,
    );

    let pocket = sandbox.write_with_mtime(
        "DCIM/Camera/pocket.png",
        &encode_stored_png(200, 200, |_, _| [4, 4, 4]),
        now_secs - 900,
    );

    let ui_old_png = encode_stored_png(360, 800, |x, y| {
        if y < 80 || (y > 400 && x < 180) {
            [31, 41, 55]
        } else {
            [245, 246, 248]
        }
    });
    let ui_new_png = encode_stored_png(360, 800, |x, y| {
        if y > 680 || (y < 320 && x >= 180) {
            [235, 240, 250]
        } else {
            [24, 28, 36]
        }
    });
    let expired_screen = sandbox.write_with_mtime(
        "Screenshots/Screenshot_old.png",
        &ui_old_png,
        now_secs - 36 * 3_600,
    );
    let fresh_screen = sandbox.write_with_mtime(
        "Screenshots/Screenshot_new.png",
        &ui_new_png,
        now_secs - 2 * 3_600,
    );

    // Bloated > 1.5 MB stored-DEFLATE PNG keeper (900 * 600 * 3 = 1.62 MB) for --diet
    let bloated_bytes = synth_camera_png(900, 600);
    assert!(bloated_bytes.len() >= 1_500_000);
    let bloated_keeper =
        sandbox.write_with_mtime("Pictures/bloated_keeper.png", &bloated_bytes, now_secs - 600);

    // Corrupt JPEG
    sandbox.write_with_mtime("Downloads/corrupt.jpg", b"CORRUPT_DATA", now_secs - 500);

    let dir_arg = sandbox.path().to_str().unwrap();

    // 1. `chaff scan <dir> --json` -> zero mutations
    let scan_out = chaff_bin()
        .args(["scan", dir_arg, "--json"])
        .output()
        .unwrap();
    assert!(
        scan_out.status.success(),
        "scan stderr: {}",
        String::from_utf8_lossy(&scan_out.stderr)
    );
    let scan_json: serde_json::Value = serde_json::from_slice(&scan_out.stdout).unwrap();
    assert_eq!(scan_json["scan_report"]["warnings_count"], 1);
    assert!(!sandbox.path().join(".chaff-trash").exists());
    assert!(wa_meme.exists() && wa_dup.exists() && pocket.exists() && expired_screen.exists());

    // 2. `chaff clean <dir> --mode stage --json` -> stages clutter, prints run_id
    let stage_out = chaff_bin()
        .args(["clean", dir_arg, "--mode", "stage", "--json"])
        .output()
        .unwrap();
    assert!(
        stage_out.status.success(),
        "clean stage stderr: {}",
        String::from_utf8_lossy(&stage_out.stderr)
    );
    let stage_json: serde_json::Value = serde_json::from_slice(&stage_out.stdout).unwrap();
    let run_id = stage_json["execution_report"]["run_id"]
        .as_str()
        .expect("run_id string")
        .to_owned();
    assert!(!wa_dup.exists() && !wa_meme.exists() && !pocket.exists() && !expired_screen.exists());
    assert!(cam_orig.exists() && wa_portrait.exists() && fresh_screen.exists());

    // 3. `chaff undo <dir> <run_id>` -> restores exact bytes
    let undo_out = chaff_bin()
        .args(["undo", dir_arg, &run_id])
        .output()
        .unwrap();
    assert!(
        undo_out.status.success(),
        "undo stderr: {}",
        String::from_utf8_lossy(&undo_out.stderr)
    );
    assert!(wa_dup.exists() && wa_meme.exists() && pocket.exists() && expired_screen.exists());
    assert_eq!(hash_bytes_blake3(&fs::read(&wa_meme).unwrap()), meme_digest);

    // 4. `chaff clean <dir> --mode purge --memes-only` -> ONLY unprotected meme deleted!
    let purge_out = chaff_bin()
        .args(["clean", dir_arg, "--mode", "purge", "--memes-only"])
        .output()
        .unwrap();
    assert!(
        purge_out.status.success(),
        "purge stderr: {}",
        String::from_utf8_lossy(&purge_out.stderr)
    );
    assert!(!wa_meme.exists(), "unprotected meme must be purged");
    assert!(
        wa_portrait.exists(),
        "FaceShieldProtected WhatsApp portrait MUST survive --mode purge"
    );
    assert_eq!(
        hash_bytes_blake3(&fs::read(&wa_portrait).unwrap()),
        portrait_digest
    );
    assert!(cam_orig.exists() && wa_dup.exists() && pocket.exists() && expired_screen.exists());

    // 5. `chaff clean <dir> --mode stage --diet` -> shrinks bloated keeper >= 25%
    let before_diet_len = fs::metadata(&bloated_keeper).unwrap().len();
    let diet_out = chaff_bin()
        .args(["clean", dir_arg, "--mode", "stage", "--diet"])
        .output()
        .unwrap();
    assert!(
        diet_out.status.success(),
        "diet stderr: {}",
        String::from_utf8_lossy(&diet_out.stderr)
    );
    let after_diet_len = fs::metadata(&bloated_keeper).unwrap().len();
    assert!(
        after_diet_len * 4 < before_diet_len * 3,
        "expected >= 25% Ghost Diet reduction ({before_diet_len} -> {after_diet_len})"
    );
    let png_sig = &fs::read(&bloated_keeper).unwrap()[..8];
    assert_eq!(png_sig, &[137, 80, 78, 71, 13, 10, 26, 10]);
}
