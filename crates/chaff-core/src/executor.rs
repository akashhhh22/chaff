//! Hexagonal `MediaActionExecutor` trait boundary, `LocalFsExecutor`, reversible `.chaff-trash`
//! staging with JSON manifest undo, and defense-in-depth `ProtectionLock` enforcement
//! (`REQ-ARCH-004`, `REQ-DEL-001..003`).

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config::ChaffConfig;
use crate::diet::{DietOutcome, shrink_image_atomic};
use crate::error::ChaffError;
use crate::hash::hash_reader_blake3;
use crate::model::{
    ActionKind, ActionPlan, ExecutionMode, ExecutionReport, MediaId, MediaItem, UndoEntry,
    UndoManifest,
};

const TRASH_DIR_NAME: &str = ".chaff-trash";
const MANIFEST_FILE_NAME: &str = "manifest.json";

/// Summary returned after restoring a staged trash run via [`undo_run`] (`REQ-DEL-002`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoReport {
    pub run_id: String,
    pub restored_count: usize,
    pub restored_bytes: u64,
}

/// Injectable platform storage mutation boundary (`REQ-ARCH-004`).
///
/// - CLI / desktop uses [`LocalFsExecutor`] (`.chaff-trash/<run-id>/manifest.json` + atomic `.chaff.tmp`).
/// - Android Phase 2 injects a JNI adapter backed by `MediaStore.createTrashRequest()`.
pub trait MediaActionExecutor: Send + Sync {
    /// Compute the write-ahead entry without moving the source (`REQ-DEL-002`).
    fn prepare_trash(
        &self,
        run_id: &str,
        index: usize,
        item: &MediaItem,
    ) -> Result<UndoEntry, ChaffError>;

    /// Move only after the full manifest has been published.
    fn stage_to_trash(&self, run_id: &str, entry: &UndoEntry) -> Result<(), ChaffError>;

    /// Atomically persists `manifest` to `<trash_root>/.chaff-trash/<run_id>/manifest.json` (`REQ-DEL-002`).
    fn write_undo_manifest(&self, manifest: &UndoManifest) -> Result<PathBuf, ChaffError>;

    /// Permanently deletes an unlocked `item` from storage (`REQ-DEL-003`), returning freed bytes.
    fn purge_item(&self, item: &MediaItem) -> Result<u64, ChaffError>;

    /// Atomically compacts `item` in place via Ghost Diet (`REQ-DIET-001..003`).
    fn shrink_item(&self, item: &MediaItem) -> Result<DietOutcome, ChaffError>;
}

fn validate_safe_run_id(run_id: &str) -> Result<(), ChaffError> {
    let trimmed = run_id.trim();
    if trimmed.is_empty()
        || trimmed != run_id
        || run_id.contains("..")
        || run_id.contains('/')
        || run_id.contains('\\')
        || run_id.contains(':')
        || run_id.contains('\0')
    {
        return Err(ChaffError::InvalidUndoRunId(run_id.to_owned()));
    }
    Ok(())
}

fn move_file_resilient(src: &Path, dst: &Path) -> Result<(), ChaffError> {
    if dst.try_exists()? {
        return Err(ChaffError::RestoreTargetAlreadyExists(dst.to_owned()));
    }
    match fs::rename(src, dst) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => {}
        Err(e) => return Err(e.into()),
    }

    // Cross-volume fallback: copy -> verify BLAKE3 integrity -> sync -> unlink original
    let expected_hash = hash_reader_blake3(File::open(src)?)?;
    let mut input = File::open(src)?;
    let mut output = File::create_new(dst)?;
    let copy = std::io::copy(&mut input, &mut output).and_then(|_| output.sync_all());
    drop(input);
    drop(output);
    if let Err(err) = copy {
        let _ = fs::remove_file(dst);
        return Err(err.into());
    }
    let copied_hash = hash_reader_blake3(File::open(dst)?)?;
    if copied_hash != expected_hash {
        let _ = fs::remove_file(dst);
        return Err(ChaffError::TrashIntegrityMismatch {
            path: dst.to_path_buf(),
        });
    }
    fs::remove_file(src)?;
    Ok(())
}

/// Pure-Rust local filesystem executor implementing `.chaff-trash/<run-id>/` staging,
/// manifest undo, Ghost Diet atomic compaction, and permanent `AutoPurge` (`REQ-ARCH-004`, `REQ-DEL-001..003`).
#[derive(Debug, Clone)]
pub struct LocalFsExecutor {
    trash_root: PathBuf,
    config: ChaffConfig,
}

impl LocalFsExecutor {
    /// Creates a [`LocalFsExecutor`] staging trash runs under `<trash_root>/.chaff-trash/<run_id>/`.
    pub fn new(trash_root: impl Into<PathBuf>, config: ChaffConfig) -> Self {
        Self {
            trash_root: trash_root.into(),
            config,
        }
    }

    /// Returns the base directory under which `.chaff-trash/` is created.
    pub fn trash_root(&self) -> &Path {
        &self.trash_root
    }

