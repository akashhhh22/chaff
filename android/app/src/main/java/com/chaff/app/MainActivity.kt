package com.chaff.app

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.database.ContentObserver
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.IntentSenderRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Slider
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.work.WorkInfo
import androidx.work.WorkManager
import com.chaff.app.data.GalleryRepository
import com.chaff.app.model.ActionCandidate
import com.chaff.app.model.BurstFrameCandidate
import com.chaff.app.model.BurstGroupCandidate
import com.chaff.app.model.ChaffContract
import com.chaff.app.model.DashboardSummary
import com.chaff.app.model.DuplicateFrameCandidate
import com.chaff.app.model.DuplicateGroupCandidate
import com.chaff.app.model.ScanOptions
import com.chaff.app.model.ScanProgressState
import com.chaff.app.model.ScreenshotTtlOption
import com.chaff.app.model.SmartBucket
import com.chaff.app.model.SocialAppFilter
import com.chaff.app.model.SocialCandidate
import com.chaff.app.model.SocialSubGroupFilter
import com.chaff.app.service.ScanForegroundService
import com.chaff.app.ui.ChaffIcons
import com.chaff.app.ui.ChaffTheme
import com.chaff.app.worker.AutoFetchScheduler
import com.chaff.app.worker.AutoFetchStatus
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlin.math.roundToInt

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val repository = GalleryRepository.fromContext(this)
        setContent {
            ChaffTheme {
                ChaffRootApp(repository = repository)
            }
        }
    }
}

private fun requiredMediaPermission(): String =
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        Manifest.permission.READ_MEDIA_IMAGES
    } else {
        Manifest.permission.READ_EXTERNAL_STORAGE
    }

