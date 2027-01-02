package com.chaff.app.model

import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale
import kotlin.math.roundToInt

enum class SmartBucket(
    val title: String,
    val subtitle: String,
    val isGhostDiet: Boolean,
) {
    MEMES(
        title = "Memes & WhatsApp",
        subtitle = "Forwarded captions, greeting graphics, and chat clutter",
        isGhostDiet = false,
    ),
    DUPLICATES(
        title = "Duplicates & Bursts",
        subtitle = "Exact copies, recompressed forwards, and softer burst frames",
        isGhostDiet = false,
    ),
    SCREENSHOTS(
        title = "Expired Screenshots",
        subtitle = "Temporary screen captures past your retention window",
        isGhostDiet = false,
    ),
    POCKET_BLUR(
        title = "Pocket & Blurry",
        subtitle = "Pitch-dark pocket shots, blown flash frames, and motion blur",
        isGhostDiet = false,
    ),
    GHOST_DIET(
        title = "Ghost Diet",
        subtitle = "Oversized keepers compactable by 25% or more in place",
        isGhostDiet = true,
    ),
}

enum class ScreenshotTtlOption(val label: String, val hours: Long) {
    HOURS_24("24h", 24L),
    DAYS_7("7d", 168L),
    DAYS_30("30d", 720L),
}

data class GalleryInputEntry(
    val path: String,
    val contentUri: String,
    val sizeBytes: Long,
    val modifiedEpochSecs: Long,
)

data class ScanOptions(
    val faceShieldEnabled: Boolean = true,
    val memeThreshold: Int = 70,
    val screenshotTtl: ScreenshotTtlOption = ScreenshotTtlOption.HOURS_24,
    val enableGhostDiet: Boolean = true,
)

data class ActionCandidate(
    val mediaId: String,
    val path: String,
    val contentUri: String,
    val bucket: SmartBucket,
    val clutterKind: String,
    val actionKind: String,
    val reason: String,
    val confidence: Int,
    val memeScore: Int,
    val reclaimableBytes: Long,
)

data class ScanTimings(
    val mediaStoreQueryMs: Long = 0L,
    val cacheLoadMs: Long = 0L,
    val jniIngestMs: Long = 0L,
    val cacheSaveMs: Long = 0L,
    val jniFinalizeMs: Long = 0L,
    val ioExifMs: Long = 0L,
    val decodeMs: Long = 0L,
    val resizeAndFeaturesMs: Long = 0L,
) {
    fun formatSummary(): String =
        "Query ${mediaStoreQueryMs}ms · Cache ${cacheLoadMs}/${cacheSaveMs}ms · " +
            "Ingest ${jniIngestMs}ms (IO ${ioExifMs}ms · Dec ${decodeMs}ms · Feat ${resizeAndFeaturesMs}ms) · " +
            "Plan ${jniFinalizeMs}ms"

    fun formatLogLine(totalPhotos: Int, cachedPhotos: Int, newPhotos: Int): String =
        "photos=$totalPhotos cached=$cachedPhotos new=$newPhotos " +
            "mediaStoreQueryMs=$mediaStoreQueryMs cacheLoadMs=$cacheLoadMs " +
            "jniIngestMs=$jniIngestMs cacheSaveMs=$cacheSaveMs jniFinalizeMs=$jniFinalizeMs " +
            "ioExifMs=$ioExifMs decodeMs=$decodeMs resizeAndFeaturesMs=$resizeAndFeaturesMs"
}

data class DashboardSummary(
    val runId: String,
    val scannedFiles: Int,
    val faceShieldedCount: Int,
    val protectedCount: Int,
    val totalReclaimableBytes: Long,
    val warningsCount: Int,
    val byBucket: Map<SmartBucket, List<ActionCandidate>>,
    val timings: ScanTimings? = null,
) {
    fun bucketBytes(bucket: SmartBucket): Long =
        byBucket[bucket].orEmpty().sumOf { it.reclaimableBytes }

    fun bucketCount(bucket: SmartBucket): Int =
        byBucket[bucket].orEmpty().size
}

data class ShrinkSummary(
    val shrunkCount: Int,
    val skippedCount: Int,
    val totalSavedBytes: Long,
)

data class IngestCacheKey(
    val path: String,
    val sizeBytes: Long,
    val modifiedEpochSecs: Long,
)

data class CachedIngestEntry(
    val key: IngestCacheKey,
    val exactHashComputed: Boolean,
    val recordJson: JSONObject,
)

