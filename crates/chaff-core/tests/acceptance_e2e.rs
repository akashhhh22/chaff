//! Milestone 6 Architecture & End-to-End Acceptance Tests (`REQ-ARCH-001..004`).

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use chaff_core::{
    ActionKind, ChaffConfig, ClutterKind, ExecutionMode, HeuristicFaceDetector, LocalFsExecutor,
    MediaItem, NoopFaceDetector, ProtectionLock, discover_media_files, execute_plan,
    hash_bytes_blake3, scan_and_plan, undo_run,
};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};

static E2E_COUNTER: AtomicU64 = AtomicU64::new(1);

struct TempGallery {
    root: PathBuf,
}

impl TempGallery {
    fn new(label: &str) -> Self {
        let id = E2E_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let root = std::env::temp_dir().join(format!("chaff_m6_{label}_{pid}_{id}"));
        if root.exists() {
            let _ = fs::remove_dir_all(&root);
        }
        fs::create_dir_all(&root).expect("create temp gallery");
        Self { root }
    }

    fn path(&self) -> &Path {
        &self.root
    }

    fn write(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let p = self.root.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(&p, bytes).expect("write file");
        p
    }

    fn write_with_mtime(&self, rel: &str, bytes: &[u8], unix_secs: u64) -> PathBuf {
        let p = self.write(rel, bytes);
        File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(unix_secs))
            .unwrap();
        p
    }
}

impl Drop for TempGallery {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

// ---------------------------------------------------------------------------
// Procedural Synthetic Fixtures
// ---------------------------------------------------------------------------

fn synth_natural_photo(w: u32, h: u32, seed_offset: u32) -> RgbImage {
    let mut img = RgbImage::new(w, h);
    for y in 0..h {
        let fy = f64::from(y) / f64::from(h.max(1));
        for x in 0..w {
            let fx = f64::from(x + seed_offset) / f64::from(w.max(1));
            let wave1 = ((fx * std::f64::consts::TAU * 2.0).cos() * 0.5 + 0.5) * 120.0;
            let wave2 = ((fy * std::f64::consts::TAU * 3.0).sin() * 0.5 + 0.5) * 80.0;
            let in_subject = x > w / 4 && x < (3 * w) / 4 && y > h / 4 && y < (3 * h) / 4;
            let subject_boost = if in_subject { 36.0 } else { 0.0 };
            let fine = if in_subject && (((x + seed_offset) / 2) + (y / 2)).is_multiple_of(2) {
                44.0
            } else if in_subject {
                -44.0
            } else {
                0.0
            };
            let r = (wave1 + subject_boost + fine + 48.0).clamp(12.0, 242.0) as u8;
            let g = (wave1 * 0.5 + wave2 * 0.6 + subject_boost + fine + 52.0).clamp(12.0, 242.0) as u8;
            let b = (wave2 + subject_boost * 0.5 + fine + 56.0).clamp(12.0, 242.0) as u8;
            img.put_pixel(x, y, Rgb([r, g, b]));
        }
    }
    img
}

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

fn synth_pocket_dark(w: u32, h: u32) -> RgbImage {
    let mut state = 0x1122_3344u32;
    let mut img = RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let v = 2 + ((state >> 24) as u8 % 8);
            img.put_pixel(x, y, Rgb([v, v, v]));
        }
    }
    img
}

fn synth_captioned_meme(w: u32, h: u32) -> RgbImage {
    let palette = [
        Rgb([33, 150, 243]),
        Rgb([255, 193, 7]),
        Rgb([76, 175, 80]),
        Rgb([233, 30, 99]),
    ];
    let mut img = RgbImage::new(w, h);
    let top_h = (h * 18) / 100;
    let bot_y = h - top_h;
    for y in 0..h {
        for x in 0..w {
            if y < top_h || y >= bot_y {
                let in_glyph = ((y > top_h / 4 && y < (top_h * 3) / 4)
                    || (y > bot_y + top_h / 4 && y < bot_y + (top_h * 3) / 4))
                    && x > w / 10
                    && x < (w * 9) / 10
                    && !((x / 28).is_multiple_of(5))
                    && (x % 14) < 6;
                let c = if in_glyph {
                    Rgb([0, 0, 0])
                } else {
                    Rgb([255, 255, 255])
                };
                img.put_pixel(x, y, c);
            } else {
                img.put_pixel(x, y, palette[(((x / 80) + (y / 80)) as usize) % 4]);
            }
        }
    }
    img
}