private fun hasGalleryPermission(context: Context): Boolean {
    if (ContextCompat.checkSelfPermission(context, requiredMediaPermission()) ==
        PackageManager.PERMISSION_GRANTED
    ) {
        return true
    }
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
        return ContextCompat.checkSelfPermission(
            context,
            Manifest.permission.READ_MEDIA_VISUAL_USER_SELECTED,
        ) == PackageManager.PERMISSION_GRANTED
    }
    return false
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ChaffRootApp(repository: GalleryRepository) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val snackbarHostState = remember { SnackbarHostState() }

    val serviceState by ScanForegroundService.uiState.collectAsState()
    val isScanning = serviceState.isScanning
    val scanProgress = serviceState.progress

    var permissionGranted by remember { mutableStateOf(hasGalleryPermission(context)) }
    var engineVersion by remember { mutableStateOf("0.1.0") }
    var options by remember { mutableStateOf(AutoFetchScheduler.loadScanOptions(context)) }
    var autoFetchEnabled by remember { mutableStateOf(AutoFetchScheduler.isEnabled(context)) }
    var autoFetchThresholdMb by remember {
        mutableStateOf(AutoFetchScheduler.getNotifyThresholdMb(context))
    }
    val autoFetchStatus by AutoFetchScheduler.statusFlow.collectAsState()
    val lifecycleOwner = LocalLifecycleOwner.current
    val latestOptions by rememberUpdatedState(options)
    var isApplyingAction by remember { mutableStateOf(false) }
    var summary by remember { mutableStateOf<DashboardSummary?>(null) }
    var lastAppliedCompletion by remember { mutableStateOf(0L) }
    var pendingScanOptions by remember { mutableStateOf<ScanOptions?>(null) }
    var showBatteryTip by remember {
        mutableStateOf(Build.MANUFACTURER.equals("samsung", ignoreCase = true))
    }

    val errorMessage = serviceState.errorMessage

    var activeBucket by remember { mutableStateOf<SmartBucket?>(null) }
    var selectedUris by remember { mutableStateOf<Set<String>>(emptySet()) }
    var burstWinnerOverrides by remember { mutableStateOf<Map<String, String>>(emptyMap()) }
    var pendingTrashUris by remember { mutableStateOf<List<Pair<String, Long>>>(emptyList()) }
    var pendingDietGeneration by remember { mutableStateOf(-1L) }
    var pendingDietCandidates by remember { mutableStateOf<List<ActionCandidate>>(emptyList()) }

    LaunchedEffect(Unit) {
        AutoFetchScheduler.syncStatus(context)
        engineVersion = repository.loadEngineVersion()
        val liveSummary = serviceState.latestSummary
        if (liveSummary != null) {
            summary = liveSummary
            lastAppliedCompletion = serviceState.completedVersion
        } else {
            val restored = repository.loadLastScan()
            if (restored != null && summary == null) {
                summary = restored
            }
        }
    }

    LaunchedEffect(serviceState.completedVersion) {
        val nextSummary = serviceState.latestSummary
        if (serviceState.completedVersion > lastAppliedCompletion && nextSummary != null) {
            summary = nextSummary
            selectedUris = emptySet()
            activeBucket = null
            burstWinnerOverrides = emptyMap()
            lastAppliedCompletion = serviceState.completedVersion
        }
    }

    val testWorkInfos by remember(context) {
        WorkManager.getInstance(context)
            .getWorkInfosForUniqueWorkFlow(AutoFetchScheduler.TEST_WORK_NAME)
    }.collectAsState(initial = emptyList())

    val isTestRunning = testWorkInfos.any {
        it.state == WorkInfo.State.ENQUEUED || it.state == WorkInfo.State.RUNNING
    }

    LaunchedEffect(testWorkInfos) {
        val latest = testWorkInfos.firstOrNull() ?: return@LaunchedEffect
        if (latest.state.isFinished) {
            AutoFetchScheduler.syncStatus(context)
        }
    }

    fun runForegroundDeltaCheck() {
        if (!autoFetchEnabled || !hasGalleryPermission(context)) return
        if (ScanForegroundService.uiState.value.isScanning) return
        scope.launch {
            try {
                val delta = repository.checkForNewPhotosAndUpdate(latestOptions) {
                    ScanForegroundService.publishSummary(it)
                } ?: return@launch
                val updated = delta.summary
                if (delta.newPhotosCount > 0 && updated != null) {
                    AutoFetchScheduler.recordRun(
                        context = context,
                        runEpochSecs = System.currentTimeMillis() / 1000L,
                        newPhotosCount = delta.newPhotosCount,
                        totalPhotosCount = delta.totalPhotosCount,
                        summary = "${updated.scannedFiles} scanned · ${
                            ChaffContract.formatBytes(updated.totalReclaimableBytes)
                        } reclaimable",
                    )
                }
            } catch (ce: CancellationException) {
                throw ce
            } catch (_: Throwable) {
                // Keep foreground UI responsive; WorkManager or manual Scan can retry.
            }
        }
    }

    DisposableEffect(lifecycleOwner, autoFetchEnabled, permissionGranted) {
        var debounceJob: Job? = null
        val lifecycleObserver = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) {
                val grantedNow = hasGalleryPermission(context)
                permissionGranted = grantedNow
                if (autoFetchEnabled && grantedNow) {
                    AutoFetchScheduler.scheduleNext(context)
                    runForegroundDeltaCheck()
                }
            }
        }
        lifecycleOwner.lifecycle.addObserver(lifecycleObserver)

        val contentObserver = if (autoFetchEnabled && permissionGranted) {
            object : ContentObserver(Handler(Looper.getMainLooper())) {
                override fun onChange(selfChange: Boolean, uri: Uri?) {
                    debounceJob?.cancel()
                    debounceJob = scope.launch {
                        delay(1_500L)
                        runForegroundDeltaCheck()
                    }
                }
            }.also { observer ->
                runCatching {
                    context.contentResolver.registerContentObserver(
                        MediaStore.Images.Media.EXTERNAL_CONTENT_URI,
                        true,
                        observer,
                    )
                }
            }
        } else {
            null
        }

        onDispose {
            debounceJob?.cancel()
            lifecycleOwner.lifecycle.removeObserver(lifecycleObserver)
            if (contentObserver != null) {
                runCatching {
                    context.contentResolver.unregisterContentObserver(contentObserver)
                }
            }
        }
    }

    val notificationPermissionLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission(),
    ) { _ ->
        val pending = pendingScanOptions ?: options
        pendingScanOptions = null
        ScanForegroundService.startScan(context, pending)
    }

    fun triggerGalleryScan(currentOptions: ScanOptions = options) {
        if (isScanning) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            pendingScanOptions = currentOptions
            notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
            return
        }
        ScanForegroundService.startScan(context, currentOptions)
    }

    fun cancelActiveScan() {
        ScanForegroundService.cancelScan(context)
    }

    val permissionLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission(),
    ) { granted ->
        permissionGranted = granted || hasGalleryPermission(context)
        if (permissionGranted) {
            if (autoFetchEnabled) AutoFetchScheduler.scheduleNext(context)
            triggerGalleryScan()
        } else {
            scope.launch {
                snackbarHostState.showSnackbar(
                    "Photo permission is needed to scan local gallery items on-device.",
                )
            }
        }
    }

    val trashIntentLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.StartIntentSenderForResult(),
    ) { result ->
        val moved = pendingTrashUris
        pendingTrashUris = emptyList()
        isApplyingAction = false
        if (result.resultCode == Activity.RESULT_OK && moved.isNotEmpty()) {
            val movedUris = moved.map { it.first }.toSet()
            val reclaimed = moved.sumOf { it.second }
            scope.launch(start = CoroutineStart.UNDISPATCHED) {
                repository.updateAfterAction(
                    current = { ScanForegroundService.uiState.value.latestSummary ?: summary },
                    publish = { updatedSummary -> ScanForegroundService.publishSummary(updatedSummary) },
                    transform = { prev ->
                        val removedPlanBytes = prev.byBucket.values
                            .flatten()
                            .filter { it.contentUri in movedUris }
                            .sumOf { it.reclaimableBytes }
                        val updatedMap = prev.byBucket.mapValues { (_, list) ->
                            list.filterNot { it.contentUri in movedUris }
                        }
                        val updatedSocial = prev.socialItems.filterNot { it.contentUri in movedUris }
                        val updatedBursts = prev.burstGroups.mapNotNull { group ->
                            val remaining = group.frames.filterNot { it.contentUri in movedUris }
                            if (remaining.size < 2) {
                                null
                            } else {
                                group.copy(frames = remaining)
                            }
                        }
                        val updatedDups = prev.duplicateGroups.mapNotNull { group ->
                            val remainingCopies = group.copies.filterNot { it.contentUri in movedUris }
                            if (group.winner.contentUri in movedUris || remainingCopies.isEmpty()) {
                                null
                            } else {
                                group.copy(copies = remainingCopies)
                            }
                        }
                        prev.copy(
                            totalReclaimableBytes = (prev.totalReclaimableBytes - removedPlanBytes).coerceAtLeast(0L),
                            byBucket = updatedMap,
                            socialItems = updatedSocial,
                            burstGroups = updatedBursts,
                            duplicateGroups = updatedDups,
                        )
                    },
                )
            }
            activeBucket = null
            selectedUris = emptySet()
            scope.launch {
                snackbarHostState.showSnackbar(
                    "Moved ${moved.size} items (${ChaffContract.formatBytes(reclaimed)}) to Android 30-day Trash.",
                )
            }
        }
    }

    val dietWriteIntentLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.StartIntentSenderForResult(),
    ) { result ->
        val currentDiet = summary?.byBucket?.get(SmartBucket.GHOST_DIET).orEmpty().toSet()
        val targets = pendingDietCandidates.filter {
            pendingDietGeneration == ScanForegroundService.uiState.value.completedVersion &&
                it.canShrink && it in currentDiet
        }
        pendingDietCandidates = emptyList()
        if (result.resultCode == Activity.RESULT_OK && targets.isNotEmpty()) {
            scope.launch {
                val shrinkRes = repository.shrinkSelectedCandidates(targets)
                isApplyingAction = false
                activeBucket = null
                selectedUris = emptySet()
                shrinkRes.onSuccess { outcome ->
                    val targetUris = targets.map { it.contentUri }.toSet()
                    repository.updateAfterAction(
                        current = { ScanForegroundService.uiState.value.latestSummary ?: summary },
                        publish = { updatedSummary -> ScanForegroundService.publishSummary(updatedSummary) },
                        transform = { prev ->
                            val removed = prev.byBucket[SmartBucket.GHOST_DIET].orEmpty()
                                .filter { it.contentUri in targetUris }
                                .sumOf { it.reclaimableBytes }
                            prev.copy(
                                totalReclaimableBytes = (prev.totalReclaimableBytes - removed).coerceAtLeast(0L),
                                byBucket = prev.byBucket.mapValues { (bucket, list) ->
                                    if (bucket.isGhostDiet) list.filterNot { it.contentUri in targetUris }
                                    else list
                                },
                            )
                        },
                    )
                    snackbarHostState.showSnackbar(
                        "Ghost Diet compacted ${outcome.shrunkCount} photos, saving ${
                            ChaffContract.formatBytes(outcome.totalSavedBytes)
                        }.",
                    )
                    triggerGalleryScan()
                }.onFailure { err ->
                    snackbarHostState.showSnackbar(
                        err.message ?: "Ghost Diet could not compact selected items.",
                    )
                }
            }
        } else {
            isApplyingAction = false
        }
    }

    Scaffold(
        snackbarHost = { SnackbarHost(hostState = snackbarHostState) },
        containerColor = MaterialTheme.colorScheme.background,
    ) { innerPadding ->
        if (!permissionGranted) {
            ProminentDisclosureScreen(
                engineVersion = engineVersion,
                modifier = Modifier
                    .fillMaxSize()
                    .padding(innerPadding),
                onGrantClick = {
                    permissionLauncher.launch(requiredMediaPermission())
                },
            )
        } else {
            DashboardScreen(
                engineVersion = engineVersion,
                options = options,
                autoFetchEnabled = autoFetchEnabled,
                autoFetchThresholdMb = autoFetchThresholdMb,
                autoFetchStatus = autoFetchStatus,
                isAutoFetchTestRunning = isTestRunning,
                summary = summary,
                isScanning = isScanning,
                scanProgress = scanProgress,
                errorMessage = errorMessage,
                showBatteryTip = showBatteryTip,
                modifier = Modifier
                    .fillMaxSize()
                    .padding(innerPadding),
                onOptionsChange = { updated ->
                    options = updated
                    AutoFetchScheduler.saveScanOptions(context, updated)
                },
                onAutoFetchChange = { enabled ->
                    autoFetchEnabled = enabled
                    AutoFetchScheduler.saveScanOptions(context, options)
                    AutoFetchScheduler.setEnabled(context, enabled)
                },
                onAutoFetchThresholdChange = { mb ->
                    autoFetchThresholdMb = mb
                    AutoFetchScheduler.setNotifyThresholdMb(context, mb)
                },
                onTestAutoFetchNow = {
                    AutoFetchScheduler.saveScanOptions(context, options)
                    AutoFetchScheduler.enqueueImmediateTest(context)
                    scope.launch {
                        snackbarHostState.showSnackbar("Running Auto-Fetch test in background...")
                    }
                },
                onScanClick = { triggerGalleryScan(options) },
                onCancelScanClick = { cancelActiveScan() },
                onDismissBatteryTip = { showBatteryTip = false },
                onOpenBatterySettings = {
                    val settingsIntent = Intent(
                        Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                        Uri.fromParts("package", context.packageName, null),
                    )
                    runCatching { context.startActivity(settingsIntent) }
                },
                onOpenBucket = { bucket ->
                    val count = summary?.bucketCount(bucket) ?: 0
                    val canOpenEmptySocial = bucket == SmartBucket.SOCIAL && summary != null
                    if (count > 0 || canOpenEmptySocial) {
                        selectedUris = emptySet()
                        activeBucket = bucket
                    }
                },
            )
        }
    }

    fun currentReview(): DashboardSummary? =
        summary?.takeIf { lastAppliedCompletion == ScanForegroundService.uiState.value.completedVersion }

    val currentBucket = activeBucket
    if (currentBucket == SmartBucket.DUPLICATES && summary?.duplicateGroups?.isNotEmpty() == true) {
        val dupGroups = summary?.duplicateGroups.orEmpty()
        DuplicatesReviewSheet(
            groups = dupGroups,
            selectedUris = selectedUris,
            isApplying = isApplyingAction,
            repository = repository,
            onToggleCopyUri = { uri ->
                selectedUris = if (uri in selectedUris) selectedUris - uri else selectedUris + uri
            },
            onDismiss = {
                if (!isApplyingAction) {
                    activeBucket = null
                }
            },
            onConfirmTrash = {
                val chosen = currentReview()?.duplicateTrashTargets(selectedUris).orEmpty()
                if (chosen.isEmpty()) return@DuplicatesReviewSheet
                if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
                    scope.launch {
                        snackbarHostState.showSnackbar(
                            "Android 11+ (API 30) is required for MediaStore batch Trash requests.",
                        )
                    }
                    return@DuplicatesReviewSheet
                }
                val uris = chosen.map { Uri.parse(it.contentUri) }
                isApplyingAction = true
                pendingTrashUris = chosen.map { it.contentUri to it.byteSize }
                val pendingIntent =
                    MediaStore.createTrashRequest(context.contentResolver, uris, true)
                trashIntentLauncher.launch(
                    IntentSenderRequest.Builder(pendingIntent.intentSender).build(),
                )
            },
        )
    } else if (currentBucket == SmartBucket.BURSTS && summary?.burstGroups?.isNotEmpty() == true) {
        val bursts = summary?.burstGroups.orEmpty()
        BurstsReviewSheet(
            burstGroups = bursts,
            selectedFrames = summary?.burstTrashTargets(
                selectedUris, burstWinnerOverrides, lastAppliedCompletion, serviceState.completedVersion
            ).orEmpty(),
            winnerOverrides = burstWinnerOverrides,
            selectedUris = selectedUris,
            isApplying = isApplyingAction,
            repository = repository,
            onToggleUri = { uri ->
                selectedUris = if (uri in selectedUris) selectedUris - uri else selectedUris + uri
            },
            onSetWinner = { groupId, newWinnerUri ->
                val (nextOverrides, nextSelected) = ChaffContract.swapBurstWinner(
                    currentOverrides = burstWinnerOverrides,
                    currentSelected = selectedUris,
                    groupId = groupId,
                    newWinnerUri = newWinnerUri,
                )
                burstWinnerOverrides = nextOverrides
                selectedUris = nextSelected
            },
            onDismiss = {
                if (!isApplyingAction) {
                    activeBucket = null
                }
            },
            onConfirmTrash = {
                val chosen = summary?.burstTrashTargets(
                    selectedUris, burstWinnerOverrides, lastAppliedCompletion,
                    ScanForegroundService.uiState.value.completedVersion,
                ).orEmpty()
                if (chosen.isEmpty()) return@BurstsReviewSheet
                if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
                    scope.launch {
                        snackbarHostState.showSnackbar(
                            "Android 11+ (API 30) is required for MediaStore batch Trash requests.",
                        )
                    }
                    return@BurstsReviewSheet
                }
                val uris = chosen.map { Uri.parse(it.contentUri) }
                isApplyingAction = true
                pendingTrashUris = chosen.map { it.contentUri to it.byteSize }
                val pendingIntent =
                    MediaStore.createTrashRequest(context.contentResolver, uris, true)
                trashIntentLauncher.launch(
                    IntentSenderRequest.Builder(pendingIntent.intentSender).build(),
                )
            },
        )
    } else if (currentBucket == SmartBucket.SOCIAL) {
        val socialItems = summary?.socialItems.orEmpty()
        SocialReviewSheet(
            items = socialItems,
            selectedUris = selectedUris,
            isApplying = isApplyingAction,
            repository = repository,
            onToggleUri = { uri ->
                val target = socialItems.firstOrNull { it.contentUri == uri }
                if (target != null && !target.isProtected) {
                    selectedUris = if (uri in selectedUris) selectedUris - uri else selectedUris + uri
                }
            },
            onSetSelected = { uris ->
                selectedUris = uris
            },
            onDismiss = {
                if (!isApplyingAction) {
                    activeBucket = null
                }
            },
            onConfirmTrash = { chosen ->
                if (currentReview() == null || chosen.isEmpty()) return@SocialReviewSheet
                if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
                    scope.launch {
                        snackbarHostState.showSnackbar(
                            "Android 11+ (API 30) is required for MediaStore batch Trash requests.",
                        )
                    }
                    return@SocialReviewSheet
                }
                val uris = chosen.map { Uri.parse(it.contentUri) }
                isApplyingAction = true
                pendingTrashUris = chosen.map { it.contentUri to it.byteSize }
                val pendingIntent =
                    MediaStore.createTrashRequest(context.contentResolver, uris, true)
                trashIntentLauncher.launch(
                    IntentSenderRequest.Builder(pendingIntent.intentSender).build(),
                )
            },
        )
    } else if (currentBucket != null) {
        val candidates = summary?.byBucket?.get(currentBucket).orEmpty()
        BucketReviewSheet(
            bucket = currentBucket,
            candidates = candidates,
            selectedUris = selectedUris,
            isApplying = isApplyingAction,
            repository = repository,
            onToggleUri = { uri ->
                selectedUris = if (uri in selectedUris) selectedUris - uri else selectedUris + uri
            },
            onSelectAllOrClear = {
                selectedUris = if (selectedUris.size == candidates.size) {
                    emptySet()
                } else {
                    candidates.map { it.contentUri }.toSet()
                }
            },
            onDismiss = {
                if (!isApplyingAction) {
                    activeBucket = null
                }
            },
            onConfirmAction = {
                val chosen = currentReview()?.byBucket?.get(currentBucket).orEmpty().filter {
                    it.contentUri in selectedUris && it.protectionLocks.isEmpty() &&
                        (!currentBucket.isGhostDiet || it.canShrink)
                }
                if (chosen.isEmpty()) return@BucketReviewSheet
                if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
                    scope.launch {
                        snackbarHostState.showSnackbar(
                            "Android 11+ (API 30) is required for MediaStore batch Trash/Write requests.",
                        )
                    }
                    return@BucketReviewSheet
                }

                val uris = chosen.map { Uri.parse(it.contentUri) }
                isApplyingAction = true
                if (currentBucket.isGhostDiet) {
                    pendingDietGeneration = lastAppliedCompletion
                    pendingDietCandidates = chosen
                    val pendingIntent = MediaStore.createWriteRequest(context.contentResolver, uris)
                    dietWriteIntentLauncher.launch(
                        IntentSenderRequest.Builder(pendingIntent.intentSender).build(),
                    )
                } else {
                    pendingTrashUris = chosen.map { it.contentUri to it.reclaimableBytes }
                    val pendingIntent =
                        MediaStore.createTrashRequest(context.contentResolver, uris, true)
                    trashIntentLauncher.launch(
                        IntentSenderRequest.Builder(pendingIntent.intentSender).build(),
                    )
                }
            },
        )
    }
}

