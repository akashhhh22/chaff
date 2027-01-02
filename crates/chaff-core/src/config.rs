//! Configuration defaults for Chaff (`SPEC.md` thresholds).

use serde::{Deserialize, Serialize};

use crate::model::{ConfidenceScore, ExecutionMode};

/// Tunable policy and signal thresholds for gallery scanning, planning, and compaction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChaffConfig {
    /// Max downscaled preview edge in pixels (`REQ-ARCH-003`).
    pub preview_max_edge: u32,
    /// Maximum `dHash` Hamming distance for near-duplicates (`REQ-DUP-002`).
    pub near_dup_max_dhash_distance: u32,
    /// Maximum `pHash` Hamming distance for near-duplicates (`REQ-DUP-002`).
    pub near_dup_max_phash_distance: u32,
    /// Maximum aspect ratio difference (`|w1/h1 - w2/h2|`) for near-duplicates (`REQ-DUP-002`).
    pub near_dup_max_aspect_delta: f64,
    /// Maximum mean luminance difference (`|mean1 - mean2|`) for near-duplicates (`REQ-DUP-002`).
    pub near_dup_max_luma_delta: f64,
    /// Maximum adjacent capture timestamp gap in seconds for camera bursts (`REQ-DUP-003`).
    pub burst_window_secs: u64,
    /// Maximum total burst span (`last_ts - first_ts`) in seconds (`REQ-DUP-003`).
    pub burst_max_span_secs: u64,
    /// Maximum `dHash` Hamming distance within a burst sequence (`REQ-DUP-003`).
    pub burst_max_dhash_distance: u32,
    /// Maximum `pHash` Hamming distance within a burst sequence (`REQ-DUP-003`).
    pub burst_max_phash_distance: u32,
    /// Alias/fallback maximum perceptual hash distance within a burst sequence (`REQ-DUP-003`).
    pub burst_max_hash_distance: u32,
    /// Maximum mean grayscale luma (`0..=255`) for pocket-dark detection (`REQ-BLUR-001`).
    pub pocket_dark_max_mean_luma: f32,
    /// Maximum grayscale standard deviation for pocket-dark detection (`REQ-BLUR-001`).
    pub pocket_dark_max_std_dev: f32,
    /// Maximum 99th-percentile luma (`0..=255`) for pocket-dark detection (`REQ-BLUR-001`).
    pub pocket_dark_max_p99_luma: u8,
    /// Minimum fraction (`0.0..=1.0`) of clipped pixels (`luma >= 248`) for flash blowout (`REQ-BLUR-002`).
    pub overexposed_min_clipped_ratio: f32,
    /// Minimum mean luma (`0..=255`) triggering washed-out flash check (`REQ-BLUR-002`).
    pub overexposed_min_mean_luma: f32,
    /// Maximum grayscale standard deviation for washed-out flash blowout (`REQ-BLUR-002`).
    pub overexposed_max_std_dev: f32,
    /// Maximum global 3x3 Laplacian variance for blurry camera photos (`REQ-BLUR-003`).
    pub blur_global_laplacian_min: f32,
    /// Minimum center-crop 3x3 Laplacian variance retained for legacy config compatibility (`REQ-BLUR-003`).
    pub blur_center_laplacian_min: f32,
    /// Best-tile (max of 3x3 grid) Laplacian variance below which all tiles are soft (`REQ-BLUR-003`).
    pub blur_best_tile_laplacian_min: f32,
    /// Best-tile Laplacian variance at or above which a tile is decisively crisp (keeper) (`REQ-BLUR-003`).
    pub blur_best_tile_crisp_min: f32,
    /// 95th-percentile Sobel gradient magnitude below which edges are soft (`REQ-BLUR-003`).
    pub blur_p95_sobel_min: f32,
    /// 95th-percentile Sobel gradient magnitude at or above which the photo is crisp (keeper) (`REQ-BLUR-003`).
    pub blur_p95_sobel_crisp_min: f32,
    /// Minimum grayscale std dev required so smooth skies/fog/walls are never flagged blurry (`REQ-BLUR-003`).
    pub blur_min_luma_std_dev: f32,
    /// Minimum tall portrait aspect ratio (`height / width`) for heuristic screenshot detection (`REQ-SHOT-001`).
    pub screenshot_min_aspect_ratio: f32,
    /// Minimum flat adjacent UI pixel ratio (`0.0..=1.0`) for heuristic screenshot detection (`REQ-SHOT-001`).
    pub screenshot_min_flat_ui_ratio: f32,
    /// Screenshot Time-To-Live in hours before expiration (`REQ-SHOT-002`, default `24` hours).
    pub screenshot_ttl_hours: u64,
    /// Screenshot Time-To-Live in seconds before expiration (`REQ-SHOT-002`, default `86_400` seconds).
    pub screenshot_ttl_secs: u64,
    /// Minimum `MemeScore` required to classify an unlocked asset as meme clutter (`REQ-MEME-001`).
    pub meme_threshold: ConfidenceScore,
    /// Alias preserved for Milestone 1 config threshold checks (`REQ-MEME-001`).
    pub meme_score_threshold: ConfidenceScore,
    /// Enables `FaceDetector` evaluation and `ProtectionLock::FaceShieldProtected` (`REQ-MEME-002`).
    pub face_shield_enabled: bool,
    /// Minimum face detection confidence to attach `ProtectionLock::FaceShieldProtected` (`REQ-MEME-002`).
    pub face_shield_threshold: ConfidenceScore,
    /// Alias preserved for Milestone 1 config threshold checks (`REQ-MEME-002`).
    pub face_shield_min_confidence: ConfidenceScore,
    /// Opt-in permanent meme deletion policy (`REQ-MEME-003`, false = `AutoTrash` default).
    pub meme_auto_purge: bool,
    /// Minimum file size in bytes eligible for Ghost Diet compaction (`REQ-DIET-001`).
    pub diet_min_bytes: u64,
    /// Alias preserved for Milestone 1 config defaults (`REQ-DIET-001`).
    pub ghost_diet_min_bytes: u64,
    /// Optional max pixel dimension cap during Ghost Diet re-encode (`REQ-DIET-001`).
    pub ghost_diet_max_edge: Option<u32>,
    /// Target JPEG quality (`1..=100`) for Ghost Diet re-encode (`REQ-DIET-001`).
    pub ghost_diet_jpeg_quality: u8,
    /// Minimum size-reduction percentage required to commit Ghost Diet (`REQ-DIET-002`, `25%`).
    pub ghost_diet_min_savings_pct: u8,
    /// Enables Ghost Diet keeper compaction during `scan_and_plan` (`REQ-DIET-001`, `--diet`).
    pub enable_ghost_diet: bool,
    /// Restricts planning exclusively to unlocked memes while preserving Face Shield locks (`--memes-only`).
    pub memes_only: bool,
    /// Default execution mode when running cleanup (`REQ-DEL-001..003`).
    pub default_execution_mode: ExecutionMode,
}