fn synth_face_portrait(w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::from_pixel(w, h, Rgb([44, 68, 102]));
    let cx = f64::from(w) * 0.50;
    let cy = f64::from(h) * 0.52;
    let rx = f64::from(w) * 0.25;
    let ry = f64::from(h) * 0.31;
    for y in 0..h {
        for x in 0..w {
            let nx = (f64::from(x) - cx) / rx;
            let ny = (f64::from(y) - cy) / ry;
            let r2 = nx * nx + ny * ny;
            if r2 <= 1.0 {
                let shade = (1.0 - 0.16 * r2).clamp(0.75, 1.0);
                let eyes = (ny > -0.22 && ny < -0.10) && (nx.abs() > 0.22 && nx.abs() < 0.52);
                if eyes {
                    img.put_pixel(x, y, Rgb([48, 35, 30]));
                } else {
                    img.put_pixel(
                        x,
                        y,
                        Rgb([
                            (218.0 * shade) as u8,
                            (164.0 * shade) as u8,
                            (132.0 * shade) as u8,
                        ]),
                    );
                }
            }
        }
    }
    img
}

fn synth_ui_screenshot(w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::from_pixel(w, h, Rgb([248, 249, 250]));
    for y in 0..(h / 12) {
        for x in 0..w {
            img.put_pixel(x, y, Rgb([31, 41, 55]));
        }
    }
    for row in 1..5 {
        let y_div = (h * row) / 6;
        for x in (w / 10)..((9 * w) / 10) {
            img.put_pixel(x, y_div, Rgb([209, 213, 219]));
        }
    }
    img
}

fn encode_jpeg(img: &RgbImage, quality: u8) -> Vec<u8> {
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, quality)
        .encode(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
    out
}

fn encode_jpeg_with_exif(img: &RgbImage, quality: u8, datetime_ascii: &str) -> Vec<u8> {
    let raw = encode_jpeg(img, quality);
    let exif_ifd_offset: u32 = 50;
    let pool_base: u32 = 104;
    let mut pool = Vec::new();
    let mut alloc = |bytes: &[u8]| -> u32 {
        let off = pool_base + (pool.len() as u32);
        pool.extend_from_slice(bytes);
        if !pool.len().is_multiple_of(2) {
            pool.push(0);
        }
        off
    };

    let make_off = alloc(b"Google\0");
    let model_off = alloc(b"Pixel 9\0");
    let mut exp = Vec::new();
    exp.extend_from_slice(&1u32.to_le_bytes());
    exp.extend_from_slice(&250u32.to_le_bytes());
    let exp_off = alloc(&exp);
    let mut dt = datetime_ascii.as_bytes().to_vec();
    dt.push(0);
    let dt_off = alloc(&dt);

    let push_entry = |b: &mut Vec<u8>, tag: u16, ty: u16, cnt: u32, vo: [u8; 4]| {
        b.extend_from_slice(&tag.to_le_bytes());
        b.extend_from_slice(&ty.to_le_bytes());
        b.extend_from_slice(&cnt.to_le_bytes());
        b.extend_from_slice(&vo);
    };

    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II");
    tiff.extend_from_slice(&42u16.to_le_bytes());
    tiff.extend_from_slice(&8u32.to_le_bytes());

    // IFD0: 3 entries (Make, Model, ExifIFD) -> 2 + 36 + 4 = 42 bytes -> ends at 50
    tiff.extend_from_slice(&3u16.to_le_bytes());
    push_entry(&mut tiff, 0x010F, 2, 7, make_off.to_le_bytes());
    push_entry(&mut tiff, 0x0110, 2, 8, model_off.to_le_bytes());
    push_entry(&mut tiff, 0x8769, 4, 1, exif_ifd_offset.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes());
    assert_eq!(tiff.len(), exif_ifd_offset as usize);

    // ExifIFD: 4 entries (ExposureTime, ISO, DateTimeOriginal, Flash) -> 2 + 48 + 4 = 54 bytes -> ends at 104
    tiff.extend_from_slice(&4u16.to_le_bytes());
    push_entry(&mut tiff, 0x829A, 5, 1, exp_off.to_le_bytes());
    push_entry(&mut tiff, 0x8827, 3, 1, [100, 0, 0, 0]);
    push_entry(&mut tiff, 0x9003, 2, dt.len() as u32, dt_off.to_le_bytes());
    push_entry(&mut tiff, 0x9209, 3, 1, [0, 0, 0, 0]);
    tiff.extend_from_slice(&0u32.to_le_bytes());
    assert_eq!(tiff.len(), pool_base as usize);
    tiff.extend_from_slice(&pool);

    let app1_len = (2 + 6 + tiff.len()) as u16;
    let mut out = Vec::with_capacity(raw.len() + 8 + tiff.len());
    out.extend_from_slice(&raw[..2]);
    out.extend_from_slice(&[0xFF, 0xE1]);
    out.extend_from_slice(&app1_len.to_be_bytes());
    out.extend_from_slice(b"Exif\0\0");
    out.extend_from_slice(&tiff);
    out.extend_from_slice(&raw[2..]);
    out
}