data class PendingIngestItem(
    val entry: GalleryInputEntry,
    val needsExactHash: Boolean,
)

data class CachePartitionResult(
    val cachedRecordsByPath: Map<String, CachedIngestEntry>,
    val toIngest: List<PendingIngestItem>,
)

data class ParsedChunkOutput(
    val records: List<CachedIngestEntry>,
    val warnings: List<JSONObject>,
    val ioExifMs: Long = 0L,
    val decodeMs: Long = 0L,
    val resizeAndFeaturesMs: Long = 0L,
)

enum class ScanStage(val label: String) {
    QUERYING("Querying gallery..."),
    SCANNING_CHUNKS("Scanning chunks..."),
    FINALIZING_PLAN("Clustering & building plan..."),
}

data class ScanProgressState(
    val stage: ScanStage = ScanStage.QUERYING,
    val processedPhotos: Int = 0,
    val totalPhotos: Int = 0,
    val cachedPhotos: Int = 0,
    val newPhotosTotal: Int = 0,
    val newPhotosProcessed: Int = 0,
    val photosPerSec: Double = 0.0,
    val elapsedMillis: Long = 0L,
) {
    val fraction: Float
        get() = when {
            stage == ScanStage.QUERYING -> 0f
            stage == ScanStage.FINALIZING_PLAN -> 1f
            totalPhotos <= 0 -> 0f
            else -> (processedPhotos.toFloat() / totalPhotos.toFloat()).coerceIn(0f, 1f)
        }

    val percentInt: Int
        get() = (fraction * 100f).roundToInt().coerceIn(0, 100)

    fun formatCountsLabel(): String =
        String.format(Locale.US, "%,d / %,d photos", processedPhotos, totalPhotos)

    fun formatCacheBreakdownLabel(): String =
        String.format(Locale.US, "Cached: %,d • New: %,d", cachedPhotos, newPhotosTotal)

    fun formatThroughputAndElapsedLabel(): String {
        val elapsedSecs = (elapsedMillis / 1000L).coerceAtLeast(0L)
        return String.format(
            Locale.US,
            "%.1f photos/sec • %ds elapsed",
            photosPerSec.coerceAtLeast(0.0),
            elapsedSecs,
        )
    }
}

object ChaffContract {
    fun mapClutterToBucket(clutterKind: String, actionKind: String): SmartBucket {
        if (actionKind == "GhostDiet" || clutterKind == "OversizedKeeper") {
            return SmartBucket.GHOST_DIET
        }
        return when (clutterKind) {
            "Meme" -> SmartBucket.MEMES
            "ExactDuplicate", "NearDuplicate", "BurstInferior" -> SmartBucket.DUPLICATES
            "ExpiredScreenshot" -> SmartBucket.SCREENSHOTS
            "PocketDark", "Overexposed", "Blurry" -> SmartBucket.POCKET_BLUR
            else -> SmartBucket.MEMES
        }
    }

    fun buildScanRequestJson(
        entries: List<GalleryInputEntry>,
        options: ScanOptions,
        nowEpochSecs: Long,
    ): String {
        val entriesArray = JSONArray()
        for (entry in entries) {
            val obj = JSONObject()
                .put("path", entry.path)
                .put("content_uri", entry.contentUri)
                .put("size_bytes", entry.sizeBytes)
                .put("modified_epoch_secs", entry.modifiedEpochSecs)
            entriesArray.put(obj)
        }

        return JSONObject()
            .put("entries", entriesArray)
            .put("face_shield_enabled", options.faceShieldEnabled)
            .put("meme_threshold", options.memeThreshold.coerceIn(0, 100))
            .put("screenshot_ttl_hours", options.screenshotTtl.hours)
            .put("enable_ghost_diet", options.enableGhostDiet)
            .put("now_epoch_secs", nowEpochSecs)
            .put("run_id", "android-$nowEpochSecs")
            .toString()
    }

