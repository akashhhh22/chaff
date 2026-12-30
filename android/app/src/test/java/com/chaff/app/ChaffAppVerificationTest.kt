package com.chaff.app

import com.chaff.app.model.ActionCandidate
import com.chaff.app.model.ChaffContract
import com.chaff.app.model.GalleryInputEntry
import com.chaff.app.model.ScanOptions
import com.chaff.app.model.ScreenshotTtlOption
import com.chaff.app.model.SmartBucket
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class ChaffAppVerificationTest {

    @Test
    fun req_and_001_002_manifest_enforces_zero_internet_and_scoped_storage() {
        val candidates = listOf(
            File("src/main/AndroidManifest.xml"),
            File("app/src/main/AndroidManifest.xml"),
        )
        val manifestFile = candidates.firstOrNull { it.exists() }
            ?: error("Could not locate AndroidManifest.xml from working dir ${File(".").absolutePath}")
        val xml = manifestFile.readText()

        assertFalse(
            "REQ-AND-001 violation: INTERNET permission must never appear in AndroidManifest.xml",
            xml.contains("INTERNET", ignoreCase = true),
        )
        assertFalse(
            "REQ-AND-001 violation: ACCESS_NETWORK_STATE must never appear in AndroidManifest.xml",
            xml.contains("ACCESS_NETWORK_STATE", ignoreCase = true),
        )
        assertFalse(
            "REQ-AND-002 violation: MANAGE_EXTERNAL_STORAGE must never appear in AndroidManifest.xml",
            xml.contains("MANAGE_EXTERNAL_STORAGE", ignoreCase = true),
        )
        assertTrue(
            "REQ-AND-002: READ_MEDIA_IMAGES must be declared",
            xml.contains("android.permission.READ_MEDIA_IMAGES"),
        )
        assertTrue(
            "REQ-AND-002: legacy READ_EXTERNAL_STORAGE maxSdkVersion=32 must be declared",
            xml.contains("android.permission.READ_EXTERNAL_STORAGE") && xml.contains("maxSdkVersion=\"32\""),
        )

        val mergedCandidates = listOf(
            File("build/intermediates/merged_manifests/debug/processDebugManifest/AndroidManifest.xml"),
            File("app/build/intermediates/merged_manifests/debug/processDebugManifest/AndroidManifest.xml"),
        )
        mergedCandidates.firstOrNull { it.exists() }?.readText()?.let { mergedXml ->
            assertFalse(
                "Merged APK manifest must contain zero INTERNET permission",
                mergedXml.contains("android.permission.INTERNET", ignoreCase = true),
            )
            assertFalse(
                "Merged APK manifest must contain zero MANAGE_EXTERNAL_STORAGE permission",
                mergedXml.contains("MANAGE_EXTERNAL_STORAGE", ignoreCase = true),
            )
        }
    }

    @Test
    fun req_and_004_build_scan_request_matches_rust_ffi_schema() {
        val entries = listOf(
            GalleryInputEntry(
                path = "/storage/emulated/0/WhatsApp/Media/WhatsApp Images/IMG-20261230-WA0001.jpg",
                contentUri = "content://media/external/images/media/401",
                sizeBytes = 245_120L,
                modifiedEpochSecs = 1_798_600_000L,
            ),
        )
        val options = ScanOptions(
            faceShieldEnabled = true,
            memeThreshold = 75,
            screenshotTtl = ScreenshotTtlOption.DAYS_7,
            enableGhostDiet = true,
        )

        val jsonStr = ChaffContract.buildScanRequestJson(entries, options, nowEpochSecs = 1_798_650_000L)
        val root = JSONObject(jsonStr)
        assertEquals(true, root.getBoolean("face_shield_enabled"))
        assertEquals(75, root.getInt("meme_threshold"))
        assertEquals(168L, root.getLong("screenshot_ttl_hours"))
        assertEquals(true, root.getBoolean("enable_ghost_diet"))
        assertEquals(1_798_650_000L, root.getLong("now_epoch_secs"))

        val arr = root.getJSONArray("entries")
        assertEquals(1, arr.length())
        val first = arr.getJSONObject(0)
        assertEquals("content://media/external/images/media/401", first.getString("content_uri"))
        assertEquals(245_120L, first.getLong("size_bytes"))
        assertEquals(1_798_600_000L, first.getLong("modified_epoch_secs"))
    }

    @Test
    fun req_and_004_parse_scan_response_groups_all_five_smart_modes() {
        val sampleResponse = """
            {
              "ok": true,
              "data": {
                "run_id": "android-run-1798650000",
                "trash_uris": [
                  "content://media/external/images/media/1",
                  "content://media/external/images/media/2",
                  "content://media/external/images/media/3",
                  "content://media/external/images/media/4"
                ],
                "diet_paths": ["/storage/emulated/0/DCIM/Camera/IMG_BIG.jpg"],
                "actions": [
                  {
                    "media_id": 1,
                    "path": "/storage/emulated/0/WhatsApp Images/IMG-WA0001.jpg",
                    "content_uri": "content://media/external/images/media/1",
                    "action_kind": "AutoTrash",
                    "clutter_kind": "Meme",
                    "reason": "Forwarded/captioned meme candidate (MemeScore 86/100)",
                    "confidence": 86,
                    "meme_score": 86,
                    "protection_locks": [],
                    "reclaimable_bytes": 400000
                  },
                  {
                    "media_id": 2,
                    "path": "/storage/emulated/0/DCIM/Camera/BURST_2.jpg",
                    "content_uri": "content://media/external/images/media/2",
                    "action_kind": "AutoTrash",
                    "clutter_kind": "BurstInferior",
                    "reason": "Inferior or softer frame in a rapid camera burst",
                    "confidence": 85,
                    "meme_score": 10,
                    "protection_locks": [],
                    "reclaimable_bytes": 1600000
                  },
                  {
                    "media_id": 3,
                    "path": "/storage/emulated/0/Pictures/Screenshots/Screenshot_old.png",
                    "content_uri": "content://media/external/images/media/3",
                    "action_kind": "AutoTrash",
                    "clutter_kind": "ExpiredScreenshot",
                    "reason": "Expired screenshot past configured TTL",
                    "confidence": 95,
                    "meme_score": 25,
                    "protection_locks": [],
                    "reclaimable_bytes": 900000
                  },
                  {
                    "media_id": 4,
                    "path": "/storage/emulated/0/DCIM/Camera/IMG_DARK.jpg",
                    "content_uri": "content://media/external/images/media/4",
                    "action_kind": "AutoTrash",
                    "clutter_kind": "PocketDark",
                    "reason": "Accidental pitch-black pocket capture",
                    "confidence": 96,
                    "meme_score": 0,
                    "protection_locks": [],
                    "reclaimable_bytes": 1100000
                  },
                  {
                    "media_id": 5,
                    "path": "/storage/emulated/0/DCIM/Camera/IMG_BIG.jpg",
                    "content_uri": "content://media/external/images/media/5",
                    "action_kind": "GhostDiet",
                    "clutter_kind": "OversizedKeeper",
                    "reason": "Oversized keeper eligible for >=25% Ghost Diet compaction",
                    "confidence": 80,
                    "meme_score": 0,
                    "protection_locks": [],
                    "reclaimable_bytes": 2000000
                  }
                ],
                "items": [],
                "report": {
                  "scanned_files": 24,
                  "protected_items": 7,
                  "face_shielded_items": 4,
                  "exact_duplicates": 0,
                  "near_duplicates": 0,
                  "burst_rejects": 1,
                  "memes": 1,
                  "pocket_dark": 1,
                  "overexposed": 0,
                  "blurry": 0,
                  "expired_screenshots": 1,
                  "ghost_diet_candidates": 1,
                  "total_planned_actions": 5,
                  "total_reclaimable_bytes": 6000000,
                  "warnings_count": 0
                },
                "warnings": []
              }
            }
        """.trimIndent()

        val summary = ChaffContract.parseScanResponseJson(sampleResponse).getOrThrow()
        assertEquals(24, summary.scannedFiles)
        assertEquals(4, summary.faceShieldedCount)
        assertEquals(7, summary.protectedCount)
        assertEquals(6_000_000L, summary.totalReclaimableBytes)
        assertEquals(1, summary.bucketCount(SmartBucket.MEMES))
        assertEquals(1, summary.bucketCount(SmartBucket.DUPLICATES))
        assertEquals(1, summary.bucketCount(SmartBucket.SCREENSHOTS))
        assertEquals(1, summary.bucketCount(SmartBucket.POCKET_BLUR))
        assertEquals(1, summary.bucketCount(SmartBucket.GHOST_DIET))
    }

    @Test
    fun req_and_005_error_envelope_returns_failure_without_throwing() {
        val errJson = """{"ok":false,"error":"FFI panic intercepted: corrupt payload"}"""
        val res = ChaffContract.parseScanResponseJson(errJson)
        assertTrue(res.isFailure)
        assertTrue(res.exceptionOrNull()?.message.orEmpty().contains("FFI panic intercepted"))

        val malformed = ChaffContract.parseScanResponseJson("{not-valid-json")
        assertTrue(malformed.isFailure)
    }

    @Test
    fun req_diet_shrink_request_and_response_roundtrip() {
        val candidate = ActionCandidate(
            mediaId = 5L,
            path = "/storage/emulated/0/DCIM/Camera/IMG_BIG.jpg",
            contentUri = "content://media/external/images/media/5",
            bucket = SmartBucket.GHOST_DIET,
            clutterKind = "OversizedKeeper",
            actionKind = "GhostDiet",
            reason = "Oversized keeper",
            confidence = 80,
            memeScore = 0,
            reclaimableBytes = 2_000_000L,
        )
        val reqJson = ChaffContract.buildShrinkRequestJson(listOf(candidate))
        val parsedReq = JSONObject(reqJson)
        assertEquals(1, parsedReq.getJSONArray("items").length())

        val respJson = """
            {
              "ok": true,
              "data": {
                "shrunk_count": 1,
                "skipped_insufficient_savings_count": 0,
                "skipped_protected_count": 0,
                "total_saved_bytes": 1850000,
                "results": []
              }
            }
        """.trimIndent()
        val outcome = ChaffContract.parseShrinkResponseJson(respJson).getOrThrow()
        assertEquals(1, outcome.shrunkCount)
        assertEquals(1_850_000L, outcome.totalSavedBytes)
        assertEquals("1.8 MB", ChaffContract.formatBytes(1_850_000L))
    }
}