// ===========================================================================
// Architecture Acceptance Tests (`REQ-ARCH-001..003`)
// ===========================================================================

/// REQ-ARCH-001: Zero network crates in Cargo.lock and 100% offline scan execution.
#[test]
fn req_arch_001_offline_zero_network_crates_in_lockfile_and_scan() {
    let cargo_lock = include_str!("../../../Cargo.lock");
    let forbidden_net = [
        "reqwest",
        "ureq",
        "hyper",
        "tokio",
        "mio",
        "curl",
        "rustls",
        "openssl-sys",
        "winhttp",
        "schannel",
        "socket2",
        "h2",
    ];
    for pkg in forbidden_net {
        let needle = format!("name = \"{pkg}\"");
        assert!(
            !cargo_lock.contains(&needle),
            "forbidden networking crate found in Cargo.lock: {pkg}"
        );
    }

    let gallery = TempGallery::new("arch001");
    for i in 0..3 {
        let jpg = encode_jpeg(&synth_natural_photo(256, 256, i * 37), 85);
        gallery.write(&format!("DCIM/Camera/img_{i}.jpg"), &jpg);
    }

    let res = scan_and_plan(
        gallery.path(),
        &ChaffConfig::default(),
        &NoopFaceDetector,
        1_800_000_000,
        "run-arch-001",
    )
    .unwrap();
    assert_eq!(res.items.len(), 3);
    assert_eq!(res.report.scanned_files, 3);
}

/// REQ-ARCH-002: Pure Rust, zero C `-sys` or `walkdir`/`clap` crates, and `std::fs::read_dir` traversal.
#[test]
fn req_arch_002_pure_rust_no_c_sys_or_walkdir_std_fs_traversal() {
    let cargo_lock = include_str!("../../../Cargo.lock");
    let core_toml = include_str!("../Cargo.toml");
    let cli_toml = include_str!("../../chaff-cli/Cargo.toml");

    // Build Cargo.lock package dependency adjacency map and verify the entire transitive
    // closure of `chaff-core` and `chaff-cli` contains zero `walkdir`, `windows-sys`,
    // `winapi`, `cmake`, `clap`, or `-sys` C/FFI crates.
    let mut adj: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for block in cargo_lock.split("[[package]]").skip(1) {
        let mut pkg_name: Option<String> = None;
        let mut deps = Vec::new();
        let mut in_deps = false;
        for raw_line in block.lines() {
            let line = raw_line.trim();
            if pkg_name.is_none()
                && let Some(n) = line
                    .strip_prefix("name = \"")
                    .and_then(|r| r.strip_suffix('"'))
            {
                pkg_name = Some(n.to_owned());
            } else if line == "dependencies = [" {
                in_deps = true;
            } else if in_deps && line == "]" {
                in_deps = false;
            } else if in_deps {
                let dep_token = line.trim_matches([',', '"', ' ']);
                if let Some(dep_name) = dep_token.split_whitespace().next()
                    && !dep_name.is_empty()
                {
                    deps.push(dep_name.to_owned());
                }
            }
        }
        if let Some(name) = pkg_name {
            adj.entry(name).or_default().extend(deps);
        }
    }

    let mut visited = std::collections::BTreeSet::new();
    let mut queue = vec!["chaff-core".to_owned(), "chaff-cli".to_owned()];
    while let Some(curr) = queue.pop() {
        if !visited.insert(curr.clone()) {
            continue;
        }
        if let Some(children) = adj.get(&curr) {
            for child in children {
                queue.push(child.clone());
            }
        }
    }

    for forbidden in ["walkdir", "windows-sys", "winapi", "cmake", "clap"] {
        assert!(
            !visited.contains(forbidden),
            "forbidden crate in chaff-core/chaff-cli dependency graph: {forbidden}"
        );
    }
    for pkg in &visited {
        assert!(
            !pkg.ends_with("-sys"),
            "zero -sys C/FFI crates permitted in chaff-core/chaff-cli graph: {pkg}"
        );
    }
    assert!(core_toml.contains("pure") && core_toml.contains("default-features = false"));
    assert!(!cli_toml.contains("clap"));

    let gallery = TempGallery::new("arch002");
    let img = synth_natural_photo(128, 128, 1);
    let jpg = encode_jpeg(&img, 85);
    gallery.write("DCIM/Camera/2026/12/a.JPG", &jpg);
    gallery.write("DCIM/Camera/2026/12/b.jpeg", &jpg);
    gallery.write("WhatsApp Images/Sent/c.jpg", &jpg);

    let mut png_buf = Vec::new();
    DynamicImage::ImageRgb8(img.clone())
        .write_to(&mut std::io::Cursor::new(&mut png_buf), ImageFormat::Png)
        .unwrap();
    gallery.write("Screenshots/d.png", &png_buf);

    let mut webp_buf = Vec::new();
    DynamicImage::ImageRgb8(img)
        .write_to(&mut std::io::Cursor::new(&mut webp_buf), ImageFormat::WebP)
        .unwrap();
    gallery.write("Downloads/e.WEBP", &webp_buf);
    gallery.write("Telegram/f.jpg", &jpg);

    // Non-media, temp, and .chaff-trash files MUST be ignored
    gallery.write("DCIM/Camera/notes.txt", b"hello");
    gallery.write("DCIM/Camera/partial.jpg.chaff.tmp", &jpg);
    gallery.write(".chaff-trash/run-old/0_trashed.jpg", &jpg);

    let discovered = discover_media_files(gallery.path()).unwrap();
    assert_eq!(discovered.len(), 6);
    let mut sorted = discovered.clone();
    sorted.sort();
    assert_eq!(discovered, sorted, "discovery order must be deterministic");
}

