package com.chaff.app

import android.Manifest
import com.chaff.app.model.DashboardSummary
import com.chaff.app.model.SmartBucket

internal fun mediaPermissions(api: Int): Array<String> = when {
    api >= 34 -> arrayOf(
        Manifest.permission.READ_MEDIA_IMAGES,
        Manifest.permission.READ_MEDIA_VISUAL_USER_SELECTED,
    )
    api >= 33 -> arrayOf(Manifest.permission.READ_MEDIA_IMAGES)
    else -> arrayOf(Manifest.permission.READ_EXTERNAL_STORAGE)
}

internal fun DashboardSummary.hasRevokedMedia(visible: Set<String>): Boolean =
    scannedFiles > visible.size ||
        byBucket.values.any { items -> items.any { it.contentUri !in visible } } ||
        socialItems.any { it.contentUri !in visible } ||
        burstGroups.any { group -> group.frames.any { it.contentUri !in visible } } ||
        duplicateGroups.any { group ->
            group.winner.contentUri !in visible || group.copies.any { it.contentUri !in visible }
        }

// Accept only item URIs from GalleryRepository's external image collection.
private val imageUri = Regex("content://media/external/images/media/([1-9][0-9]{0,18})")

internal suspend fun applyMediaBatches(
    selected: List<String>,
    setBusy: (Boolean) -> Unit,
    request: suspend (List<String>) -> Boolean,
    applyApproved: suspend (List<String>) -> Unit,
): Boolean {
    setBusy(true)
    try {
        val unique = selected.distinct()
        require(unique.isNotEmpty() && unique.all {
            imageUri.matchEntire(it)?.groupValues?.get(1)?.toLongOrNull() != null
        }) { "Invalid photo selection. Rescan and try again." }
        for (batch in unique.chunked(1_500)) {
            if (!request(batch)) return false
            applyApproved(batch)
        }
        return true
    } finally {
        setBusy(false)
    }
}

internal fun DashboardSummary.afterTrash(movedUris: Set<String>): DashboardSummary {
    val removedPlanBytes = byBucket.values
        .flatten()
        .filter { it.contentUri in movedUris }
        .sumOf { it.reclaimableBytes }
    val updatedMap = byBucket.mapValues { (_, list) ->
        list.filterNot { it.contentUri in movedUris }
    }
    val updatedSocial = socialItems.filterNot { it.contentUri in movedUris }
    val updatedBursts = burstGroups.mapNotNull { group ->
        val remaining = group.frames.filterNot { it.contentUri in movedUris }
        if (remaining.size < 2) {
            null
        } else {
            group.copy(frames = remaining)
        }
    }
    val updatedDups = duplicateGroups.mapNotNull { group ->
        val remainingCopies = group.copies.filterNot { it.contentUri in movedUris }
        if (group.winner.contentUri in movedUris || remainingCopies.isEmpty()) {
            null
        } else {
            group.copy(copies = remainingCopies)
        }
    }
    return copy(
        totalReclaimableBytes = (totalReclaimableBytes - removedPlanBytes).coerceAtLeast(0L),
        byBucket = updatedMap,
        socialItems = updatedSocial,
        burstGroups = updatedBursts,
        duplicateGroups = updatedDups,
    )
}

internal fun DashboardSummary.afterDiet(targetUris: Set<String>): DashboardSummary {
    val removed = byBucket[SmartBucket.GHOST_DIET].orEmpty()
        .filter { it.contentUri in targetUris }
        .sumOf { it.reclaimableBytes }
    return copy(
        totalReclaimableBytes = (totalReclaimableBytes - removed).coerceAtLeast(0L),
        byBucket = byBucket.mapValues { (bucket, list) ->
            if (bucket.isGhostDiet) list.filterNot { it.contentUri in targetUris } else list
        },
    )
}
