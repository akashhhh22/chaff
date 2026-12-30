package com.chaff.app.data

import android.content.ContentResolver
import android.content.ContentUris
import android.graphics.Bitmap
import android.media.MediaScannerConnection
import android.net.Uri
import android.os.Build
import android.provider.MediaStore
import android.util.LruCache
import android.util.Size
import com.chaff.app.model.ActionCandidate
import com.chaff.app.model.ChaffContract
import com.chaff.app.model.DashboardSummary
import com.chaff.app.model.GalleryInputEntry
import com.chaff.app.model.ScanOptions
import com.chaff.app.model.ShrinkSummary
import com.chaff.app.nativebridge.ChaffNative
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.File

class GalleryRepository(
    private val contentResolver: ContentResolver,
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

    suspend fun scanDeviceGallery(options: ScanOptions): Result<DashboardSummary> =
        withContext(Dispatchers.IO) {
            runCatching {
                val entries = queryMediaStoreEntries()
                val nowEpochSecs = System.currentTimeMillis() / 1000L
                val requestJson = ChaffContract.buildScanRequestJson(
                    entries = entries,
                    options = options,
                    nowEpochSecs = nowEpochSecs,
                )
                val responseJson = ChaffNative.nativeScanGallery(requestJson)
                ChaffContract.parseScanResponseJson(responseJson).getOrThrow()
            }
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
        fun fromContext(context: android.content.Context): GalleryRepository =
            GalleryRepository(
                contentResolver = context.applicationContext.contentResolver,
                onScanMediaPaths = { paths ->
                    MediaScannerConnection.scanFile(context.applicationContext, paths, null, null)
                },
            )
    }
}