/// REQ-ARCH-003: Streaming memory-bounded parallel ingestion drops full-resolution frames immediately.
#[test]
fn req_arch_003_streaming_downscale_drops_full_frame_buffers() {
    assert!(
        std::mem::size_of::<MediaItem>() < 512,
        "MediaItem must remain compact (< 512B), got {}B",
        std::mem::size_of::<MediaItem>()
    );

    let gallery = TempGallery::new("arch003");
    for i in 0..12 {
        let big = synth_natural_photo(1024, 768, i * 19);
        gallery.write(&format!("DCIM/Camera/highres_{i:02}.jpg"), &encode_jpeg(&big, 85));
    }

    let res = scan_and_plan(
        gallery.path(),
        &ChaffConfig::default(),
        &HeuristicFaceDetector,
        1_800_000_000,
        "run-arch-003",
    )
    .unwrap();
    assert_eq!(res.items.len(), 12);
    assert!(res.warnings.is_empty());
}

// ===========================================================================
// Full Synthetic Phone Gallery End-to-End Pipeline Test
// ===========================================================================

#[test]
fn e2e_synthetic_phone_gallery_full_pipeline_and_lifecycle() {
    let gallery = TempGallery::new("phone_e2e");
    let now_secs: u64 = 1_798_650_000; // 2026-12-30

    // 1. Camera original + exact WhatsApp duplicate
    let orig_bytes = encode_jpeg_with_exif(&synth_natural_photo(640, 480, 10), 90, "2026:12:28 10:00:00");
    let cam_orig_path = gallery.write_with_mtime("DCIM/Camera/PXL_orig.jpg", &orig_bytes, now_secs - 7_200);
    let wa_dup_path = gallery.write_with_mtime(
        "WhatsApp Images/IMG-20261229-WA0001.jpg",
        &orig_bytes,
        now_secs - 3_600,
    );

    // 2. 2-photo camera burst (sharp vs. blurred, 1s apart, asymmetric natural-style scene with crisp subject)
    let mut burst_sharp_rgb = RgbImage::new(640, 480);
    for y in 0..480u32 {
        let fy = f64::from(y) / 480.0;
        for x in 0..640u32 {
            let fx = f64::from(x) / 640.0;
            let hill = 0.45 + 0.14 * (fx * 3.1 + 0.4).sin() - 0.08 * (fx * 5.7).cos();
            let (mut r, mut g, mut b) = if fy < hill {
                (90.0 + fx * 60.0, 145.0 + fy * 70.0, 215.0 - fx * 30.0)
            } else if fx > 0.28 && fx < 0.68 && fy > 0.36 && fy < 0.80 {
                // Keep the burst fixture outside the skin-tone range now that camera faces are shielded.
                (82.0, 125.0 + (fx - 0.28) * 60.0, 175.0 - (fy - 0.36) * 80.0)
            } else {
                (55.0 + fx * 45.0, 95.0 + fy * 55.0, 48.0 + fx * 30.0)
            };
            let in_subject = x > 180 && x < 435 && y > 175 && y < 380;
            if in_subject {
                let fine = if ((x / 2) + (y / 2)).is_multiple_of(2) { 26.0 } else { -26.0 };
                r += fine;
                g += fine;
                b += fine;
            }
            burst_sharp_rgb.put_pixel(
                x,
                y,
                Rgb([
                    r.clamp(16.0, 238.0) as u8,
                    g.clamp(16.0, 238.0) as u8,
                    b.clamp(16.0, 238.0) as u8,
                ]),
            );
        }
    }
    let burst_blur_rgb = synth_box_blur(&burst_sharp_rgb, 3);
    let burst_sharp_path = gallery.write_with_mtime(
        "DCIM/Camera/PXL_burst_sharp.jpg",
        &encode_jpeg_with_exif(&burst_sharp_rgb, 92, "2026:12:29 12:00:00"),
        now_secs - 5_000,
    );
    let burst_blur_path = gallery.write_with_mtime(
        "DCIM/Camera/PXL_burst_blur.jpg",
        &encode_jpeg_with_exif(&burst_blur_rgb, 92, "2026:12:29 12:00:01"),
        now_secs - 4_999,
    );

    // 3. Classic WhatsApp white-caption-bar meme
    let meme_path = gallery.write_with_mtime(
        "WhatsApp Images/IMG-20261229-WA0002.jpg",
        &encode_jpeg(&synth_captioned_meme(720, 720), 85),
        now_secs - 4_000,
    );

    // 4. WhatsApp family portrait protected by Face Shield (even with meme filename/origin!)
    let portrait_bytes = encode_jpeg(&synth_face_portrait(640, 800), 90);
    let portrait_digest = hash_bytes_blake3(&portrait_bytes);
    let portrait_path = gallery.write_with_mtime(
        "WhatsApp Images/IMG-20261229-WA0003.jpg",
        &portrait_bytes,
        now_secs - 3_800,
    );

    // 5. Pitch-black pocket shot
    let pocket_path = gallery.write_with_mtime(
        "DCIM/Camera/PXL_pocket.jpg",
        &encode_jpeg(&synth_pocket_dark(640, 480), 85),
        now_secs - 3_000,
    );

    // 6. Expired screenshot (> 24h) + distinct fresh screenshot (< 24h)
    let mut expired_screen_png = Vec::new();
    DynamicImage::ImageRgb8(synth_ui_screenshot(540, 1200))
        .write_to(
            &mut std::io::Cursor::new(&mut expired_screen_png),
            ImageFormat::Png,
        )
        .unwrap();
    let mut fresh_ui_img = RgbImage::from_pixel(540, 1200, Rgb([22, 27, 34]));
    // 2x4 dashboard tile grid so fresh screenshot has a distinct perceptual hash from expired list UI
    for row in 0..4u32 {
        for col in 0..2u32 {
            let x0 = 36 + col * 252;
            let y0 = 140 + row * 250;
            let color = if (row + col).is_multiple_of(2) {
                Rgb([235, 240, 248])
            } else {
                Rgb([59, 130, 246])
            };
            for y in y0..(y0 + 190) {
                for x in x0..(x0 + 216) {
                    fresh_ui_img.put_pixel(x, y, color);
                }
            }
        }
    }
    let mut fresh_screen_png = Vec::new();
    DynamicImage::ImageRgb8(fresh_ui_img)
        .write_to(
            &mut std::io::Cursor::new(&mut fresh_screen_png),
            ImageFormat::Png,
        )
        .unwrap();
    let expired_screen_path = gallery.write_with_mtime(
        "Screenshots/Screenshot_expired.png",
        &expired_screen_png,
        now_secs - 30 * 3_600,
    );
    let fresh_screen_path = gallery.write_with_mtime(
        "Screenshots/Screenshot_fresh.png",
        &fresh_screen_png,
        now_secs - 4 * 3_600,
    );

    // 7. Bloated PNG keeper (distinct ocean-ring landscape, 1000x750 -> shrunk >= 25% when diet enabled with max_edge=500)
    let bloated_png_path = gallery.path().join("Pictures/bloated_keeper.png");
    fs::create_dir_all(bloated_png_path.parent().unwrap()).unwrap();
    let mut keeper_rgb = RgbImage::new(1000, 750);
    for y in 0..750u32 {
        for x in 0..1000u32 {
            let dx = f64::from(x) - 500.0;
            let dy = f64::from(y) - 375.0;
            let dist = (dx * dx + dy * dy).sqrt();
            let r = ((dist * 0.25).sin() * 35.0 + 45.0) as u8;
            let g = ((f64::from(x) * 0.03).cos() * 65.0 + 135.0) as u8;
            let b = ((f64::from(y) * 0.04).sin() * 55.0 + 195.0) as u8;
            keeper_rgb.put_pixel(x, y, Rgb([r, g, b]));
        }
    }
    DynamicImage::ImageRgb8(keeper_rgb)
        .save_with_format(&bloated_png_path, ImageFormat::Png)
        .unwrap();
    File::options()
        .write(true)
        .open(&bloated_png_path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(now_secs - 2_000))
        .unwrap();

    // 8. Corrupt .jpg file -> recorded in warnings, scan still succeeds
    let corrupt_path = gallery.write("Downloads/corrupt_broken.jpg", b"NOT_A_VALID_JPEG_HEADER");

    let config = ChaffConfig {
        enable_ghost_diet: true,
        diet_min_bytes: 50_000,
        ghost_diet_max_edge: Some(500),
        ..ChaffConfig::default()
    };

    // Phase A: Scan & Plan
    let scan_res = scan_and_plan(
        gallery.path(),
        &config,
        &HeuristicFaceDetector,
        now_secs,
        "run-e2e-stage",
    )
    .unwrap();

    assert_eq!(scan_res.items.len(), 10);
    assert_eq!(scan_res.warnings.len(), 1);
    assert_eq!(scan_res.warnings[0].path, corrupt_path);

    assert_eq!(scan_res.report.exact_duplicates, 1);
    let b_s = scan_res.items.iter().find(|i| i.path == burst_sharp_path).unwrap();
    let b_b = scan_res.items.iter().find(|i| i.path == burst_blur_path).unwrap();
    assert_eq!(
        scan_res.report.burst_rejects,
        1,
        "burst d={} p={} ts_s={} ts_b={} origin=({:?},{:?}) exif=({:?},{:?})",
        b_s.perceptual_hash.dhash_distance(&b_b.perceptual_hash),
        b_s.perceptual_hash.phash_distance(&b_b.perceptual_hash),
        b_s.effective_capture_timestamp(),
        b_b.effective_capture_timestamp(),
        b_s.origin,
        b_b.origin,
        b_s.exif.as_ref().and_then(|e| e.captured_at_unix_secs),
        b_b.exif.as_ref().and_then(|e| e.captured_at_unix_secs),
    );
    assert_eq!(scan_res.report.memes, 1);
    assert_eq!(scan_res.report.pocket_dark, 1);
    assert_eq!(scan_res.report.expired_screenshots, 1);
    assert_eq!(scan_res.report.ghost_diet_candidates, 1);

    let portrait_item = scan_res
        .items
        .iter()
        .find(|i| i.path == portrait_path)
        .unwrap();
    assert!(portrait_item.has_protection_lock(ProtectionLock::FaceShieldProtected));

    // Verify exact planned action targets
    let find_kind = |p: &Path| -> Option<(ActionKind, ClutterKind)> {
        scan_res
            .plan
            .actions()
            .iter()
            .find(|a| a.path() == p)
            .map(|a| (a.kind(), a.clutter()))
    };
    assert_eq!(find_kind(&wa_dup_path), Some((ActionKind::AutoTrash, ClutterKind::ExactDuplicate)));
    assert_eq!(find_kind(&burst_blur_path), Some((ActionKind::AutoTrash, ClutterKind::BurstInferior)));
    assert_eq!(find_kind(&meme_path), Some((ActionKind::AutoTrash, ClutterKind::Meme)));
    assert_eq!(find_kind(&pocket_path), Some((ActionKind::AutoTrash, ClutterKind::PocketDark)));
    assert_eq!(
        find_kind(&expired_screen_path),
        Some((ActionKind::AutoTrash, ClutterKind::ExpiredScreenshot))
    );
    assert_eq!(
        find_kind(&bloated_png_path),
        Some((ActionKind::GhostDiet, ClutterKind::OversizedKeeper))
    );
    assert_eq!(find_kind(&cam_orig_path), None);
    assert_eq!(find_kind(&burst_sharp_path), None);
    assert_eq!(find_kind(&portrait_path), None);
    assert_eq!(find_kind(&fresh_screen_path), None);

    // Phase B: DryRun -> zero disk mutations
    let executor = LocalFsExecutor::new(gallery.path(), config.clone());
    let dry_rep = execute_plan(
        &scan_res.plan,
        &scan_res.items,
        ExecutionMode::DryRun,
        &executor,
    )
    .unwrap();
    assert_eq!(dry_rep.trashed_count, 5);
    assert_eq!(dry_rep.shrunk_count, 1);
    assert!(!gallery.path().join(".chaff-trash").exists());

    // Phase C: StageToTrash (without diet first so undo restores exact original gallery)
    let stage_cfg = ChaffConfig {
        enable_ghost_diet: false,
        ..config.clone()
    };
    let stage_scan = scan_and_plan(
        gallery.path(),
        &stage_cfg,
        &HeuristicFaceDetector,
        now_secs,
        "run-e2e-undoable",
    )
    .unwrap();
    let stage_exec = LocalFsExecutor::new(gallery.path(), stage_cfg);
    let stage_rep = execute_plan(
        &stage_scan.plan,
        &stage_scan.items,
        ExecutionMode::StageToTrash,
        &stage_exec,
    )
    .unwrap();
    assert_eq!(stage_rep.trashed_count, 5);
    assert!(!meme_path.exists() && !wa_dup_path.exists());
    assert!(cam_orig_path.exists() && portrait_path.exists() && burst_sharp_path.exists());

    // Phase D: Undo -> exact byte restoration
    let undo_rep = undo_run(gallery.path(), "run-e2e-undoable").unwrap();
    assert_eq!(undo_rep.restored_count, 5);
    assert!(meme_path.exists() && wa_dup_path.exists() && pocket_path.exists());

    // Phase E: Memes-only AutoPurge -> ONLY unprotected meme deleted; Face-Shielded portrait untouched!
    let purge_memes_cfg = ChaffConfig {
        memes_only: true,
        meme_auto_purge: true,
        ..ChaffConfig::default()
    };
    let meme_scan = scan_and_plan(
        gallery.path(),
        &purge_memes_cfg,
        &HeuristicFaceDetector,
        now_secs,
        "run-e2e-purge-memes",
    )
    .unwrap();
    let purge_exec = LocalFsExecutor::new(gallery.path(), purge_memes_cfg);
    let purge_rep = execute_plan(
        &meme_scan.plan,
        &meme_scan.items,
        ExecutionMode::AutoPurge,
        &purge_exec,
    )
    .unwrap();
    assert_eq!(purge_rep.purged_count, 1);
    assert!(!meme_path.exists(), "unprotected meme must be purged");
    assert!(
        portrait_path.exists(),
        "FaceShieldProtected WhatsApp portrait MUST survive --mode purge"
    );
    assert_eq!(
        hash_bytes_blake3(&fs::read(&portrait_path).unwrap()),
        portrait_digest
    );
    assert!(wa_dup_path.exists() && pocket_path.exists() && expired_screen_path.exists());
}

