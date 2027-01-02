//! Rust-owned incremental ingestion cache (`schema_version = 4`, with clean `v3` fallback)
//! for `chaff-ffi` (`REQ-AND-006`).

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

use chaff_core::IngestedRecord;
use serde::{Deserialize, Serialize};

use crate::contract::{AndroidMediaEntry, IngestedRecordDto};

pub const CACHE_SCHEMA_VERSION: u32 = 4;
const FACE_HEURISTIC_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CacheKey {
    pub path: String,
    pub size_bytes: u64,
    pub modified_epoch_secs: u64,
}

impl CacheKey {
    pub fn from_entry(entry: &AndroidMediaEntry) -> Self {
        Self {
            path: entry.path.clone(),
            size_bytes: entry.size_bytes.unwrap_or(0),
            modified_epoch_secs: entry.modified_epoch_secs.unwrap_or(0),
        }
    }
}

/// Cached unreadable/unsupported file metadata so unchanged files are not re-decoded every scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedCacheEntry {
    pub path: String,
    pub size_bytes: u64,
    pub modified_epoch_secs: u64,
    pub reason: String,
}

impl SkippedCacheEntry {
    pub fn key(&self) -> CacheKey {
        CacheKey {
            path: self.path.clone(),
            size_bytes: self.size_bytes,
            modified_epoch_secs: self.modified_epoch_secs,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheEntryV3 {
    pub path: String,
    pub size_bytes: u64,
    pub modified_epoch_secs: u64,
    pub exact_hash_computed: bool,
    pub record: IngestedRecordDto,
}

impl CacheEntryV3 {
    pub fn key(&self) -> CacheKey {
        CacheKey {
            path: self.path.clone(),
            size_bytes: self.size_bytes,
            modified_epoch_secs: self.modified_epoch_secs,
        }
    }

    pub fn from_record(rec: IngestedRecord) -> Self {
        Self {
            path: rec.item.path.to_string_lossy().into_owned(),
            size_bytes: rec.item.byte_size,
            modified_epoch_secs: rec.item.modified_at_unix_secs,
            exact_hash_computed: rec.exact_hash_computed,
            record: IngestedRecordDto::from(rec),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CacheFileV3 {
    pub schema_version: u32,
    #[serde(default)]
    pub face_heuristic_version: u32,
    pub entries: Vec<CacheEntryV3>,
    #[serde(default)]
    pub skipped: Vec<SkippedCacheEntry>,
}

type CacheMap = HashMap<CacheKey, CacheEntryV3>;
type SkippedMap = HashMap<CacheKey, SkippedCacheEntry>;

struct CacheSlot {
    map: CacheMap,
    skipped: SkippedMap,
    dirty: bool,
}

fn global_cache_registry() -> &'static Mutex<HashMap<PathBuf, CacheSlot>> {
    static REGISTRY: OnceLock<Mutex<HashMap<PathBuf, CacheSlot>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn validate_cache_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("cache_path must not be empty".to_owned());
    }
    Ok(PathBuf::from(trimmed))
}

fn load_state_from_disk(path: &Path) -> (CacheMap, SkippedMap) {
    let Ok(file) = File::open(path) else {
        return (HashMap::new(), HashMap::new());
    };
    let reader = BufReader::new(file);
    let Ok(parsed): Result<CacheFileV3, _> = serde_json::from_reader(reader) else {
        return (HashMap::new(), HashMap::new());
    };
    // Accept v4 (native) and v3 (migrate valid records cleanly without forcing a cold rescan).
    if parsed.schema_version != CACHE_SCHEMA_VERSION && parsed.schema_version != 3 {
        return (HashMap::new(), HashMap::new());
    }

    let mut map = HashMap::with_capacity(parsed.entries.len());
    for entry in parsed.entries {
        // Earlier heuristics capped patterned portraits at 30 even without a graphic palette.
        if parsed.face_heuristic_version < FACE_HEURISTIC_VERSION
            && entry.record.meme_assessment.face_confidence.get() == 30
        {
            continue;
        }
        map.insert(entry.key(), entry);
    }
    let mut skipped = HashMap::with_capacity(parsed.skipped.len());
    for entry in parsed.skipped {
        // The old 128 MiB decoder rejected ordinary 50 MP camera frames.
        if entry.reason == "Memory limit exceeded" {
            continue;
        }
        skipped.insert(entry.key(), entry);
    }
    (map, skipped)
}

fn save_map_atomic(path: &Path, map: &CacheMap, skipped: &SkippedMap) -> Result<u64, String> {
    let started = Instant::now();
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create cache dir {}: {e}", parent.display()))?;
    }

    let tmp_path = PathBuf::from(format!("{}.tmp", path.display()));
    let payload = CacheFileV3 {
        schema_version: CACHE_SCHEMA_VERSION,
        face_heuristic_version: FACE_HEURISTIC_VERSION,
        entries: map.values().cloned().collect(),
        skipped: skipped.values().cloned().collect(),
    };

    let write_res = (|| -> Result<(), String> {
        let file = File::create(&tmp_path)
            .map_err(|e| format!("failed to create temp cache {}: {e}", tmp_path.display()))?;
        let mut writer = BufWriter::new(file);
        serde_json::to_writer(&mut writer, &payload)
            .map_err(|e| format!("failed to serialize cache JSON: {e}"))?;
        writer
            .flush()
            .map_err(|e| format!("failed to flush temp cache: {e}"))?;
        drop(writer);
        fs::rename(&tmp_path, path)
            .map_err(|e| format!("failed to replace cache {}: {e}", path.display()))?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res?;

    Ok(started.elapsed().as_millis() as u64)
}

/// Refreshes clean slots from disk, preserving uncheckpointed chunks, and returns `(cache_load_ms, diff_hits, missing)`.
/// Both valid cached records and unchanged unreadable/unsupported `skipped` entries count as hits.
pub fn load_and_diff(
    path: &Path,
    entries: &[AndroidMediaEntry],
) -> (u64, usize, Vec<(usize, bool)>) {
    let started = Instant::now();
    let mut guard = global_cache_registry()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let slot = guard
        .entry(path.to_path_buf())
        .or_insert_with(|| CacheSlot {
            map: HashMap::new(),
            skipped: HashMap::new(),
            dirty: false,
        });
    if !slot.dirty {
        (slot.map, slot.skipped) = load_state_from_disk(path);
    }
    let (map, skipped) = (&slot.map, &slot.skipped);
    let load_ms = started.elapsed().as_millis() as u64;

    let mut size_counts: HashMap<u64, usize> = HashMap::with_capacity(entries.len());
    for entry in entries {
        if let Some(sz) = entry.size_bytes {
            *size_counts.entry(sz).or_insert(0) += 1;
        }
    }

    let mut hits = 0usize;
    let mut missing = Vec::new();
    for (idx, entry) in entries.iter().enumerate() {
        let needs_exact_hash = entry
            .size_bytes
            .is_some_and(|sz| size_counts.get(&sz).copied().unwrap_or(0) > 1);
        let key = CacheKey::from_entry(entry);
        if skipped.contains_key(&key) {
            hits += 1;
            continue;
        }
        match map.get(&key) {
            Some(cached) if !needs_exact_hash || cached.exact_hash_computed => {
                hits += 1;
            }
            _ => {
                missing.push((idx, needs_exact_hash));
            }
        }
    }

    (load_ms, hits, missing)
}

/// Merges newly ingested records and unreadable/unsupported skipped entries into the cached state
/// for `path`, checkpointing atomically to disk when `flush_to_disk` is `true`.
pub fn merge_and_checkpoint(
    path: &Path,
    new_records: Vec<IngestedRecord>,
    new_skipped: Vec<SkippedCacheEntry>,
    flush_to_disk: bool,
) -> Result<u64, String> {
    let mut guard = global_cache_registry()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let slot = guard.entry(path.to_path_buf()).or_insert_with(|| {
        let (map, skipped) = load_state_from_disk(path);
        CacheSlot {
            map,
            skipped,
            dirty: false,
        }
    });

    if !new_records.is_empty() {
        for rec in new_records {
            let cached = CacheEntryV3::from_record(rec);
            let key = cached.key();
            slot.skipped.remove(&key);
            slot.map.insert(key, cached);
        }
        slot.dirty = true;
    }

    if !new_skipped.is_empty() {
        for skip in new_skipped {
            let key = skip.key();
            if !slot.map.contains_key(&key) {
                slot.skipped.insert(key, skip);
            }
        }
        slot.dirty = true;
    }

    if flush_to_disk && (slot.dirty || !path.exists()) {
        let save_ms = save_map_atomic(path, &slot.map, &slot.skipped)?;
        slot.dirty = false;
        Ok(save_ms)
    } else {
        Ok(0)
    }
}

/// Reads active records directly from the Rust-owned cache for `path` (reloading from disk if cold),
/// refreshes `content_uri` bindings, prunes deleted keys from both `entries` and `skipped`, and
/// persists if dirty or pruned.
pub fn resolve_active_records(
    path: &Path,
    active_entries: &[AndroidMediaEntry],
) -> Vec<IngestedRecord> {
    let mut guard = global_cache_registry()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let slot = guard.entry(path.to_path_buf()).or_insert_with(|| {
        let (map, skipped) = load_state_from_disk(path);
        CacheSlot {
            map,
            skipped,
            dirty: false,
        }
    });

    let mut active_keys = HashSet::with_capacity(active_entries.len());
    let mut ordered = Vec::with_capacity(active_entries.len());

    for entry in active_entries {
        let key = CacheKey::from_entry(entry);
        active_keys.insert(key.clone());
        if let Some(cached) = slot.map.get(&key) {
            let mut rec = IngestedRecord::from(cached.record.clone());
            rec.content_uri = Some(entry.content_uri.clone());
            ordered.push(rec);
        }
    }

    let before_entries_len = slot.map.len();
    let before_skipped_len = slot.skipped.len();
    slot.map.retain(|k, _| active_keys.contains(k));
    slot.skipped.retain(|k, _| active_keys.contains(k));
    let pruned = slot.map.len() != before_entries_len || slot.skipped.len() != before_skipped_len;
    if (slot.dirty || pruned) && save_map_atomic(path, &slot.map, &slot.skipped).is_ok() {
        slot.dirty = false;
    }

    ordered
}