    fun parseScanResponseJson(rawJson: String): Result<DashboardSummary> = runCatching {
        val root = JSONObject(rawJson)
        if (!root.optBoolean("ok", false)) {
            val errMsg = root.optString("error", "Native Rust scan failed")
            throw IllegalStateException(errMsg)
        }

        val data = root.getJSONObject("data")
        val report = data.getJSONObject("report")
        val actionsJson = data.optJSONArray("actions") ?: JSONArray()

        val grouped = SmartBucket.entries.associateWith { mutableListOf<ActionCandidate>() }

        for (i in 0 until actionsJson.length()) {
            val act = actionsJson.getJSONObject(i)
            val uri = act.optString("content_uri", "")
            if (uri.isBlank()) continue

            val clutterKind = act.optString("clutter_kind", "Meme")
            val actionKind = act.optString("action_kind", "AutoTrash")
            val bucket = mapClutterToBucket(clutterKind, actionKind)

            grouped.getValue(bucket).add(
                ActionCandidate(
                    mediaId = act.optString("media_id", i.toString()),
                    path = act.optString("path", ""),
                    contentUri = uri,
                    bucket = bucket,
                    clutterKind = clutterKind,
                    actionKind = actionKind,
                    reason = act.optString("reason", ""),
                    confidence = act.optInt("confidence", 0),
                    memeScore = act.optInt("meme_score", 0),
                    reclaimableBytes = act.optLong("reclaimable_bytes", 0L),
                ),
            )
        }

        DashboardSummary(
            runId = data.optString("run_id", ""),
            scannedFiles = report.optInt("scanned_files", 0),
            faceShieldedCount = report.optInt("face_shielded_items", 0),
            protectedCount = report.optInt("protected_items", 0),
            totalReclaimableBytes = report.optLong("total_reclaimable_bytes", 0L),
            warningsCount = report.optInt("warnings_count", 0),
            byBucket = grouped,
        )
    }

    fun buildShrinkRequestJson(candidates: List<ActionCandidate>): String {
        val itemsArray = JSONArray()
        for (item in candidates) {
            itemsArray.put(
                JSONObject()
                    .put("path", item.path)
                    .put("content_uri", item.contentUri)
                    .put("protection_locks", JSONArray()),
            )
        }
        return JSONObject()
            .put("items", itemsArray)
            .toString()
    }

    fun parseShrinkResponseJson(rawJson: String): Result<ShrinkSummary> = runCatching {
        val root = JSONObject(rawJson)
        if (!root.optBoolean("ok", false)) {
            throw IllegalStateException(root.optString("error", "Ghost Diet shrink failed"))
        }
        val data = root.getJSONObject("data")
        val skipped = data.optInt("skipped_insufficient_savings_count", 0) +
            data.optInt("skipped_protected_count", 0)
        ShrinkSummary(
            shrunkCount = data.optInt("shrunk_count", 0),
            skippedCount = skipped,
            totalSavedBytes = data.optLong("total_saved_bytes", 0L),
        )
    }

    fun parseNativeVersion(rawJson: String): String = runCatching {
        val root = JSONObject(rawJson)
        if (root.optBoolean("ok", false)) {
            root.getJSONObject("data").optString("version", "0.1.0")
        } else {
            "0.1.0"
        }
    }.getOrDefault("0.1.0")

    fun formatBytes(bytes: Long): String {
        if (bytes <= 0L) return "0 B"
        if (bytes < 1024L) return "$bytes B"
        val kb = bytes / 1024.0
        if (kb < 1024.0) return String.format(Locale.US, "%.1f KB", kb)
        val mb = kb / 1024.0
        if (mb < 1024.0) return String.format(Locale.US, "%.1f MB", mb)
        val gb = mb / 1024.0
        return String.format(Locale.US, "%.2f GB", gb)
    }

    fun partitionWithCache(
        entries: List<GalleryInputEntry>,
        cache: Map<IngestCacheKey, CachedIngestEntry>,
    ): CachePartitionResult {
        val sizeCounts = HashMap<Long, Int>(entries.size)
        for (entry in entries) {
            sizeCounts[entry.sizeBytes] = (sizeCounts[entry.sizeBytes] ?: 0) + 1
        }

        val cachedByPath = LinkedHashMap<String, CachedIngestEntry>()
        val toIngest = ArrayList<PendingIngestItem>()

        for (entry in entries) {
            val needsExactHash = (sizeCounts[entry.sizeBytes] ?: 0) > 1
            val key = IngestCacheKey(
                path = entry.path,
                sizeBytes = entry.sizeBytes,
                modifiedEpochSecs = entry.modifiedEpochSecs,
            )
            val hit = cache[key]
            if (hit != null && (!needsExactHash || hit.exactHashComputed)) {
                val refreshedRecord = JSONObject(hit.recordJson.toString())
                    .put("content_uri", entry.contentUri)
                cachedByPath[entry.path] = hit.copy(recordJson = refreshedRecord)
            } else {
                toIngest.add(
                    PendingIngestItem(
                        entry = entry,
                        needsExactHash = needsExactHash,
                    ),
                )
            }
        }

        return CachePartitionResult(
            cachedRecordsByPath = cachedByPath,
            toIngest = toIngest,
        )
    }