/// Step 3: Single-pass `downscale_shared_preview` (`<= 256px` RGB + Gray) matches full-frame
/// perceptual hash & face shield classification cleanly without re-resizing the source bitmap.
#[test]
fn step3_single_shared_preview_feature_parity() {
    use chaff_core::{
        FaceDetector, compute_perceptual_hash, compute_perceptual_hash_from_gray,
        downscale_shared_preview,
    };

    let meme_img = DynamicImage::ImageRgb8(synth_captioned_meme(1200, 1200));
    let portrait_rgb = synth_face_portrait(1000, 1250);
    let portrait_img = DynamicImage::ImageRgb8(portrait_rgb);
    let natural_rgb = synth_natural_photo(1280, 960, 42);
    let natural_blur_img = DynamicImage::ImageRgb8(synth_box_blur(&natural_rgb, 4));
    let natural_img = DynamicImage::ImageRgb8(natural_rgb);

    for (label, img) in [
        ("meme", &meme_img),
        ("portrait", &portrait_img),
        ("natural", &natural_img),
    ] {
        let shared = downscale_shared_preview(img, 256).unwrap();
        assert!(shared.rgb.width <= 256 && shared.rgb.height <= 256);
        assert_eq!(shared.rgb.width, shared.gray.width);
        assert_eq!(shared.rgb.height, shared.gray.height);
        assert_eq!(
            shared.rgb.pixels.len(),
            (shared.rgb.width as usize) * (shared.rgb.height as usize) * 3
        );
        assert_eq!(
            shared.gray.pixels.len(),
            (shared.gray.width as usize) * (shared.gray.height as usize)
        );

        let full_hash = compute_perceptual_hash(img).unwrap();
        let preview_hash = compute_perceptual_hash_from_gray(&shared.gray).unwrap();
        let d_dist = full_hash.dhash_distance(&preview_hash);
        let p_dist = full_hash.phash_distance(&preview_hash);
        assert!(
            d_dist <= 2,
            "{label} dhash drift too large (distance={d_dist}): full={full_hash:?} preview={preview_hash:?}"
        );
        if label != "natural" {
            assert!(
                p_dist <= 4,
                "{label} phash drift too large (distance={p_dist}): full={full_hash:?} preview={preview_hash:?}"
            );
        }

        // Face Shield heuristic parity between full-frame and shared <= 256px RGB preview
        let full_face = HeuristicFaceDetector.face_confidence(img).get();
        let preview_face = HeuristicFaceDetector
            .face_confidence_from_preview(&shared.rgb, img)
            .get();
        assert!(
            full_face.abs_diff(preview_face) <= 5,
            "{label} face confidence drift too large: full={full_face} preview={preview_face}"
        );
    }

    // Burst self-consistency: sharp and blurred copies hashed via shared preview stay clustered
    let full_sharp = compute_perceptual_hash(&natural_img).unwrap();
    let full_blur = compute_perceptual_hash(&natural_blur_img).unwrap();
    let sharp_prev = downscale_shared_preview(&natural_img, 256).unwrap();
    let blur_prev = downscale_shared_preview(&natural_blur_img, 256).unwrap();
    let h_sharp = compute_perceptual_hash_from_gray(&sharp_prev.gray).unwrap();
    let h_blur = compute_perceptual_hash_from_gray(&blur_prev.gray).unwrap();
    let full_d_dist = full_sharp.dhash_distance(&full_blur);
    let full_p_dist = full_sharp.phash_distance(&full_blur);
    let prev_d_dist = h_sharp.dhash_distance(&h_blur);
    let prev_p_dist = h_sharp.phash_distance(&h_blur);
    assert!(
        prev_d_dist.abs_diff(full_d_dist) <= 2,
        "preview burst dhash drift {prev_d_dist} vs full {full_d_dist}"
    );
    assert!(
        prev_p_dist.abs_diff(full_p_dist) <= 4,
        "preview burst phash drift {prev_p_dist} vs full {full_p_dist}"
    );
}

