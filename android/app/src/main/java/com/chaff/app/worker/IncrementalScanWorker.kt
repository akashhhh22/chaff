package com.chaff.app.worker

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.provider.MediaStore
import androidx.core.content.ContextCompat
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.ExistingWorkPolicy
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.ListenableWorker.Result as WorkResult
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import androidx.work.workDataOf
import com.chaff.app.MainActivity
import com.chaff.app.R
import com.chaff.app.data.GalleryRepository
import com.chaff.app.model.ChaffContract
import com.chaff.app.model.ScanOptions
import com.chaff.app.model.ScreenshotTtlOption
import com.chaff.app.service.ScanForegroundService
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.text.NumberFormat
import java.time.Duration
import java.util.Locale

internal suspend fun runAutoFetch(
    work: suspend () -> Unit,
    onError: (Exception) -> Unit,
    rearm: () -> Unit,
): WorkResult = try {
    work()
    rearm()
    WorkResult.success()
} catch (ce: CancellationException) {
    throw ce
} catch (err: Exception) {
    onError(err)
    WorkResult.retry()
}

/**
 * Opt-in background worker triggered by `MediaStore` content URI changes when battery is not low.
 * Ingests ONLY newly added/modified photos via Rust `nativeDiffCache`, updates `chaff_last_scan.json`,
 * never deletes anything automatically, and optionally notifies when new clutter meets the threshold
 * (`REQ-AND-008`).
 */
class IncrementalScanWorker(
    appContext: Context,
    params: WorkerParameters,
) : CoroutineWorker(appContext, params) {

    override suspend fun doWork(): Result {
        val ctx = applicationContext
        val isManualTest = inputData.getBoolean(AutoFetchScheduler.KEY_IS_MANUAL_TEST, false)
        if (!isManualTest && !AutoFetchScheduler.isEnabled(ctx)) {
            return Result.success()
        }
        if (!hasReadMediaPermission(ctx)) {
            AutoFetchScheduler.recordRun(
                context = ctx,
                runEpochSecs = System.currentTimeMillis() / 1000L,
                newPhotosCount = 0,
                summary = "Skipped: photo permission not granted",
            )
            return Result.success()
        }
        var ingestedNewCount = 0
        return runAutoFetch(
            work = {
                val repository = GalleryRepository.fromContext(ctx)
                val previousBytes = repository.loadLastScan()?.totalReclaimableBytes ?: 0L
                val options = AutoFetchScheduler.loadScanOptions(ctx)
                val updated = repository.scanDeviceGalleryIncrementally(
                    options = options,
                    onProgress = {},
                    onSummary = { ScanForegroundService.publishSummary(it) },
                    onIngestedCount = { ingestedNewCount = it },
                )
                val nowSecs = System.currentTimeMillis() / 1000L
                AutoFetchScheduler.recordRun(
                    context = ctx,
                    runEpochSecs = nowSecs,
                    newPhotosCount = ingestedNewCount,
                    totalPhotosCount = updated.scannedFiles,
                    summary = "${updated.scannedFiles} scanned · ${
                        ChaffContract.formatBytes(updated.totalReclaimableBytes)
                    } reclaimable",
                )
                val thresholdMb = AutoFetchScheduler.getNotifyThresholdMb(ctx)
                if (AutoFetchScheduler.shouldNotifyNewClutter(
                        previousBytes = previousBytes,
                        currentBytes = updated.totalReclaimableBytes,
                        thresholdMb = thresholdMb,
                    )
                ) {
                    val deltaBytes = (updated.totalReclaimableBytes - previousBytes).coerceAtLeast(0L)
                    postQuietClutterNotification(ctx, deltaBytes, updated.totalReclaimableBytes)
                }
            },
            onError = { err ->
                AutoFetchScheduler.recordRun(
                    context = ctx,
                    runEpochSecs = System.currentTimeMillis() / 1000L,
                    newPhotosCount = ingestedNewCount,
                    summary = err.message ?: "Auto-fetch failed",
                )
            },
            rearm = {
                if (!isManualTest && AutoFetchScheduler.isEnabled(ctx)) {
                    AutoFetchScheduler.scheduleNext(ctx, afterSuccess = true)
                }
            },
        )
    }

    private fun hasReadMediaPermission(context: Context): Boolean {
        val primary = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            Manifest.permission.READ_MEDIA_IMAGES
        } else {
            Manifest.permission.READ_EXTERNAL_STORAGE
        }
        if (ContextCompat.checkSelfPermission(context, primary) == PackageManager.PERMISSION_GRANTED) {
            return true
        }
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE &&
            ContextCompat.checkSelfPermission(
                context,
                Manifest.permission.READ_MEDIA_VISUAL_USER_SELECTED,
            ) == PackageManager.PERMISSION_GRANTED
    }

    private fun postQuietClutterNotification(
        context: Context,
        deltaBytes: Long,
        totalBytes: Long,
    ) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            return
        }

        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        val channel = NotificationChannel(
            CHANNEL_AUTO_FETCH_ID,
            "Auto-Fetch New Clutter",
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = "Quiet summary when newly added photos cross your clutter threshold."
            setShowBadge(false)
        }
        manager.createNotificationChannel(channel)

        val openIntent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val openPending = PendingIntent.getActivity(
            context,
            3,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val notif = Notification.Builder(context, CHANNEL_AUTO_FETCH_ID)
            .setSmallIcon(R.mipmap.ic_launcher)
            .setContentTitle("New clutter ready to review")
            .setContentText(
                "${ChaffContract.formatBytes(deltaBytes)} new · ${
                    ChaffContract.formatBytes(totalBytes)
                } total reclaimable",
            )
            .setAutoCancel(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(openPending)
            .build()

        manager.notify(AUTO_FETCH_NOTIFICATION_ID, notif)
    }

    companion object {
        private const val CHANNEL_AUTO_FETCH_ID = "chaff_auto_fetch_summary"
        private const val AUTO_FETCH_NOTIFICATION_ID = 1003
    }
}

