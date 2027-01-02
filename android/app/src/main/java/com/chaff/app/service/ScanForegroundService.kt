package com.chaff.app.service

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.SystemClock
import androidx.core.content.ContextCompat
import com.chaff.app.MainActivity
import com.chaff.app.R
import com.chaff.app.data.GalleryRepository
import com.chaff.app.model.ChaffContract
import com.chaff.app.model.DashboardSummary
import com.chaff.app.model.ScanOptions
import com.chaff.app.model.ScanProgressState
import com.chaff.app.model.ScreenshotTtlOption
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

data class ScanServiceUiState(
    val isScanning: Boolean = false,
    val progress: ScanProgressState? = null,
    val latestSummary: DashboardSummary? = null,
    val errorMessage: String? = null,
    val completedVersion: Long = 0L,
)

/**
 * Data-sync Foreground Service executing Chaff's chunked Rust-cached gallery scan so scanning
 * continues cleanly while the app is minimized or the screen is off (`REQ-AND-007`).
 */
class ScanForegroundService : Service() {
    private val serviceScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private lateinit var repository: GalleryRepository
    private lateinit var notificationManager: NotificationManager
    private var activeJob: Job? = null
    private var lastNotificationMs: Long = 0L

    override fun onCreate() {
        super.onCreate()
        repository = GalleryRepository.fromContext(this)
        notificationManager = getSystemService(NotificationManager::class.java)
        ensureNotificationChannels()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_CANCEL_SCAN -> {
                cancelActiveScan(startId)
                return START_NOT_STICKY
            }
            ACTION_START_SCAN, null -> {
                val options = extractScanOptions(intent)
                startScanIfIdle(options, startId)
                return START_NOT_STICKY
            }
            else -> return START_NOT_STICKY
        }
    }

    /**
     * Android 15+ (API 35+) `dataSync` foreground service time-limit handler (`REQ-AND-007`):
     * cancels work cleanly, flushes the Rust cache checkpoint, and exits without crashing.
     */
    override fun onTimeout(startId: Int, fgsType: Int) {
        activeJob?.cancel()
        activeJob = null
        repository.flushCacheCheckpointBlocking()
        _uiState.update {
            it.copy(
                isScanning = false,
                progress = null,
                errorMessage = "Background scan paused by Android time limit. Cached progress is saved — tap Rescan to finish.",
            )
        }
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf(startId)
    }

    override fun onDestroy() {
        activeJob?.cancel()
        serviceScope.cancel()
        super.onDestroy()
    }

    private fun startScanIfIdle(options: ScanOptions, startId: Int) {
        if (activeJob?.isActive == true) {
            return
        }

        val initialProgress = ScanProgressState()
        _uiState.update {
            it.copy(
                isScanning = true,
                progress = initialProgress,
                errorMessage = null,
            )
        }

        val initialNotif = buildProgressNotification(initialProgress)
        lastNotificationMs = SystemClock.elapsedRealtime()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(
                PROGRESS_NOTIFICATION_ID,
                initialNotif,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
            )
        } else {
            startForeground(PROGRESS_NOTIFICATION_ID, initialNotif)
        }

        activeJob = serviceScope.launch {
            try {
                val summary = repository.scanDeviceGalleryIncrementally(
                    options = options,
                    onProgress = { snapshot ->
                        _uiState.update {
                            it.copy(isScanning = true, progress = snapshot)
                        }
                        val now = SystemClock.elapsedRealtime()
                        if (now - lastNotificationMs >= NOTIFICATION_THROTTLE_MS) {
                            lastNotificationMs = now
                            notifyIfPermitted(
                                PROGRESS_NOTIFICATION_ID,
                                buildProgressNotification(snapshot),
                            )
                        }
                    },
                )
                _uiState.update {
                    it.copy(
                        isScanning = false,
                        progress = null,
                        latestSummary = summary,
                        errorMessage = null,
                        completedVersion = it.completedVersion + 1L,
                    )
                }
                stopForeground(STOP_FOREGROUND_REMOVE)
                notifyIfPermitted(
                    COMPLETE_NOTIFICATION_ID,
                    buildCompletionNotification(summary),
                )
            } catch (_: CancellationException) {
                repository.flushCacheCheckpointBlocking()
                _uiState.update {
                    it.copy(isScanning = false, progress = null)
                }
                stopForeground(STOP_FOREGROUND_REMOVE)
            } catch (err: Throwable) {
                repository.flushCacheCheckpointBlocking()
                _uiState.update {
                    it.copy(
                        isScanning = false,
                        progress = null,
                        errorMessage = err.message ?: "Unable to scan local gallery.",
                    )
                }
                stopForeground(STOP_FOREGROUND_REMOVE)
            } finally {
                activeJob = null
                stopSelf(startId)
            }
        }
    }

    private fun cancelActiveScan(startId: Int) {
        activeJob?.cancel()
        activeJob = null
        repository.flushCacheCheckpointBlocking()
        _uiState.update {
            it.copy(isScanning = false, progress = null)
        }
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf(startId)
    }

    private fun ensureNotificationChannels() {
        val progressChannel = NotificationChannel(
            CHANNEL_PROGRESS_ID,
            "Gallery Scan Progress",
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = "Shows live on-device photo scan progress with a Cancel button."
            setShowBadge(false)
        }
        val completeChannel = NotificationChannel(
            CHANNEL_COMPLETE_ID,
            "Gallery Scan Complete",
            NotificationManager.IMPORTANCE_DEFAULT,
        ).apply {
            description = "Notifies when an offline gallery scan finishes."
        }
        notificationManager.createNotificationChannel(progressChannel)
        notificationManager.createNotificationChannel(completeChannel)
    }

    private fun buildProgressNotification(progress: ScanProgressState): Notification {
        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val openPending = PendingIntent.getActivity(
            this,
            0,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val cancelIntent = Intent(this, ScanForegroundService::class.java).apply {
            action = ACTION_CANCEL_SCAN
        }
        val cancelPending = PendingIntent.getService(
            this,
            1,
            cancelIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val title = progress.stage.label
        val text = if (progress.totalPhotos > 0) {
            "Scanned ${progress.processedPhotos} / ${progress.totalPhotos} photos"
        } else {
            "Preparing offline gallery scan..."
        }

        val cancelAction = Notification.Action.Builder(
            null,
            "Cancel",
            cancelPending,
        ).build()

        return Notification.Builder(this, CHANNEL_PROGRESS_ID)
            .setSmallIcon(R.mipmap.ic_launcher)
            .setContentTitle(title)
            .setContentText(text)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(openPending)
            .setProgress(100, progress.percentInt, progress.totalPhotos <= 0)
            .addAction(cancelAction)
            .build()
    }

    private fun buildCompletionNotification(summary: DashboardSummary): Notification {
        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val openPending = PendingIntent.getActivity(
            this,
            2,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val text = "${summary.scannedFiles} photos scanned · ${
            ChaffContract.formatBytes(summary.totalReclaimableBytes)
        } reclaimable"

        return Notification.Builder(this, CHANNEL_COMPLETE_ID)
            .setSmallIcon(R.mipmap.ic_launcher)
            .setContentTitle("Chaff scan complete")
            .setContentText(text)
            .setAutoCancel(true)
            .setContentIntent(openPending)
            .build()
    }

    private fun notifyIfPermitted(id: Int, notification: Notification) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            return
        }
        notificationManager.notify(id, notification)
    }

    private fun extractScanOptions(intent: Intent?): ScanOptions {
        if (intent == null) return ScanOptions()
        val ttlName = intent.getStringExtra(EXTRA_SCREENSHOT_TTL)
        val ttl = ScreenshotTtlOption.entries.firstOrNull { it.name == ttlName }
            ?: ScreenshotTtlOption.HOURS_24
        return ScanOptions(
            faceShieldEnabled = intent.getBooleanExtra(EXTRA_FACE_SHIELD, true),
            memeThreshold = intent.getIntExtra(EXTRA_MEME_THRESHOLD, 70).coerceIn(0, 100),
            screenshotTtl = ttl,
            enableGhostDiet = intent.getBooleanExtra(EXTRA_ENABLE_GHOST_DIET, true),
        )
    }

    companion object {
        const val ACTION_START_SCAN = "com.chaff.app.action.START_SCAN"
        const val ACTION_CANCEL_SCAN = "com.chaff.app.action.CANCEL_SCAN"
        const val EXTRA_FACE_SHIELD = "extra_face_shield"
        const val EXTRA_MEME_THRESHOLD = "extra_meme_threshold"
        const val EXTRA_SCREENSHOT_TTL = "extra_screenshot_ttl"
        const val EXTRA_ENABLE_GHOST_DIET = "extra_enable_ghost_diet"

        private const val CHANNEL_PROGRESS_ID = "chaff_scan_progress"
        private const val CHANNEL_COMPLETE_ID = "chaff_scan_complete"
        private const val PROGRESS_NOTIFICATION_ID = 1001
        private const val COMPLETE_NOTIFICATION_ID = 1002
        private const val NOTIFICATION_THROTTLE_MS = 350L

        private val _uiState = MutableStateFlow(ScanServiceUiState())
        val uiState: StateFlow<ScanServiceUiState> = _uiState.asStateFlow()

        fun startScan(context: Context, options: ScanOptions) {
            val intent = Intent(context, ScanForegroundService::class.java).apply {
                action = ACTION_START_SCAN
                putExtra(EXTRA_FACE_SHIELD, options.faceShieldEnabled)
                putExtra(EXTRA_MEME_THRESHOLD, options.memeThreshold)
                putExtra(EXTRA_SCREENSHOT_TTL, options.screenshotTtl.name)
                putExtra(EXTRA_ENABLE_GHOST_DIET, options.enableGhostDiet)
            }
            ContextCompat.startForegroundService(context, intent)
        }

        fun cancelScan(context: Context) {
            val intent = Intent(context, ScanForegroundService::class.java).apply {
                action = ACTION_CANCEL_SCAN
            }
            runCatching { context.startService(intent) }
        }

        fun publishSummary(summary: DashboardSummary) {
            _uiState.update {
                it.copy(
                    latestSummary = summary,
                    completedVersion = it.completedVersion + 1L,
                )
            }
        }
    }
}