#[test]
fn wave1_duplicate_survivors_resist_purge() {
    for (folder, image, memes_only) in [
        ("WhatsApp Images", synth_captioned_meme(800, 800), true),
        ("WhatsApp Images", synth_captioned_meme(800, 800), false),
        ("Screenshots", synth_ui_screenshot(256, 512), false),
        ("Camera", synth_pocket_dark(256, 256), false),
    ] {
        let gallery = TempGallery::new("survivors");
        let bytes = encode_jpeg(&image, 95);
        for name in ["a.jpg", "b.jpg"] {
            gallery.write_with_mtime(&format!("{folder}/{name}"), &bytes, 100);
        }
        let config = ChaffConfig {
            memes_only,
            meme_auto_purge: true,
            ..Default::default()
        };
        let scan =
            scan_and_plan(gallery.path(), &config, &NoopFaceDetector, 200000, "run").unwrap();
        let winner = scan.duplicate_groups[0].winner_id;
        let survivor = scan.items.iter().find(|i| i.id == winner).unwrap();
        assert!(survivor.has_protection_lock(ProtectionLock::CameraOriginalProtected));
        let executor = LocalFsExecutor::new(gallery.path(), config);
        execute_plan(&scan.plan, &scan.items, ExecutionMode::AutoPurge, &executor).unwrap();
        assert!(survivor.path.exists());
    }
}