data class AutoFetchStatus(
    val lastRunEpochSecs: Long = 0L,
    val lastNewPhotosCount: Int = 0,
    val lastTotalPhotosCount: Int = 0,
    val lastResultSummary: String = "",
)

object AutoFetchScheduler {
    const val UNIQUE_WORK_NAME = "chaff_auto_fetch_new_photos"
    const val TEST_WORK_NAME = "chaff_auto_fetch_new_photos_test"
    const val KEY_IS_MANUAL_TEST = "is_manual_test"
    const val DEFAULT_THRESHOLD_MB = 50L
    val THRESHOLD_OPTIONS_MB = listOf(25L, 50L, 100L)

    private const val PREFS_NAME = "chaff_auto_fetch_prefs"
    private const val KEY_ENABLED = "auto_fetch_enabled"
    private const val KEY_THRESHOLD_MB = "auto_fetch_notify_threshold_mb"
    private const val KEY_LAST_RUN_EPOCH_SECS = "auto_fetch_last_run_epoch_secs"
    private const val KEY_LAST_NEW_PHOTOS_COUNT = "auto_fetch_last_new_photos_count"
    private const val KEY_LAST_TOTAL_PHOTOS_COUNT = "auto_fetch_last_total_photos_count"
    private const val KEY_LAST_RESULT_SUMMARY = "auto_fetch_last_result_summary"
    private const val KEY_FACE_SHIELD = "opt_face_shield"
    private const val KEY_MEME_THRESHOLD = "opt_meme_threshold"
    private const val KEY_SCREENSHOT_TTL = "opt_screenshot_ttl"
    private const val KEY_GHOST_DIET = "opt_ghost_diet"

    private val _statusFlow = MutableStateFlow(AutoFetchStatus())
    val statusFlow: StateFlow<AutoFetchStatus> = _statusFlow.asStateFlow()

    internal fun publishStatus(status: AutoFetchStatus) {
        _statusFlow.value = status
    }

    fun syncStatus(context: Context): AutoFetchStatus {
        val loaded = loadStatus(context)
        publishStatus(loaded)
        return loaded
    }

    fun formatStatusLine(
        status: AutoFetchStatus,
        nowEpochSecs: Long = System.currentTimeMillis() / 1000L,
    ): String {
        if (status.lastRunEpochSecs <= 0L) return "Not run yet"
        val elapsed = (nowEpochSecs - status.lastRunEpochSecs).coerceAtLeast(0L)
        val relative = when {
            elapsed < 60L -> "just now"
            elapsed < 3_600L -> "${elapsed / 60L}m ago"
            elapsed < 86_400L -> "${elapsed / 3_600L}h ago"
            else -> "${elapsed / 86_400L}d ago"
        }
        val numFmt = NumberFormat.getIntegerInstance(Locale.US)
        val deltaText = if (status.lastNewPhotosCount > 0) {
            val noun = if (status.lastNewPhotosCount == 1) "photo" else "photos"
            "+${numFmt.format(status.lastNewPhotosCount)} new $noun"
        } else {
            "0 new photos"
        }
        val totalSuffix = if (status.lastTotalPhotosCount > 0) {
            " (total ${numFmt.format(status.lastTotalPhotosCount)})"
        } else {
            ""
        }
        return "Last auto-fetch: $relative · $deltaText$totalSuffix"
    }

