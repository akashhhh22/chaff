package com.chaff.app

import com.chaff.app.data.IngestCacheStore
import com.chaff.app.data.LastScanStore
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
import com.chaff.app.model.ScreenshotTtlOption
import com.chaff.app.model.SmartBucket
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files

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
            mediaId = "5",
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

    @Test
    fun req_and_006_partition_cache_hits_and_size_gated_exact_hash_flags() {
        val uniqueCachedEntry = GalleryInputEntry(
            path = "/storage/emulated/0/DCIM/Camera/IMG_100.jpg",
            contentUri = "content://media/external/images/media/100",
            sizeBytes = 1_111_111L,
            modifiedEpochSecs = 1_798_000_100L,
        )
        val newlyCollidingCachedEntry = GalleryInputEntry(
            path = "/storage/emulated/0/DCIM/Camera/IMG_200.jpg",
            contentUri = "content://media/external/images/media/200",
            sizeBytes = 2_222_222L,
            modifiedEpochSecs = 1_798_000_200L,
        )
        val whatsappForwardSameSize = GalleryInputEntry(
            path = "/storage/emulated/0/WhatsApp Images/IMG-WA0200.jpg",
            contentUri = "content://media/external/images/media/201",
            sizeBytes = 2_222_222L,
            modifiedEpochSecs = 1_798_000_300L,
        )
        val brandNewUniqueSize = GalleryInputEntry(
            path = "/storage/emulated/0/Pictures/Screenshots/Screen_1.png",
            contentUri = "content://media/external/images/media/300",
            sizeBytes = 333_333L,
            modifiedEpochSecs = 1_798_000_400L,
        )

        val key100 = IngestCacheKey(uniqueCachedEntry.path, uniqueCachedEntry.sizeBytes, uniqueCachedEntry.modifiedEpochSecs)
        val key200 = IngestCacheKey(
            newlyCollidingCachedEntry.path,
            newlyCollidingCachedEntry.sizeBytes,
            newlyCollidingCachedEntry.modifiedEpochSecs,
        )
        val cache = mapOf(
            key100 to CachedIngestEntry(
                key = key100,
                exactHashComputed = false,
                recordJson = JSONObject().put("content_uri", "content://old/100"),
            ),
            // Previously unique size (exactHashComputed = false), now has a size twin (2_222_222L)!
            key200 to CachedIngestEntry(
                key = key200,
                exactHashComputed = false,
                recordJson = JSONObject().put("content_uri", "content://old/200"),
            ),
        )

        val part = ChaffContract.partitionWithCache(
            entries = listOf(
                uniqueCachedEntry,
                newlyCollidingCachedEntry,
                whatsappForwardSameSize,
                brandNewUniqueSize,
            ),
            cache = cache,
        )

        // Only IMG_100 is a valid cache hit (its content_uri refreshed to latest MediaStore URI)
        assertEquals(1, part.cachedRecordsByPath.size)
        assertEquals(
            "content://media/external/images/media/100",
            part.cachedRecordsByPath.getValue(uniqueCachedEntry.path).recordJson.getString("content_uri"),
        )

        // IMG_200 and IMG-WA0200 share size 2_222_222 -> both queued with needsExactHash = true!
        // Screen_1 has unique size 333_333 -> queued with needsExactHash = false!
        assertEquals(3, part.toIngest.size)
        val byPath = part.toIngest.associateBy { it.entry.path }
        assertTrue(byPath.getValue(newlyCollidingCachedEntry.path).needsExactHash)
        assertTrue(byPath.getValue(whatsappForwardSameSize.path).needsExactHash)
        assertFalse(byPath.getValue(brandNewUniqueSize.path).needsExactHash)
    }

    @Test
    fun req_and_006_ingest_cache_store_atomic_persistence_and_corrupt_recovery() {
        val tempDir = Files.createTempDirectory("chaff_cache_test").toFile()
        try {
            val cacheFile = File(tempDir, "chaff_ingest_cache.json")
            val store = IngestCacheStore(cacheFile)

            // Missing file loads empty cleanly
            assertTrue(store.load().isEmpty())

            val key = IngestCacheKey("/storage/emulated/0/DCIM/IMG_1.jpg", 512_000L, 1_798_500_000L)
            val record = JSONObject()
                .put("content_uri", "content://media/external/images/media/11")
                .put("exact_hash_computed", true)
            store.save(
                listOf(
                    CachedIngestEntry(
                        key = key,
                        exactHashComputed = true,
                        recordJson = record,
                    ),
                ),
            )

            val loaded = store.load()
            assertEquals(1, loaded.size)
            assertTrue(loaded.getValue(key).exactHashComputed)
            assertEquals(
                "content://media/external/images/media/11",
                loaded.getValue(key).recordJson.getString("content_uri"),
            )
            assertFalse(File(tempDir, "chaff_ingest_cache.json.tmp").exists())

            // Corrupt cache file gracefully recovers to emptyMap() without throwing
            cacheFile.writeText("{corrupt-json-payload")
            assertTrue(store.load().isEmpty())
        } finally {
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun req_and_006_chunk_finalize_json_and_live_meter_formatting() {
        val state = ScanProgressState(
            stage = ScanStage.SCANNING_CHUNKS,
            processedPhotos = 360,
            totalPhotos = 2840,
            cachedPhotos = 200,
            newPhotosTotal = 2640,
            newPhotosProcessed = 160,
            photosPerSec = 18.4,
            elapsedMillis = 12_200L,
        )
        assertEquals(13, state.percentInt)
        assertEquals("360 / 2,840 photos", state.formatCountsLabel())
        assertEquals("Cached: 200 • New: 2,640", state.formatCacheBreakdownLabel())
        assertEquals("18.4 photos/sec • 12s elapsed", state.formatThroughputAndElapsedLabel())

        val entry = GalleryInputEntry(
            path = "/storage/emulated/0/WhatsApp Images/IMG-WA0999.jpg",
            contentUri = "content://media/external/images/media/999",
            sizeBytes = 420_000L,
            modifiedEpochSecs = 1_798_700_000L,
        )
        val chunkReq = JSONObject(
            ChaffContract.buildIngestChunkRequestJson(
                batch = listOf(com.chaff.app.model.PendingIngestItem(entry, needsExactHash = false)),
                options = ScanOptions(faceShieldEnabled = false, memeThreshold = 80),
            ),
        )
        assertEquals(true, chunkReq.getBoolean("face_shield_enabled"))
        assertEquals(
            false,
            chunkReq.getJSONArray("entries").getJSONObject(0).getBoolean("needs_exact_hash"),
        )

        val mockChunkResp = """
            {
              "ok": true,
              "data": {
                "records": [
                  {
                    "item": {
                      "path": "/storage/emulated/0/WhatsApp Images/IMG-WA0999.jpg",
                      "byte_size": 420000,
                      "modified_at_unix_secs": 1798700000
                    },
                    "content_uri": "content://media/external/images/media/999",
                    "exact_hash_computed": false
                  }
                ],
                "warnings": []
              }
            }
        """.trimIndent()
        val parsedChunk = ChaffContract
            .parseIngestChunkResponseJson(mockChunkResp, mapOf(entry.path to entry))
            .getOrThrow()
        assertEquals(1, parsedChunk.records.size)
        assertFalse(parsedChunk.records[0].exactHashComputed)

        val finReq = JSONObject(
            ChaffContract.buildFinalizePlanRequestJson(
                orderedRecords = parsedChunk.records.map { it.recordJson },
                warnings = parsedChunk.warnings,
                options = ScanOptions(
                    faceShieldEnabled = false,
                    memeThreshold = 80,
                    screenshotTtl = ScreenshotTtlOption.DAYS_30,
                ),
                nowEpochSecs = 1_798_800_000L,
            ),
        )
        assertEquals(false, finReq.getBoolean("face_shield_enabled"))
        assertEquals(720L, finReq.getLong("screenshot_ttl_hours"))
        assertEquals(1, finReq.getJSONArray("records").length())
    }

    @Test
    fun req_and_006_org_json_preserves_u64_max_strings_and_discards_v1_float_corrupted_cache() {
        val tempDir = Files.createTempDirectory("chaff_u64_cache_test").toFile()
        try {
            val cacheFile = File(tempDir, "chaff_ingest_cache.json")
            val store = IngestCacheStore(cacheFile)

            // 1. Legacy v1 cache containing float-corrupted `1.0718489977818155E19` MUST be discarded!
            cacheFile.writeText(
                """
                {
                  "version": 1,
                  "entries": [
                    {
                      "path": "/storage/emulated/0/DCIM/Camera/IMG_LEGACY.jpg",
                      "size_bytes": 512000,
                      "modified_epoch_secs": 1798500000,
                      "exact_hash_computed": false,
                      "record": {
                        "item": { "id": 1.0718489977818155E19 }
                      }
                    }
                  ]
                }
                """.trimIndent(),
            )
            assertTrue(
                "Legacy v1 cache without schema_version=2 must be discarded cleanly",
                store.load().isEmpty(),
            )

            // 2. Round-trip u64::MAX ("18446744073709551615") and Galaxy A55 ("10718489977818155123")
            // through org.json -> IngestCacheStore v2 -> FinalizePlanRequest with zero float conversion!
            val u64MaxStr = "18446744073709551615"
            val a55IdStr = "10718489977818155123"
            val entry = GalleryInputEntry(
                path = "/storage/emulated/0/WhatsApp Images/IMG-WA7777.jpg",
                contentUri = "content://media/external/images/media/7777",
                sizeBytes = 640_000L,
                modifiedEpochSecs = 1_798_900_000L,
            )
            val chunkRespWithMaxU64 = """
                {
                  "ok": true,
                  "data": {
                    "records": [
                      {
                        "item": {
                          "id": "$u64MaxStr",
                          "path": "${entry.path}",
                          "byte_size": 640000,
                          "modified_at_unix_secs": 1798900000,
                          "perceptual_hash": {
                            "dhash": "$u64MaxStr",
                            "phash": "$a55IdStr"
                          }
                        },
                        "content_uri": "${entry.contentUri}",
                        "meme_assessment": {
                          "media_id": "$u64MaxStr"
                        },
                        "exact_hash_computed": false
                      }
                    ],
                    "warnings": []
                  }
                }
            """.trimIndent()

            val parsed = ChaffContract
                .parseIngestChunkResponseJson(chunkRespWithMaxU64, mapOf(entry.path to entry))
                .getOrThrow()
            store.save(parsed.records)

            val rawSavedCache = cacheFile.readText()
            assertEquals(2, JSONObject(rawSavedCache).getInt("schema_version"))

            val reloaded = store.load()
            assertEquals(1, reloaded.size)
            val reloadedRecord = reloaded.values.first().recordJson

            val finJson = ChaffContract.buildFinalizePlanRequestJson(
                orderedRecords = listOf(reloadedRecord),
                warnings = emptyList(),
                options = ScanOptions(),
                nowEpochSecs = 1_798_905_000L,
            )
            assertFalse(
                "org.json must never emit scientific-notation floats for u64 strings: $finJson",
                finJson.contains("e+", ignoreCase = true) || finJson.contains("1.84467", ignoreCase = true),
            )
            assertTrue(finJson.contains("\"$u64MaxStr\""))
            assertTrue(finJson.contains("\"$a55IdStr\""))

            val recOut = JSONObject(finJson).getJSONArray("records").getJSONObject(0)
            assertEquals(u64MaxStr, recOut.getJSONObject("item").getString("id"))
            assertEquals(
                u64MaxStr,
                recOut.getJSONObject("item").getJSONObject("perceptual_hash").getString("dhash"),
            )
            assertEquals(
                a55IdStr,
                recOut.getJSONObject("item").getJSONObject("perceptual_hash").getString("phash"),
            )
            assertEquals(u64MaxStr, recOut.getJSONObject("meme_assessment").getString("media_id"))

            // 3. Also verify ScanResponseDto action media_id > i64::MAX parses losslessly as String
            val scanRespWithMaxU64 = """
                {
                  "ok": true,
                  "data": {
                    "run_id": "a55-u64",
                    "trash_uris": ["${entry.contentUri}"],
                    "diet_paths": [],
                    "actions": [
                      {
                        "media_id": "$u64MaxStr",
                        "path": "${entry.path}",
                        "content_uri": "${entry.contentUri}",
                        "action_kind": "AutoTrash",
                        "clutter_kind": "Meme",
                        "reason": "Meme candidate",
                        "confidence": 85,
                        "meme_score": 85,
                        "protection_locks": [],
                        "reclaimable_bytes": 640000
                      }
                    ],
                    "items": [],
                    "report": { "scanned_files": 1, "total_reclaimable_bytes": 640000 },
                    "warnings": []
                  }
                }
            """.trimIndent()
            val summary = ChaffContract.parseScanResponseJson(scanRespWithMaxU64).getOrThrow()
            assertEquals(u64MaxStr, summary.byBucket.getValue(SmartBucket.MEMES).single().mediaId)
        } finally {
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun step1_on_open_bucket_starts_with_empty_selection_for_safety() {
        val candidates = listOf(
            File("src/main/java/com/chaff/app/MainActivity.kt"),
            File("app/src/main/java/com/chaff/app/MainActivity.kt"),
        )
        val mainActivity = candidates.firstOrNull { it.exists() }
            ?: error("Could not locate MainActivity.kt from working dir ${File(".").absolutePath}")
        val src = mainActivity.readText()
        val openBucketStart = src.indexOf("onOpenBucket = {")
        assertTrue("onOpenBucket handler must exist in MainActivity.kt", openBucketStart >= 0)
        val openBucketSnippet = src.substring(openBucketStart, (openBucketStart + 360).coerceAtMost(src.length))

        assertTrue(
            "Opening a bucket MUST default selectedUris to emptySet() so nothing is pre-selected for deletion",
            openBucketSnippet.contains("selectedUris = emptySet()"),
        )
        assertFalse(
            "onOpenBucket MUST NOT pre-select all candidates",
            openBucketSnippet.contains("candidates.map { it.contentUri }.toSet()"),
        )
    }

    @Test
    fun step1_last_scan_store_persists_dashboard_summary_with_u64_ids_and_timings() {
        val tempDir = Files.createTempDirectory("chaff_last_scan_test").toFile()
        try {
            val file = File(tempDir, "chaff_last_scan.json")
            val store = LastScanStore(file)

            assertEquals(null, store.load())

            val u64MaxStr = "18446744073709551615"
            val timings = ScanTimings(
                mediaStoreQueryMs = 142L,
                cacheLoadMs = 18L,
                jniIngestMs = 3_840L,
                cacheSaveMs = 26L,
                jniFinalizeMs = 14L,
                ioExifMs = 950L,
                decodeMs = 2_310L,
                resizeAndFeaturesMs = 580L,
            )
            val meme = ActionCandidate(
                mediaId = u64MaxStr,
                path = "/storage/emulated/0/WhatsApp Images/IMG-WA01.jpg",
                contentUri = "content://media/external/images/media/42",
                bucket = SmartBucket.MEMES,
                clutterKind = "Meme",
                actionKind = "AutoTrash",
                reason = "Meme candidate (88/100)",
                confidence = 88,
                memeScore = 88,
                reclaimableBytes = 512_000L,
            )
            val summary = DashboardSummary(
                runId = "android-step1",
                scannedFiles = 120,
                faceShieldedCount = 9,
                protectedCount = 15,
                totalReclaimableBytes = 512_000L,
                warningsCount = 1,
                byBucket = SmartBucket.entries.associateWith { bucket ->
                    if (bucket == SmartBucket.MEMES) listOf(meme) else emptyList()
                },
                timings = timings,
            )

            store.save(summary)
            assertFalse(File(tempDir, "chaff_last_scan.json.tmp").exists())

            val reloaded = store.load()
            assertEquals(summary, reloaded)
            assertEquals(u64MaxStr, reloaded?.byBucket?.getValue(SmartBucket.MEMES)?.single()?.mediaId)

            val summaryText = reloaded?.timings?.formatSummary().orEmpty()
            assertTrue(summaryText.contains("142ms"))
            assertTrue(summaryText.contains("3840ms") || summaryText.contains("3.8s"))
            assertTrue(summaryText.contains("14ms"))

            // Corrupt file recovers cleanly to null
            file.writeText("{corrupt")
            assertEquals(null, store.load())
        } finally {
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun step1_parse_ingest_chunk_response_extracts_rust_timing_fields() {
        val entry = GalleryInputEntry(
            path = "/storage/emulated/0/DCIM/Camera/IMG_T.jpg",
            contentUri = "content://media/external/images/media/901",
            sizeBytes = 300_000L,
            modifiedEpochSecs = 1_798_950_000L,
        )
        val raw = """
            {
              "ok": true,
              "data": {
                "records": [],
                "warnings": [],
                "timings": {
                  "io_exif_ms": 115,
                  "decode_ms": 420,
                  "resize_and_features_ms": 87
                }
              }
            }
        """.trimIndent()
        val parsed = ChaffContract
            .parseIngestChunkResponseJson(raw, mapOf(entry.path to entry))
            .getOrThrow()
        assertEquals(115L, parsed.ioExifMs)
        assertEquals(420L, parsed.decodeMs)
        assertEquals(87L, parsed.resizeAndFeaturesMs)
    }
}
