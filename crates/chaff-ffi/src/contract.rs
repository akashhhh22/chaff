//! Pure-Rust panic-safe JSON contract for the Android JNI bridge (`REQ-AND-003..005`).

use std::collections::{BTreeMap, HashMap};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chaff_core::{
    ActionKind, ChaffConfig, ClutterKind, ConfidenceScore, DietOutcome, FaceDetector, FolderOrigin,
    HeuristicFaceDetector, IngestedRecord, MediaId, MediaItem, NoopFaceDetector, PlannedAction,
    ProtectionLock, ScanEntryInput, ScanReport, ScanResult, ScanWarning, discover_media_files,
    finalize_ingested_records, ingest_entries_chunk, scan_entries_and_plan, shrink_image_atomic,
};
use serde::{Deserialize, Serialize};

const STATIC_SERIALIZE_ERR_JSON: &str =
    r#"{"ok":false,"error":"internal FFI JSON serialization failure"}"#;

/// Panic-safe envelope returned by every FFI entrypoint (`REQ-AND-005`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FfiResponse<T> {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Engine metadata payload returned by [`chaff_version_json`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionData {
    pub version: String,
    pub engine: String,
    pub offline_only: bool,
}

/// Explicit Android `MediaStore` item passed in [`ScanRequest`] or [`IngestChunkRequest`] (`REQ-AND-004`, `REQ-AND-006`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AndroidMediaEntry {
    pub path: String,
    pub content_uri: String,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub modified_epoch_secs: Option<u64>,
    #[serde(default)]
    pub needs_exact_hash: Option<bool>,
}

/// JSON input payload for [`scan_gallery_json`] (`REQ-AND-004`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScanRequest {
    #[serde(default)]
    pub entries: Vec<AndroidMediaEntry>,
    #[serde(default)]
    pub roots: Vec<String>,
    /// Optional Android ML Kit face confidence map (`0..=100`) keyed by `content_uri` or `path` (`REQ-AND-004`).
    #[serde(default)]
    pub face_scores: Option<HashMap<String, u8>>,
    #[serde(default)]
    pub now_epoch_secs: Option<u64>,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub memes_only: Option<bool>,
    #[serde(default)]
    pub enable_ghost_diet: Option<bool>,
    #[serde(default)]
    pub meme_threshold: Option<u8>,
    #[serde(default)]
    pub face_shield_enabled: Option<bool>,
    #[serde(default)]
    pub face_shield_threshold: Option<u8>,
    #[serde(default)]
    pub screenshot_ttl_hours: Option<u64>,
    #[serde(default)]
    pub diet_min_bytes: Option<u64>,
}

/// Actionable item mapped 1-to-1 back to its Android `MediaStore` `content_uri` (`REQ-AND-004`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedUriAction {
    pub media_id: u64,
    pub path: String,
    pub content_uri: Option<String>,
    pub action_kind: ActionKind,
    pub clutter_kind: ClutterKind,
    pub reason: String,
    pub confidence: u8,
    pub meme_score: u8,
    pub protection_locks: Vec<ProtectionLock>,
    pub reclaimable_bytes: u64,
}

/// Full per-item transparency summary including shielded family photos (`REQ-AND-004`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScannedItemSummary {
    pub media_id: u64,
    pub path: String,
    pub content_uri: Option<String>,
    pub origin: FolderOrigin,
    pub byte_size: u64,
    pub meme_score: u8,
    pub face_confidence: u8,
    pub protection_locks: Vec<ProtectionLock>,
    pub planned_action: Option<ActionKind>,
    pub clutter_kind: Option<ClutterKind>,
    pub reason: String,
    pub reclaimable_bytes: u64,
}

/// Output payload inside `FfiResponse<ScanGalleryData>` (`REQ-AND-002`, `REQ-AND-004`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanGalleryData {
    pub run_id: String,
    /// `content://` URIs ready for `MediaStore.createTrashRequest()` (`REQ-AND-002`).
    pub trash_uris: Vec<String>,
    /// File paths eligible for Ghost Diet compaction.
    pub diet_paths: Vec<String>,
    pub actions: Vec<PlannedUriAction>,
    pub items: Vec<ScannedItemSummary>,
    pub report: ScanReport,
    pub warnings: Vec<ScanWarning>,
}

