package com.chaff.app

import com.chaff.app.data.LastScanStore
import com.chaff.app.data.withScanSession
import com.chaff.app.service.ScanGeneration
import com.chaff.app.worker.runAutoFetch
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import com.chaff.app.model.ActionCandidate
import com.chaff.app.model.ChaffContract
import com.chaff.app.model.DashboardSummary
import com.chaff.app.model.GalleryInputEntry
import com.chaff.app.model.PendingIngestItem
import com.chaff.app.model.ScanOptions
import com.chaff.app.model.ScanProgressState
import com.chaff.app.model.ScanStage
import com.chaff.app.model.ScanTimings
import com.chaff.app.model.ScreenshotTtlOption
import com.chaff.app.model.SmartBucket
import com.chaff.app.model.SocialAppFilter
import com.chaff.app.model.SocialSubGroupFilter
import com.chaff.app.worker.AutoFetchScheduler
import com.chaff.app.worker.AutoFetchStatus
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files

class ChaffAppVerificationTest {
    private val appDir get() = if (File("src/main").exists()) File(".") else File("app")

    private fun photo(id: Int) = "content://media/external/images/media/$id"

    @Test
    fun wave3PermissionSetsAndRevocationWithoutAdditions() {
        assertEquals(listOf("android.permission.READ_EXTERNAL_STORAGE"), mediaPermissions(32).toList())
        assertEquals(listOf("android.permission.READ_MEDIA_IMAGES"), mediaPermissions(33).toList())
        assertEquals(listOf("android.permission.READ_MEDIA_IMAGES",
            "android.permission.READ_MEDIA_VISUAL_USER_SELECTED"), mediaPermissions(34).toList())
        val summary = ChaffContract.parseScanResponseJson("""
            {"ok":true,"data":{"report":{"scanned_files":2},"duplicate_groups":[
            {"winner":{"content_uri":"${photo(1)}","protection_locks":["CameraOriginalProtected"]},
             "copies":[{"content_uri":"${photo(2)}","protection_locks":[]}]}]}}
        """).getOrThrow()
        assertFalse(summary.hasRevokedMedia(setOf(photo(1), photo(2))))
        assertTrue(summary.hasRevokedMedia(setOf(photo(2), photo(3))))
        assertTrue(summary.hasRevokedMedia(setOf(photo(1))))
        assertTrue(summary.hasRevokedMedia(emptySet()))
    }

    @Test
    fun wave3SequentialApprovalsDeduplicateAndStopOnDenial() = runBlocking {
        val photos = (1..3001).map(::photo)
        val prompts = mutableListOf<Int>()
        val applied = mutableListOf<String>()
        var busy = false
        val completed = applyMediaBatches(
            photos + photos, { busy = it },
            { prompts.add(it.size); prompts.size < 3 },
            { assertTrue(busy); applied.addAll(it) },
        )
        assertEquals(listOf(1500, 1500, 1), prompts)
        assertEquals(photos.take(3000), applied)
        assertFalse(completed)
        assertFalse(busy)
    }

    @Test
    fun wave3RejectInvalidUrisAndClearBusyAfterExceptions() = runBlocking {
        var busy = false
        for (bad in listOf("", "file:///image", "content://evil/external/images/media/1",
            photo(0), photo(-1), photo(1) + "?id=2", photo(1) + "/2", photo(1) + "0".repeat(20))) {
            var launched = false
            runCatching {
                applyMediaBatches(listOf(photo(1), bad), { busy = it }, { launched = true; true }, {})
            }
            assertFalse(bad, launched)
            assertFalse(busy)
        }
        for (error in listOf(SecurityException(), IllegalArgumentException(), CancellationException())) {
            val failure = runCatching {
                applyMediaBatches(listOf(photo(1)), { busy = it }, { throw error }, {})
            }
            assertEquals(error, failure.exceptionOrNull())
            assertFalse(busy)
        }
    }

    @Test
    fun wave3TargetAndCompileApi36() {
        val build = appDir.resolve("build.gradle.kts").readText()
        assertTrue(build.contains("compileSdk = 36"))
        assertTrue(build.contains("targetSdk = 36"))
    }

    @Test
    fun wave3PackagingRequiresNativeLibraryAndPreservesJniNames() {
        val build = appDir.resolve("build.gradle.kts").readText()
        assertTrue(build.contains("dependsOn(verifyChaffNative)"))
        val rules = appDir.resolve("proguard-rules.pro").readText()
        assertTrue(rules.contains("-keep class com.chaff.app.nativebridge.ChaffNative"))
        assertTrue(rules.contains("native <methods>;"))
    }

    @Test
    fun wave3PartialAccessIsDeclaredAndReselectable() {
        val manifest = appDir.resolve("src/main/AndroidManifest.xml").readText()
        assertTrue(manifest.contains("android.permission.READ_MEDIA_VISUAL_USER_SELECTED"))
        val activity = source("MainActivity")
        assertTrue(activity.contains("RequestMultiplePermissions()"))
        assertTrue(activity.contains("Update Selected Photos"))
    }

    @Test
    fun wave3AllMediaApprovalsUseOneBatchLauncher() {
        val activity = source("MainActivity")
        assertEquals(1, activity.split("MediaStore.createTrashRequest(").size - 1)
        assertEquals(1, activity.split("MediaStore.createWriteRequest(").size - 1)
        assertEquals(1, activity.split("StartIntentSenderForResult()").size - 1)
    }

    @Test
    fun wave2SessionsExcludeSamePathAndReleaseOnCancellation() = runBlocking {
        val order = mutableListOf<String>()
        withScanSession("a") {
            val cancelled = launch(start = CoroutineStart.UNDISPATCHED) {
                withScanSession("a") { order.add("cancelled") }
            }
            cancelled.cancel()
            launch(start = CoroutineStart.UNDISPATCHED) {
                withScanSession("a") { order.add("next") }
            }
            withScanSession("b") { order.add("independent") }
            assertEquals(listOf("independent"), order)
        }
        kotlinx.coroutines.yield()
        assertEquals(listOf("independent", "next"), order)
    }

    @Test
    fun wave2GenerationsInvalidateBeforeRestart() {
        val scans = ScanGeneration()
        val old = scans.start()
        scans.invalidate()
        assertFalse(scans.isCurrent(old))
        val next = scans.start()
        assertTrue(next > old)
        assertFalse(scans.isCurrent(old))
        assertTrue(scans.isCurrent(next))
    }