@Composable
private fun ProminentDisclosureScreen(
    engineVersion: String,
    modifier: Modifier = Modifier,
    onGrantClick: () -> Unit,
) {
    Column(
        modifier = modifier.padding(horizontal = 24.dp, vertical = 28.dp),
        verticalArrangement = Arrangement.SpaceBetween,
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = MaterialTheme.colorScheme.secondaryContainer,
                ) {
                    Icon(
                        imageVector = ChaffIcons.ShieldLock,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.onSecondaryContainer,
                        modifier = Modifier.padding(8.dp).size(22.dp),
                    )
                }
                Text(
                    text = "Chaff v$engineVersion · Offline Rust Engine",
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }

            Spacer(modifier = Modifier.height(8.dp))

            Text(
                text = "100% Offline — Zero Internet Permission.",
                style = MaterialTheme.typography.headlineMedium,
                color = MaterialTheme.colorScheme.onBackground,
            )

            Text(
                text = "Chaff scans local photos on-device to group memes, bursts, and expired screenshots; deleted items go safely to Android's 30-day Trash.",
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )

            Surface(
                shape = RoundedCornerShape(14.dp),
                color = MaterialTheme.colorScheme.surface,
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(
                    modifier = Modifier.padding(18.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    DisclosureRow(
                        title = "No network socket in the APK",
                        detail = "Chaff omits android.permission.INTERNET so the OS blocks any network access.",
                    )
                    HorizontalDivider(color = MaterialTheme.colorScheme.outline.copy(alpha = 0.5f))
                    DisclosureRow(
                        title = "Face Shield keeps real people safe",
                        detail = "Portraits in WhatsApp and Downloads receive a safety lock against auto-trash.",
                    )
                    HorizontalDivider(color = MaterialTheme.colorScheme.outline.copy(alpha = 0.5f))
                    DisclosureRow(
                        title = "Reversible 30-day Android Trash",
                        detail = "You review every batch and confirm via Android's official system Trash prompt.",
                    )
                }
            }
        }

        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Button(
                onClick = onGrantClick,
                shape = RoundedCornerShape(12.dp),
                contentPadding = PaddingValues(vertical = 15.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(
                    text = "Allow Local Photo Access",
                    style = MaterialTheme.typography.labelLarge,
                )
            }
            Text(
                text = "Requests READ_MEDIA_IMAGES only. Never requests All-Files access.",
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun DisclosureRow(title: String, detail: String) {
    Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
        Text(
            text = title,
            style = MaterialTheme.typography.titleMedium,
            color = MaterialTheme.colorScheme.onSurface,
        )
        Text(
            text = detail,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
private fun DashboardScreen(
    engineVersion: String,
    options: ScanOptions,
    autoFetchEnabled: Boolean,
    autoFetchThresholdMb: Long,
    autoFetchStatus: AutoFetchStatus,
    isAutoFetchTestRunning: Boolean,
    summary: DashboardSummary?,
    isScanning: Boolean,
    scanProgress: ScanProgressState?,
    errorMessage: String?,
    showBatteryTip: Boolean,
    modifier: Modifier = Modifier,
    onOptionsChange: (ScanOptions) -> Unit,
    onAutoFetchChange: (Boolean) -> Unit,
    onAutoFetchThresholdChange: (Long) -> Unit,
    onTestAutoFetchNow: () -> Unit,
    onScanClick: () -> Unit,
    onCancelScanClick: () -> Unit,
    onDismissBatteryTip: () -> Unit,
    onOpenBatterySettings: () -> Unit,
    onOpenBucket: (SmartBucket) -> Unit,
) {
    LazyColumn(
        modifier = modifier,
        contentPadding = PaddingValues(horizontal = 18.dp, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        item {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column {
                    Text(
                        text = "Chaff",
                        style = MaterialTheme.typography.headlineMedium,
                        color = MaterialTheme.colorScheme.onBackground,
                    )
                    Text(
                        text = "Offline SIMD gallery cleaner · v$engineVersion",
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }

                Surface(
                    shape = RoundedCornerShape(999.dp),
                    color = MaterialTheme.colorScheme.secondaryContainer,
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 7.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Icon(
                            imageVector = ChaffIcons.ShieldLock,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.onSecondaryContainer,
                            modifier = Modifier.size(16.dp),
                        )
                        Text(
                            text = "Face Shield: ${summary?.faceShieldedCount ?: 0}",
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSecondaryContainer,
                        )
                    }
                }
            }
        }

        item {
            if (isScanning && scanProgress != null) {
                LiveScanMeterCard(
                    progress = scanProgress,
                    onCancelClick = onCancelScanClick,
                )
            } else {
                Surface(
                    shape = RoundedCornerShape(14.dp),
                    color = MaterialTheme.colorScheme.surface,
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(
                        modifier = Modifier.padding(18.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(
                                text = ChaffContract.formatBytes(summary?.totalReclaimableBytes ?: 0L) +
                                    " reclaimable",
                                style = MaterialTheme.typography.titleLarge,
                                color = MaterialTheme.colorScheme.onSurface,
                            )
                            Text(
                                text = if (summary == null) {
                                    "Tap below to analyse MediaStore photos locally"
                                } else {
                                    val base = "${summary.scannedFiles} photos scanned · ${summary.protectedCount} protected"
                                    if (summary.skippedUnsupportedCount > 0) {
                                        "$base · ${summary.skippedUnsupportedCount} unsupported skipped"
                                    } else {
                                        base
                                    }
                                },
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            summary?.timings?.let { timingSnapshot ->
                                Text(
                                    text = timingSnapshot.formatSummary(),
                                    style = MaterialTheme.typography.labelMedium,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }

                        Button(
                            onClick = onScanClick,
                            shape = RoundedCornerShape(12.dp),
                            contentPadding = PaddingValues(vertical = 13.dp),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text(if (summary == null) "Scan Phone Gallery" else "Rescan Phone Gallery")
                        }
                    }
                }
            }
        }

        if (errorMessage != null) {
            item {
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = MaterialTheme.colorScheme.error.copy(alpha = 0.14f),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.error),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = errorMessage,
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onBackground,
                        modifier = Modifier.padding(14.dp),
                    )
                }
            }
        }

        if (showBatteryTip) {
            item {
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.65f),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(
                        modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text(
                            text = "Samsung One UI background tip",
                            style = MaterialTheme.typography.labelLarge,
                            color = MaterialTheme.colorScheme.onSurface,
                        )
                        Text(
                            text = "For uninterrupted screen-off scans, open App Info and set Battery to Unrestricted.",
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        Row(
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            OutlinedButton(
                                onClick = onOpenBatterySettings,
                                shape = RoundedCornerShape(8.dp),
                                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp),
                            ) {
                                Text("Open Battery Settings", style = MaterialTheme.typography.labelMedium)
                            }
                            TextButton(onClick = onDismissBatteryTip) {
                                Text("Dismiss", style = MaterialTheme.typography.labelMedium)
                            }
                        }
                    }
                }
            }
        }

        item {
            ScanControlsSection(
                options = options,
                autoFetchEnabled = autoFetchEnabled,
                autoFetchThresholdMb = autoFetchThresholdMb,
                autoFetchStatus = autoFetchStatus,
                isAutoFetchTestRunning = isAutoFetchTestRunning,
                onOptionsChange = onOptionsChange,
                onAutoFetchChange = onAutoFetchChange,
                onAutoFetchThresholdChange = onAutoFetchThresholdChange,
                onTestAutoFetchNow = onTestAutoFetchNow,
            )
        }

        items(SmartBucket.entries) { bucket ->
            val count = summary?.bucketCount(bucket) ?: 0
            val bytes = summary?.bucketBytes(bucket) ?: 0L
            SmartBucketRow(
                bucket = bucket,
                count = count,
                reclaimableBytes = bytes,
                forceEnabled = bucket == SmartBucket.SOCIAL && summary != null,
                onClick = { onOpenBucket(bucket) },
            )
        }
    }
}

@Composable
private fun LiveScanMeterCard(
    progress: ScanProgressState,
    onCancelClick: () -> Unit,
) {
    Surface(
        shape = RoundedCornerShape(14.dp),
        color = MaterialTheme.colorScheme.surface,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.55f)),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(18.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = progress.stage.label,
                    style = MaterialTheme.typography.titleMedium,
                    color = MaterialTheme.colorScheme.onSurface,
                )
                Text(
                    text = "${progress.percentInt}%",
                    style = MaterialTheme.typography.titleLarge,
                    color = MaterialTheme.colorScheme.primary,
                )
            }

            LinearProgressIndicator(
                progress = { progress.fraction },
                color = MaterialTheme.colorScheme.primary,
                trackColor = MaterialTheme.colorScheme.surfaceVariant,
                modifier = Modifier
                    .fillMaxWidth()
                    .height(8.dp)
                    .clip(RoundedCornerShape(999.dp)),
            )

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = progress.formatCountsLabel(),
                    style = MaterialTheme.typography.titleMedium,
                    color = MaterialTheme.colorScheme.onSurface,
                )
                Text(
                    text = progress.formatCacheBreakdownLabel(),
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }

            HorizontalDivider(color = MaterialTheme.colorScheme.outline.copy(alpha = 0.5f))

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = progress.formatThroughputAndElapsedLabel(),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                OutlinedButton(
                    onClick = onCancelClick,
                    shape = RoundedCornerShape(10.dp),
                    contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
                ) {
                    Text(
                        text = "Cancel",
                        style = MaterialTheme.typography.labelLarge,
                    )
                }
            }
        }
    }
}

