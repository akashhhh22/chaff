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
import com.chaff.app.model.ActionCandidate
import com.chaff.app.model.CachedIngestEntry
import com.chaff.app.model.ChaffContract
import com.chaff.app.model.DashboardSummary
import com.chaff.app.model.GalleryInputEntry
import com.chaff.app.model.IngestCacheKey
import com.chaff.app.model.ScanOptions
import com.chaff.app.model.ScanProgressState
import com.chaff.app.model.ScanStage
import com.chaff.app.model.ScanTimings
import com.chaff.app.model.ShrinkSummary
import com.chaff.app.nativebridge.ChaffNative
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File

class GalleryRepository(
    private val contentResolver: ContentResolver,
    private val cacheStore: IngestCacheStore,
    private val lastScanStore: LastScanStore,
    private val onScanMediaPaths: (Array<String>) -> Unit,
) {
    private val cacheLock = Any()
    private val lastScanLock = Any()

    private val thumbnailCache = object : LruCache<String, Bitmap>(24 * 1024) {
        override fun sizeOf(key: String, value: Bitmap): Int =
            (value.allocationByteCount / 1024).coerceAtLeast(1)
    }

    suspend fun loadEngineVersion(): String = withContext(Dispatchers.IO) {
        runCatching { ChaffContract.parseNativeVersion(ChaffNative.nativeVersion()) }
            .getOrDefault("0.1.0")
    }

    suspend fun loadLastScan(): DashboardSummary? = withContext(Dispatchers.IO) {
        synchronized(lastScanLock) { lastScanStore.load() }
    }

    suspend fun saveLastScan(summary: DashboardSummary) = withContext(Dispatchers.IO) {
        runCatching {
            synchronized(lastScanLock) { lastScanStore.save(summary) }
        }
    }

    /**
     * Executes a chunked, cancellable gallery scan backed by `chaff_ingest_cache.json`,
     * streaming live [`ScanProgressState`] updates after every ~36-photo batch (`REQ-AND-006`).
     */
    suspend fun scanDeviceGalleryIncrementally(
        options: ScanOptions,
        chunkSize: Int = DEFAULT_CHUNK_SIZE,
        onProgress: (ScanProgressState) -> Unit,
    ): DashboardSummary = withContext(Dispatchers.IO) {
        val startedElapsedMs = SystemClock.elapsedRealtime()
        onProgress(ScanProgressState(stage = ScanStage.QUERYING))

        currentCoroutineContext().ensureActive()
        val tQueryStart = SystemClock.elapsedRealtime()
        val entries = queryMediaStoreEntries()
        val mediaStoreQueryMs = (SystemClock.elapsedRealtime() - tQueryStart).coerceAtLeast(0L)
        currentCoroutineContext().ensureActive()

        val tCacheLoadStart = SystemClock.elapsedRealtime()
        val existingCache = synchronized(cacheLock) { cacheStore.load() }
        val cacheLoadMs = (SystemClock.elapsedRealtime() - tCacheLoadStart).coerceAtLeast(0L)
        val partition = ChaffContract.partitionWithCache(entries, existingCache)

        val totalPhotos = entries.size
        val cachedPhotos = partition.cachedRecordsByPath.size
        val newTotal = partition.toIngest.size

        val newlyIngestedByPath = LinkedHashMap<String, CachedIngestEntry>(newTotal)
        val accumulatedWarnings = ArrayList<JSONObject>()

        var jniIngestMs = 0L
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
                for (batch in partition.toIngest.chunked(safeChunkSize)) {
                    currentCoroutineContext().ensureActive()

                    val batchByPath = batch.associate { it.entry.path to it.entry }
                    val chunkReqJson = ChaffContract.buildIngestChunkRequestJson(batch, options)
                    val tChunkJni = SystemClock.elapsedRealtime()
                    val chunkRespJson = ChaffNative.nativeIngestChunk(chunkReqJson)
                    jniIngestMs += (SystemClock.elapsedRealtime() - tChunkJni).coerceAtLeast(0L)

                    currentCoroutineContext().ensureActive()
                    val parsedChunk = ChaffContract
                        .parseIngestChunkResponseJson(chunkRespJson, batchByPath)
                        .getOrThrow()

                    totalIoExifMs += parsedChunk.ioExifMs
                    totalDecodeMs += parsedChunk.decodeMs
                    totalResizeAndFeaturesMs += parsedChunk.resizeAndFeaturesMs

                    for (cachedEntry in parsedChunk.records) {
                        newlyIngestedByPath[cachedEntry.key.path] = cachedEntry
                    }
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
            // Persist partial progress even if cancelled mid-scan so resuming next time is instant
            if (!completedAllChunks && newlyIngestedByPath.isNotEmpty()) {
                runCatching {
                    val mergedPartial = LinkedHashMap<IngestCacheKey, CachedIngestEntry>(
                        existingCache.size + newlyIngestedByPath.size,
                    )
                    mergedPartial.putAll(existingCache)
                    for (fresh in newlyIngestedByPath.values) {
                        mergedPartial[fresh.key] = fresh
                    }
                    synchronized(cacheLock) {
                        cacheStore.save(mergedPartial.values)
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

        val orderedRecords = ArrayList<JSONObject>(entries.size)
        val activeCacheEntries = ArrayList<CachedIngestEntry>(entries.size)
        for (entry in entries) {
            val resolved = newlyIngestedByPath[entry.path]
                ?: partition.cachedRecordsByPath[entry.path]
            if (resolved != null) {
                orderedRecords.add(resolved.recordJson)
                activeCacheEntries.add(resolved)
            }
        }

        val tCacheSaveStart = SystemClock.elapsedRealtime()
        runCatching {
            synchronized(cacheLock) {
                cacheStore.save(activeCacheEntries)
            }
        }
        val cacheSaveMs = (SystemClock.elapsedRealtime() - tCacheSaveStart).coerceAtLeast(0L)

        currentCoroutineContext().ensureActive()
        val nowEpochSecs = System.currentTimeMillis() / 1000L
        val finalizeReqJson = ChaffContract.buildFinalizePlanRequestJson(
            orderedRecords = orderedRecords,
            warnings = accumulatedWarnings,
            options = options,
            nowEpochSecs = nowEpochSecs,
        )
        val tFinalizeStart = SystemClock.elapsedRealtime()
        val finalizeRespJson = ChaffNative.nativeFinalizePlan(finalizeReqJson)
        val jniFinalizeMs = (SystemClock.elapsedRealtime() - tFinalizeStart).coerceAtLeast(0L)
        val timings = ScanTimings(
            mediaStoreQueryMs = mediaStoreQueryMs,
            cacheLoadMs = cacheLoadMs,
            jniIngestMs = jniIngestMs,
            cacheSaveMs = cacheSaveMs,
            jniFinalizeMs = jniFinalizeMs,
            ioExifMs = totalIoExifMs,
            decodeMs = totalDecodeMs,
            resizeAndFeaturesMs = totalResizeAndFeaturesMs,
        )
        val summary = ChaffContract
            .parseScanResponseJson(finalizeRespJson)
            .getOrThrow()
            .copy(timings = timings)

        Log.i("ChaffPerf", timings.formatLogLine(totalPhotos, cachedPhotos, newTotal))
        runCatching {
            synchronized(lastScanLock) {
                lastScanStore.save(summary)
            }
        }
        summary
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

    @Suppress("DEPRECATION")
    private fun queryMediaStoreEntries(): List<GalleryInputEntry> {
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
        )
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            projection.add(MediaStore.Images.Media.IS_TRASHED)
            projection.add(MediaStore.Images.Media.IS_PENDING)
        }

        val selection = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            "${MediaStore.Images.Media.IS_TRASHED} = 0 AND ${MediaStore.Images.Media.IS_PENDING} = 0"
        } else {
            null
        }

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

            while (cursor.moveToNext()) {
                val id = cursor.getLong(idCol)
                val path = cursor.getString(dataCol)?.trim().orEmpty()
                if (path.isEmpty() || !File(path).exists()) continue

                val size = cursor.getLong(sizeCol).coerceAtLeast(0L)
                val modified = cursor.getLong(modCol).coerceAtLeast(0L)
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
                    ),
                )
            }
        }
        return entries
    }

    companion object {
        private const val DEFAULT_CHUNK_SIZE = 36
        private const val CACHE_FILENAME = "chaff_ingest_cache.json"
        private const val LAST_SCAN_FILENAME = "chaff_last_scan.json"

        fun fromContext(context: android.content.Context): GalleryRepository {
            val appCtx = context.applicationContext
            return GalleryRepository(
                contentResolver = appCtx.contentResolver,
                cacheStore = IngestCacheStore(File(appCtx.filesDir, CACHE_FILENAME)),
                lastScanStore = LastScanStore(File(appCtx.filesDir, LAST_SCAN_FILENAME)),
                onScanMediaPaths = { paths ->
                    MediaScannerConnection.scanFile(appCtx, paths, null, null)
                },
            )
        }
    }
}
