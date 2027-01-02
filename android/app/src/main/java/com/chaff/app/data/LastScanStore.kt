package com.chaff.app.data

import com.chaff.app.model.ChaffContract
import com.chaff.app.model.DashboardSummary
import org.json.JSONObject
import java.io.File

/**
 * Persists the latest [DashboardSummary] atomically to `filesDir/chaff_last_scan.json`
 * so switching apps or restarting never resets scan results back to `0 B`.
 */
class LastScanStore(private val storeFile: File) {

    fun load(): DashboardSummary? = runCatching {
        if (!storeFile.exists() || !storeFile.isFile) {
            return null
        }
        val root = JSONObject(storeFile.readText(Charsets.UTF_8))
        if (root.optInt("schema_version", -1) != CURRENT_SCHEMA_VERSION) {
            return null
        }
        val summaryObj = root.optJSONObject("summary") ?: return null
        ChaffContract.dashboardSummaryFromJson(summaryObj)
    }.getOrNull()

    fun save(summary: DashboardSummary) {
        val parent = storeFile.parentFile
        if (parent != null && !parent.exists()) {
            parent.mkdirs()
        }

        val payload = JSONObject()
            .put("schema_version", CURRENT_SCHEMA_VERSION)
            .put("summary", ChaffContract.dashboardSummaryToJson(summary))
            .toString()

        val tmpFile = File(storeFile.parentFile, "${storeFile.name}.tmp")
        try {
            tmpFile.writeText(payload, Charsets.UTF_8)
            if (!tmpFile.renameTo(storeFile)) {
                tmpFile.copyTo(storeFile, overwrite = true)
                tmpFile.delete()
            }
        } finally {
            if (tmpFile.exists()) {
                tmpFile.delete()
            }
        }
    }

    companion object {
        const val CURRENT_SCHEMA_VERSION = 1
    }
}