    fun recordRun(
        context: Context,
        runEpochSecs: Long,
        newPhotosCount: Int,
        summary: String,
        totalPhotosCount: Int = 0,
    ) {
        val safeNew = newPhotosCount.coerceAtLeast(0)
        val safeTotal = totalPhotosCount.coerceAtLeast(0)
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putLong(KEY_LAST_RUN_EPOCH_SECS, runEpochSecs)
            .putInt(KEY_LAST_NEW_PHOTOS_COUNT, safeNew)
            .putInt(KEY_LAST_TOTAL_PHOTOS_COUNT, safeTotal)
            .putString(KEY_LAST_RESULT_SUMMARY, summary)
            .apply()
        publishStatus(
            AutoFetchStatus(
                lastRunEpochSecs = runEpochSecs,
                lastNewPhotosCount = safeNew,
                lastTotalPhotosCount = safeTotal,
                lastResultSummary = summary,
            ),
        )
    }

    fun loadStatus(context: Context): AutoFetchStatus {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        return AutoFetchStatus(
            lastRunEpochSecs = prefs.getLong(KEY_LAST_RUN_EPOCH_SECS, 0L),
            lastNewPhotosCount = prefs.getInt(KEY_LAST_NEW_PHOTOS_COUNT, 0),
            lastTotalPhotosCount = prefs.getInt(KEY_LAST_TOTAL_PHOTOS_COUNT, 0),
            lastResultSummary = prefs.getString(KEY_LAST_RESULT_SUMMARY, "").orEmpty(),
        )
    }

    fun enqueueImmediateTest(context: Context) {
        val request = OneTimeWorkRequestBuilder<IncrementalScanWorker>()
            .setConstraints(Constraints.NONE)
            .setInputData(workDataOf(KEY_IS_MANUAL_TEST to true))
            .build()
        WorkManager.getInstance(context).enqueueUniqueWork(
            TEST_WORK_NAME,
            ExistingWorkPolicy.REPLACE,
            request,
        )
    }

    fun shouldNotifyNewClutter(
        previousBytes: Long,
        currentBytes: Long,
        thresholdMb: Long,
    ): Boolean {
        if (thresholdMb <= 0L) return false
        val delta = currentBytes - previousBytes
        val thresholdBytes = thresholdMb * 1024L * 1024L
        return delta >= thresholdBytes
    }

    fun buildConstraints(): Constraints =
        Constraints.Builder()
            .addContentUriTrigger(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, true)
            .setTriggerContentUpdateDelay(Duration.ofSeconds(15))
            .setTriggerContentMaxDelay(Duration.ofMinutes(2))
            .setRequiresBatteryNotLow(true)
            .build()

    fun isEnabled(context: Context): Boolean =
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getBoolean(KEY_ENABLED, false)

    fun setEnabled(context: Context, enabled: Boolean) {
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putBoolean(KEY_ENABLED, enabled)
            .apply()
        if (enabled) {
            scheduleNext(context)
        } else {
            cancel(context)
        }
    }

    fun getNotifyThresholdMb(context: Context): Long =
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getLong(KEY_THRESHOLD_MB, DEFAULT_THRESHOLD_MB)
            .coerceAtLeast(1L)

    fun setNotifyThresholdMb(context: Context, mb: Long) {
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putLong(KEY_THRESHOLD_MB, mb.coerceAtLeast(1L))
            .apply()
    }

    fun saveScanOptions(context: Context, options: ScanOptions) {
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putBoolean(KEY_FACE_SHIELD, options.faceShieldEnabled)
            .putInt(KEY_MEME_THRESHOLD, options.memeThreshold.coerceIn(0, 100))
            .putString(KEY_SCREENSHOT_TTL, options.screenshotTtl.name)
            .putBoolean(KEY_GHOST_DIET, options.enableGhostDiet)
            .apply()
    }

    fun loadScanOptions(context: Context): ScanOptions {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val ttlName = prefs.getString(KEY_SCREENSHOT_TTL, ScreenshotTtlOption.HOURS_24.name)
        val ttl = ScreenshotTtlOption.entries.firstOrNull { it.name == ttlName }
            ?: ScreenshotTtlOption.HOURS_24
        return ScanOptions(
            faceShieldEnabled = prefs.getBoolean(KEY_FACE_SHIELD, true),
            memeThreshold = prefs.getInt(KEY_MEME_THRESHOLD, 70).coerceIn(0, 100),
            screenshotTtl = ttl,
            enableGhostDiet = prefs.getBoolean(KEY_GHOST_DIET, true),
        )
    }

    fun scheduleNext(context: Context, afterSuccess: Boolean = false) {
        val request = OneTimeWorkRequestBuilder<IncrementalScanWorker>()
            .setConstraints(buildConstraints())
            .build()
        WorkManager.getInstance(context).enqueueUniqueWork(
            UNIQUE_WORK_NAME,
            if (afterSuccess) ExistingWorkPolicy.APPEND_OR_REPLACE else ExistingWorkPolicy.KEEP,
            request,
        )
    }

    fun cancel(context: Context) {
        WorkManager.getInstance(context).cancelUniqueWork(UNIQUE_WORK_NAME)
    }
}
