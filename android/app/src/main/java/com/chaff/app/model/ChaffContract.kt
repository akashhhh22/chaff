package com.chaff.app.model

import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale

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
    val mediaId: Long,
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

data class DashboardSummary(
    val runId: String,
    val scannedFiles: Int,
    val faceShieldedCount: Int,
    val protectedCount: Int,
    val totalReclaimableBytes: Long,
    val warningsCount: Int,
    val byBucket: Map<SmartBucket, List<ActionCandidate>>,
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
                    mediaId = act.optLong("media_id", i.toLong()),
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
}
