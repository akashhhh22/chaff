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
    SOCIAL(
        title = "Social",
        subtitle = "WhatsApp, Instagram, Telegram, Snapchat, Reddit, and more",
        isGhostDiet = false,
    ),
    MEMES(
        title = "Memes",
        subtitle = "Multi-gate captioned graphics and forwarded visual memes",
        isGhostDiet = false,
    ),
    BURSTS(
        title = "Bursts",
        subtitle = "Softer or inferior frames from rapid camera bursts",
        isGhostDiet = false,
    ),
    DUPLICATES(
        title = "Duplicates",
        subtitle = "Exact copies and recompressed near-duplicates",
        isGhostDiet = false,
    ),
    SCREENSHOTS(
        title = "Expired Screenshots",
        subtitle = "Temporary screen captures past your retention window",
        isGhostDiet = false,
    ),
    POCKET_BLUR(
        title = "Blurry & Pocket",
        subtitle = "Pitch-dark pocket shots, blown flash frames, and motion blur",
        isGhostDiet = false,
    ),
    GHOST_DIET(
        title = "Ghost Diet",
        subtitle = "Oversized keepers compactable by 25% or more in place",
        isGhostDiet = true,
    ),
}

enum class SocialAppFilter(val wireName: String, val displayName: String) {
    WHATSAPP("WhatsApp", "WhatsApp"),
    INSTAGRAM("Instagram", "Instagram"),
    TELEGRAM("Telegram", "Telegram"),
    SNAPCHAT("Snapchat", "Snapchat"),
    REDDIT("Reddit", "Reddit"),
    TWITTER_X("TwitterX", "Twitter / X"),
    FACEBOOK("Facebook", "Facebook"),
    MESSENGER("Messenger", "Messenger"),
    DISCORD("Discord", "Discord"),
    OTHER_SOCIAL("OtherSocial", "Other Social");

    companion object {
        fun fromWire(raw: String): SocialAppFilter =
            entries.firstOrNull { it.wireName.equals(raw, ignoreCase = true) } ?: OTHER_SOCIAL
    }
}

enum class SocialSubGroupFilter(val wireName: String, val displayName: String) {
    RECEIVED("Received", "Received"),
    SENT("Sent", "Sent"),
    REPEATED_FORWARD("RepeatedForward", "Repeated Forward"),
    STATUS_OR_STORY_SAVE("StatusOrStorySave", "Status / Story"),
    CHAT_SCREENSHOT("ChatScreenshot", "Chat Screenshot"),
    POSTER_OR_FLYER("PosterOrFlyer", "Posters & Flyers"),
    OTHER("Other", "Other");

    companion object {
        fun fromWire(raw: String): SocialSubGroupFilter =
            entries.firstOrNull { it.wireName.equals(raw, ignoreCase = true) } ?: OTHER
    }
}

data class SocialCandidate(
    val mediaId: String,
    val path: String,
    val contentUri: String,
    val byteSize: Long,
    val app: SocialAppFilter,
    val subGroup: SocialSubGroupFilter,
    val isDuplicateOrForward: Boolean,
    val duplicateBadge: String?,
    val clutterKind: String?,
    val reason: String,
    val reclaimableBytes: Long,
    val isProtected: Boolean,
    val protectionLocks: List<String> = emptyList(),
    val signals: List<String> = emptyList(),
)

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
    val dateTakenEpochSecs: Long? = null,
)

data class BurstFrameCandidate(
    val mediaId: String,
    val path: String,
    val contentUri: String,
    val byteSize: Long,
    val timestampSecs: Long,
    val scorePct: Int,
    val centerSharpness: Double,
    val exposureScore: Double,
    val pixelCount: Long,
    val isSuggestedWinner: Boolean,
    val isProtected: Boolean,
    val reason: String,
)