    @Test
    fun wave2OnlySuccessfulWorkerRearms() = runBlocking {
        var scheduled = 0
        var failures = 0
        suspend fun run(block: suspend () -> Unit) = runAutoFetch(
            work = block, onError = { failures++ }, rearm = { scheduled++ },
        )
        assertEquals(androidx.work.ListenableWorker.Result.retry(), run { error("IO") })
        assertEquals(0, scheduled)
        try {
            run { throw CancellationException() }
            throw AssertionError("cancelled worker returned a result")
        } catch (_: CancellationException) {
            assertEquals(1, failures)
            assertEquals(0, scheduled)
        }
        assertEquals(androidx.work.ListenableWorker.Result.success(), run {})
        assertEquals(1, scheduled)
    }

    private fun source(path: String) = listOf("src", "app/src")
        .map { File("$it/main/java/com/chaff/app/$path.kt") }.first { it.exists() }.readText()

    @Test
    fun wave2IndependentStoresCanReadAndWriteTheSameSummary() {
        val dir = Files.createTempDirectory("chaff_store_race").toFile()
        val pool = java.util.concurrent.Executors.newFixedThreadPool(4)
        try {
            val file = File(dir, "summary.json")
            val sample = DashboardSummary("initial", 1, 0, 0, 0L, 0, emptyMap())
            LastScanStore(file).save(sample)
            val start = java.util.concurrent.CyclicBarrier(4)
            val tasks = List(4) { writer ->
                pool.submit {
                    val store = LastScanStore(file)
                    start.await()
                    repeat(20) {
                        store.save(sample.copy(runId = "$writer-$it"))
                        assertEquals(1, store.load()?.scannedFiles)
                    }
                }
            }
            tasks.forEach { it.get() }
        } finally {
            pool.shutdownNow()
            pool.awaitTermination(5, java.util.concurrent.TimeUnit.SECONDS)
            dir.deleteRecursively()
        }
    }

    @Test
    fun wave2ScanAndDeltaSharePathLock() {
        val repo = source("data/GalleryRepository")
        for (method in listOf("checkForNewPhotosAndUpdate", "scanDeviceGalleryIncrementally")) {
            assertTrue(method, repo.substringAfter("fun $method(").substringBefore("private suspend fun")
                .substringBefore("queryMediaStoreEntries()").contains("withScanSession"))
        }
    }

    @Test
    fun wave2TrashAndDietPublishUpdatedSummary() {
        val actions = source("MainActivity").substringAfter("fun requestMediaAction(")
        assertTrue(actions.contains("ScanForegroundService.publishSummary(updatedSummary)"))
        assertTrue(actions.contains("repository.updateAfterAction("))
    }

    @Test
    fun wave2CancelledJobCannotFinishAnotherScan() {
        val service = source("service/ScanForegroundService")
        assertTrue(service.contains("isCurrent(generation)"))
        assertTrue(service.substringAfter("finally {").substringBefore("private fun")
            .contains("isCurrent(generation)"))
    }

    @Test
    fun wave2WorkerDoesNotReplaceRetryOrSwallowCancellation() {
        val worker = source("worker/IncrementalScanWorker")
        assertFalse(worker.substringAfter("Result.retry()").substringBefore("private fun")
            .contains("finally"))
        assertTrue(worker.contains("catch (ce: CancellationException)"))
        assertTrue(worker.contains("ExistingWorkPolicy.KEEP"))
        assertTrue(source("MainActivity").contains("AutoFetchScheduler.scheduleNext(context)"))
    }

    @Test
    fun wave1BurstConfirmationUsesCurrentWinnerLocksAndGeneration() {
        val raw = """{"ok":true,"data":{"report":{},"burst_groups":[{
            "group_id":"b","suggested_winner_uri":"content://a","frames":[
                {"content_uri":"content://a","is_protected":true},
                {"content_uri":"content://b","is_protected":false},
                {"content_uri":"content://c","is_protected":true},
                {"content_uri":"content://d","is_protected":false}
            ]}]}}"""
        val summary = ChaffContract.parseScanResponseJson(raw).getOrThrow()
        val selected = setOf("content://a","content://b","content://c","content://d")
        val winners = mapOf("b" to "content://b")
        assertTrue(summary.burstTrashTargets(selected, winners, 8L, 9L).isEmpty())
        assertEquals(listOf("content://d"),
            summary.burstTrashTargets(selected, winners, 9L, 9L).map { it.contentUri })
    }

    @Test
    fun wave1ProtectedCopyStaysVisibleWithoutReclaimableBytes() {
        val raw = """{"ok":true,"data":{"report":{},"duplicate_groups":[{
            "winner":{"content_uri":"content://media/1","protection_locks":["CameraOriginalProtected"]},
            "copies":[{"content_uri":"content://media/2","byte_size":512,"protection_locks":["UserPinned"]}]
        }]}}"""
        val summary = ChaffContract.parseScanResponseJson(raw).getOrThrow()
        val saved = ChaffContract.dashboardSummaryToJson(summary)
        val restored = ChaffContract.dashboardSummaryFromJson(saved)
        assertEquals(1, restored.duplicateGroups.single().copies.size)
        assertEquals(0L, restored.bucketBytes(SmartBucket.DUPLICATES))
        assertTrue(restored.duplicateTrashTargets(setOf("content://media/2")).isEmpty())
        assertEquals("UserPinned", saved.getJSONArray("duplicate_groups").getJSONObject(0)
            .getJSONArray("copies").getJSONObject(0).getJSONArray("protection_locks").getString(0))
    }

    @Test
    fun wave1DietCarriesScanIdentityAndLocksAcrossRestore() {
        val raw = """{"ok":true,"data":{"report":{},"actions":[{
            "content_uri":"content://media/1","path":"/gallery/a.jpg","action_kind":"GhostDiet",
            "clutter_kind":"OversizedKeeper","expected_size_bytes":3000000,
            "expected_modified_epoch_secs":123,"protection_locks":["UserPinned"]
        }]}}"""
        val summary = ChaffContract.parseScanResponseJson(raw).getOrThrow()
        val restored = ChaffContract.dashboardSummaryFromJson(ChaffContract.dashboardSummaryToJson(summary))
        val item = JSONObject(ChaffContract.buildShrinkRequestJson(
            restored.byBucket.getValue(SmartBucket.GHOST_DIET)
        )).getJSONArray("items").getJSONObject(0)
        assertEquals(3000000L, item.optLong("expected_size_bytes"))
        assertEquals(123L, item.optLong("expected_modified_epoch_secs"))
        assertEquals("UserPinned", item.getJSONArray("protection_locks").getString(0))
    }