#[test]
fn wave1_camera_face_is_shielded_even_when_defective() {
    let gallery = TempGallery::new("camera_face");
    let path = gallery.write(
        "Camera/a.jpg",
        &encode_jpeg(&synth_pocket_dark(128, 128), 95),
    );
    let entry = chaff_core::ScanEntryInput {
        path,
        content_uri: None,
        size_bytes: None,
        modified_epoch_secs: None,
        date_taken_epoch_secs: None,
        needs_exact_hash: true,
        precomputed_face_score: Some(chaff_core::ConfidenceScore::new(95)),
    };
    let scan = chaff_core::scan_entries_and_plan(
        &[entry],
        &ChaffConfig::default(),
        &NoopFaceDetector,
        100,
        "run",
    )
    .unwrap();
    assert!(scan.items[0].has_protection_lock(ProtectionLock::FaceShieldProtected));
    assert!(scan.plan.actions().is_empty());
}

#[test]
fn wave1_patterned_portrait_is_not_a_poster() {
    use chaff_core::FaceDetector;
    let photo = RgbImage::from_fn(96, 96, |x, y| {
        if (x as i32 - 48).pow(2) * 2 + (y as i32 - 48).pow(2) < 900 {
            Rgb([200, 145, 110])
        } else {
            Rgb([
                (x * 23) as u8,
                if x % 2 == 0 { 25 } else { 225 },
                (y * 17) as u8,
            ])
        }
    });
    assert!(
        HeuristicFaceDetector
            .face_confidence(&DynamicImage::ImageRgb8(photo))
            .get()
            >= 60
    );
}