@Composable
private fun ScanControlsSection(
    options: ScanOptions,
    autoFetchEnabled: Boolean,
    autoFetchThresholdMb: Long,
    autoFetchStatus: AutoFetchStatus,
    isAutoFetchTestRunning: Boolean,
    onOptionsChange: (ScanOptions) -> Unit,
    onAutoFetchChange: (Boolean) -> Unit,
    onAutoFetchThresholdChange: (Long) -> Unit,
    onTestAutoFetchNow: () -> Unit,
) {
    Surface(
        shape = RoundedCornerShape(14.dp),
        color = MaterialTheme.colorScheme.surface,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = "Face Shield Protection",
                        style = MaterialTheme.typography.titleMedium,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                    Text(
                        text = "Never auto-trash WhatsApp or downloaded family portraits",
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(
                    checked = options.faceShieldEnabled,
                    onCheckedChange = { onOptionsChange(options.copy(faceShieldEnabled = it)) },
                )
            }

            HorizontalDivider(color = MaterialTheme.colorScheme.outline.copy(alpha = 0.5f))

            Column {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = "Meme Threshold",
                        style = MaterialTheme.typography.titleMedium,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                    Text(
                        text = "${options.memeThreshold} / 100",
                        style = MaterialTheme.typography.labelLarge,
                        color = MaterialTheme.colorScheme.primary,
                    )
                }
                Slider(
                    value = options.memeThreshold.toFloat(),
                    onValueChange = {
                        onOptionsChange(options.copy(memeThreshold = it.roundToInt()))
                    },
                    valueRange = 50f..95f,
                )
            }

            HorizontalDivider(color = MaterialTheme.colorScheme.outline.copy(alpha = 0.5f))

            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = "Screenshot Retention TTL",
                    style = MaterialTheme.typography.titleMedium,
                    color = MaterialTheme.colorScheme.onSurface,
                )
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    ScreenshotTtlOption.entries.forEach { ttl ->
                        FilterChip(
                            selected = options.screenshotTtl == ttl,
                            onClick = { onOptionsChange(options.copy(screenshotTtl = ttl)) },
                            label = { Text(ttl.label) },
                        )
                    }
                }
            }

            HorizontalDivider(color = MaterialTheme.colorScheme.outline.copy(alpha = 0.5f))

            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "Auto-Fetch New Photos",
                            style = MaterialTheme.typography.titleMedium,
                            color = MaterialTheme.colorScheme.onSurface,
                        )
                        Text(
                            text = "Scans newly added photos in the background when battery isn't low. Never auto-deletes.",
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Switch(
                        checked = autoFetchEnabled,
                        onCheckedChange = onAutoFetchChange,
                    )
                }

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = if (isAutoFetchTestRunning) {
                            "Auto-fetch running..."
                        } else {
                            AutoFetchScheduler.formatStatusLine(autoFetchStatus)
                        },
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.weight(1f),
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                    TextButton(
                        onClick = onTestAutoFetchNow,
                        enabled = !isAutoFetchTestRunning,
                        contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                    ) {
                        Text("Test Now", style = MaterialTheme.typography.labelMedium)
                    }
                }

                if (autoFetchEnabled) {
                    Text(
                        text = "Notify when new clutter reaches",
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        AutoFetchScheduler.THRESHOLD_OPTIONS_MB.forEach { mb ->
                            FilterChip(
                                selected = autoFetchThresholdMb == mb,
                                onClick = { onAutoFetchThresholdChange(mb) },
                                label = { Text("$mb MB") },
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun SmartBucketRow(
    bucket: SmartBucket,
    count: Int,
    reclaimableBytes: Long,
    forceEnabled: Boolean = false,
    onClick: () -> Unit,
) {
    val enabled = count > 0 || forceEnabled
    Surface(
        shape = RoundedCornerShape(14.dp),
        color = MaterialTheme.colorScheme.surface,
        border = BorderStroke(
            width = 1.dp,
            color = if (enabled) {
                MaterialTheme.colorScheme.primary.copy(alpha = 0.45f)
            } else {
                MaterialTheme.colorScheme.outline
            },
        ),
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(14.dp))
            .clickable(enabled = enabled, onClick = onClick),
    ) {
        Row(
            modifier = Modifier.padding(16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Surface(
                shape = RoundedCornerShape(10.dp),
                color = if (enabled) {
                    MaterialTheme.colorScheme.primaryContainer
                } else {
                    MaterialTheme.colorScheme.surfaceVariant
                },
            ) {
                Icon(
                    imageVector = ChaffIcons.forBucket(bucket),
                    contentDescription = null,
                    tint = if (enabled) {
                        MaterialTheme.colorScheme.onPrimaryContainer
                    } else {
                        MaterialTheme.colorScheme.onSurfaceVariant
                    },
                    modifier = Modifier.padding(10.dp).size(20.dp),
                )
            }

            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    text = bucket.title,
                    style = MaterialTheme.typography.titleMedium,
                    color = MaterialTheme.colorScheme.onSurface,
                )
                Text(
                    text = bucket.subtitle,
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }

            Column(horizontalAlignment = Alignment.End) {
                Text(
                    text = ChaffContract.formatBytes(reclaimableBytes),
                    style = MaterialTheme.typography.titleMedium,
                    color = if (enabled) {
                        MaterialTheme.colorScheme.primary
                    } else {
                        MaterialTheme.colorScheme.onSurfaceVariant
                    },
                )
                Text(
                    text = if (count == 1) "1 item" else "$count items",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun DuplicatesReviewSheet(
    groups: List<DuplicateGroupCandidate>,
    selectedUris: Set<String>,
    isApplying: Boolean,
    repository: GalleryRepository,
    onToggleCopyUri: (String) -> Unit,
    onDismiss: () -> Unit,
    onConfirmTrash: () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var previewFrame by remember { mutableStateOf<Pair<String, DuplicateFrameCandidate>?>(null) }

    val allCopies = remember(groups) { groups.flatMap { it.copies } }
    val selectedCopies = remember(allCopies, selectedUris) {
        allCopies.filter { it.contentUri in selectedUris && !it.isProtected }
    }
    val selectedBytes = remember(selectedCopies) { selectedCopies.sumOf { it.byteSize } }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = MaterialTheme.colorScheme.surface,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 18.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column {
                Text(
                    text = "Duplicates",
                    style = MaterialTheme.typography.titleLarge,
                    color = MaterialTheme.colorScheme.onSurface,
                )
                Text(
                    text = "${groups.size} group${if (groups.size == 1) "" else "s"} · ${selectedCopies.size} selected · ${
                        ChaffContract.formatBytes(selectedBytes)
                    } (0 pre-selected by default)",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }

            LazyColumn(
                verticalArrangement = Arrangement.spacedBy(12.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .height(430.dp),
            ) {
                items(groups, key = { it.groupId }) { group ->
                    Surface(
                        shape = RoundedCornerShape(14.dp),
                        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(
                            modifier = Modifier.padding(12.dp),
                            verticalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Surface(
                                    color = if (group.isExact) {
                                        MaterialTheme.colorScheme.primaryContainer
                                    } else {
                                        MaterialTheme.colorScheme.secondaryContainer
                                    },
                                    shape = RoundedCornerShape(6.dp),
                                ) {
                                    Text(
                                        text = if (group.isExact) "100% Exact Copy" else "Near-Exact Match",
                                        style = MaterialTheme.typography.labelSmall,
                                        color = if (group.isExact) {
                                            MaterialTheme.colorScheme.onPrimaryContainer
                                        } else {
                                            MaterialTheme.colorScheme.onSecondaryContainer
                                        },
                                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                                    )
                                }
                                Text(
                                    text = if (group.copies.size == 1) {
                                        "1 duplicate copy"
                                    } else {
                                        "${group.copies.size} duplicate copies"
                                    },
                                    style = MaterialTheme.typography.labelMedium,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }

                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(10.dp),
                                verticalAlignment = Alignment.Top,
                            ) {
                                // Left: Kept Original
                                DuplicateCompareTile(
                                    frame = group.winner,
                                    isOriginal = true,
                                    isSelected = false,
                                    badgeText = "Original Kept",
                                    repository = repository,
                                    modifier = Modifier.weight(1f),
                                    onTapPreview = { previewFrame = "Original Kept" to group.winner },
                                    onToggleSelect = {},
                                )

                                // Right: Duplicate Copy(s)
                                if (group.copies.size == 1) {
                                    val copy = group.copies.single()
                                    val matchLabel = if (group.isExact) {
                                        "Exact Copy"
                                    } else {
                                        "d:${copy.dhashDistance} p:${copy.phashDistance}"
                                    }
                                    DuplicateCompareTile(
                                        frame = copy,
                                        isOriginal = false,
                                        isSelected = copy.contentUri in selectedUris,
                                        badgeText = matchLabel,
                                        repository = repository,
                                        modifier = Modifier.weight(1f),
                                        onTapPreview = { previewFrame = "Duplicate Copy" to copy },
                                        onToggleSelect = { onToggleCopyUri(copy.contentUri) },
                                    )
                                } else {
                                    LazyRow(
                                        modifier = Modifier.weight(1f),
                                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    ) {
                                        items(group.copies, key = { it.contentUri }) { copy ->
                                            val matchLabel = if (group.isExact) {
                                                "Exact Copy"
                                            } else {
                                                "d:${copy.dhashDistance} p:${copy.phashDistance}"
                                            }
                                            DuplicateCompareTile(
                                                frame = copy,
                                                isOriginal = false,
                                                isSelected = copy.contentUri in selectedUris,
                                                badgeText = matchLabel,
                                                repository = repository,
                                                modifier = Modifier.size(width = 148.dp, height = 216.dp),
                                                onTapPreview = { previewFrame = "Duplicate Copy" to copy },
                                                onToggleSelect = { onToggleCopyUri(copy.contentUri) },
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                OutlinedButton(
                    onClick = onDismiss,
                    enabled = !isApplying,
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.weight(0.36f),
                ) {
                    Text("Cancel")
                }

                Button(
                    onClick = onConfirmTrash,
                    enabled = selectedCopies.isNotEmpty() && !isApplying,
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.weight(0.64f),
                ) {
                    Text(
                        text = "Move Selected to 30-Day Trash",
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }

    previewFrame?.let { (roleLabel, frame) ->
        DuplicateLargePreviewDialog(
            roleLabel = roleLabel,
            frame = frame,
            repository = repository,
            onDismiss = { previewFrame = null },
        )
    }
}

@Composable
private fun DuplicateCompareTile(
    frame: DuplicateFrameCandidate,
    isOriginal: Boolean,
    isSelected: Boolean,
    badgeText: String,
    repository: GalleryRepository,
    modifier: Modifier = Modifier,
    onTapPreview: () -> Unit,
    onToggleSelect: () -> Unit,
) {
    val bitmap by produceState<android.graphics.Bitmap?>(initialValue = null, frame.contentUri) {
        value = repository.loadThumbnail(frame.contentUri, edgePx = 384)
    }

    val shape = RoundedCornerShape(10.dp)
    val borderColor = when {
        isOriginal -> Color(0xFF2E7D32)
        isSelected -> MaterialTheme.colorScheme.error
        else -> MaterialTheme.colorScheme.outline
    }

    Column(
        modifier = modifier,
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .aspectRatio(1f)
                .clip(shape)
                .background(MaterialTheme.colorScheme.surfaceVariant)
                .border(
                    width = if (isOriginal || isSelected) 2.5.dp else 1.dp,
                    color = borderColor,
                    shape = shape,
                )
                .clickable(onClick = onTapPreview),
        ) {
            val loaded = bitmap
            if (loaded != null) {
                Image(
                    bitmap = loaded.asImageBitmap(),
                    contentDescription = frame.folderLabel,
                    contentScale = ContentScale.Crop,
                    modifier = Modifier.fillMaxSize(),
                )
            } else {
                Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    Icon(
                        imageVector = ChaffIcons.DuplicatesStack,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(22.dp),
                    )
                }
            }

            if (!isOriginal && !frame.isProtected) {
                Box(
                    modifier = Modifier
                        .align(Alignment.TopEnd)
                        .padding(6.dp)
                        .size(24.dp)
                        .clip(RoundedCornerShape(6.dp))
                        .background(
                            if (isSelected) {
                                MaterialTheme.colorScheme.error
                            } else {
                                Color.Black.copy(alpha = 0.50f)
                            },
                        )
                        .clickable(onClick = onToggleSelect),
                    contentAlignment = Alignment.Center,
                ) {
                    if (isSelected) {
                        Icon(
                            imageVector = ChaffIcons.Check,
                            contentDescription = "Selected for trash",
                            tint = Color.White,
                            modifier = Modifier.size(14.dp),
                        )
                    }
                }
            }

            Surface(
                color = if (isOriginal) Color(0xFF2E7D32) else Color.Black.copy(alpha = 0.68f),
                shape = RoundedCornerShape(topEnd = 8.dp),
                modifier = Modifier.align(Alignment.BottomStart),
            ) {
                Text(
                    text = if (!isOriginal && frame.isProtected) "Protected" else badgeText,
                    style = MaterialTheme.typography.labelSmall,
                    color = Color.White,
                    modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                )
            }
        }

        Text(
            text = frame.folderLabel,
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurface,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            text = "${frame.resolutionLabel()} · ${ChaffContract.formatBytes(frame.byteSize)}",
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun DuplicateLargePreviewDialog(
    roleLabel: String,
    frame: DuplicateFrameCandidate,
    repository: GalleryRepository,
    onDismiss: () -> Unit,
) {
    val bitmap by produceState<android.graphics.Bitmap?>(initialValue = null, frame.contentUri) {
        value = repository.loadThumbnail(frame.contentUri, edgePx = 1024)
    }

    Dialog(onDismissRequest = onDismiss) {
        Surface(
            shape = RoundedCornerShape(16.dp),
            color = MaterialTheme.colorScheme.surface,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier.padding(14.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = roleLabel,
                        style = MaterialTheme.typography.titleMedium,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                    TextButton(onClick = onDismiss) {
                        Text("Close")
                    }
                }
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(340.dp)
                        .clip(RoundedCornerShape(10.dp))
                        .background(MaterialTheme.colorScheme.surfaceVariant),
                    contentAlignment = Alignment.Center,
                ) {
                    val loaded = bitmap
                    if (loaded != null) {
                        Image(
                            bitmap = loaded.asImageBitmap(),
                            contentDescription = frame.path,
                            contentScale = ContentScale.Fit,
                            modifier = Modifier.fillMaxSize(),
                        )
                    } else {
                        Icon(
                            imageVector = ChaffIcons.DuplicatesStack,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(32.dp),
                        )
                    }
                }
                Text(
                    text = "${frame.folderLabel} · ${frame.resolutionLabel()} · ${
                        ChaffContract.formatBytes(frame.byteSize)
                    }",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurface,
                )
                Text(
                    text = frame.path,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun BurstsReviewSheet(
    burstGroups: List<BurstGroupCandidate>,
    winnerOverrides: Map<String, String>,
    selectedUris: Set<String>,
    isApplying: Boolean,
    repository: GalleryRepository,
    onToggleUri: (String) -> Unit,
    onSetWinner: (String, String) -> Unit,
    onDismiss: () -> Unit,
    selectedFrames: List<BurstFrameCandidate>,
    onConfirmTrash: () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val selectedBytes = remember(selectedFrames) { selectedFrames.sumOf { it.byteSize } }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = MaterialTheme.colorScheme.surface,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 18.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column {
                Text(
                    text = "Bursts",
                    style = MaterialTheme.typography.titleLarge,
                    color = MaterialTheme.colorScheme.onSurface,
                )
                Text(
                    text = "${burstGroups.size} burst${if (burstGroups.size == 1) "" else "s"} · ${selectedFrames.size} selected · ${
                        ChaffContract.formatBytes(selectedBytes)
                    } (0 pre-selected by default)",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }

            LazyColumn(
                verticalArrangement = Arrangement.spacedBy(12.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .height(420.dp),
            ) {
                items(burstGroups, key = { it.groupId }) { group ->
                    val activeWinnerUri = group.effectiveWinnerUri(winnerOverrides)
                    val overridden = group.isUserOverridden(winnerOverrides)
                    Surface(
                        shape = RoundedCornerShape(14.dp),
                        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(
                            modifier = Modifier.padding(12.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(
                                    text = "${group.frames.size} frames · ${group.spanSecs}s",
                                    style = MaterialTheme.typography.titleMedium,
                                    color = MaterialTheme.colorScheme.onSurface,
                                )
                                Surface(
                                    color = MaterialTheme.colorScheme.secondaryContainer,
                                    shape = RoundedCornerShape(6.dp),
                                ) {
                                    Text(
                                        text = if (overridden) "Best chosen by you" else group.reason,
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.onSecondaryContainer,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                                    )
                                }
                            }

                            LazyRow(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                                items(group.frames, key = { it.contentUri }) { frame ->
                                    val isWinner = frame.contentUri == activeWinnerUri
                                    BurstFrameTile(
                                        frame = frame,
                                        isActiveWinner = isWinner,
                                        isOverridden = overridden && isWinner,
                                        isSelectedForTrash = frame.contentUri in selectedUris,
                                        repository = repository,
                                        onToggleTrash = { onToggleUri(frame.contentUri) },
                                        onSetBest = { onSetWinner(group.groupId, frame.contentUri) },
                                    )
                                }
                            }
                        }
                    }
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                OutlinedButton(
                    onClick = onDismiss,
                    enabled = !isApplying,
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.weight(0.36f),
                ) {
                    Text("Cancel")
                }

                Button(
                    onClick = onConfirmTrash,
                    enabled = selectedFrames.isNotEmpty() && !isApplying,
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.weight(0.64f),
                ) {
                    Text(
                        text = "Move Selected to 30-Day Trash",
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

@Composable
private fun BurstFrameTile(
    frame: BurstFrameCandidate,
    isActiveWinner: Boolean,
    isOverridden: Boolean,
    isSelectedForTrash: Boolean,
    repository: GalleryRepository,
    onToggleTrash: () -> Unit,
    onSetBest: () -> Unit,
) {
    val bitmap by produceState<android.graphics.Bitmap?>(initialValue = null, frame.contentUri) {
        value = repository.loadThumbnail(frame.contentUri)
    }

    val shape = RoundedCornerShape(10.dp)
    val borderColor = when {
        isActiveWinner -> MaterialTheme.colorScheme.primary
        isSelectedForTrash -> MaterialTheme.colorScheme.error
        else -> MaterialTheme.colorScheme.outline
    }

    Column(
        modifier = Modifier.size(width = 136.dp, height = 212.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Box(
            modifier = Modifier
                .size(136.dp)
                .clip(shape)
                .background(MaterialTheme.colorScheme.surfaceVariant)
                .border(
                    width = if (isActiveWinner || isSelectedForTrash) 2.5.dp else 1.dp,
                    color = borderColor,
                    shape = shape,
                )
                .clickable(enabled = !isActiveWinner && !frame.isProtected, onClick = onToggleTrash),
        ) {
            val loaded = bitmap
            if (loaded != null) {
                Image(
                    bitmap = loaded.asImageBitmap(),
                    contentDescription = frame.reason,
                    contentScale = ContentScale.Crop,
                    modifier = Modifier.fillMaxSize(),
                )
            } else {
                Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    Icon(
                        imageVector = ChaffIcons.BurstFrames,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(22.dp),
                    )
                }
            }

            // Score badge (top-left)
            Surface(
                color = Color.Black.copy(alpha = 0.68f),
                shape = RoundedCornerShape(bottomEnd = 8.dp),
                modifier = Modifier.align(Alignment.TopStart),
            ) {
                Text(
                    text = "${frame.scorePct}%",
                    style = MaterialTheme.typography.labelSmall,
                    color = Color.White,
                    modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                )
            }

            // Winner badge or trash checkbox (top-right)
            if (!isActiveWinner && !frame.isProtected) {
                Box(
                    modifier = Modifier
                        .align(Alignment.TopEnd)
                        .padding(6.dp)
                        .size(22.dp)
                        .clip(RoundedCornerShape(6.dp))
                        .background(
                            if (isSelectedForTrash) {
                                MaterialTheme.colorScheme.error
                            } else {
                                Color.Black.copy(alpha = 0.45f)
                            },
                        ),
                    contentAlignment = Alignment.Center,
                ) {
                    if (isSelectedForTrash) {
                        Icon(
                            imageVector = ChaffIcons.Check,
                            contentDescription = "Selected for trash",
                            tint = Color.White,
                            modifier = Modifier.size(14.dp),
                        )
                    }
                }
            }

            Surface(
                color = Color.Black.copy(alpha = 0.65f),
                shape = RoundedCornerShape(topEnd = 8.dp),
                modifier = Modifier.align(Alignment.BottomStart),
            ) {
                Text(
                    text = ChaffContract.formatBytes(frame.byteSize),
                    style = MaterialTheme.typography.labelSmall,
                    color = Color.White,
                    modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                )
            }
        }

        if (isActiveWinner) {
            Surface(
                color = MaterialTheme.colorScheme.primaryContainer,
                shape = RoundedCornerShape(6.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(
                    text = if (isOverridden) "Best (Selected)" else "Suggested Best",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onPrimaryContainer,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(horizontal = 6.dp, vertical = 4.dp),
                )
            }
            Text(
                text = frame.reason,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        } else {
            Text(
                text = frame.reason,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            OutlinedButton(
                onClick = onSetBest,
                shape = RoundedCornerShape(8.dp),
                contentPadding = PaddingValues(horizontal = 8.dp, vertical = 4.dp),
                modifier = Modifier.fillMaxWidth().height(30.dp),
            ) {
                Text(
                    text = "Set as Best",
                    style = MaterialTheme.typography.labelSmall,
                    maxLines = 1,
                )
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SocialReviewSheet(
    items: List<SocialCandidate>,
    selectedUris: Set<String>,
    isApplying: Boolean,
    repository: GalleryRepository,
    onToggleUri: (String) -> Unit,
    onSetSelected: (Set<String>) -> Unit,
    onDismiss: () -> Unit,
    onConfirmTrash: (List<SocialCandidate>) -> Unit,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var activeApp by remember { mutableStateOf<SocialAppFilter?>(null) }
    var activeSubGroup by remember { mutableStateOf<SocialSubGroupFilter?>(null) }
    var showInaccessibleCard by remember { mutableStateOf(true) }

    val appBuckets = remember(items) {
        items.groupBy { it.app }
            .entries
            .sortedByDescending { entry -> entry.value.sumOf { it.byteSize } }
            .map { (app, list) -> Triple(app, list.size, list.sumOf { it.byteSize }) }
    }

    val appFiltered = remember(items, activeApp) {
        if (activeApp == null) items else items.filter { it.app == activeApp }
    }

    val availableSubGroups = remember(appFiltered) {
        appFiltered.groupBy { it.subGroup }
            .entries
            .sortedByDescending { it.value.size }
            .map { (sub, list) -> sub to list.size }
    }

    val visibleItems = remember(appFiltered, activeSubGroup) {
        if (activeSubGroup == null) appFiltered else appFiltered.filter { it.subGroup == activeSubGroup }
    }

    val selectableVisible = remember(visibleItems) {
        visibleItems.filterNot { it.isProtected }
    }

    val selectedBytes = remember(items, selectedUris) {
        items.filter { it.contentUri in selectedUris }.sumOf { it.byteSize }
    }

    val totalSocialBytes = remember(items) { items.sumOf { it.byteSize } }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = MaterialTheme.colorScheme.surface,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 18.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = "Social",
                        style = MaterialTheme.typography.titleLarge,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                    Text(
                        text = "${selectedUris.size} of ${visibleItems.size} selected · ${
                            ChaffContract.formatBytes(selectedBytes)
                        }",
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                TextButton(
                    enabled = selectableVisible.isNotEmpty(),
                    onClick = {
                        val visibleSelectableUris = selectableVisible.map { it.contentUri }.toSet()
                        val allSelected = visibleSelectableUris.isNotEmpty() &&
                            visibleSelectableUris.all { it in selectedUris }
                        onSetSelected(if (allSelected) emptySet() else visibleSelectableUris)
                    },
                ) {
                    val visibleSelectableUris = selectableVisible.map { it.contentUri }.toSet()
                    val allSelected = visibleSelectableUris.isNotEmpty() &&
                        visibleSelectableUris.all { it in selectedUris }
                    Text(if (allSelected) "Clear All" else "Select All")
                }
            }

            if (appBuckets.isNotEmpty()) {
                LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    item {
                        FilterChip(
                            selected = activeApp == null,
                            onClick = {
                                activeApp = null
                                activeSubGroup = null
                            },
                            label = {
                                Text(
                                    "All · ${items.size} · ${ChaffContract.formatBytes(totalSocialBytes)}",
                                    maxLines = 1,
                                )
                            },
                        )
                    }
                    items(appBuckets, key = { it.first.name }) { (app, count, bytes) ->
                        FilterChip(
                            selected = activeApp == app,
                            onClick = {
                                activeApp = app
                                activeSubGroup = null
                            },
                            label = {
                                Text(
                                    "${app.displayName} · $count · ${ChaffContract.formatBytes(bytes)}",
                                    maxLines = 1,
                                )
                            },
                        )
                    }
                }
            }

            if (availableSubGroups.isNotEmpty()) {
                LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    item {
                        FilterChip(
                            selected = activeSubGroup == null,
                            onClick = { activeSubGroup = null },
                            label = { Text("All types") },
                        )
                    }
                    items(availableSubGroups, key = { it.first.name }) { (sub, count) ->
                        FilterChip(
                            selected = activeSubGroup == sub,
                            onClick = { activeSubGroup = sub },
                            label = { Text("${sub.displayName} · $count") },
                        )
                    }
                }
            }

            if (visibleItems.isEmpty()) {
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = MaterialTheme.colorScheme.surfaceVariant,
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(140.dp),
                ) {
                    Box(contentAlignment = Alignment.Center, modifier = Modifier.padding(16.dp)) {
                        Text(
                            text = "No accessible social media items match this filter. Camera originals are never included here.",
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            } else {
                LazyVerticalGrid(
                    columns = GridCells.Fixed(2),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(340.dp),
                ) {
                    items(visibleItems, key = { it.contentUri }) { item ->
                        SocialCandidateTile(
                            candidate = item,
                            isSelected = item.contentUri in selectedUris,
                            repository = repository,
                            onClick = { onToggleUri(item.contentUri) },
                        )
                    }
                }
            }

            Surface(
                shape = RoundedCornerShape(12.dp),
                color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.65f),
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outline),
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable { showInaccessibleCard = !showInaccessibleCard },
            ) {
                Column(
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = "Apps Chaff can't access",
                            style = MaterialTheme.typography.labelLarge,
                            color = MaterialTheme.colorScheme.onSurface,
                        )
                        Text(
                            text = if (showInaccessibleCard) "Hide" else "Show",
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.primary,
                        )
                    }
                    if (showInaccessibleCard) {
                        Text(
                            text = "Android scoped storage keeps these private: Snapchat private Memories, WhatsApp .Statuses/hidden chats, Telegram internal cache, Instagram in-app saves, and Signal.",
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                OutlinedButton(
                    onClick = onDismiss,
                    enabled = !isApplying,
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.weight(0.36f),
                ) {
                    Text("Cancel")
                }

                Button(
                    onClick = {
                        onConfirmTrash(items.filter { it.contentUri in selectedUris && !it.isProtected })
                    },
                    enabled = selectedUris.isNotEmpty() && !isApplying,
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.weight(0.64f),
                ) {
                    Text(
                        text = "Move Selected to 30-Day Trash",
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

@Composable
private fun SocialCandidateTile(
    candidate: SocialCandidate,
    isSelected: Boolean,
    repository: GalleryRepository,
    onClick: () -> Unit,
) {
    val bitmap by produceState<android.graphics.Bitmap?>(initialValue = null, candidate.contentUri) {
        value = repository.loadThumbnail(candidate.contentUri)
    }

    val shape = RoundedCornerShape(10.dp)
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(enabled = !candidate.isProtected, onClick = onClick),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .aspectRatio(1f)
                .clip(shape)
                .background(MaterialTheme.colorScheme.surfaceVariant)
                .border(
                    width = if (isSelected) 2.dp else 1.dp,
                    color = if (isSelected) {
                        MaterialTheme.colorScheme.primary
                    } else {
                        MaterialTheme.colorScheme.outline
                    },
                    shape = shape,
                ),
        ) {
            val loaded = bitmap
            if (loaded != null) {
                Image(
                    bitmap = loaded.asImageBitmap(),
                    contentDescription = candidate.reason,
                    contentScale = ContentScale.Crop,
                    modifier = Modifier.fillMaxSize(),
                )
            } else {
                Box(
                    modifier = Modifier.fillMaxSize(),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = ChaffIcons.SocialApps,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(22.dp),
                    )
                }
            }

            if (candidate.isProtected) {
                Surface(
                    color = MaterialTheme.colorScheme.secondaryContainer,
                    shape = RoundedCornerShape(6.dp),
                    modifier = Modifier
                        .align(Alignment.TopEnd)
                        .padding(6.dp),
                ) {
                    Icon(
                        imageVector = ChaffIcons.ShieldLock,
                        contentDescription = "Protected",
                        tint = MaterialTheme.colorScheme.onSecondaryContainer,
                        modifier = Modifier.padding(4.dp).size(14.dp),
                    )
                }
            } else {
                Box(
                    modifier = Modifier
                        .align(Alignment.TopEnd)
                        .padding(6.dp)
                        .size(22.dp)
                        .clip(RoundedCornerShape(6.dp))
                        .background(
                            if (isSelected) {
                                MaterialTheme.colorScheme.primary
                            } else {
                                Color.Black.copy(alpha = 0.45f)
                            },
                        ),
                    contentAlignment = Alignment.Center,
                ) {
                    if (isSelected) {
                        Icon(
                            imageVector = ChaffIcons.Check,
                            contentDescription = "Selected",
                            tint = MaterialTheme.colorScheme.onPrimary,
                            modifier = Modifier.size(14.dp),
                        )
                    }
                }
            }

            Surface(
                color = Color.Black.copy(alpha = 0.65f),
                shape = RoundedCornerShape(topEnd = 8.dp),
                modifier = Modifier.align(Alignment.BottomStart),
            ) {
                Text(
                    text = ChaffContract.formatBytes(candidate.byteSize),
                    style = MaterialTheme.typography.labelMedium,
                    color = Color.White,
                    modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                )
            }
        }

        Column(
            modifier = Modifier.fillMaxWidth(),
            verticalArrangement = Arrangement.spacedBy(3.dp),
        ) {
            Surface(
                color = MaterialTheme.colorScheme.surfaceVariant,
                shape = RoundedCornerShape(6.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(
                    text = "${candidate.app.displayName} · ${candidate.subGroup.displayName}",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                )
            }
            candidate.duplicateBadge?.let { badge ->
                Surface(
                    color = MaterialTheme.colorScheme.secondaryContainer,
                    shape = RoundedCornerShape(6.dp),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = badge,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSecondaryContainer,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                    )
                }
            }
            if (candidate.isProtected) {
                Surface(
                    color = MaterialTheme.colorScheme.primaryContainer,
                    shape = RoundedCornerShape(6.dp),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = "Protected",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onPrimaryContainer,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                    )
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun BucketReviewSheet(
    bucket: SmartBucket,
    candidates: List<ActionCandidate>,
    selectedUris: Set<String>,
    isApplying: Boolean,
    repository: GalleryRepository,
    onToggleUri: (String) -> Unit,
    onSelectAllOrClear: () -> Unit,
    onDismiss: () -> Unit,
    onConfirmAction: () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val selectedBytes = remember(candidates, selectedUris) {
        candidates.filter { it.contentUri in selectedUris }.sumOf { it.reclaimableBytes }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = MaterialTheme.colorScheme.surface,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 18.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = bucket.title,
                        style = MaterialTheme.typography.titleLarge,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                    Text(
                        text = "${selectedUris.size} of ${candidates.size} selected · ${
                            ChaffContract.formatBytes(selectedBytes)
                        }",
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                TextButton(onClick = onSelectAllOrClear) {
                    Text(
                        if (selectedUris.size == candidates.size) "Clear All" else "Select All",
                    )
                }
            }

            val columns = if (bucket == SmartBucket.MEMES) 2 else 3
            LazyVerticalGrid(
                columns = GridCells.Fixed(columns),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .height(420.dp),
            ) {
                items(candidates, key = { it.contentUri }) { item ->
                    val isSelected = item.contentUri in selectedUris
                    ThumbnailCandidateTile(
                        candidate = item,
                        isSelected = isSelected,
                        showSignals = bucket == SmartBucket.MEMES && item.signals.isNotEmpty(),
                        repository = repository,
                        onClick = { onToggleUri(item.contentUri) },
                    )
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                OutlinedButton(
                    onClick = onDismiss,
                    enabled = !isApplying,
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.weight(0.36f),
                ) {
                    Text("Cancel")
                }

                Button(
                    onClick = onConfirmAction,
                    enabled = selectedUris.isNotEmpty() && !isApplying,
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.weight(0.64f),
                ) {
                    val label = if (bucket.isGhostDiet) {
                        "Run Ghost Diet Shrink"
                    } else {
                        "Move Selected to 30-Day Trash"
                    }
                    Text(
                        text = label,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

@Composable
private fun ThumbnailCandidateTile(
    candidate: ActionCandidate,
    isSelected: Boolean,
    showSignals: Boolean,
    repository: GalleryRepository,
    onClick: () -> Unit,
) {
    val bitmap by produceState<android.graphics.Bitmap?>(initialValue = null, candidate.contentUri) {
        value = repository.loadThumbnail(candidate.contentUri)
    }

    val shape = RoundedCornerShape(10.dp)
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .aspectRatio(1f)
                .clip(shape)
                .background(MaterialTheme.colorScheme.surfaceVariant)
                .border(
                    width = if (isSelected) 2.dp else 1.dp,
                    color = if (isSelected) {
                        MaterialTheme.colorScheme.primary
                    } else {
                        MaterialTheme.colorScheme.outline
                    },
                    shape = shape,
                ),
        ) {
            val loaded = bitmap
            if (loaded != null) {
                Image(
                    bitmap = loaded.asImageBitmap(),
                    contentDescription = candidate.reason,
                    contentScale = ContentScale.Crop,
                    modifier = Modifier.fillMaxSize(),
                )
            } else {
                Box(
                    modifier = Modifier.fillMaxSize(),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = ChaffIcons.forBucket(candidate.bucket),
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(22.dp),
                    )
                }
            }

            Box(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .padding(6.dp)
                    .size(22.dp)
                    .clip(RoundedCornerShape(6.dp))
                    .background(
                        if (isSelected) {
                            MaterialTheme.colorScheme.primary
                        } else {
                            Color.Black.copy(alpha = 0.45f)
                        },
                    ),
                contentAlignment = Alignment.Center,
            ) {
                if (isSelected) {
                    Icon(
                        imageVector = ChaffIcons.Check,
                        contentDescription = "Selected",
                        tint = MaterialTheme.colorScheme.onPrimary,
                        modifier = Modifier.size(14.dp),
                    )
                }
            }

            Surface(
                color = Color.Black.copy(alpha = 0.65f),
                shape = RoundedCornerShape(topEnd = 8.dp),
                modifier = Modifier.align(Alignment.BottomStart),
            ) {
                Text(
                    text = ChaffContract.formatBytes(candidate.reclaimableBytes),
                    style = MaterialTheme.typography.labelMedium,
                    color = Color.White,
                    modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                )
            }
        }

        if (showSignals) {
            Column(
                modifier = Modifier.fillMaxWidth(),
                verticalArrangement = Arrangement.spacedBy(3.dp),
            ) {
                candidate.signals.forEach { tag ->
                    Surface(
                        color = MaterialTheme.colorScheme.surfaceVariant,
                        shape = RoundedCornerShape(6.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(
                            text = tag,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                        )
                    }
                }
            }
        }
    }
}