/// Alias for [`ScanGalleryData`] returned by single-shot scan and chunked finalize (`REQ-AND-006`).
pub type ScanResponseDto = ScanGalleryData;

/// Input payload for [`ingest_chunk_json`] (`REQ-AND-006`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IngestChunkRequest {
    #[serde(default)]
    pub entries: Vec<AndroidMediaEntry>,
    #[serde(default)]
    pub face_scores: Option<HashMap<String, u8>>,
    #[serde(default)]
    pub face_shield_enabled: Option<bool>,
    #[serde(default)]
    pub face_shield_threshold: Option<u8>,
    #[serde(default)]
    pub meme_threshold: Option<u8>,
}

/// Output payload inside `FfiResponse<IngestChunkData>` (`REQ-AND-006`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IngestChunkData {
    pub records: Vec<IngestedRecord>,
    pub warnings: Vec<ScanWarning>,
}

/// Input payload for [`finalize_plan_json`] (`REQ-AND-006`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FinalizePlanRequest {
    #[serde(default)]
    pub records: Vec<IngestedRecord>,
    #[serde(default)]
    pub warnings: Vec<ScanWarning>,
    #[serde(default)]
    pub now_epoch_secs: Option<u64>,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub memes_only: Option<bool>,
    #[serde(default)]
    pub enable_ghost_diet: Option<bool>,
    #[serde(default)]
    pub meme_threshold: Option<u8>,
    #[serde(default)]
    pub face_shield_enabled: Option<bool>,
    #[serde(default)]
    pub face_shield_threshold: Option<u8>,
    #[serde(default)]
    pub screenshot_ttl_hours: Option<u64>,
    #[serde(default)]
    pub diet_min_bytes: Option<u64>,
}

/// Optional structured item inside [`ShrinkImagesRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShrinkTargetInput {
    pub path: String,
    #[serde(default)]
    pub content_uri: Option<String>,
    #[serde(default)]
    pub protection_locks: Vec<ProtectionLock>,
}

/// Input payload for [`shrink_images_json`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ShrinkImagesRequest {
    #[serde(default)]
    pub items: Vec<ShrinkTargetInput>,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub jpeg_quality: Option<u8>,
    #[serde(default)]
    pub max_edge: Option<u32>,
    #[serde(default)]
    pub min_savings_pct: Option<u8>,
}

/// Per-file outcome inside [`ShrinkImagesData`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShrinkItemResult {
    pub path: String,
    pub content_uri: Option<String>,
    pub shrunk: bool,
    pub skipped_reason: Option<String>,
    pub saved_bytes: u64,
}

/// Output payload inside `FfiResponse<ShrinkImagesData>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShrinkImagesData {
    pub shrunk_count: usize,
    pub skipped_insufficient_savings_count: usize,
    pub skipped_protected_count: usize,
    pub total_saved_bytes: u64,
    pub results: Vec<ShrinkItemResult>,
}

/// Executes `op` inside `std::panic::catch_unwind`, guaranteeing a valid JSON [`FfiResponse`]
/// string and preventing any panic from unwinding across FFI (`REQ-AND-005`).
pub fn execute_in_ffi_envelope<T, F>(op: F) -> String
where
    T: Serialize,
    F: FnOnce() -> Result<T, String>,
{
    let response: FfiResponse<T> = match catch_unwind(AssertUnwindSafe(op)) {
        Ok(Ok(data)) => FfiResponse {
            ok: true,
            data: Some(data),
            error: None,
        },
        Ok(Err(err_msg)) => FfiResponse {
            ok: false,
            data: None,
            error: Some(err_msg),
        },
        Err(panic_payload) => {
            let msg = if let Some(s) = panic_payload.downcast_ref::<&str>() {
                format!("FFI panic intercepted: {s}")
            } else if let Some(s) = panic_payload.downcast_ref::<String>() {
                format!("FFI panic intercepted: {s}")
            } else {
                "FFI panic intercepted: unknown panic payload".to_owned()
            };
            FfiResponse {
                ok: false,
                data: None,
                error: Some(msg),
            }
        }
    };

    serde_json::to_string(&response).unwrap_or_else(|_| STATIC_SERIALIZE_ERR_JSON.to_owned())
}