    fun buildIngestChunkRequestJson(
        batch: List<PendingIngestItem>,
        options: ScanOptions,
    ): String {
        val entriesArray = JSONArray()
        for (pending in batch) {
            val entry = pending.entry
            entriesArray.put(
                JSONObject()
                    .put("path", entry.path)
                    .put("content_uri", entry.contentUri)
                    .put("size_bytes", entry.sizeBytes)
                    .put("modified_epoch_secs", entry.modifiedEpochSecs)
                    .put("needs_exact_hash", pending.needsExactHash),
            )
        }

        // Always compute face_confidence during ingestion so cached records adapt dynamically
        // when the user toggles Face Shield ON/OFF later without re-decoding image pixels.
        return JSONObject()
            .put("entries", entriesArray)
            .put("face_shield_enabled", true)
            .put("meme_threshold", options.memeThreshold.coerceIn(0, 100))
            .toString()
    }

    fun parseIngestChunkResponseJson(
        rawJson: String,
        batchByPath: Map<String, GalleryInputEntry>,
    ): Result<ParsedChunkOutput> = runCatching {
        val root = JSONObject(rawJson)
        if (!root.optBoolean("ok", false)) {
            throw IllegalStateException(
                root.optString("error", "Native Rust chunk ingestion failed"),
            )
        }

        val data = root.getJSONObject("data")
        val recordsJson = data.optJSONArray("records") ?: JSONArray()
        val warningsJson = data.optJSONArray("warnings") ?: JSONArray()

        val parsedRecords = ArrayList<CachedIngestEntry>(recordsJson.length())
        for (i in 0 until recordsJson.length()) {
            val recObj = recordsJson.getJSONObject(i)
            val itemObj = recObj.getJSONObject("item")
            val itemPath = itemObj.optString("path", "")
            val sourceEntry = batchByPath[itemPath]
            val sizeBytes = sourceEntry?.sizeBytes ?: itemObj.optLong("byte_size", 0L)
            val modifiedSecs =
                sourceEntry?.modifiedEpochSecs ?: itemObj.optLong("modified_at_unix_secs", 0L)
            val exactComputed = recObj.optBoolean("exact_hash_computed", true)

            parsedRecords.add(
                CachedIngestEntry(
                    key = IngestCacheKey(
                        path = itemPath,
                        sizeBytes = sizeBytes,
                        modifiedEpochSecs = modifiedSecs,
                    ),
                    exactHashComputed = exactComputed,
                    recordJson = recObj,
                ),
            )
        }

        val parsedWarnings = ArrayList<JSONObject>(warningsJson.length())
        for (i in 0 until warningsJson.length()) {
            warningsJson.optJSONObject(i)?.let { parsedWarnings.add(it) }
        }

        val timingsObj = data.optJSONObject("timings")
        val ioExifMs = timingsObj?.optLong("io_exif_ms", 0L)?.coerceAtLeast(0L) ?: 0L
        val decodeMs = timingsObj?.optLong("decode_ms", 0L)?.coerceAtLeast(0L) ?: 0L
        val resizeAndFeaturesMs =
            timingsObj?.optLong("resize_and_features_ms", 0L)?.coerceAtLeast(0L) ?: 0L

        ParsedChunkOutput(
            records = parsedRecords,
            warnings = parsedWarnings,
            ioExifMs = ioExifMs,
            decodeMs = decodeMs,
            resizeAndFeaturesMs = resizeAndFeaturesMs,
        )
    }

    fun buildFinalizePlanRequestJson(
        orderedRecords: List<JSONObject>,
        warnings: List<JSONObject>,
        options: ScanOptions,
        nowEpochSecs: Long,
    ): String {
        val recordsArray = JSONArray()
        for (rec in orderedRecords) {
            recordsArray.put(rec)
        }
        val warningsArray = JSONArray()
        for (warn in warnings) {
            warningsArray.put(warn)
        }

        return JSONObject()
            .put("records", recordsArray)
            .put("warnings", warningsArray)
            .put("face_shield_enabled", options.faceShieldEnabled)
            .put("meme_threshold", options.memeThreshold.coerceIn(0, 100))
            .put("screenshot_ttl_hours", options.screenshotTtl.hours)
            .put("enable_ghost_diet", options.enableGhostDiet)
            .put("now_epoch_secs", nowEpochSecs)
            .put("run_id", "android-$nowEpochSecs")
            .toString()
    }