    /// Returns the active [`ChaffConfig`].
    pub fn config(&self) -> &ChaffConfig {
        &self.config
    }

    /// Restores every file staged during `run_id` back to its original path (`REQ-DEL-002`).
    pub fn undo(&self, run_id: &str) -> Result<UndoReport, ChaffError> {
        undo_run(&self.trash_root, run_id)
    }
}

impl MediaActionExecutor for LocalFsExecutor {
    fn prepare_trash(
        &self,
        run_id: &str,
        index: usize,
        item: &MediaItem,
    ) -> Result<UndoEntry, ChaffError> {
        validate_safe_run_id(run_id)?;

        let meta = fs::metadata(&item.path)?;
        let actual_size = meta.len();
        let actual_hash = hash_reader_blake3(File::open(&item.path)?)?;

        let base_name = item
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("media.bin");
        let staged_rel = PathBuf::from(format!("{index}_{base_name}"));
        Ok(UndoEntry {
            media_id: item.id,
            staged_relative_path: staged_rel,
            original_path: item.path.clone(),
            blake3_hash: actual_hash,
            byte_size: actual_size,
            modified_at_unix_secs: item.modified_at_unix_secs,
        })
    }

    fn stage_to_trash(&self, run_id: &str, entry: &UndoEntry) -> Result<(), ChaffError> {
        validate_safe_run_id(run_id)?;
        let run_dir = self.trash_root.join(TRASH_DIR_NAME).join(run_id);
        move_file_resilient(
            &entry.original_path,
            &run_dir.join(&entry.staged_relative_path),
        )
    }

    fn write_undo_manifest(&self, manifest: &UndoManifest) -> Result<PathBuf, ChaffError> {
        validate_safe_run_id(&manifest.run_id)?;

        let run_dir = self.trash_root.join(TRASH_DIR_NAME).join(&manifest.run_id);
        fs::create_dir_all(self.trash_root.join(TRASH_DIR_NAME))?;
        fs::create_dir(&run_dir)?;

        let manifest_path = run_dir.join(MANIFEST_FILE_NAME);
        let tmp_path = run_dir.join("manifest.json.chaff.tmp");
        let payload = serde_json::to_vec_pretty(manifest)
            .map_err(|e| ChaffError::ManifestJson(e.to_string()))?;

        {
            let mut tmp_file = File::create(&tmp_path)?;
            tmp_file.write_all(&payload)?;
            tmp_file.flush()?;
            tmp_file.sync_all()?;
        }

        if let Err(err) = fs::rename(&tmp_path, &manifest_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(ChaffError::Io(err));
        }

        #[cfg(unix)]
        File::open(&run_dir)?.sync_all()?;
        Ok(manifest_path)
    }

    fn purge_item(&self, item: &MediaItem) -> Result<u64, ChaffError> {
        let freed = fs::metadata(&item.path)?.len();
        fs::remove_file(&item.path)?;
        Ok(freed)
    }

    fn shrink_item(&self, item: &MediaItem) -> Result<DietOutcome, ChaffError> {
        shrink_image_atomic(&item.path, &self.config)
    }
}