impl ChaffConfig {
    /// Resolves the active screenshot TTL duration in seconds, honoring explicit overrides
    /// to either `screenshot_ttl_hours` or `screenshot_ttl_secs` (`REQ-SHOT-002`).
    pub const fn effective_screenshot_ttl_secs(&self) -> u64 {
        if self.screenshot_ttl_hours != 24 {
            self.screenshot_ttl_hours.saturating_mul(3_600)
        } else {
            self.screenshot_ttl_secs
        }
    }

    /// Resolves the active meme score threshold (`REQ-MEME-001`), honoring explicit overrides
    /// to either `meme_threshold` or `meme_score_threshold`.
    pub const fn effective_meme_threshold(&self) -> ConfidenceScore {
        if self.meme_threshold.get() != 70 {
            self.meme_threshold
        } else {
            self.meme_score_threshold
        }
    }

    /// Resolves the active Face Shield confidence threshold (`REQ-MEME-002`), honoring explicit
    /// overrides to either `face_shield_threshold` or `face_shield_min_confidence`.
    pub const fn effective_face_shield_threshold(&self) -> ConfidenceScore {
        if self.face_shield_threshold.get() != 60 {
            self.face_shield_threshold
        } else {
            self.face_shield_min_confidence
        }
    }

    /// Resolves the active Ghost Diet minimum byte size threshold (`REQ-DIET-001`), honoring
    /// explicit overrides to either `diet_min_bytes` or `ghost_diet_min_bytes`.
    pub const fn effective_diet_min_bytes(&self) -> u64 {
        if self.diet_min_bytes != 1_500_000 {
            self.diet_min_bytes
        } else {
            self.ghost_diet_min_bytes
        }
    }
}

impl Default for ChaffConfig {
    fn default() -> Self {
        Self {
            preview_max_edge: 256,
            near_dup_max_dhash_distance: 3,
            near_dup_max_phash_distance: 4,
            near_dup_max_aspect_delta: 0.04,
            near_dup_max_luma_delta: 12.0,
            burst_window_secs: 8,
            burst_max_span_secs: 30,
            burst_max_dhash_distance: 10,
            burst_max_phash_distance: 10,
            burst_max_hash_distance: 10,
            pocket_dark_max_mean_luma: 15.0,
            pocket_dark_max_std_dev: 12.0,
            pocket_dark_max_p99_luma: 38,
            overexposed_min_clipped_ratio: 0.80,
            overexposed_min_mean_luma: 238.0,
            overexposed_max_std_dev: 18.0,
            blur_global_laplacian_min: 22.0,
            blur_center_laplacian_min: 45.0,
            blur_best_tile_laplacian_min: 40.0,
            blur_best_tile_crisp_min: 55.0,
            blur_p95_sobel_min: 32.0,
            blur_p95_sobel_crisp_min: 42.0,
            blur_min_luma_std_dev: 18.0,
            screenshot_min_aspect_ratio: 1.9,
            screenshot_min_flat_ui_ratio: 0.55,
            screenshot_ttl_hours: 24,
            screenshot_ttl_secs: 86_400,
            meme_threshold: ConfidenceScore::clamped(70),
            meme_score_threshold: ConfidenceScore::clamped(70),
            face_shield_enabled: true,
            face_shield_threshold: ConfidenceScore::clamped(60),
            face_shield_min_confidence: ConfidenceScore::clamped(60),
            meme_auto_purge: false,
            diet_min_bytes: 1_500_000,
            ghost_diet_min_bytes: 1_500_000,
            ghost_diet_max_edge: Some(2560),
            ghost_diet_jpeg_quality: 80,
            ghost_diet_min_savings_pct: 25,
            enable_ghost_diet: false,
            memes_only: false,
            default_execution_mode: ExecutionMode::StageToTrash,
        }
    }
}