/// Returns engine version and offline-privacy metadata as `FfiResponse<VersionData>` JSON (`REQ-AND-003`).
pub fn chaff_version_json() -> String {
    execute_in_ffi_envelope(|| {
        Ok(VersionData {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            engine: "chaff-core".to_owned(),
            offline_only: true,
        })
    })
}

fn current_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn build_scan_config(req: &ScanRequest) -> Result<ChaffConfig, String> {
    let mut config = ChaffConfig::default();

    if let Some(memes_only) = req.memes_only {
        config.memes_only = memes_only;
    }
    if let Some(diet) = req.enable_ghost_diet {
        config.enable_ghost_diet = diet;
    }
    if let Some(shield_on) = req.face_shield_enabled {
        config.face_shield_enabled = shield_on;
    }
    if let Some(raw_meme_thresh) = req.meme_threshold {
        let score = ConfidenceScore::try_new(raw_meme_thresh).map_err(|e| e.to_string())?;
        config.meme_threshold = score;
        config.meme_score_threshold = score;
    }
    if let Some(raw_face_thresh) = req.face_shield_threshold {
        let score = ConfidenceScore::try_new(raw_face_thresh).map_err(|e| e.to_string())?;
        config.face_shield_threshold = score;
        config.face_shield_min_confidence = score;
    }
    if let Some(ttl_hours) = req.screenshot_ttl_hours {
        config.screenshot_ttl_hours = ttl_hours;
        config.screenshot_ttl_secs = ttl_hours.saturating_mul(3_600);
    }
    if let Some(min_bytes) = req.diet_min_bytes {
        config.diet_min_bytes = min_bytes;
        config.ghost_diet_min_bytes = min_bytes;
    }

    Ok(config)
}

fn resolve_precomputed_face_score(
    face_scores: Option<&HashMap<String, u8>>,
    content_uri: Option<&str>,
    path: &Path,
) -> Option<ConfidenceScore> {
    let map = face_scores?;
    if let Some(uri) = content_uri
        && let Some(&raw) = map.get(uri)
    {
        return Some(ConfidenceScore::clamped(raw));
    }

    let path_str = path.to_string_lossy();
    if let Some(&raw) = map.get(path_str.as_ref()) {
        return Some(ConfidenceScore::clamped(raw));
    }

    let normalized = path_str.replace('\\', "/");
    map.get(&normalized).copied().map(ConfidenceScore::clamped)
}

fn describe_clutter_reason(clutter: ClutterKind, meme_score: u8, confidence: u8) -> String {
    match clutter {
        ClutterKind::ExactDuplicate => {
            "Exact byte-for-byte duplicate of a higher-priority original".to_owned()
        }
        ClutterKind::NearDuplicate => format!(
            "Perceptual near-duplicate / recompressed copy (confidence {confidence}%)"
        ),
        ClutterKind::BurstInferior => {
            "Inferior or softer frame in a rapid camera burst".to_owned()
        }
        ClutterKind::Meme => format!(
            "Forwarded/captioned meme candidate (MemeScore {meme_score}/100)"
        ),
        ClutterKind::PocketDark => "Accidental pitch-black pocket capture".to_owned(),
        ClutterKind::Overexposed => "Severely blown-out / overexposed flash shot".to_owned(),
        ClutterKind::Blurry => "Out-of-focus or motion-blurred camera photo".to_owned(),
        ClutterKind::ExpiredScreenshot => "Expired screenshot past configured TTL".to_owned(),
        ClutterKind::OversizedKeeper => {
            "Oversized keeper eligible for >=25% Ghost Diet compaction".to_owned()
        }
    }
}

fn describe_item_retention(item: &MediaItem) -> String {
    if item.has_protection_lock(ProtectionLock::FaceShieldProtected) {
        "Protected by Face Shield (human face detected)".to_owned()
    } else if item.has_protection_lock(ProtectionLock::UserPinned) {
        "Protected by explicit user pin".to_owned()
    } else if item.has_protection_lock(ProtectionLock::BurstWinner) {
        "Protected sharpest winner of camera burst".to_owned()
    } else if item.has_protection_lock(ProtectionLock::CameraOriginalProtected) {
        "Protected canonical camera original".to_owned()
    } else {
        "Retained clean memory".to_owned()
    }
}

