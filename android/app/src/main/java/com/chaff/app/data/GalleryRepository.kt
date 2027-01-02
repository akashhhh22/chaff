package com.chaff.app.data

import android.content.ContentResolver
import android.content.ContentUris
import android.graphics.Bitmap
import android.media.MediaScannerConnection
import android.net.Uri
import android.os.Build
import android.os.SystemClock
import android.provider.MediaStore
import android.util.Log
import android.util.LruCache
import android.util.Size
import com.chaff.app.hasRevokedMedia
import com.chaff.app.model.ActionCandidate
import com.chaff.app.model.ChaffContract
import com.chaff.app.model.DashboardSummary
import com.chaff.app.model.GalleryInputEntry
import com.chaff.app.model.PendingIngestItem
import com.chaff.app.model.ScanOptions
import com.chaff.app.model.ScanProgressState
import com.chaff.app.model.ScanStage
import com.chaff.app.model.ScanTimings
import com.chaff.app.model.ShrinkSummary
import com.chaff.app.nativebridge.ChaffNative
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File

private val scanSessions = ConcurrentHashMap<String, Mutex>()

internal suspend fun <T> withScanSession(path: String, block: suspend () -> T): T =
    scanSessions.computeIfAbsent(path) { Mutex() }.withLock { block() }

data class DeltaScanResult(
    val newPhotosCount: Int,
    val totalPhotosCount: Int,
    val summary: DashboardSummary?,
)