data class BurstGroupCandidate(
    val groupId: String,
    val suggestedWinnerMediaId: String,
    val suggestedWinnerUri: String?,
    val reason: String,
    val spanSecs: Long,
    val frames: List<BurstFrameCandidate>,
) {
    fun effectiveWinnerUri(overrides: Map<String, String>): String? {
        val chosen = overrides[groupId]
        if (chosen != null && frames.any { it.contentUri == chosen }) {
            return chosen
        }
        return suggestedWinnerUri ?: frames.firstOrNull { it.isSuggestedWinner }?.contentUri
            ?: frames.firstOrNull()?.contentUri
    }

    fun isUserOverridden(overrides: Map<String, String>): Boolean {
        val chosen = overrides[groupId] ?: return false
        return chosen != suggestedWinnerUri && frames.any { it.contentUri == chosen }
    }
}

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
    val signals: List<String> = emptyList(),
    val protectionLocks: List<String> = emptyList(),
    val expectedSizeBytes: Long = -1,
    val expectedModifiedEpochSecs: Long = -1,
) {
    val canShrink: Boolean
        get() = bucket.isGhostDiet && actionKind == "GhostDiet" && protectionLocks.isEmpty() &&
            expectedSizeBytes > 0 && expectedModifiedEpochSecs >= 0
}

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

data class DuplicateFrameCandidate(
    val mediaId: String,
    val path: String,
    val folderLabel: String,
    val width: Int,
    val height: Int,
    val byteSize: Long,
    val contentUri: String,
    val dhashDistance: Int,
    val phashDistance: Int,
    val protectionLocks: List<String>,
) {
    val isProtected: Boolean get() = protectionLocks.isNotEmpty()
    fun resolutionLabel(): String = if (width > 0 && height > 0) "${width}×${height}" else "—"
}

data class DuplicateGroupCandidate(
    val groupId: String,
    val isExact: Boolean,
    val winner: DuplicateFrameCandidate,
    val copies: List<DuplicateFrameCandidate>,
)

data class DashboardSummary(
    val runId: String,
    val scannedFiles: Int,
    val faceShieldedCount: Int,
    val protectedCount: Int,
    val totalReclaimableBytes: Long,
    val warningsCount: Int,
    val byBucket: Map<SmartBucket, List<ActionCandidate>>,
    val socialItems: List<SocialCandidate> = emptyList(),
    val burstGroups: List<BurstGroupCandidate> = emptyList(),
    val duplicateGroups: List<DuplicateGroupCandidate> = emptyList(),
    val skippedUnsupportedCount: Int = 0,
    val timings: ScanTimings? = null,
) {
    fun burstTrashTargets(
        selected: Set<String>,
        overrides: Map<String, String>,
        selectionGeneration: Long,
        currentGeneration: Long,
    ): List<BurstFrameCandidate> {
        if (selectionGeneration != currentGeneration) return emptyList()
        return burstGroups.flatMap { group ->
            val winner = group.effectiveWinnerUri(overrides)
            group.frames.filter { it.contentUri in selected && it.contentUri != winner && !it.isProtected }
        }
    }

    fun duplicateTrashTargets(selected: Set<String>): List<DuplicateFrameCandidate> =
        duplicateGroups.flatMap { group ->
            group.copies.filter { it.contentUri in selected && !it.isProtected }
        }

    fun bucketBytes(bucket: SmartBucket): Long =
        when (bucket) {
            SmartBucket.SOCIAL -> socialItems.sumOf { it.byteSize }
            SmartBucket.BURSTS -> if (burstGroups.isNotEmpty()) {
                burstGroups.sumOf { group ->
                    val winner = group.effectiveWinnerUri(emptyMap())
                    group.frames.filter { it.contentUri != winner && !it.isProtected }
                        .sumOf { it.byteSize }
                }
            } else {
                byBucket[bucket].orEmpty().sumOf { it.reclaimableBytes }
            }
            SmartBucket.DUPLICATES -> if (duplicateGroups.isNotEmpty()) {
                duplicateGroups.sumOf { group -> group.copies.filterNot { it.isProtected }.sumOf { it.byteSize } }
            } else {
                byBucket[bucket].orEmpty().sumOf { it.reclaimableBytes }
            }
            else -> byBucket[bucket].orEmpty().sumOf { it.reclaimableBytes }
        }

    fun bucketCount(bucket: SmartBucket): Int =
        when (bucket) {
            SmartBucket.SOCIAL -> socialItems.size
            SmartBucket.BURSTS -> if (burstGroups.isNotEmpty()) {
                burstGroups.size
            } else {
                byBucket[bucket].orEmpty().size
            }
            SmartBucket.DUPLICATES -> if (duplicateGroups.isNotEmpty()) {
                duplicateGroups.size
            } else {
                byBucket[bucket].orEmpty().size
            }
            else -> byBucket[bucket].orEmpty().size
        }
}