fn build_scan_gallery_data(scan_res: ScanResult) -> ScanGalleryData {
    let items_by_id: BTreeMap<MediaId, &MediaItem> =
        scan_res.items.iter().map(|i| (i.id, i)).collect();
    let actions_by_id: BTreeMap<MediaId, &PlannedAction> = scan_res
        .plan
        .actions()
        .iter()
        .map(|a| (a.media_id(), a))
        .collect();

    let mut trash_uris = Vec::new();
    let mut diet_paths = Vec::new();
    let mut actions = Vec::with_capacity(scan_res.plan.actions().len());

    for act in scan_res.plan.actions() {
        let id = act.media_id();
        let content_uri = scan_res.content_uris.get(&id).cloned();
        let meme_score = scan_res
            .meme_assessments
            .get(&id)
            .map_or(0, |m| m.meme_score.get());
        let locks: Vec<ProtectionLock> = items_by_id
            .get(&id)
            .map(|it| it.protection_locks().iter().copied().collect())
            .unwrap_or_default();
        let conf = act.confidence().get();
        let reason = describe_clutter_reason(act.clutter(), meme_score, conf);

        if act.kind().is_destructive() {
            if let Some(ref uri) = content_uri {
                trash_uris.push(uri.clone());
            }
        } else if act.kind() == ActionKind::GhostDiet {
            diet_paths.push(act.path().to_string_lossy().into_owned());
        }

        actions.push(PlannedUriAction {
            media_id: id.get(),
            path: act.path().to_string_lossy().into_owned(),
            content_uri,
            action_kind: act.kind(),
            clutter_kind: act.clutter(),
            reason,
            confidence: conf,
            meme_score,
            protection_locks: locks,
            reclaimable_bytes: act.estimated_bytes_saved(),
        });
    }

    let mut items = Vec::with_capacity(scan_res.items.len());
    for item in &scan_res.items {
        let content_uri = scan_res.content_uris.get(&item.id).cloned();
        let (meme_score, face_confidence) =
            scan_res.meme_assessments.get(&item.id).map_or((0, 0), |m| {
                (m.meme_score.get(), m.face_confidence.get())
            });
        let locks: Vec<ProtectionLock> = item.protection_locks().iter().copied().collect();

        let (planned_action, clutter_kind, reason, reclaimable_bytes) =
            if let Some(act) = actions_by_id.get(&item.id) {
                (
                    Some(act.kind()),
                    Some(act.clutter()),
                    describe_clutter_reason(act.clutter(), meme_score, act.confidence().get()),
                    act.estimated_bytes_saved(),
                )
            } else {
                (None, None, describe_item_retention(item), 0)
            };

        items.push(ScannedItemSummary {
            media_id: item.id.get(),
            path: item.path.to_string_lossy().into_owned(),
            content_uri,
            origin: item.origin,
            byte_size: item.byte_size,
            meme_score,
            face_confidence,
            protection_locks: locks,
            planned_action,
            clutter_kind,
            reason,
            reclaimable_bytes,
        });
    }

    ScanGalleryData {
        run_id: scan_res.plan.run_id().to_owned(),
        trash_uris,
        diet_paths,
        actions,
        items,
        report: scan_res.report,
        warnings: scan_res.warnings,
    }
}

