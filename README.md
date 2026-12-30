# Chaff

> **"Separate your memories from the chaff."**

Chaff is an ultra-lightweight, **100% offline**, pure-Rust photo, meme, screenshot, and WhatsApp gallery cleaner built with zero networking crates, zero C/C++ `-sys` build dependencies, and strict defense-in-depth safety locks.

---

## Key Capabilities

1. **Exact & Perceptual Near-Duplicate Deduplication (`REQ-DUP-001..002`)**
   - Pure-Rust streaming `blake3` exact deduplication preferring `Camera` originals over `WhatsApp`, `Telegram`, and `Downloads`.
   - SIMD-downscaled (`fast_image_resize`) 64-bit `dHash` (`9×8` horizontal gradient) + 64-bit `pHash` (`32×32 -> 8×8` Type-II DCT) indexed in a generic metric `BkTree<K, V>` (`POPCNT` Hamming radius search + Union-Find connected components).
2. **Burst "Best-Shot" Judge (`REQ-DUP-003`)**
   - Groups rapid-fire camera bursts (`<= 3s` delta) and elects `ProtectionLock::BurstWinner` using center-crop 3×3 Laplacian sharpness variance, pixel resolution, and mid-tone exposure balance.
3. **Meme Terminator + Face Shield (`REQ-MEME-001..003`)**
   - Multi-signal `MemeScore(0..=100)` combining missing optical EXIF, messaging/download origin (`IMG-YYYYMMDD-WA*`), top/bottom caption-bar anatomy + glyph stroke edges, synthetic 9-bit palette concentration, and repeated-forward boosts.
   - Pluggable `FaceDetector: Send + Sync` (`HeuristicFaceDetector` YCbCr central portrait region heuristic today; Android MediaPipe/MLKit ready via trait injection) attaches `ProtectionLock::FaceShieldProtected` so real family photos in WhatsApp are **never** auto-deleted, even under `--mode purge`.
4. **Pocket, Flash-Blowout & Blur Sweeper + Screenshot TTL (`REQ-BLUR-001..003`, `REQ-SHOT-001..002`)**
   - Detects pitch-black pocket captures (while preserving night-sky point highlights), blown-out flash misfires, and motion-blurred camera shots (while preserving shallow-DOF bokeh portraits).
   - Sweeps expired screenshots past a configurable TTL (`24h` default).
5. **"Ghost Diet" Crash-Safe Compaction (`REQ-DIET-001..003`)**
   - Re-encodes oversized keepers into a sibling `<filename>.chaff.tmp` file, validates header decodability, and atomically replaces the original **only** when savings are `>= 25%`.
6. **Two-Phase Plan -> Execute & Reversible Undo (`REQ-ARCH-004`, `REQ-DEL-001..003`)**
   - Hexagonal `MediaActionExecutor` trait (`LocalFsExecutor` for CLI staging into `.chaff-trash/<run-id>/manifest.json`; ready for Android `MediaStore.createTrashRequest()`).
   - Pre-flight defense-in-depth `ProtectionLock` verification fails closed (`ChaffError::ProtectedItemViolation`) before any disk mutation.

---

## Architecture & Workspace Layout

```text
chaff/
├── Cargo.toml                  # Rust edition 2024, size-optimized release profile (opt-level="z", LTO, strip)
├── specs/
│   ├── SPEC.md                 # Formal numbered specification (REQ-ARCH, REQ-TYPE, REQ-DUP, REQ-BLUR, REQ-SHOT, REQ-MEME, REQ-DIET, REQ-DEL)
│   └── ACCEPTANCE_TESTS.md     # 1-to-1 requirement traceability matrix with procedural synthetic fixtures
└── crates/
    ├── chaff-core/             # Pure-Rust engine (model, hash, bktree, cluster, exif, quality, screenshot, meme, diet, executor, scanner)
    └── chaff-cli/              # Zero-dependency CLI (`std::env::args` parser + JSON/human reporting)
```

- **Memory-Bounded Parallel Streaming (`REQ-ARCH-003`)**: `scanner::scan_and_plan` traverses directories via `std::fs::read_dir` (skipping `.chaff-trash` and symlinks) and ingests files across `rayon` workers, immediately dropping decoded `DynamicImage` frames inside each worker closure so only `< 512 B` scalar `MediaItem` records remain in RAM.

---

## CLI Usage

### 1. Dry-Run Scan (Zero Disk Changes)
```powershell
chaff-cli scan "D:\PhoneBackup\Gallery"
chaff-cli scan "D:\PhoneBackup\Gallery" --diet --meme-threshold 75 --screenshot-ttl 48 --json
```

### 2. Reversible Cleanup (`--mode stage`, Default)
Moves clutter into `<dir>/.chaff-trash/<run-id>/` with a BLAKE3-verified `manifest.json` and prints the exact `undo` command:
```powershell
chaff-cli clean "D:\PhoneBackup\Gallery"
chaff-cli clean "D:\PhoneBackup\Gallery" --mode stage --diet
```

### 3. Lossless Undo
Restores every file staged in `<run-id>` back to its original path (recreating missing parent folders if needed):
```powershell
chaff-cli undo "D:\PhoneBackup\Gallery" run-1798650000-1234-0
```

### 4. Opt-In Permanent Meme Purge (`--mode purge --memes-only`)
Permanently deletes unlocked memes while **still enforcing `FaceShieldProtected`** and all other `ProtectionLock`s:
```powershell
chaff-cli clean "D:\PhoneBackup\Gallery" --mode purge --memes-only
```

---

## Build & Verify (`windows-gnu`)

```powershell
cargo +stable-x86_64-pc-windows-gnu test --workspace
cargo +stable-x86_64-pc-windows-gnu clippy --workspace --all-targets -- -D warnings
cargo +stable-x86_64-pc-windows-gnu build --workspace --release
cargo +stable-x86_64-pc-windows-gnu tree --workspace
```