class GalleryRepository(
    private val contentResolver: ContentResolver,
    private val cacheFilePath: String,
    private val lastScanStore: LastScanStore,
    private val onScanMediaPaths: (Array<String>) -> Unit,
) {

    private val thumbnailCache = object : LruCache<String, Bitmap>(24 * 1024) {
        override fun sizeOf(key: String, value: Bitmap): Int =
            (value.allocationByteCount / 1024).coerceAtLeast(1)
    }

    suspend fun loadEngineVersion(): String = withContext(Dispatchers.IO) {
        runCatching { ChaffContract.parseNativeVersion(ChaffNative.nativeVersion()) }
            .getOrDefault("0.1.0")
    }

    suspend fun loadLastScan(): DashboardSummary? = withContext(Dispatchers.IO) {
        lastScanStore.load()
    }

    // Keep publication in the same session as persistence, including user actions.
    suspend fun updateAfterAction(
        transform: (DashboardSummary) -> DashboardSummary,
        current: () -> DashboardSummary?,
        publish: (DashboardSummary) -> Unit,
    ) = withContext(NonCancellable) {
        withScanSession(cacheFilePath) {
            val updated = current()?.let(transform) ?: return@withScanSession
            publish(updated)
            withContext(Dispatchers.IO) { runCatching { lastScanStore.save(updated) } }
        }
    }

    /**
     * Fast delta-only check for foreground `ON_RESUME` and debounced `ContentObserver` triggers.
     * Rebuild the visible plan after removals even when no new records need decoding.
     * With auto-fetch off, only reconcile access to previously scanned photos.
     */
    suspend fun checkForNewPhotosAndUpdate(
        options: ScanOptions,
        chunkSize: Int = DEFAULT_CHUNK_SIZE,
        fetchNew: Boolean,
        current: () -> DashboardSummary?,
        onSummary: (DashboardSummary) -> Unit,
    ): DeltaScanResult? = withContext(Dispatchers.IO) {
        withScanSession(cacheFilePath) {
            val previous = current() ?: lastScanStore.load()
            if (!fetchNew && previous == null) return@withScanSession null
            val tQueryStart = SystemClock.elapsedRealtime()
            val queryResult = queryMediaStoreEntries()
            val entries = queryResult.entries
            val skippedUnsupportedCount = queryResult.skippedUnsupportedCount
            val mediaStoreQueryMs = (SystemClock.elapsedRealtime() - tQueryStart).coerceAtLeast(0L)
            currentCoroutineContext().ensureActive()

            val revoked = previous?.hasRevokedMedia(entries.mapTo(HashSet()) { it.contentUri }) == true
            if (!fetchNew && !revoked) return@withScanSession null
            val entriesJson = ChaffContract.buildEntriesJson(entries)
            val tDiffStart = SystemClock.elapsedRealtime()
            val diffRespJson = ChaffNative.nativeDiffCache(cacheFilePath, entriesJson)
            val diffWallMs = (SystemClock.elapsedRealtime() - tDiffStart).coerceAtLeast(0L)
            val diffResult = ChaffContract.parseDiffCacheResponseJson(diffRespJson).getOrThrow()

            if (!revoked && diffResult.missing.isEmpty()) {
                return@withScanSession DeltaScanResult(
                    newPhotosCount = 0,
                    totalPhotosCount = entries.size,
                    summary = null,
                )
            }

            val summary = ingestMissingAndFinalize(
                startedElapsedMs = tQueryStart,
                mediaStoreQueryMs = mediaStoreQueryMs,
                cacheLoadMs = maxOf(diffResult.cacheLoadMs, diffWallMs),
                entries = entries,
                entriesJson = entriesJson,
                skippedUnsupportedCount = skippedUnsupportedCount,
                cachedPhotos = diffResult.cacheHits,
                missingItems = if (!fetchNew) emptyList() else diffResult.missing.mapNotNull { item ->
                    entries.getOrNull(item.index)?.let { entry ->
                        PendingIngestItem(entry = entry, needsExactHash = item.needsExactHash)
                    }
                },
                options = options,
                chunkSize = chunkSize,
                onProgress = {},
                onIngestedCount = null,
                onSummary = onSummary,
            )
            DeltaScanResult(
                newPhotosCount = if (fetchNew) diffResult.missing.size else 0,
                totalPhotosCount = summary.scannedFiles,
                summary = summary,
            )
        }
    }

    /**
     * Executes a chunked, cancellable gallery scan backed by the Rust-owned
     * `chaff_ingest_cache.v3.json` so Kotlin never loads or passes multi-megabyte cached
     * record arrays through `org.json` (`REQ-AND-006`).
     */
    suspend fun scanDeviceGalleryIncrementally(
        options: ScanOptions,
        chunkSize: Int = DEFAULT_CHUNK_SIZE,
        onProgress: suspend (ScanProgressState) -> Unit,
        onSummary: (DashboardSummary) -> Unit,
        onIngestedCount: ((Int) -> Unit)? = null,
    ): DashboardSummary = withContext(Dispatchers.IO) {
        withScanSession(cacheFilePath) {
            val startedElapsedMs = SystemClock.elapsedRealtime()
            onProgress(ScanProgressState(stage = ScanStage.QUERYING))

            currentCoroutineContext().ensureActive()
            val tQueryStart = SystemClock.elapsedRealtime()
            val queryResult = queryMediaStoreEntries()
            val entries = queryResult.entries
            val skippedUnsupportedCount = queryResult.skippedUnsupportedCount
            val mediaStoreQueryMs = (SystemClock.elapsedRealtime() - tQueryStart).coerceAtLeast(0L)
            currentCoroutineContext().ensureActive()

            val entriesJson = ChaffContract.buildEntriesJson(entries)
            val tDiffStart = SystemClock.elapsedRealtime()
            val diffRespJson = ChaffNative.nativeDiffCache(cacheFilePath, entriesJson)
            val diffWallMs = (SystemClock.elapsedRealtime() - tDiffStart).coerceAtLeast(0L)
            val diffResult = ChaffContract.parseDiffCacheResponseJson(diffRespJson).getOrThrow()

            val toIngest = diffResult.missing.mapNotNull { item ->
                entries.getOrNull(item.index)?.let { entry ->
                    PendingIngestItem(entry = entry, needsExactHash = item.needsExactHash)
                }
            }
            ingestMissingAndFinalize(
                startedElapsedMs = startedElapsedMs,
                mediaStoreQueryMs = mediaStoreQueryMs,
                cacheLoadMs = maxOf(diffResult.cacheLoadMs, diffWallMs),
                entries = entries,
                entriesJson = entriesJson,
                skippedUnsupportedCount = skippedUnsupportedCount,
                cachedPhotos = diffResult.cacheHits,
                missingItems = toIngest,
                options = options,
                chunkSize = chunkSize,
                onProgress = onProgress,
                onIngestedCount = onIngestedCount,
                onSummary = onSummary,
            )
        }
    }

    private suspend fun ingestMissingAndFinalize(
        startedElapsedMs: Long,
        mediaStoreQueryMs: Long,
        cacheLoadMs: Long,
        entries: List<GalleryInputEntry>,
        entriesJson: String,
        skippedUnsupportedCount: Int,
        cachedPhotos: Int,
        missingItems: List<PendingIngestItem>,
        options: ScanOptions,
        chunkSize: Int,
        onProgress: suspend (ScanProgressState) -> Unit,
        onSummary: (DashboardSummary) -> Unit,
        onIngestedCount: ((Int) -> Unit)?,
    ): DashboardSummary {
        val totalPhotos = entries.size
        val newTotal = missingItems.size

        val accumulatedWarnings = ArrayList<JSONObject>()
        var jniIngestMs = 0L
        var totalCacheSaveMs = 0L
        var totalIoExifMs = 0L
        var totalDecodeMs = 0L
        var totalResizeAndFeaturesMs = 0L

        val chunkLoopStartedMs = SystemClock.elapsedRealtime()
        onProgress(
            ScanProgressState(
                stage = ScanStage.SCANNING_CHUNKS,
                processedPhotos = cachedPhotos,
                totalPhotos = totalPhotos,
                cachedPhotos = cachedPhotos,
                newPhotosTotal = newTotal,
                newPhotosProcessed = 0,
                photosPerSec = 0.0,
                elapsedMillis = (chunkLoopStartedMs - startedElapsedMs).coerceAtLeast(0L),
            ),
        )

        var newProcessedCount = 0
        var completedAllChunks = false
        try {
            if (newTotal > 0) {
                val safeChunkSize = chunkSize.coerceIn(16, 64)
                val batches = missingItems.chunked(safeChunkSize)
                for ((chunkIdx, batch) in batches.withIndex()) {
                    currentCoroutineContext().ensureActive()

                    val shouldFlush =
                        ((chunkIdx + 1) % CHECKPOINT_EVERY_CHUNKS == 0) ||
                            ((chunkIdx + 1) == batches.size)
                    val chunkReqJson = ChaffContract.buildIngestChunkRequestJson(
                        batch = batch,
                        options = options,
                        flushToDisk = shouldFlush,
                    )
                    val tChunkJni = SystemClock.elapsedRealtime()
                    val chunkRespJson = ChaffNative.nativeIngestChunkToCache(cacheFilePath, chunkReqJson)
                    jniIngestMs += (SystemClock.elapsedRealtime() - tChunkJni).coerceAtLeast(0L)

                    currentCoroutineContext().ensureActive()
                    val parsedChunk = ChaffContract
                        .parseIngestChunkToCacheResponseJson(chunkRespJson)
                        .getOrThrow()

                    totalIoExifMs += parsedChunk.ioExifMs
                    totalDecodeMs += parsedChunk.decodeMs
                    totalResizeAndFeaturesMs += parsedChunk.resizeAndFeaturesMs
                    totalCacheSaveMs += parsedChunk.cacheSaveMs
                    accumulatedWarnings.addAll(parsedChunk.warnings)
                    newProcessedCount += batch.size

                    val nowMs = SystemClock.elapsedRealtime()
                    val totalElapsedMs = (nowMs - startedElapsedMs).coerceAtLeast(0L)
                    val ingestSecs = ((nowMs - chunkLoopStartedMs).coerceAtLeast(1L)) / 1000.0
                    val throughput = if (ingestSecs >= 0.05) {
                        newProcessedCount / ingestSecs
                    } else {
                        newProcessedCount.toDouble()
                    }

                    onProgress(
                        ScanProgressState(
                            stage = ScanStage.SCANNING_CHUNKS,
                            processedPhotos = (cachedPhotos + newProcessedCount)
                                .coerceAtMost(totalPhotos),
                            totalPhotos = totalPhotos,
                            cachedPhotos = cachedPhotos,
                            newPhotosTotal = newTotal,
                            newPhotosProcessed = newProcessedCount,
                            photosPerSec = throughput,
                            elapsedMillis = totalElapsedMs,
                        ),
                    )
                }
            }
            completedAllChunks = true
        } finally {
            if (!completedAllChunks) {
                withContext(NonCancellable) {
                    runCatching {
                        ChaffNative.nativeIngestChunkToCache(
                            cacheFilePath,
                            """{"entries":[],"flush_to_disk":true}""",
                        )
                    }
                }
            }
        }

        currentCoroutineContext().ensureActive()
        val beforeFinalizeMs = SystemClock.elapsedRealtime()
        val finalElapsedBeforePlan = (beforeFinalizeMs - startedElapsedMs).coerceAtLeast(0L)
        val finalIngestSecs = ((beforeFinalizeMs - chunkLoopStartedMs).coerceAtLeast(1L)) / 1000.0
        val finalThroughput = if (newProcessedCount > 0 && finalIngestSecs >= 0.05) {
            newProcessedCount / finalIngestSecs
        } else if (totalPhotos > 0 && finalElapsedBeforePlan > 0L) {
            totalPhotos / (finalElapsedBeforePlan / 1000.0).coerceAtLeast(0.05)
        } else {
            0.0
        }

        onProgress(
            ScanProgressState(
                stage = ScanStage.FINALIZING_PLAN,
                processedPhotos = totalPhotos,
                totalPhotos = totalPhotos,
                cachedPhotos = cachedPhotos,
                newPhotosTotal = newTotal,
                newPhotosProcessed = newProcessedCount,
                photosPerSec = finalThroughput,
                elapsedMillis = finalElapsedBeforePlan,
            ),
        )

        currentCoroutineContext().ensureActive()
        val nowEpochSecs = System.currentTimeMillis() / 1000L
        val optionsJson = ChaffContract.buildFinalizeOptionsJson(
            warnings = accumulatedWarnings,
            options = options,
            nowEpochSecs = nowEpochSecs,
        )
        val tFinalizeStart = SystemClock.elapsedRealtime()
        val finalizeRespJson = ChaffNative.nativeFinalizeFromCache(
            cachePath = cacheFilePath,
            activeEntriesJson = entriesJson,
            optionsJson = optionsJson,
        )
        val jniFinalizeMs = (SystemClock.elapsedRealtime() - tFinalizeStart).coerceAtLeast(0L)

        val timings = ScanTimings(
            mediaStoreQueryMs = mediaStoreQueryMs,
            cacheLoadMs = cacheLoadMs,
            jniIngestMs = (jniIngestMs - totalCacheSaveMs).coerceAtLeast(0L),
            cacheSaveMs = totalCacheSaveMs,
            jniFinalizeMs = jniFinalizeMs,
            ioExifMs = totalIoExifMs,
            decodeMs = totalDecodeMs,
            resizeAndFeaturesMs = totalResizeAndFeaturesMs,
        )
        val summary = ChaffContract
            .parseScanResponseJson(finalizeRespJson)
            .getOrThrow()
            .copy(
                skippedUnsupportedCount = skippedUnsupportedCount,
                timings = timings,
            )

        onIngestedCount?.invoke(newProcessedCount)
        Log.i(
            "ChaffPerf",
            "${timings.formatLogLine(totalPhotos, cachedPhotos, newTotal)} skippedUnsupported=$skippedUnsupportedCount",
        )
        currentCoroutineContext().ensureActive()
        runCatching { lastScanStore.save(summary) }
        withContext(Dispatchers.Main.immediate) { onSummary(summary) }
        return summary
    }

    suspend fun shrinkSelectedCandidates(candidates: List<ActionCandidate>): Result<ShrinkSummary> =
        withContext(Dispatchers.IO) {
            runCatching {
                val requestJson = ChaffContract.buildShrinkRequestJson(candidates)
                val responseJson = ChaffNative.nativeShrinkImages(requestJson)
                val summary = ChaffContract.parseShrinkResponseJson(responseJson).getOrThrow()
                if (summary.shrunkCount > 0) {
                    val paths = candidates.map { it.path }.filter { it.isNotBlank() }.toTypedArray()
                    if (paths.isNotEmpty()) {
                        onScanMediaPaths(paths)
                    }
                }
                summary
            }
        }

    suspend fun loadThumbnail(contentUri: String, edgePx: Int = 256): Bitmap? =
        withContext(Dispatchers.IO) {
            synchronized(thumbnailCache) {
                thumbnailCache.get(contentUri)?.let { return@withContext it }
            }
            val bmp = runCatching {
                contentResolver.loadThumbnail(
                    Uri.parse(contentUri),
                    Size(edgePx, edgePx),
                    null,
                )
            }.getOrNull()

            if (bmp != null) {
                synchronized(thumbnailCache) {
                    thumbnailCache.put(contentUri, bmp)
                }
            }
            bmp
        }

    private data class MediaStoreQueryResult(
        val entries: List<GalleryInputEntry>,
        val skippedUnsupportedCount: Int,
    )

    @Suppress("DEPRECATION")
    private fun queryMediaStoreEntries(): MediaStoreQueryResult {
        val collection = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            MediaStore.Images.Media.getContentUri(MediaStore.VOLUME_EXTERNAL)
        } else {
            MediaStore.Images.Media.EXTERNAL_CONTENT_URI
        }

        val projection = mutableListOf(
            MediaStore.Images.Media._ID,
            MediaStore.Images.Media.DATA,
            MediaStore.Images.Media.SIZE,
            MediaStore.Images.Media.DATE_MODIFIED,
            MediaStore.Images.Media.DATE_TAKEN,
        )
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            projection.add(MediaStore.Images.Media.IS_TRASHED)
            projection.add(MediaStore.Images.Media.IS_PENDING)
        }

        val baseSelection = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            "${MediaStore.Images.Media.IS_TRASHED} = 0 AND ${MediaStore.Images.Media.IS_PENDING} = 0"
        } else {
            null
        }
        val supportedFilter =
            "${MediaStore.Images.Media.MIME_TYPE} IN ('image/jpeg', 'image/png', 'image/webp') AND ${MediaStore.Images.Media.SIZE} > 0"
        val selection = if (baseSelection != null) {
            "$baseSelection AND $supportedFilter"
        } else {
            supportedFilter
        }

        val totalImages = contentResolver.query(
            collection,
            arrayOf(MediaStore.Images.Media._ID),
            baseSelection,
            null,
            null,
        )?.use { it.count } ?: 0

        val entries = ArrayList<GalleryInputEntry>(512)
        contentResolver.query(
            collection,
            projection.toTypedArray(),
            selection,
            null,
            "${MediaStore.Images.Media.DATE_MODIFIED} DESC",
        )?.use { cursor ->
            val idCol = cursor.getColumnIndexOrThrow(MediaStore.Images.Media._ID)
            val dataCol = cursor.getColumnIndexOrThrow(MediaStore.Images.Media.DATA)
            val sizeCol = cursor.getColumnIndexOrThrow(MediaStore.Images.Media.SIZE)
            val modCol = cursor.getColumnIndexOrThrow(MediaStore.Images.Media.DATE_MODIFIED)
            val takenCol = cursor.getColumnIndex(MediaStore.Images.Media.DATE_TAKEN)

            while (cursor.moveToNext()) {
                val id = cursor.getLong(idCol)
                val path = cursor.getString(dataCol)?.trim().orEmpty()
                if (path.isEmpty()) continue

                val size = cursor.getLong(sizeCol).coerceAtLeast(0L)
                val modified = cursor.getLong(modCol).coerceAtLeast(0L)
                val dateTakenSecs = if (takenCol >= 0 && !cursor.isNull(takenCol)) {
                    val millis = cursor.getLong(takenCol)
                    if (millis > 0L) millis / 1000L else null
                } else {
                    null
                }
                val uri = ContentUris.withAppendedId(
                    MediaStore.Images.Media.EXTERNAL_CONTENT_URI,
                    id,
                ).toString()

                entries.add(
                    GalleryInputEntry(
                        path = path,
                        contentUri = uri,
                        sizeBytes = size,
                        modifiedEpochSecs = modified,
                        dateTakenEpochSecs = dateTakenSecs,
                    ),
                )
            }
        } ?: error("Unable to query accessible photos")
        val skippedUnsupportedCount = (totalImages - entries.size).coerceAtLeast(0)
        return MediaStoreQueryResult(
            entries = entries,
            skippedUnsupportedCount = skippedUnsupportedCount,
        )
    }

    companion object {
        private const val DEFAULT_CHUNK_SIZE = 36
        private const val CHECKPOINT_EVERY_CHUNKS = 6
        const val CACHE_FILENAME = "chaff_ingest_cache.v3.json"
        private const val LAST_SCAN_FILENAME = "chaff_last_scan.json"

        fun fromContext(context: android.content.Context): GalleryRepository {
            val appCtx = context.applicationContext
            return GalleryRepository(
                contentResolver = appCtx.contentResolver,
                cacheFilePath = File(appCtx.filesDir, CACHE_FILENAME).absolutePath,
                lastScanStore = LastScanStore(File(appCtx.filesDir, LAST_SCAN_FILENAME)),
                onScanMediaPaths = { paths ->
                    MediaScannerConnection.scanFile(appCtx, paths, null, null)
                },
            )
        }
    }
}