/// Parses `request_json`, runs parallel streaming scan + planning (with optional ML Kit `face_scores`
/// and `HeuristicFaceDetector` fallback), and maps actions 1-to-1 to `MediaStore` `content_uri`s
/// (`REQ-AND-004`, `REQ-AND-005`).
pub fn scan_gallery_json(request_json: &str) -> String {
    execute_in_ffi_envelope(|| {
        let req: ScanRequest = serde_json::from_str(request_json)
            .map_err(|e| format!("invalid ScanRequest JSON: {e}"))?;
        let config = build_scan_config(&req)?;
        let now_epoch_secs = req.now_epoch_secs.unwrap_or_else(current_epoch_secs);
        let run_id = req
            .run_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("android-run-{now_epoch_secs}"));

        let mut scan_inputs = Vec::with_capacity(req.entries.len());
        for entry in &req.entries {
            let path = PathBuf::from(&entry.path);
            let precomputed_face_score = resolve_precomputed_face_score(
                req.face_scores.as_ref(),
                Some(entry.content_uri.as_str()),
                &path,
            );
            scan_inputs.push(ScanEntryInput {
                path,
                content_uri: Some(entry.content_uri.clone()),
                size_bytes: entry.size_bytes,
                modified_epoch_secs: entry.modified_epoch_secs,
                precomputed_face_score,
                needs_exact_hash: entry.needs_exact_hash.unwrap_or(true),
            });
        }

        for root_str in &req.roots {
            let root_path = Path::new(root_str);
            let discovered = discover_media_files(root_path).map_err(|e| e.to_string())?;
            for path in discovered {
                let precomputed_face_score =
                    resolve_precomputed_face_score(req.face_scores.as_ref(), None, &path);
                scan_inputs.push(ScanEntryInput {
                    path,
                    content_uri: None,
                    size_bytes: None,
                    modified_epoch_secs: None,
                    precomputed_face_score,
                    needs_exact_hash: true,
                });
            }
        }

        let heuristic = HeuristicFaceDetector;
        let noop = NoopFaceDetector;
        let fallback_detector: &dyn FaceDetector = if config.face_shield_enabled {
            &heuristic
        } else {
            &noop
        };

        let scan_res = scan_entries_and_plan(
            &scan_inputs,
            &config,
            fallback_detector,
            now_epoch_secs,
            &run_id,
        )
        .map_err(|e| e.to_string())?;

        Ok(build_scan_gallery_data(scan_res))
    })
}

/// Runs Ghost Diet atomic shrink-in-place on requested non-protected paths and returns saved bytes
/// inside `FfiResponse<ShrinkImagesData>` (`REQ-DIET-001..003`, `REQ-AND-005`).
pub fn shrink_images_json(request_json: &str) -> String {
    execute_in_ffi_envelope(|| {
        let req: ShrinkImagesRequest = serde_json::from_str(request_json)
            .map_err(|e| format!("invalid ShrinkImagesRequest JSON: {e}"))?;

        let mut config = ChaffConfig::default();
        if let Some(q) = req.jpeg_quality {
            config.ghost_diet_jpeg_quality = q.clamp(1, 100);
        }
        if let Some(max_edge) = req.max_edge {
            config.ghost_diet_max_edge = Some(max_edge);
        }
        if let Some(min_pct) = req.min_savings_pct {
            config.ghost_diet_min_savings_pct = min_pct.clamp(1, 99);
        }

        let mut targets = req.items;
        for path in req.paths {
            targets.push(ShrinkTargetInput {
                path,
                content_uri: None,
                protection_locks: Vec::new(),
            });
        }

        let mut shrunk_count = 0usize;
        let mut skipped_insufficient_savings_count = 0usize;
        let mut skipped_protected_count = 0usize;
        let mut total_saved_bytes = 0u64;
        let mut results = Vec::with_capacity(targets.len());

        for target in targets {
            if !target.protection_locks.is_empty() {
                skipped_protected_count += 1;
                results.push(ShrinkItemResult {
                    path: target.path,
                    content_uri: target.content_uri,
                    shrunk: false,
                    skipped_reason: Some(format!(
                        "protected item skipped (locks: {:?})",
                        target.protection_locks
                    )),
                    saved_bytes: 0,
                });
                continue;
            }

            match shrink_image_atomic(Path::new(&target.path), &config) {
                Ok(DietOutcome::Shrunk { saved_bytes, .. }) => {
                    shrunk_count += 1;
                    total_saved_bytes = total_saved_bytes.saturating_add(saved_bytes);
                    results.push(ShrinkItemResult {
                        path: target.path,
                        content_uri: target.content_uri,
                        shrunk: true,
                        skipped_reason: None,
                        saved_bytes,
                    });
                }
                Ok(DietOutcome::SkippedInsufficientSavings { .. }) => {
                    skipped_insufficient_savings_count += 1;
                    results.push(ShrinkItemResult {
                        path: target.path,
                        content_uri: target.content_uri,
                        shrunk: false,
                        skipped_reason: Some(
                            "re-encoded size did not meet minimum savings threshold".to_owned(),
                        ),
                        saved_bytes: 0,
                    });
                }
                Err(err) => {
                    results.push(ShrinkItemResult {
                        path: target.path,
                        content_uri: target.content_uri,
                        shrunk: false,
                        skipped_reason: Some(err.to_string()),
                        saved_bytes: 0,
                    });
                }
            }
        }

        Ok(ShrinkImagesData {
            shrunk_count,
            skipped_insufficient_savings_count,
            skipped_protected_count,
            total_saved_bytes,
            results,
        })
    })
}