    @Test
    fun req_and_001_002_manifest_enforces_zero_internet_and_scoped_storage() {
        val candidates = listOf(
            File("src/main/AndroidManifest.xml"),
            File("app/src/main/AndroidManifest.xml"),
        )
        val manifestFile = candidates.firstOrNull { it.exists() }
            ?: error("Could not locate AndroidManifest.xml from working dir ${File(".").absolutePath}")
        val xml = manifestFile.readText()

        val usesPermissionTags = Regex("<uses-permission\\b[^>]*>", RegexOption.DOT_MATCHES_ALL)
            .findAll(xml)
            .map { it.value }
            .toList()
        val activeNetworkPerms = usesPermissionTags.filter { tag ->
            (tag.contains("android.permission.INTERNET") ||
                tag.contains("android.permission.ACCESS_NETWORK_STATE")) &&
                !tag.contains("tools:node=\"remove\"")
        }
        assertTrue(
            "REQ-AND-001 violation: active network permission found in AndroidManifest.xml: $activeNetworkPerms",
            activeNetworkPerms.isEmpty(),
        )
        assertFalse(
            "REQ-AND-002 violation: MANAGE_EXTERNAL_STORAGE must never appear in AndroidManifest.xml",
            xml.contains("MANAGE_EXTERNAL_STORAGE", ignoreCase = true),
        )
        assertFalse(
            "REQ-AND-007 violation: REQUEST_IGNORE_BATTERY_OPTIMIZATIONS must never appear in AndroidManifest.xml",
            xml.contains("REQUEST_IGNORE_BATTERY_OPTIMIZATIONS", ignoreCase = true),
        )
        assertTrue(
            "REQ-AND-002: READ_MEDIA_IMAGES must be declared",
            xml.contains("android.permission.READ_MEDIA_IMAGES"),
        )
        assertTrue(
            "REQ-AND-002: legacy READ_EXTERNAL_STORAGE maxSdkVersion=32 must be declared",
            xml.contains("android.permission.READ_EXTERNAL_STORAGE") && xml.contains("maxSdkVersion=\"32\""),
        )
        assertTrue(
            "REQ-AND-007: FOREGROUND_SERVICE must be declared",
            xml.contains("android.permission.FOREGROUND_SERVICE"),
        )
        assertTrue(
            "REQ-AND-007: FOREGROUND_SERVICE_DATA_SYNC must be declared",
            xml.contains("android.permission.FOREGROUND_SERVICE_DATA_SYNC"),
        )
        assertTrue(
            "REQ-AND-007: POST_NOTIFICATIONS must be declared",
            xml.contains("android.permission.POST_NOTIFICATIONS"),
        )
        assertTrue(
            "REQ-AND-007: ScanForegroundService must be registered with foregroundServiceType=dataSync",
            xml.contains("ScanForegroundService") && xml.contains("foregroundServiceType=\"dataSync\""),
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
                "Merged APK manifest must contain zero ACCESS_NETWORK_STATE permission",
                mergedXml.contains("android.permission.ACCESS_NETWORK_STATE", ignoreCase = true),
            )
            assertFalse(
                "Merged APK manifest must contain zero MANAGE_EXTERNAL_STORAGE permission",
                mergedXml.contains("MANAGE_EXTERNAL_STORAGE", ignoreCase = true),
            )
            assertFalse(
                "Merged APK manifest must contain zero REQUEST_IGNORE_BATTERY_OPTIMIZATIONS permission",
                mergedXml.contains("REQUEST_IGNORE_BATTERY_OPTIMIZATIONS", ignoreCase = true),
            )
            assertTrue(
                "Merged APK manifest must declare FOREGROUND_SERVICE_DATA_SYNC",
                mergedXml.contains("android.permission.FOREGROUND_SERVICE_DATA_SYNC"),
            )
            assertTrue(
                "Merged APK manifest must declare ScanForegroundService dataSync type",
                mergedXml.contains("ScanForegroundService") && mergedXml.contains("foregroundServiceType=\"dataSync\""),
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
                    "media_id": "1",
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
                    "media_id": "2",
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
                    "media_id": "3",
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
                    "media_id": "4",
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
                    "media_id": "5",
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
        assertEquals(0, summary.bucketCount(SmartBucket.SOCIAL))
        assertEquals(1, summary.bucketCount(SmartBucket.MEMES))
        assertEquals(1, summary.bucketCount(SmartBucket.BURSTS))
        assertEquals(0, summary.bucketCount(SmartBucket.DUPLICATES))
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
    fun req_and_006_live_meter_formatting_and_chunk_request_schema() {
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
                batch = listOf(PendingIngestItem(entry, needsExactHash = false)),
                options = ScanOptions(faceShieldEnabled = false, memeThreshold = 80),
            ),
        )
        assertEquals(true, chunkReq.getBoolean("face_shield_enabled"))
        assertEquals(
            false,
            chunkReq.getJSONArray("entries").getJSONObject(0).getBoolean("needs_exact_hash"),
        )
    }

