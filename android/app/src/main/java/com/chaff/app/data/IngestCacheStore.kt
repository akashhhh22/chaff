package com.chaff.app.data

import com.chaff.app.model.CachedIngestEntry
import com.chaff.app.model.IngestCacheKey
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

/**
 * Incremental on-device ingestion cache stored in `filesDir/chaff_ingest_cache.json` (`REQ-AND-006`).
 */
class IngestCacheStore(private val cacheFile: File) {

    fun load(): Map<IngestCacheKey, CachedIngestEntry> = runCatching {
        if (!cacheFile.exists() || !cacheFile.isFile) {
            return emptyMap()
        }
        val root = JSONObject(cacheFile.readText(Charsets.UTF_8))
        if (root.optInt("schema_version", -1) != CURRENT_SCHEMA_VERSION) {
            return emptyMap()
        }
        val arr = root.optJSONArray("entries") ?: return emptyMap()
        val out = LinkedHashMap<IngestCacheKey, CachedIngestEntry>(arr.length())

        for (i in 0 until arr.length()) {
            val obj = arr.optJSONObject(i) ?: continue
            val path = obj.optString("path", "")
            if (path.isEmpty()) continue
            val sizeBytes = obj.optLong("size_bytes", -1L)
            val modifiedSecs = obj.optLong("modified_epoch_secs", -1L)
            if (sizeBytes < 0L || modifiedSecs < 0L) continue
            val record = obj.optJSONObject("record") ?: continue
            val exactComputed = obj.optBoolean(
                "exact_hash_computed",
                record.optBoolean("exact_hash_computed", false),
            )
            val key = IngestCacheKey(
                path = path,
                sizeBytes = sizeBytes,
                modifiedEpochSecs = modifiedSecs,
            )
            out[key] = CachedIngestEntry(
                key = key,
                exactHashComputed = exactComputed,
                recordJson = record,
            )
        }
        out
    }.getOrElse { emptyMap() }

    fun save(entries: Collection<CachedIngestEntry>) {
        val parent = cacheFile.parentFile
        if (parent != null && !parent.exists()) {
            parent.mkdirs()
        }

        val arr = JSONArray()
        for (entry in entries) {
            arr.put(
                JSONObject()
                    .put("path", entry.key.path)
                    .put("size_bytes", entry.key.sizeBytes)
                    .put("modified_epoch_secs", entry.key.modifiedEpochSecs)
                    .put("exact_hash_computed", entry.exactHashComputed)
                    .put("record", entry.recordJson),
            )
        }

        val payload = JSONObject()
            .put("schema_version", CURRENT_SCHEMA_VERSION)
            .put("entries", arr)
            .toString()

        val tmpFile = File(cacheFile.parentFile, "${cacheFile.name}.tmp")
        try {
            tmpFile.writeText(payload, Charsets.UTF_8)
            if (!tmpFile.renameTo(cacheFile)) {
                tmpFile.copyTo(cacheFile, overwrite = true)
                tmpFile.delete()
            }
        } finally {
            if (tmpFile.exists()) {
                tmpFile.delete()
            }
        }
    }

    companion object {
        const val CURRENT_SCHEMA_VERSION = 2
    }
}
