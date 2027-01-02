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
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import com.chaff.app.MainActivity
import com.chaff.app.R
import com.chaff.app.data.GalleryRepository
import com.chaff.app.model.ChaffContract
import com.chaff.app.model.ScanOptions
import com.chaff.app.model.ScreenshotTtlOption
import com.chaff.app.service.ScanForegroundService
import java.time.Duration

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
        if (!AutoFetchScheduler.isEnabled(ctx)) {
            return Result.success()
        }
        if (!hasReadMediaPermission(ctx)) {
            return Result.success()
        }
        if (ScanForegroundService.uiState.value.isScanning) {
            AutoFetchScheduler.scheduleNext(ctx)
            return Result.success()
        }

        val repository = GalleryRepository.fromContext(ctx)
        val previousBytes = repository.loadLastScan()?.totalReclaimableBytes ?: 0L
        val options = AutoFetchScheduler.loadScanOptions(ctx)

        return try {
            val updated = repository.scanDeviceGalleryIncrementally(
                options = options,
                onProgress = {},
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
            Result.success()
        } catch (_: Throwable) {
            repository.flushCacheCheckpointBlocking()
            Result.retry()
        } finally {
            if (AutoFetchScheduler.isEnabled(ctx)) {
                AutoFetchScheduler.scheduleNext(ctx)
            }
        }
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

object AutoFetchScheduler {
    const val UNIQUE_WORK_NAME = "chaff_auto_fetch_new_photos"
    const val DEFAULT_THRESHOLD_MB = 50L
    val THRESHOLD_OPTIONS_MB = listOf(25L, 50L, 100L)

    private const val PREFS_NAME = "chaff_auto_fetch_prefs"
    private const val KEY_ENABLED = "auto_fetch_enabled"
    private const val KEY_THRESHOLD_MB = "auto_fetch_notify_threshold_mb"
    private const val KEY_FACE_SHIELD = "opt_face_shield"
    private const val KEY_MEME_THRESHOLD = "opt_meme_threshold"
    private const val KEY_SCREENSHOT_TTL = "opt_screenshot_ttl"
    private const val KEY_GHOST_DIET = "opt_ghost_diet"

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

    fun scheduleNext(context: Context) {
        val request = OneTimeWorkRequestBuilder<IncrementalScanWorker>()
            .setConstraints(buildConstraints())
            .build()
        WorkManager.getInstance(context).enqueueUniqueWork(
            UNIQUE_WORK_NAME,
            ExistingWorkPolicy.REPLACE,
            request,
        )
    }

    fun cancel(context: Context) {
        WorkManager.getInstance(context).cancelUniqueWork(UNIQUE_WORK_NAME)
    }
}