    @Test
    fun req_and_006_step2_rust_owned_cache_contract_and_no_kotlin_cache_store() {
        // 1. IngestCacheStore.kt must no longer exist in Android Kotlin sources
        val legacyStoreCandidates = listOf(
            File("src/main/java/com/chaff/app/data/IngestCacheStore.kt"),
            File("app/src/main/java/com/chaff/app/data/IngestCacheStore.kt"),
        )
        assertTrue(
            "IngestCacheStore.kt must be deleted; Rust owns chaff_ingest_cache.v3.json",
            legacyStoreCandidates.none { it.exists() },
        )

        // 2. GalleryRepository.kt must use nativeDiffCache / nativeIngestChunkToCache / nativeFinalizeFromCache
        val repoCandidates = listOf(
            File("src/main/java/com/chaff/app/data/GalleryRepository.kt"),
            File("app/src/main/java/com/chaff/app/data/GalleryRepository.kt"),
        )
        val repoSrc = repoCandidates.first { it.exists() }.readText()
        assertTrue(repoSrc.contains("chaff_ingest_cache.v3.json"))
        assertTrue(repoSrc.contains("ChaffNative.nativeDiffCache"))
        assertTrue(repoSrc.contains("ChaffNative.nativeIngestChunkToCache"))
        assertTrue(repoSrc.contains("ChaffNative.nativeFinalizeFromCache"))

        // 3. Lean entries JSON builder
        val entries = listOf(
            GalleryInputEntry(
                path = "/storage/emulated/0/DCIM/Camera/IMG_1.jpg",
                contentUri = "content://media/external/images/media/1",
                sizeBytes = 512_000L,
                modifiedEpochSecs = 1_798_900_000L,
            ),
        )
        val entriesArr = JSONArray(ChaffContract.buildEntriesJson(entries))
        assertEquals(1, entriesArr.length())
        assertEquals(512_000L, entriesArr.getJSONObject(0).getLong("size_bytes"))
        assertEquals("content://media/external/images/media/1", entriesArr.getJSONObject(0).getString("content_uri"))

        // 4. Lean DiffCacheData parser
        val diffJson = """
            {
              "ok": true,
              "data": {
                "total_entries": 4,
                "cache_hits": 2,
                "cache_load_ms": 17,
                "missing": [
                  { "index": 1, "needs_exact_hash": true },
                  { "index": 3, "needs_exact_hash": false }
                ]
              }
            }
        """.trimIndent()
        val diff = ChaffContract.parseDiffCacheResponseJson(diffJson).getOrThrow()
        assertEquals(4, diff.totalEntries)
        assertEquals(2, diff.cacheHits)
        assertEquals(17L, diff.cacheLoadMs)
        assertEquals(2, diff.missing.size)
        assertTrue(diff.missing[0].needsExactHash)
        assertFalse(diff.missing[1].needsExactHash)

        // 5. Lean IngestChunkToCacheData parser (with Rust timings + cache_save_ms)
        val chunkCacheJson = """
            {
              "ok": true,
              "data": {
                "ingested_count": 36,
                "warnings": [{ "path": "/bad.jpg", "reason": "corrupt" }],
                "timings": {
                  "io_exif_ms": 115,
                  "decode_ms": 420,
                  "resize_and_features_ms": 87
                },
                "cache_save_ms": 23
              }
            }
        """.trimIndent()
        val chunkOut = ChaffContract.parseIngestChunkToCacheResponseJson(chunkCacheJson).getOrThrow()
        assertEquals(36, chunkOut.ingestedCount)
        assertEquals(1, chunkOut.warnings.size)
        assertEquals(115L, chunkOut.ioExifMs)
        assertEquals(420L, chunkOut.decodeMs)
        assertEquals(87L, chunkOut.resizeAndFeaturesMs)
        assertEquals(23L, chunkOut.cacheSaveMs)

        // 6. FinalizeOptionsRequest JSON builder (no cached records!)
        val optsObj = JSONObject(
            ChaffContract.buildFinalizeOptionsJson(
                warnings = chunkOut.warnings,
                options = ScanOptions(
                    faceShieldEnabled = false,
                    memeThreshold = 82,
                    screenshotTtl = ScreenshotTtlOption.DAYS_30,
                ),
                nowEpochSecs = 1_798_950_000L,
            ),
        )
        assertFalse(optsObj.has("records"))
        assertEquals(false, optsObj.getBoolean("face_shield_enabled"))
        assertEquals(82, optsObj.getInt("meme_threshold"))
        assertEquals(720L, optsObj.getLong("screenshot_ttl_hours"))
        assertEquals(1, optsObj.getJSONArray("warnings").length())

        // 7. Error envelope returns failure without throwing
        assertTrue(
            ChaffContract.parseDiffCacheResponseJson("""{"ok":false,"error":"bad json"}""").isFailure,
        )
        assertTrue(
            ChaffContract.parseIngestChunkToCacheResponseJson("""{"ok":false,"error":"boom"}""").isFailure,
        )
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
    fun step3_batched_flush_flag_and_no_sequential_fuse_exists_check() {
        val entry = GalleryInputEntry(
            path = "/storage/emulated/0/DCIM/Camera/IMG_B1.jpg",
            contentUri = "content://media/external/images/media/3001",
            sizeBytes = 900_000L,
            modifiedEpochSecs = 1_799_000_000L,
        )
        val defaultJson = JSONObject(
            ChaffContract.buildIngestChunkRequestJson(
                batch = listOf(PendingIngestItem(entry, needsExactHash = false)),
                options = ScanOptions(),
            ),
        )
        assertTrue(defaultJson.getBoolean("flush_to_disk"))

        val deferredJson = JSONObject(
            ChaffContract.buildIngestChunkRequestJson(
                batch = listOf(PendingIngestItem(entry, needsExactHash = false)),
                options = ScanOptions(),
                flushToDisk = false,
            ),
        )
        assertFalse(deferredJson.getBoolean("flush_to_disk"))

        val repoCandidates = listOf(
            File("src/main/java/com/chaff/app/data/GalleryRepository.kt"),
            File("app/src/main/java/com/chaff/app/data/GalleryRepository.kt"),
        )
        val repoSrc = repoCandidates.first { it.exists() }.readText()
        assertFalse(
            "queryMediaStoreEntries must not run sequential File(path).exists() FUSE checks",
            repoSrc.contains("File(path).exists()"),
        )
        assertTrue(
            "GalleryRepository must batch disk checkpoints across chunks",
            repoSrc.contains("CHECKPOINT_EVERY_CHUNKS"),
        )
    }

    @Test
    fun step4_meme_signal_tags_parse_and_persist_roundtrip() {
        val sampleResponse = """
            {
              "ok": true,
              "data": {
                "run_id": "step4-signals",
                "trash_uris": ["content://media/external/images/media/901"],
                "diet_paths": [],
                "actions": [
                  {
                    "media_id": "901",
                    "path": "/storage/emulated/0/WhatsApp Images/IMG-20261231-WA0901.jpg",
                    "content_uri": "content://media/external/images/media/901",
                    "action_kind": "AutoTrash",
                    "clutter_kind": "Meme",
                    "reason": "Forwarded/captioned meme candidate (MemeScore 90/100)",
                    "confidence": 90,
                    "meme_score": 90,
                    "protection_locks": [],
                    "reclaimable_bytes": 320000,
                    "signals": [
                      "No camera EXIF",
                      "WhatsApp / Downloads",
                      "Caption bar with text",
                      "Graphic / text card"
                    ]
                  }
                ],
                "items": [],
                "report": {
                  "scanned_files": 1,
                  "protected_items": 0,
                  "face_shielded_items": 0,
                  "exact_duplicates": 0,
                  "near_duplicates": 0,
                  "burst_rejects": 0,
                  "memes": 1,
                  "pocket_dark": 0,
                  "overexposed": 0,
                  "blurry": 0,
                  "expired_screenshots": 0,
                  "ghost_diet_candidates": 0,
                  "total_planned_actions": 1,
                  "total_reclaimable_bytes": 320000,
                  "warnings_count": 0
                },
                "warnings": []
              }
            }
        """.trimIndent()

        val parsed = ChaffContract.parseScanResponseJson(sampleResponse).getOrThrow()
        val expectedTags = listOf(
            "No camera EXIF",
            "WhatsApp / Downloads",
            "Caption bar with text",
            "Graphic / text card",
        )
        assertEquals(expectedTags, parsed.byBucket.getValue(SmartBucket.MEMES).single().signals)

        val tempDir = Files.createTempDirectory("chaff_step4_signals").toFile()
        try {
            val store = LastScanStore(File(tempDir, "chaff_last_scan.json"))
            store.save(parsed)
            val reloaded = store.load()
            assertEquals(expectedTags, reloaded?.byBucket?.getValue(SmartBucket.MEMES)?.single()?.signals)
        } finally {
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun step5_social_items_parse_filter_and_persist_roundtrip() {
        assertEquals(7, SmartBucket.entries.size)
        val sampleResponse = """
            {
              "ok": true,
              "data": {
                "run_id": "step5-social",
                "trash_uris": [],
                "diet_paths": [],
                "actions": [
                  {
                    "media_id": "10",
                    "path": "/storage/emulated/0/DCIM/Camera/BURST_2.jpg",
                    "content_uri": "content://media/external/images/media/10",
                    "action_kind": "AutoTrash",
                    "clutter_kind": "BurstInferior",
                    "reason": "Softer burst frame",
                    "confidence": 85,
                    "meme_score": 0,
                    "protection_locks": [],
                    "reclaimable_bytes": 1500000
                  },
                  {
                    "media_id": "11",
                    "path": "/storage/emulated/0/WhatsApp Images/DUP.jpg",
                    "content_uri": "content://media/external/images/media/11",
                    "action_kind": "AutoTrash",
                    "clutter_kind": "ExactDuplicate",
                    "reason": "Exact duplicate",
                    "confidence": 100,
                    "meme_score": 0,
                    "protection_locks": [],
                    "reclaimable_bytes": 450000
                  }
                ],
                "items": [],
                "social_items": [
                  {
                    "media_id": "18446744073709551615",
                    "path": "/storage/emulated/0/WhatsApp Images/IMG-20261231-WA0001.jpg",
                    "content_uri": "content://media/external/images/media/601",
                    "byte_size": 450000,
                    "app": "WhatsApp",
                    "sub_group": "RepeatedForward",
                    "is_duplicate_or_forward": true,
                    "duplicate_badge": "Repeated forward",
                    "clutter_kind": "ExactDuplicate",
                    "reason": "Exact duplicate",
                    "reclaimable_bytes": 450000,
                    "is_protected": false,
                    "protection_locks": [],
                    "signals": ["WhatsApp / Downloads"]
                  },
                  {
                    "media_id": "602",
                    "path": "/storage/emulated/0/Pictures/Instagram/family.jpg",
                    "content_uri": "content://media/external/images/media/602",
                    "byte_size": 800000,
                    "app": "Instagram",
                    "sub_group": "Other",
                    "is_duplicate_or_forward": false,
                    "duplicate_badge": null,
                    "clutter_kind": null,
                    "reason": "Protected by Face Shield",
                    "reclaimable_bytes": 800000,
                    "is_protected": true,
                    "protection_locks": ["FaceShieldProtected"],
                    "signals": []
                  }
                ],
                "report": {
                  "scanned_files": 4,
                  "protected_items": 1,
                  "face_shielded_items": 1,
                  "exact_duplicates": 1,
                  "near_duplicates": 0,
                  "burst_rejects": 1,
                  "memes": 0,
                  "pocket_dark": 0,
                  "overexposed": 0,
                  "blurry": 0,
                  "expired_screenshots": 0,
                  "ghost_diet_candidates": 0,
                  "social_items": 2,
                  "total_planned_actions": 2,
                  "total_reclaimable_bytes": 1950000,
                  "warnings_count": 0
                },
                "warnings": []
              }
            }
        """.trimIndent()

        val parsed = ChaffContract.parseScanResponseJson(sampleResponse).getOrThrow()
        assertEquals(1, parsed.bucketCount(SmartBucket.BURSTS))
        assertEquals(1, parsed.bucketCount(SmartBucket.DUPLICATES))
        assertEquals(2, parsed.bucketCount(SmartBucket.SOCIAL))
        assertEquals(1_250_000L, parsed.bucketBytes(SmartBucket.SOCIAL))

        val wa = parsed.socialItems.first { it.app == SocialAppFilter.WHATSAPP }
        assertEquals("18446744073709551615", wa.mediaId)
        assertEquals(SocialSubGroupFilter.REPEATED_FORWARD, wa.subGroup)
        assertEquals("Repeated forward", wa.duplicateBadge)
        assertFalse(wa.isProtected)

        val ig = parsed.socialItems.first { it.app == SocialAppFilter.INSTAGRAM }
        assertTrue(ig.isProtected)
        assertEquals(null, ig.duplicateBadge)

        val tempDir = Files.createTempDirectory("chaff_step5_social").toFile()
        try {
            val store = LastScanStore(File(tempDir, "chaff_last_scan.json"))
            store.save(parsed)
            val reloaded = store.load()
            assertEquals(parsed.socialItems, reloaded?.socialItems)
        } finally {
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun step6_burst_groups_parse_winner_override_and_persist_roundtrip() {
        val entry = GalleryInputEntry(
            path = "/storage/emulated/0/DCIM/Camera/B1.jpg",
            contentUri = "content://media/external/images/media/701",
            sizeBytes = 2_400_000L,
            modifiedEpochSecs = 1_799_005_000L,
            dateTakenEpochSecs = 1_799_000_001L,
        )
        val entriesJson = JSONArray(ChaffContract.buildEntriesJson(listOf(entry)))
        assertEquals(1_799_000_001L, entriesJson.getJSONObject(0).getLong("date_taken_epoch_secs"))

        val sampleResponse = """
            {
              "ok": true,
              "data": {
                "run_id": "step6-bursts",
                "trash_uris": [],
                "diet_paths": [],
                "actions": [],
                "items": [],
                "social_items": [],
                "burst_groups": [
                  {
                    "group_id": "burst-701",
                    "suggested_winner_media_id": "701",
                    "suggested_winner_uri": "content://media/external/images/media/701",
                    "reason": "Sharpest focus · Best exposure",
                    "span_secs": 3,
                    "frames": [
                      {
                        "media_id": "701",
                        "path": "/storage/emulated/0/DCIM/Camera/B1.jpg",
                        "content_uri": "content://media/external/images/media/701",
                        "byte_size": 2400000,
                        "timestamp_secs": 1799000001,
                        "score_pct": 94,
                        "center_sharpness": 185.5,
                        "exposure_score": 0.92,
                        "pixel_count": 12000000,
                        "is_suggested_winner": true,
                        "is_protected": true,
                        "reason": "Sharpest focus · Best exposure"
                      },
                      {
                        "media_id": "702",
                        "path": "/storage/emulated/0/DCIM/Camera/B2.jpg",
                        "content_uri": "content://media/external/images/media/702",
                        "byte_size": 2100000,
                        "timestamp_secs": 1799000004,
                        "score_pct": 62,
                        "center_sharpness": 72.1,
                        "exposure_score": 0.71,
                        "pixel_count": 12000000,
                        "is_suggested_winner": false,
                        "is_protected": false,
                        "reason": "Softer focus"
                      }
                    ]
                  }
                ],
                "report": {
                  "scanned_files": 2,
                  "protected_items": 1,
                  "face_shielded_items": 0,
                  "exact_duplicates": 0,
                  "near_duplicates": 0,
                  "burst_rejects": 1,
                  "memes": 0,
                  "pocket_dark": 0,
                  "overexposed": 0,
                  "blurry": 0,
                  "expired_screenshots": 0,
                  "ghost_diet_candidates": 0,
                  "social_items": 0,
                  "total_planned_actions": 0,
                  "total_reclaimable_bytes": 0,
                  "warnings_count": 0
                },
                "warnings": []
              }
            }
        """.trimIndent()

        val parsed = ChaffContract.parseScanResponseJson(sampleResponse).getOrThrow()
        assertEquals(1, parsed.burstGroups.size)
        val group = parsed.burstGroups.single()
        assertEquals(1, parsed.bucketCount(SmartBucket.BURSTS))
        assertEquals(2_100_000L, parsed.bucketBytes(SmartBucket.BURSTS))
        assertEquals("content://media/external/images/media/701", group.effectiveWinnerUri(emptyMap()))
        assertFalse(group.isUserOverridden(emptyMap()))

        // Winner swap switches active winner AND keeps 0 pre-selected (removes newly crowned winner if selected)
        val (overrides, selectedAfterSwap) = ChaffContract.swapBurstWinner(
            currentOverrides = emptyMap(),
            currentSelected = setOf("content://media/external/images/media/702"),
            groupId = group.groupId,
            newWinnerUri = "content://media/external/images/media/702",
        )
        assertEquals("content://media/external/images/media/702", group.effectiveWinnerUri(overrides))
        assertTrue(group.isUserOverridden(overrides))
        assertTrue(
            "winner swap must remove new winner from selection and never pre-select old winner",
            selectedAfterSwap.isEmpty(),
        )

        val tempDir = Files.createTempDirectory("chaff_step6_burst").toFile()
        try {
            val store = LastScanStore(File(tempDir, "chaff_last_scan.json"))
            store.save(parsed)
            val reloaded = store.load()
            assertEquals(parsed.burstGroups, reloaded?.burstGroups)
        } finally {
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun step7_foreground_service_timeout_and_samsung_battery_settings_policy() {
        val serviceCandidates = listOf(
            File("src/main/java/com/chaff/app/service/ScanForegroundService.kt"),
            File("app/src/main/java/com/chaff/app/service/ScanForegroundService.kt"),
        )
        val serviceSrc = serviceCandidates.first { it.exists() }.readText()
        assertTrue(
            "ScanForegroundService must override Android 15 onTimeout(startId, fgsType)",
            serviceSrc.contains("override fun onTimeout(startId: Int, fgsType: Int)"),
        )
        assertTrue(
            "Timeout must stop promptly without synchronous JNI checkpointing",
            !serviceSrc.contains("flushCacheCheckpointBlocking()") && serviceSrc.contains("stopSelf()"),
        )
        assertTrue(
            "ScanForegroundService must expose shared StateFlow for seamless UI reconnect",
            serviceSrc.contains("StateFlow<ScanServiceUiState>"),
        )

        val mainCandidates = listOf(
            File("src/main/java/com/chaff/app/MainActivity.kt"),
            File("app/src/main/java/com/chaff/app/MainActivity.kt"),
        )
        val mainSrc = mainCandidates.first { it.exists() }.readText()
        assertTrue(
            "MainActivity must open standard ACTION_APPLICATION_DETAILS_SETTINGS",
            mainSrc.contains("Settings.ACTION_APPLICATION_DETAILS_SETTINGS"),
        )
        assertFalse(
            "MainActivity must NEVER use restricted ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS",
            mainSrc.contains("ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS"),
        )
    }

    @Test
    fun step8_auto_fetch_worker_constraints_threshold_and_safety() {
        val mb = 1024L * 1024L
        assertFalse(AutoFetchScheduler.shouldNotifyNewClutter(100 * mb, 149 * mb, 50L))
        assertTrue(AutoFetchScheduler.shouldNotifyNewClutter(100 * mb, 150 * mb, 50L))
        assertTrue(AutoFetchScheduler.shouldNotifyNewClutter(0L, 60 * mb, 50L))
        assertFalse(AutoFetchScheduler.shouldNotifyNewClutter(200 * mb, 120 * mb, 50L))
        assertFalse(AutoFetchScheduler.shouldNotifyNewClutter(0L, 100 * mb, 0L))

        val workerCandidates = listOf(
            File("src/main/java/com/chaff/app/worker/IncrementalScanWorker.kt"),
            File("app/src/main/java/com/chaff/app/worker/IncrementalScanWorker.kt"),
        )
        val workerSrc = workerCandidates.first { it.exists() }.readText()
        assertTrue(
            "IncrementalScanWorker must trigger on MediaStore EXTERNAL_CONTENT_URI",
            workerSrc.contains("addContentUriTrigger(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, true)"),
        )
        assertTrue(
            "IncrementalScanWorker must require battery not low",
            workerSrc.contains("setRequiresBatteryNotLow(true)"),
        )
        assertFalse(
            "IncrementalScanWorker must NEVER delete or trash media automatically",
            workerSrc.contains("createTrashRequest") || workerSrc.contains("delete("),
        )

        val gradleCandidates = listOf(
            File("build.gradle.kts"),
            File("app/build.gradle.kts"),
        )
        val gradleSrc = gradleCandidates.first { it.exists() }.readText()
        assertTrue(
            "build.gradle.kts must depend on androidx.work:work-runtime-ktx:2.10.0",
            gradleSrc.contains("androidx.work:work-runtime-ktx:2.10.0"),
        )
    }

    @Test
    fun fix_mediastore_mime_filter_and_skipped_unsupported_count() {
        val repoCandidates = listOf(
            File("src/main/java/com/chaff/app/data/GalleryRepository.kt"),
            File("app/src/main/java/com/chaff/app/data/GalleryRepository.kt"),
        )
        val repoSrc = repoCandidates.first { it.exists() }.readText()
        assertTrue(
            "queryMediaStoreEntries must filter MIME_TYPE IN ('image/jpeg', 'image/png', 'image/webp')",
            repoSrc.contains("MIME_TYPE") &&
                repoSrc.contains("image/jpeg") &&
                repoSrc.contains("image/png") &&
                repoSrc.contains("image/webp"),
        )
        assertTrue(
            "queryMediaStoreEntries must filter SIZE > 0",
            repoSrc.contains("SIZE} > 0"),
        )

        val summary = DashboardSummary(
            runId = "skip-test",
            scannedFiles = 120,
            faceShieldedCount = 4,
            protectedCount = 12,
            totalReclaimableBytes = 4_000_000L,
            warningsCount = 0,
            byBucket = SmartBucket.entries.associateWith { emptyList() },
            skippedUnsupportedCount = 775,
        )
        val tempDir = Files.createTempDirectory("chaff_skip_count").toFile()
        try {
            val store = LastScanStore(File(tempDir, "chaff_last_scan.json"))
            store.save(summary)
            val reloaded = store.load()
            assertEquals(775, reloaded?.skippedUnsupportedCount)
        } finally {
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun fix_auto_fetch_status_formatting_and_test_now_policy() {
        assertEquals(
            "Not run yet",
            AutoFetchScheduler.formatStatusLine(AutoFetchStatus(), nowEpochSecs = 10_000L),
        )
        assertEquals(
            "Last auto-fetch: just now · +1 new photo (total 9,111)",
            AutoFetchScheduler.formatStatusLine(
                AutoFetchStatus(
                    lastRunEpochSecs = 9_990L,
                    lastNewPhotosCount = 1,
                    lastTotalPhotosCount = 9_111,
                ),
                nowEpochSecs = 10_000L,
            ),
        )
        assertEquals(
            "Last auto-fetch: 5m ago · +12 new photos",
            AutoFetchScheduler.formatStatusLine(
                AutoFetchStatus(lastRunEpochSecs = 9_700L, lastNewPhotosCount = 12),
                nowEpochSecs = 10_000L,
            ),
        )
        assertEquals(
            "Last auto-fetch: 2h ago · 0 new photos",
            AutoFetchScheduler.formatStatusLine(
                AutoFetchStatus(lastRunEpochSecs = 2_800L, lastNewPhotosCount = 0),
                nowEpochSecs = 10_000L,
            ),
        )
        assertEquals(
            "Last auto-fetch: 3d ago · +4 new photos (total 250)",
            AutoFetchScheduler.formatStatusLine(
                AutoFetchStatus(
                    lastRunEpochSecs = 1_000_000L - 3 * 86_400L,
                    lastNewPhotosCount = 4,
                    lastTotalPhotosCount = 250,
                ),
                nowEpochSecs = 1_000_000L,
            ),
        )

        val workerCandidates = listOf(
            File("src/main/java/com/chaff/app/worker/IncrementalScanWorker.kt"),
            File("app/src/main/java/com/chaff/app/worker/IncrementalScanWorker.kt"),
        )
        val workerSrc = workerCandidates.first { it.exists() }.readText()
        assertTrue(workerSrc.contains("KEY_LAST_RUN_EPOCH_SECS"))
        assertTrue(workerSrc.contains("KEY_LAST_NEW_PHOTOS_COUNT"))
        assertTrue(workerSrc.contains("KEY_LAST_TOTAL_PHOTOS_COUNT"))
        assertTrue(workerSrc.contains("KEY_LAST_RESULT_SUMMARY"))
        assertTrue(workerSrc.contains("enqueueImmediateTest"))
        assertTrue(workerSrc.contains("ScanForegroundService.publishSummary"))
        assertTrue(workerSrc.contains("statusFlow"))

        val mainCandidates = listOf(
            File("src/main/java/com/chaff/app/MainActivity.kt"),
            File("app/src/main/java/com/chaff/app/MainActivity.kt"),
        )
        val mainSrc = mainCandidates.first { it.exists() }.readText()
        assertTrue(mainSrc.contains("Test Now"))
        assertTrue(mainSrc.contains("enqueueImmediateTest"))
    }

    @Test
    fun fix_auto_fetch_live_status_flow_publish_summary_and_resume_delta_observer() {
        val status = AutoFetchStatus(
            lastRunEpochSecs = 1_800_000_000L,
            lastNewPhotosCount = 1,
            lastTotalPhotosCount = 9_111,
            lastResultSummary = "9111 scanned · 10 MB reclaimable",
        )
        AutoFetchScheduler.publishStatus(status)
        assertEquals(status, AutoFetchScheduler.statusFlow.value)

        // Reset clean state so tests remain isolated
        AutoFetchScheduler.publishStatus(AutoFetchStatus())

        val serviceCandidates = listOf(
            File("src/main/java/com/chaff/app/service/ScanForegroundService.kt"),
            File("app/src/main/java/com/chaff/app/service/ScanForegroundService.kt"),
        )
        val serviceSrc = serviceCandidates.first { it.exists() }.readText()
        assertTrue(
            "ScanForegroundService must expose publishSummary(summary)",
            serviceSrc.contains("fun publishSummary(summary: DashboardSummary)"),
        )

        val repoCandidates = listOf(
            File("src/main/java/com/chaff/app/data/GalleryRepository.kt"),
            File("app/src/main/java/com/chaff/app/data/GalleryRepository.kt"),
        )
        val repoSrc = repoCandidates.first { it.exists() }.readText()
        assertTrue(
            "GalleryRepository must provide delta-only checkForNewPhotosAndUpdate",
            repoSrc.contains("suspend fun checkForNewPhotosAndUpdate("),
        )
        assertTrue(
            "A zero-addition delta must still reconcile revoked media",
            repoSrc.contains("hasRevokedMedia("),
        )

        val mainCandidates = listOf(
            File("src/main/java/com/chaff/app/MainActivity.kt"),
            File("app/src/main/java/com/chaff/app/MainActivity.kt"),
        )
        val mainSrc = mainCandidates.first { it.exists() }.readText()
        assertTrue(
            "MainActivity must collect AutoFetchScheduler.statusFlow",
            mainSrc.contains("AutoFetchScheduler.statusFlow.collectAsState()"),
        )
        assertTrue(
            "MainActivity must register a MediaStore ContentObserver",
            mainSrc.contains("ContentObserver") &&
                mainSrc.contains("MediaStore.Images.Media.EXTERNAL_CONTENT_URI"),
        )
        assertTrue(
            "MainActivity must run delta check on Lifecycle.Event.ON_RESUME",
            mainSrc.contains("Lifecycle.Event.ON_RESUME") &&
                mainSrc.contains("checkForNewPhotosAndUpdate"),
        )
        assertTrue(
            "ContentObserver must debounce media change events (~1.5s)",
            mainSrc.contains("1_500L") || mainSrc.contains("1500L"),
        )

        val workerCandidates = listOf(
            File("src/main/java/com/chaff/app/worker/IncrementalScanWorker.kt"),
            File("app/src/main/java/com/chaff/app/worker/IncrementalScanWorker.kt"),
        )
        val workerSrc = workerCandidates.first { it.exists() }.readText()
        val testFnStart = workerSrc.indexOf("fun enqueueImmediateTest(")
        assertTrue("enqueueImmediateTest must exist", testFnStart >= 0)
        val testFnSnippet = workerSrc.substring(testFnStart, (testFnStart + 420).coerceAtMost(workerSrc.length))
        assertFalse(
            "Manual Test Now run must NOT require battery-not-low",
            testFnSnippet.contains("setRequiresBatteryNotLow"),
        )
    }

    @Test
    fun fix_poster_or_flyer_subgroup_wire_mapping() {
        val poster = SocialSubGroupFilter.fromWire("PosterOrFlyer")
        assertEquals(SocialSubGroupFilter.POSTER_OR_FLYER, poster)
        assertEquals("Posters & Flyers", poster.displayName)
    }

    @Test
    fun fix_duplicate_groups_parse_and_persist_roundtrip() {
        val sampleResponse = """
            {
              "ok": true,
              "data": {
                "run_id": "dup-compare-1",
                "trash_uris": [],
                "diet_paths": [],
                "actions": [],
                "items": [],
                "social_items": [],
                "burst_groups": [],
                "duplicate_groups": [
                  {
                    "group_id": "exact-9001",
                    "is_exact": true,
                    "winner": {
                      "media_id": "9001",
                      "protection_locks": ["CameraOriginalProtected"],
                      "path": "/storage/emulated/0/DCIM/Camera/PXL_1.jpg",
                      "folder_label": "Camera",
                      "width": 4000,
                      "height": 3000,
                      "byte_size": 3200000,
                      "content_uri": "content://media/external/images/media/9001",
                      "dhash_distance": 0,
                      "phash_distance": 0
                    },
                    "copies": [
                      {
                        "media_id": "9002",
                        "protection_locks": [],
                        "path": "/storage/emulated/0/WhatsApp Images/IMG-WA1.jpg",
                        "folder_label": "WhatsApp Images",
                        "width": 4000,
                        "height": 3000,
                        "byte_size": 3200000,
                        "content_uri": "content://media/external/images/media/9002",
                        "dhash_distance": 0,
                        "phash_distance": 0
                      }
                    ]
                  }
                ],
                "report": {
                  "scanned_files": 2,
                  "protected_items": 1,
                  "face_shielded_items": 0,
                  "exact_duplicates": 1,
                  "near_duplicates": 0,
                  "burst_rejects": 0,
                  "memes": 0,
                  "pocket_dark": 0,
                  "overexposed": 0,
                  "blurry": 0,
                  "expired_screenshots": 0,
                  "ghost_diet_candidates": 0,
                  "social_items": 0,
                  "total_planned_actions": 1,
                  "total_reclaimable_bytes": 3200000,
                  "warnings_count": 0
                },
                "warnings": []
              }
            }
        """.trimIndent()

        val parsed = ChaffContract.parseScanResponseJson(sampleResponse).getOrThrow()
        assertEquals(1, parsed.duplicateGroups.size)
        assertEquals(1, parsed.bucketCount(SmartBucket.DUPLICATES))
        assertEquals(3_200_000L, parsed.bucketBytes(SmartBucket.DUPLICATES))
        val grp = parsed.duplicateGroups.single()
        assertTrue(grp.isExact)
        assertEquals("Camera", grp.winner.folderLabel)
        assertEquals("4000×3000", grp.winner.resolutionLabel())
        assertEquals("WhatsApp Images", grp.copies.single().folderLabel)

        val tempDir = Files.createTempDirectory("chaff_dup_groups").toFile()
        try {
            val store = LastScanStore(File(tempDir, "chaff_last_scan.json"))
            store.save(parsed)
            val reloaded = store.load()
            assertEquals(parsed.duplicateGroups, reloaded?.duplicateGroups)
        } finally {
            tempDir.deleteRecursively()
        }
    }
}