    fun dashboardSummaryToJson(summary: DashboardSummary): JSONObject {
        val bucketsObj = JSONObject()
        for (bucket in SmartBucket.entries) {
            val arr = JSONArray()
            for (item in summary.byBucket[bucket].orEmpty()) {
                arr.put(
                    JSONObject()
                        .put("media_id", item.mediaId)
                        .put("path", item.path)
                        .put("content_uri", item.contentUri)
                        .put("clutter_kind", item.clutterKind)
                        .put("action_kind", item.actionKind)
                        .put("reason", item.reason)
                        .put("confidence", item.confidence)
                        .put("meme_score", item.memeScore)
                        .put("reclaimable_bytes", item.reclaimableBytes),
                )
            }
            bucketsObj.put(bucket.name, arr)
        }

        val out = JSONObject()
            .put("run_id", summary.runId)
            .put("scanned_files", summary.scannedFiles)
            .put("face_shielded_count", summary.faceShieldedCount)
            .put("protected_count", summary.protectedCount)
            .put("total_reclaimable_bytes", summary.totalReclaimableBytes)
            .put("warnings_count", summary.warningsCount)
            .put("by_bucket", bucketsObj)

        summary.timings?.let { t ->
            out.put(
                "timings",
                JSONObject()
                    .put("mediaStoreQueryMs", t.mediaStoreQueryMs)
                    .put("cacheLoadMs", t.cacheLoadMs)
                    .put("jniIngestMs", t.jniIngestMs)
                    .put("cacheSaveMs", t.cacheSaveMs)
                    .put("jniFinalizeMs", t.jniFinalizeMs)
                    .put("ioExifMs", t.ioExifMs)
                    .put("decodeMs", t.decodeMs)
                    .put("resizeAndFeaturesMs", t.resizeAndFeaturesMs),
            )
        }

        return out
    }

    fun dashboardSummaryFromJson(root: JSONObject): DashboardSummary {
        val bucketsObj = root.optJSONObject("by_bucket") ?: JSONObject()
        val grouped = LinkedHashMap<SmartBucket, List<ActionCandidate>>(SmartBucket.entries.size)
        for (bucket in SmartBucket.entries) {
            val arr = bucketsObj.optJSONArray(bucket.name) ?: JSONArray()
            val list = ArrayList<ActionCandidate>(arr.length())
            for (i in 0 until arr.length()) {
                val item = arr.optJSONObject(i) ?: continue
                val uri = item.optString("content_uri", "")
                if (uri.isBlank()) continue
                list.add(
                    ActionCandidate(
                        mediaId = item.optString("media_id", i.toString()),
                        path = item.optString("path", ""),
                        contentUri = uri,
                        bucket = bucket,
                        clutterKind = item.optString("clutter_kind", "Meme"),
                        actionKind = item.optString("action_kind", "AutoTrash"),
                        reason = item.optString("reason", ""),
                        confidence = item.optInt("confidence", 0),
                        memeScore = item.optInt("meme_score", 0),
                        reclaimableBytes = item.optLong("reclaimable_bytes", 0L),
                    ),
                )
            }
            grouped[bucket] = list
        }

        val timings = root.optJSONObject("timings")?.let { t ->
            ScanTimings(
                mediaStoreQueryMs = t.optLong("mediaStoreQueryMs", 0L),
                cacheLoadMs = t.optLong("cacheLoadMs", 0L),
                jniIngestMs = t.optLong("jniIngestMs", 0L),
                cacheSaveMs = t.optLong("cacheSaveMs", 0L),
                jniFinalizeMs = t.optLong("jniFinalizeMs", 0L),
                ioExifMs = t.optLong("ioExifMs", 0L),
                decodeMs = t.optLong("decodeMs", 0L),
                resizeAndFeaturesMs = t.optLong("resizeAndFeaturesMs", 0L),
            )
        }

        return DashboardSummary(
            runId = root.optString("run_id", ""),
            scannedFiles = root.optInt("scanned_files", 0),
            faceShieldedCount = root.optInt("face_shielded_count", 0),
            protectedCount = root.optInt("protected_count", 0),
            totalReclaimableBytes = root.optLong("total_reclaimable_bytes", 0L),
            warningsCount = root.optInt("warnings_count", 0),
            byBucket = grouped,
            timings = timings,
        )
    }
}