data class ShrinkSummary(
    val shrunkCount: Int,
    val skippedCount: Int,
    val totalSavedBytes: Long,
)

data class PendingIngestItem(
    val entry: GalleryInputEntry,
    val needsExactHash: Boolean,
)

data class DiffCacheMissingItem(
    val index: Int,
    val needsExactHash: Boolean,
)

data class DiffCacheResult(
    val totalEntries: Int,
    val cacheHits: Int,
    val cacheLoadMs: Long,
    val missing: List<DiffCacheMissingItem>,
)

data class IngestChunkToCacheResult(
    val ingestedCount: Int,
    val warnings: List<JSONObject>,
    val ioExifMs: Long,
    val decodeMs: Long,
    val resizeAndFeaturesMs: Long,
    val cacheSaveMs: Long,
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
            "BurstInferior" -> SmartBucket.BURSTS
            "ExactDuplicate", "NearDuplicate" -> SmartBucket.DUPLICATES
            "ExpiredScreenshot" -> SmartBucket.SCREENSHOTS
            "PocketDark", "Overexposed", "Blurry" -> SmartBucket.POCKET_BLUR
            else -> SmartBucket.MEMES
        }
    }

    /**
     * Switches the active winner for a burst group without pre-selecting any sibling for deletion.
     * Removes the newly crowned winner from [currentSelected] if it happened to be checked.
     */
    fun swapBurstWinner(
        currentOverrides: Map<String, String>,
        currentSelected: Set<String>,
        groupId: String,
        newWinnerUri: String,
    ): Pair<Map<String, String>, Set<String>> =
        (currentOverrides + (groupId to newWinnerUri)) to (currentSelected - newWinnerUri)

    fun buildEntriesJson(entries: List<GalleryInputEntry>): String {
        val arr = JSONArray()
        for (entry in entries) {
            val obj = JSONObject()
                .put("path", entry.path)
                .put("content_uri", entry.contentUri)
                .put("size_bytes", entry.sizeBytes)
                .put("modified_epoch_secs", entry.modifiedEpochSecs)
            entry.dateTakenEpochSecs?.let { obj.put("date_taken_epoch_secs", it) }
            arr.put(obj)
        }
        return arr.toString()
    }

    fun parseDiffCacheResponseJson(rawJson: String): Result<DiffCacheResult> = runCatching {
        val root = JSONObject(rawJson)
        if (!root.optBoolean("ok", false)) {
            throw IllegalStateException(root.optString("error", "Native cache diff failed"))
        }
        val data = root.getJSONObject("data")
        val missingJson = data.optJSONArray("missing") ?: JSONArray()
        val missing = ArrayList<DiffCacheMissingItem>(missingJson.length())
        for (i in 0 until missingJson.length()) {
            val item = missingJson.optJSONObject(i) ?: continue
            missing.add(
                DiffCacheMissingItem(
                    index = item.getInt("index"),
                    needsExactHash = item.optBoolean("needs_exact_hash", true),
                ),
            )
        }
        DiffCacheResult(
            totalEntries = data.optInt("total_entries", 0),
            cacheHits = data.optInt("cache_hits", 0),
            cacheLoadMs = data.optLong("cache_load_ms", 0L).coerceAtLeast(0L),
            missing = missing,
        )
    }

    fun parseIngestChunkToCacheResponseJson(rawJson: String): Result<IngestChunkToCacheResult> =
        runCatching {
            val root = JSONObject(rawJson)
            if (!root.optBoolean("ok", false)) {
                throw IllegalStateException(
                    root.optString("error", "Native Rust chunk ingestion failed"),
                )
            }
            val data = root.getJSONObject("data")
            val warningsJson = data.optJSONArray("warnings") ?: JSONArray()
            val warnings = ArrayList<JSONObject>(warningsJson.length())
            for (i in 0 until warningsJson.length()) {
                warningsJson.optJSONObject(i)?.let { warnings.add(it) }
            }
            val timingsObj = data.optJSONObject("timings")
            IngestChunkToCacheResult(
                ingestedCount = data.optInt("ingested_count", 0),
                warnings = warnings,
                ioExifMs = timingsObj?.optLong("io_exif_ms", 0L)?.coerceAtLeast(0L) ?: 0L,
                decodeMs = timingsObj?.optLong("decode_ms", 0L)?.coerceAtLeast(0L) ?: 0L,
                resizeAndFeaturesMs =
                    timingsObj?.optLong("resize_and_features_ms", 0L)?.coerceAtLeast(0L) ?: 0L,
                cacheSaveMs = data.optLong("cache_save_ms", 0L).coerceAtLeast(0L),
            )
        }

    fun buildFinalizeOptionsJson(
        warnings: List<JSONObject>,
        options: ScanOptions,
        nowEpochSecs: Long,
    ): String {
        val warningsArray = JSONArray()
        for (warn in warnings) {
            warningsArray.put(warn)
        }
        return JSONObject()
            .put("warnings", warningsArray)
            .put("face_shield_enabled", options.faceShieldEnabled)
            .put("meme_threshold", options.memeThreshold.coerceIn(0, 100))
            .put("screenshot_ttl_hours", options.screenshotTtl.hours)
            .put("enable_ghost_diet", options.enableGhostDiet)
            .put("now_epoch_secs", nowEpochSecs)
            .put("run_id", "android-$nowEpochSecs")
            .toString()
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
            entry.dateTakenEpochSecs?.let { obj.put("date_taken_epoch_secs", it) }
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

    fun buildIngestChunkRequestJson(
        batch: List<PendingIngestItem>,
        options: ScanOptions,
        flushToDisk: Boolean = true,
    ): String {
        val entriesArray = JSONArray()
        for (pending in batch) {
            val entry = pending.entry
            val obj = JSONObject()
                .put("path", entry.path)
                .put("content_uri", entry.contentUri)
                .put("size_bytes", entry.sizeBytes)
                .put("modified_epoch_secs", entry.modifiedEpochSecs)
                .put("needs_exact_hash", pending.needsExactHash)
            entry.dateTakenEpochSecs?.let { obj.put("date_taken_epoch_secs", it) }
            entriesArray.put(obj)
        }

        // Always compute face_confidence during ingestion so cached records adapt dynamically
        // when the user toggles Face Shield ON/OFF later without re-decoding image pixels.
        return JSONObject()
            .put("entries", entriesArray)
            .put("face_shield_enabled", true)
            .put("meme_threshold", options.memeThreshold.coerceIn(0, 100))
            .put("flush_to_disk", flushToDisk)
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
            val signalsJson = act.optJSONArray("signals")
            val signals = if (signalsJson != null) {
                buildList(signalsJson.length()) {
                    for (s in 0 until signalsJson.length()) {
                        val tag = signalsJson.optString(s, "")
                        if (tag.isNotBlank()) add(tag)
                    }
                }
            } else {
                emptyList()
            }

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
                    signals = signals,
                    protectionLocks = parseStringList(act.optJSONArray("protection_locks")),
                    expectedSizeBytes = act.optLong("expected_size_bytes", -1),
                    expectedModifiedEpochSecs = act.optLong("expected_modified_epoch_secs", -1),
                ),
            )
        }

        val socialJson = data.optJSONArray("social_items") ?: JSONArray()
        val socialItems = parseSocialItemsArray(socialJson)
        val burstGroups = parseBurstGroupsArray(data.optJSONArray("burst_groups") ?: JSONArray())
        val duplicateGroups =
            parseDuplicateGroupsArray(data.optJSONArray("duplicate_groups") ?: JSONArray())

        DashboardSummary(
            runId = data.optString("run_id", ""),
            scannedFiles = report.optInt("scanned_files", 0),
            faceShieldedCount = report.optInt("face_shielded_items", 0),
            protectedCount = report.optInt("protected_items", 0),
            totalReclaimableBytes = report.optLong("total_reclaimable_bytes", 0L),
            warningsCount = report.optInt("warnings_count", 0),
            byBucket = grouped,
            socialItems = socialItems,
            burstGroups = burstGroups,
            duplicateGroups = duplicateGroups,
        )
    }

    private fun parseDuplicateFrame(obj: JSONObject?): DuplicateFrameCandidate? {
        obj ?: return null
        val uri = obj.optString("content_uri", "")
        if (uri.isBlank()) return null
        return DuplicateFrameCandidate(
            mediaId = obj.optString("media_id", ""),
            path = obj.optString("path", ""),
            folderLabel = obj.optString("folder_label", "Gallery"),
            width = obj.optInt("width", 0).coerceAtLeast(0),
            height = obj.optInt("height", 0).coerceAtLeast(0),
            byteSize = obj.optLong("byte_size", 0L).coerceAtLeast(0L),
            contentUri = uri,
            dhashDistance = obj.optInt("dhash_distance", 0).coerceAtLeast(0),
            protectionLocks = parseStringList(obj.getJSONArray("protection_locks")),
            phashDistance = obj.optInt("phash_distance", 0).coerceAtLeast(0),
        )
    }

    private fun parseDuplicateGroupsArray(arr: JSONArray): List<DuplicateGroupCandidate> {
        val out = ArrayList<DuplicateGroupCandidate>(arr.length())
        for (i in 0 until arr.length()) {
            val obj = arr.optJSONObject(i) ?: continue
            val winner = parseDuplicateFrame(obj.optJSONObject("winner")) ?: continue
            val copiesJson = obj.optJSONArray("copies") ?: JSONArray()
            val copies = ArrayList<DuplicateFrameCandidate>(copiesJson.length())
            for (j in 0 until copiesJson.length()) {
                parseDuplicateFrame(copiesJson.optJSONObject(j))?.let { copies.add(it) }
            }
            if (copies.isEmpty()) continue
            out.add(
                DuplicateGroupCandidate(
                    groupId = obj.optString("group_id", "dup-$i"),
                    isExact = obj.optBoolean("is_exact", true),
                    winner = winner,
                    copies = copies,
                ),
            )
        }
        return out
    }

    private fun parseBurstGroupsArray(arr: JSONArray): List<BurstGroupCandidate> {
        val out = ArrayList<BurstGroupCandidate>(arr.length())
        for (i in 0 until arr.length()) {
            val obj = arr.optJSONObject(i) ?: continue
            val framesJson = obj.optJSONArray("frames") ?: JSONArray()
            val frames = ArrayList<BurstFrameCandidate>(framesJson.length())
            for (j in 0 until framesJson.length()) {
                val f = framesJson.optJSONObject(j) ?: continue
                val uri = f.optString("content_uri", "")
                if (uri.isBlank()) continue
                frames.add(
                    BurstFrameCandidate(
                        mediaId = f.optString("media_id", j.toString()),
                        path = f.optString("path", ""),
                        contentUri = uri,
                        byteSize = f.optLong("byte_size", 0L).coerceAtLeast(0L),
                        timestampSecs = f.optLong("timestamp_secs", 0L),
                        scorePct = f.optInt("score_pct", 0).coerceIn(0, 100),
                        centerSharpness = f.optDouble("center_sharpness", 0.0),
                        exposureScore = f.optDouble("exposure_score", 0.0),
                        pixelCount = f.optLong("pixel_count", 0L).coerceAtLeast(0L),
                        isSuggestedWinner = f.optBoolean("is_suggested_winner", false),
                        isProtected = f.optBoolean("is_protected", false),
                        reason = f.optString("reason", ""),
                    ),
                )
            }
            if (frames.size < 2) continue
            val winnerUriRaw = if (obj.isNull("suggested_winner_uri")) {
                ""
            } else {
                obj.optString("suggested_winner_uri", "")
            }
            out.add(
                BurstGroupCandidate(
                    groupId = obj.optString("group_id", "burst-$i"),
                    suggestedWinnerMediaId = obj.optString("suggested_winner_media_id", ""),
                    suggestedWinnerUri = winnerUriRaw.ifBlank { null },
                    reason = obj.optString("reason", "Best overall score"),
                    spanSecs = obj.optLong("span_secs", 0L).coerceAtLeast(0L),
                    frames = frames,
                ),
            )
        }
        return out
    }

    private fun parseStringList(arr: JSONArray?): List<String> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val value = arr.optString(i, "")
                if (value.isNotBlank()) add(value)
            }
        }
    }

    private fun parseSocialItemsArray(arr: JSONArray): List<SocialCandidate> {
        val out = ArrayList<SocialCandidate>(arr.length())
        for (i in 0 until arr.length()) {
            val obj = arr.optJSONObject(i) ?: continue
            val uri = obj.optString("content_uri", "")
            if (uri.isBlank()) continue
            val dupBadgeRaw = if (obj.isNull("duplicate_badge")) "" else obj.optString("duplicate_badge", "")
            val clutterRaw = if (obj.isNull("clutter_kind")) "" else obj.optString("clutter_kind", "")
            val byteSize = obj.optLong("byte_size", 0L).coerceAtLeast(0L)
            out.add(
                SocialCandidate(
                    mediaId = obj.optString("media_id", i.toString()),
                    path = obj.optString("path", ""),
                    contentUri = uri,
                    byteSize = byteSize,
                    app = SocialAppFilter.fromWire(obj.optString("app", "OtherSocial")),
                    subGroup = SocialSubGroupFilter.fromWire(obj.optString("sub_group", "Other")),
                    isDuplicateOrForward = obj.optBoolean("is_duplicate_or_forward", false),
                    duplicateBadge = dupBadgeRaw.ifBlank { null },
                    clutterKind = clutterRaw.ifBlank { null },
                    reason = obj.optString("reason", ""),
                    reclaimableBytes = obj.optLong("reclaimable_bytes", byteSize).coerceAtLeast(0L),
                    isProtected = obj.optBoolean("is_protected", false),
                    protectionLocks = parseStringList(obj.optJSONArray("protection_locks")),
                    signals = parseStringList(obj.optJSONArray("signals")),
                ),
            )
        }
        return out
    }

    fun buildShrinkRequestJson(candidates: List<ActionCandidate>): String {
        val itemsArray = JSONArray()
        for (item in candidates) {
            itemsArray.put(
                JSONObject()
                    .put("path", item.path)
                    .put("content_uri", item.contentUri)
                    .put("protection_locks", JSONArray(item.protectionLocks))
                    .put("expected_size_bytes", item.expectedSizeBytes)
                    .put("expected_modified_epoch_secs", item.expectedModifiedEpochSecs),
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

    fun dashboardSummaryToJson(summary: DashboardSummary): JSONObject {
        val bucketsObj = JSONObject()
        for (bucket in SmartBucket.entries) {
            val arr = JSONArray()
            for (item in summary.byBucket[bucket].orEmpty()) {
                val signalsArr = JSONArray()
                for (tag in item.signals) {
                    signalsArr.put(tag)
                }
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
                        .put("reclaimable_bytes", item.reclaimableBytes)
                        .put("protection_locks", JSONArray(item.protectionLocks))
                        .put("expected_size_bytes", item.expectedSizeBytes)
                        .put("expected_modified_epoch_secs", item.expectedModifiedEpochSecs)
                        .put("signals", signalsArr),
                )
            }
            bucketsObj.put(bucket.name, arr)
        }

        val socialArr = JSONArray()
        for (item in summary.socialItems) {
            val locksArr = JSONArray().apply { item.protectionLocks.forEach { put(it) } }
            val sigArr = JSONArray().apply { item.signals.forEach { put(it) } }
            val obj = JSONObject()
                .put("media_id", item.mediaId)
                .put("path", item.path)
                .put("content_uri", item.contentUri)
                .put("byte_size", item.byteSize)
                .put("app", item.app.wireName)
                .put("sub_group", item.subGroup.wireName)
                .put("is_duplicate_or_forward", item.isDuplicateOrForward)
                .put("duplicate_badge", item.duplicateBadge ?: JSONObject.NULL)
                .put("clutter_kind", item.clutterKind ?: JSONObject.NULL)
                .put("reason", item.reason)
                .put("reclaimable_bytes", item.reclaimableBytes)
                .put("is_protected", item.isProtected)
                .put("protection_locks", locksArr)
                .put("signals", sigArr)
            socialArr.put(obj)
        }

        val burstsArr = JSONArray()
        for (group in summary.burstGroups) {
            val framesArr = JSONArray()
            for (f in group.frames) {
                framesArr.put(
                    JSONObject()
                        .put("media_id", f.mediaId)
                        .put("path", f.path)
                        .put("content_uri", f.contentUri)
                        .put("byte_size", f.byteSize)
                        .put("timestamp_secs", f.timestampSecs)
                        .put("score_pct", f.scorePct)
                        .put("center_sharpness", f.centerSharpness)
                        .put("exposure_score", f.exposureScore)
                        .put("pixel_count", f.pixelCount)
                        .put("is_suggested_winner", f.isSuggestedWinner)
                        .put("is_protected", f.isProtected)
                        .put("reason", f.reason),
                )
            }
            burstsArr.put(
                JSONObject()
                    .put("group_id", group.groupId)
                    .put("suggested_winner_media_id", group.suggestedWinnerMediaId)
                    .put("suggested_winner_uri", group.suggestedWinnerUri ?: JSONObject.NULL)
                    .put("reason", group.reason)
                    .put("span_secs", group.spanSecs)
                    .put("frames", framesArr),
            )
        }

        val dupsArr = JSONArray()
        fun dupFrameToJson(f: DuplicateFrameCandidate): JSONObject =
            JSONObject()
                .put("media_id", f.mediaId)
                .put("path", f.path)
                .put("folder_label", f.folderLabel)
                .put("width", f.width)
                .put("height", f.height)
                .put("byte_size", f.byteSize)
                .put("content_uri", f.contentUri)
                .put("dhash_distance", f.dhashDistance)
                .put("phash_distance", f.phashDistance)
                .put("protection_locks", JSONArray(f.protectionLocks))

        for (group in summary.duplicateGroups) {
            val copiesArr = JSONArray()
            for (c in group.copies) {
                copiesArr.put(dupFrameToJson(c))
            }
            dupsArr.put(
                JSONObject()
                    .put("group_id", group.groupId)
                    .put("is_exact", group.isExact)
                    .put("winner", dupFrameToJson(group.winner))
                    .put("copies", copiesArr),
            )
        }

        val out = JSONObject()
            .put("run_id", summary.runId)
            .put("scanned_files", summary.scannedFiles)
            .put("face_shielded_count", summary.faceShieldedCount)
            .put("protected_count", summary.protectedCount)
            .put("total_reclaimable_bytes", summary.totalReclaimableBytes)
            .put("warnings_count", summary.warningsCount)
            .put("skipped_unsupported_count", summary.skippedUnsupportedCount)
            .put("by_bucket", bucketsObj)
            .put("social_items", socialArr)
            .put("burst_groups", burstsArr)
            .put("duplicate_groups", dupsArr)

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
                val signalsJson = item.optJSONArray("signals")
                val signals = if (signalsJson != null) {
                    buildList(signalsJson.length()) {
                        for (s in 0 until signalsJson.length()) {
                            val tag = signalsJson.optString(s, "")
                            if (tag.isNotBlank()) add(tag)
                        }
                    }
                } else {
                    emptyList()
                }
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
                        signals = signals,
                        protectionLocks = parseStringList(item.optJSONArray("protection_locks")),
                        expectedSizeBytes = item.optLong("expected_size_bytes", -1),
                        expectedModifiedEpochSecs = item.optLong("expected_modified_epoch_secs", -1),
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

        val socialItems = parseSocialItemsArray(root.optJSONArray("social_items") ?: JSONArray())
        val burstGroups = parseBurstGroupsArray(root.optJSONArray("burst_groups") ?: JSONArray())
        val duplicateGroups =
            parseDuplicateGroupsArray(root.optJSONArray("duplicate_groups") ?: JSONArray())

        return DashboardSummary(
            runId = root.optString("run_id", ""),
            scannedFiles = root.optInt("scanned_files", 0),
            faceShieldedCount = root.optInt("face_shielded_count", 0),
            protectedCount = root.optInt("protected_count", 0),
            totalReclaimableBytes = root.optLong("total_reclaimable_bytes", 0L),
            warningsCount = root.optInt("warnings_count", 0),
            byBucket = grouped,
            socialItems = socialItems,
            burstGroups = burstGroups,
            duplicateGroups = duplicateGroups,
            skippedUnsupportedCount = root.optInt("skipped_unsupported_count", 0).coerceAtLeast(0),
            timings = timings,
        )
    }
}