/// Executes `plan` against `items` under `mode` using `executor`, enforcing defense-in-depth
/// [`crate::model::ProtectionLock`] verification before ANY disk mutation (`REQ-DEL-001..003`).
pub fn execute_plan(
    plan: &ActionPlan,
    items: &[MediaItem],
    mode: ExecutionMode,
    executor: &dyn MediaActionExecutor,
) -> Result<ExecutionReport, ChaffError> {
    let items_by_id: BTreeMap<MediaId, &MediaItem> = items.iter().map(|i| (i.id, i)).collect();

    // Pre-flight Defense-in-Depth Safety Pass (REQ-DEL-003):
    // Verify EVERY target exists in `items` and holds zero `ProtectionLock`s for destructive actions
    // BEFORE mutating a single file on disk.
    let mut resolved = Vec::with_capacity(plan.actions().len());
    for action in plan.actions() {
        let item = items_by_id
            .get(&action.media_id())
            .copied()
            .ok_or_else(|| ChaffError::UnknownMediaId(action.media_id()))?;

        if action.kind().is_destructive() && item.is_protected() {
            return Err(ChaffError::ProtectedItemViolation {
                media_id: item.id,
                path: item.path.clone(),
                locks: item.protection_locks().iter().copied().collect(),
            });
        }
        resolved.push((action, item));
    }

    let mut trashed_count = 0usize;
    let mut purged_count = 0usize;
    let mut shrunk_count = 0usize;
    let mut skipped_count = 0usize;
    let mut bytes_reclaimed = 0u64;

    if mode == ExecutionMode::DryRun {
        for (action, _) in resolved {
            match action.kind() {
                ActionKind::AutoTrash => trashed_count += 1,
                ActionKind::AutoPurge => purged_count += 1,
                ActionKind::GhostDiet => shrunk_count += 1,
            }
            bytes_reclaimed = bytes_reclaimed.saturating_add(action.estimated_bytes_saved());
        }
        return Ok(ExecutionReport {
            run_id: plan.run_id().to_owned(),
            mode,
            trashed_count,
            purged_count,
            shrunk_count,
            skipped_count,
            bytes_reclaimed,
            manifest_path: None,
        });
    }

    // Publish the entire write-ahead manifest before any file can leave the gallery.
    let mut undo_entries = Vec::new();
    if mode == ExecutionMode::StageToTrash {
        for (action, item) in &resolved {
            if action.kind().is_destructive() {
                undo_entries.push(executor.prepare_trash(
                    plan.run_id(),
                    undo_entries.len(),
                    item,
                )?);
            }
        }
    }
    let manifest = UndoManifest {
        run_id: plan.run_id().to_owned(),
        created_at_unix_secs: plan.created_at_unix_secs(),
        entries: undo_entries,
    };
    let manifest_path = if manifest.entries.is_empty() {
        None
    } else {
        Some(executor.write_undo_manifest(&manifest)?)
    };

    for (action, item) in resolved {
        match (mode, action.kind()) {
            (ExecutionMode::StageToTrash, ActionKind::AutoTrash | ActionKind::AutoPurge) => {
                let entry = &manifest.entries[trashed_count];
                executor.stage_to_trash(plan.run_id(), entry)?;
                bytes_reclaimed = bytes_reclaimed.saturating_add(entry.byte_size);
                trashed_count += 1;
            }
            (ExecutionMode::AutoPurge, ActionKind::AutoTrash | ActionKind::AutoPurge) => {
                let freed = executor.purge_item(item)?;
                bytes_reclaimed = bytes_reclaimed.saturating_add(freed);
                purged_count += 1;
            }
            (_, ActionKind::GhostDiet) => match executor.shrink_item(item)? {
                DietOutcome::Shrunk { saved_bytes, .. } => {
                    shrunk_count += 1;
                    bytes_reclaimed = bytes_reclaimed.saturating_add(saved_bytes);
                }
                DietOutcome::SkippedInsufficientSavings { .. } | DietOutcome::SkippedAnimation => {
                    skipped_count += 1;
                }
            },
            (ExecutionMode::DryRun, _) => unreachable!("DryRun handled prior to mutations"),
        }
    }

    Ok(ExecutionReport {
        run_id: plan.run_id().to_owned(),
        mode,
        trashed_count,
        purged_count,
        shrunk_count,
        skipped_count,
        bytes_reclaimed,
        manifest_path,
    })
}

/// Restores all staged files recorded in `<trash_root>/.chaff-trash/<run_id>/manifest.json`
/// back to their exact original paths (recreating missing parent directories as needed) (`REQ-DEL-002`).
pub fn undo_run(trash_root: &Path, run_id: &str) -> Result<UndoReport, ChaffError> {
    validate_safe_run_id(run_id)?;

    let trash_base = trash_root.join(TRASH_DIR_NAME);
    let run_dir = trash_base.join(run_id);
    let manifest_path = run_dir.join(MANIFEST_FILE_NAME);
    if !manifest_path.exists() {
        return Err(ChaffError::UndoManifestNotFound(manifest_path));
    }

    let raw_json = fs::read(&manifest_path)?;
    let manifest: UndoManifest =
        serde_json::from_slice(&raw_json).map_err(|e| ChaffError::ManifestJson(e.to_string()))?;

    // An entry may still be at its source, or already restored by a prior undo attempt.
    let mut pending = Vec::new();
    for entry in &manifest.entries {
        let staged = run_dir.join(&entry.staged_relative_path);
        let source = if staged.try_exists()? {
            if entry.original_path.try_exists()? {
                return Err(ChaffError::RestoreTargetAlreadyExists(
                    entry.original_path.clone(),
                ));
            }
            pending.push(entry);
            &staged
        } else {
            &entry.original_path
        };
        if hash_reader_blake3(File::open(source)?)? != entry.blake3_hash {
            return Err(ChaffError::TrashIntegrityMismatch {
                path: source.clone(),
            });
        }
    }

    let mut restored_count = 0usize;
    let mut restored_bytes = 0u64;

    for entry in pending {
        if let Some(parent) = entry.original_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let staged_path = run_dir.join(&entry.staged_relative_path);
        move_file_resilient(&staged_path, &entry.original_path)?;

        if entry.modified_at_unix_secs > 0
            && let Ok(restored_file) = File::options().write(true).open(&entry.original_path)
        {
            let _ = restored_file
                .set_modified(UNIX_EPOCH + Duration::from_secs(entry.modified_at_unix_secs));
        }

        restored_count += 1;
        restored_bytes = restored_bytes.saturating_add(entry.byte_size);
    }

    let _ = fs::remove_file(&manifest_path);
    let _ = fs::remove_dir(&run_dir);
    let _ = fs::remove_dir(&trash_base);

    Ok(UndoReport {
        run_id: manifest.run_id,
        restored_count,
        restored_bytes,
    })
}