/// Ingests a batch of `MediaStore` entries on a bounded `rayon` pool and returns serializable
/// [`IngestedRecord`]s + chunk warnings inside `FfiResponse<IngestChunkData>` (`REQ-AND-006`).
pub fn ingest_chunk_json(request_json: &str) -> String {
    execute_in_ffi_envelope(|| {
        let req: IngestChunkRequest = serde_json::from_str(request_json)
            .map_err(|e| format!("invalid IngestChunkRequest JSON: {e}"))?;

        // Always capture face_confidence during ingestion unless explicitly disabled so cached
        // IngestedRecords can dynamically toggle Face Shield ON/OFF during finalize_plan_json.
        let mut config = ChaffConfig {
            face_shield_enabled: req.face_shield_enabled.unwrap_or(true),
            ..ChaffConfig::default()
        };
        if let Some(raw_face_thresh) = req.face_shield_threshold {
            let score = ConfidenceScore::try_new(raw_face_thresh).map_err(|e| e.to_string())?;
            config.face_shield_threshold = score;
            config.face_shield_min_confidence = score;
        }
        if let Some(raw_meme_thresh) = req.meme_threshold {
            let score = ConfidenceScore::try_new(raw_meme_thresh).map_err(|e| e.to_string())?;
            config.meme_threshold = score;
            config.meme_score_threshold = score;
        }

        let mut scan_inputs = Vec::with_capacity(req.entries.len());
        for entry in &req.entries {
            let path = PathBuf::from(&entry.path);
            let precomputed_face_score = resolve_precomputed_face_score(
                req.face_scores.as_ref(),
                Some(entry.content_uri.as_str()),
                &path,
            );
            scan_inputs.push(ScanEntryInput {
                path,
                content_uri: Some(entry.content_uri.clone()),
                size_bytes: entry.size_bytes,
                modified_epoch_secs: entry.modified_epoch_secs,
                precomputed_face_score,
                needs_exact_hash: entry.needs_exact_hash.unwrap_or(true),
            });
        }

        let heuristic = HeuristicFaceDetector;
        let noop = NoopFaceDetector;
        let fallback_detector: &dyn FaceDetector = if config.face_shield_enabled {
            &heuristic
        } else {
            &noop
        };

        let out = ingest_entries_chunk(&scan_inputs, &config, fallback_detector);
        Ok(IngestChunkData {
            records: out.records,
            warnings: out.warnings,
        })
    })
}

/// Finalizes an `ActionPlan` and [`ScanResponseDto`] from combined cached + freshly-ingested
/// [`IngestedRecord`]s inside `FfiResponse<ScanGalleryData>` (`REQ-AND-006`).
pub fn finalize_plan_json(request_json: &str) -> String {
    execute_in_ffi_envelope(|| {
        let req: FinalizePlanRequest = serde_json::from_str(request_json)
            .map_err(|e| format!("invalid FinalizePlanRequest JSON: {e}"))?;

        let proxy_scan_req = ScanRequest {
            now_epoch_secs: req.now_epoch_secs,
            run_id: req.run_id.clone(),
            memes_only: req.memes_only,
            enable_ghost_diet: req.enable_ghost_diet,
            meme_threshold: req.meme_threshold,
            face_shield_enabled: req.face_shield_enabled,
            face_shield_threshold: req.face_shield_threshold,
            screenshot_ttl_hours: req.screenshot_ttl_hours,
            diet_min_bytes: req.diet_min_bytes,
            ..ScanRequest::default()
        };
        let config = build_scan_config(&proxy_scan_req)?;
        let now_epoch_secs = req.now_epoch_secs.unwrap_or_else(current_epoch_secs);
        let run_id = req
            .run_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("android-run-{now_epoch_secs}"));

        let scan_res =
            finalize_ingested_records(&req.records, req.warnings, &config, now_epoch_secs, &run_id)
                .map_err(|e| e.to_string())?;

        Ok(build_scan_gallery_data(scan_res))
    })
}
