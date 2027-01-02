package com.chaff.app.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.path
import androidx.compose.ui.unit.dp
import com.chaff.app.model.SmartBucket

/**
 * Custom 24dp 2dp-stroke geometric vector icons (zero emoji glyphs, zero bloated icon-pack AARs).
 */
object ChaffIcons {
    private fun strokeIcon(name: String, block: ImageVector.Builder.() -> Unit): ImageVector =
        ImageVector.Builder(
            name = name,
            defaultWidth = 24.dp,
            defaultHeight = 24.dp,
            viewportWidth = 24f,
            viewportHeight = 24f,
        ).apply(block).build()

    val ShieldLock: ImageVector by lazy {
        strokeIcon("ShieldLock") {
            path(
                stroke = SolidColor(Color.White),
                strokeLineWidth = 2f,
                strokeLineCap = StrokeCap.Round,
                strokeLineJoin = StrokeJoin.Round,
            ) {
                moveTo(12f, 3f)
                lineTo(19f, 6f)
                verticalLineTo(11.5f)
                curveTo(19f, 16.2f, 16f, 19.8f, 12f, 21f)
                curveTo(8f, 19.8f, 5f, 16.2f, 5f, 11.5f)
                verticalLineTo(6f)
                close()
                moveTo(9.5f, 12f)
                lineTo(11.2f, 13.8f)
                lineTo(14.8f, 10f)
            }
        }
    }

    val MemesChat: ImageVector by lazy {
        strokeIcon("MemesChat") {
            path(
                stroke = SolidColor(Color.White),
                strokeLineWidth = 2f,
                strokeLineCap = StrokeCap.Round,
                strokeLineJoin = StrokeJoin.Round,
            ) {
                moveTo(4f, 5f)
                horizontalLineTo(20f)
                verticalLineTo(16f)
                horizontalLineTo(9f)
                lineTo(4f, 20f)
                close()
                moveTo(8f, 9f)
                horizontalLineTo(16f)
                moveTo(8f, 12.5f)
                horizontalLineTo(13.5f)
            }
        }
    }

    val DuplicatesStack: ImageVector by lazy {
        strokeIcon("DuplicatesStack") {
            path(
                stroke = SolidColor(Color.White),
                strokeLineWidth = 2f,
                strokeLineCap = StrokeCap.Round,
                strokeLineJoin = StrokeJoin.Round,
            ) {
                moveTo(8f, 8f)
                horizontalLineTo(19f)
                verticalLineTo(19f)
                horizontalLineTo(8f)
                close()
                moveTo(5f, 15f)
                verticalLineTo(5f)
                horizontalLineTo(15f)
            }
        }
    }

    val ScreenshotPhone: ImageVector by lazy {
        strokeIcon("ScreenshotPhone") {
            path(
                stroke = SolidColor(Color.White),
                strokeLineWidth = 2f,
                strokeLineCap = StrokeCap.Round,
                strokeLineJoin = StrokeJoin.Round,
            ) {
                moveTo(7f, 3f)
                horizontalLineTo(17f)
                verticalLineTo(21f)
                horizontalLineTo(7f)
                close()
                moveTo(10f, 18f)
                horizontalLineTo(14f)
            }
        }
    }

    val PocketBlur: ImageVector by lazy {
        strokeIcon("PocketBlur") {
            path(
                stroke = SolidColor(Color.White),
                strokeLineWidth = 2f,
                strokeLineCap = StrokeCap.Round,
                strokeLineJoin = StrokeJoin.Round,
            ) {
                moveTo(12f, 4f)
                curveTo(16.4f, 4f, 20f, 7.6f, 20f, 12f)
                curveTo(20f, 16.4f, 16.4f, 20f, 12f, 20f)
                curveTo(7.6f, 20f, 4f, 16.4f, 4f, 12f)
                curveTo(4f, 7.6f, 7.6f, 4f, 12f, 4f)
                close()
                moveTo(8.5f, 8.5f)
                lineTo(15.5f, 15.5f)
            }
        }
    }

    val GhostDietCompress: ImageVector by lazy {
        strokeIcon("GhostDietCompress") {
            path(
                stroke = SolidColor(Color.White),
                strokeLineWidth = 2f,
                strokeLineCap = StrokeCap.Round,
                strokeLineJoin = StrokeJoin.Round,
            ) {
                moveTo(4f, 9f)
                horizontalLineTo(9f)
                verticalLineTo(4f)
                moveTo(20f, 9f)
                horizontalLineTo(15f)
                verticalLineTo(4f)
                moveTo(4f, 15f)
                horizontalLineTo(9f)
                verticalLineTo(20f)
                moveTo(20f, 15f)
                horizontalLineTo(15f)
                verticalLineTo(20f)
            }
        }
    }

    val Check: ImageVector by lazy {
        strokeIcon("Check") {
            path(
                stroke = SolidColor(Color.White),
                strokeLineWidth = 2.4f,
                strokeLineCap = StrokeCap.Round,
                strokeLineJoin = StrokeJoin.Round,
            ) {
                moveTo(5f, 12.5f)
                lineTo(10f, 17.5f)
                lineTo(19f, 7.5f)
            }
        }
    }

    val SocialApps: ImageVector by lazy {
        strokeIcon("SocialApps") {
            path(
                stroke = SolidColor(Color.White),
                strokeLineWidth = 2f,
                strokeLineCap = StrokeCap.Round,
                strokeLineJoin = StrokeJoin.Round,
            ) {
                moveTo(4f, 6f)
                horizontalLineTo(15f)
                verticalLineTo(13f)
                horizontalLineTo(8f)
                lineTo(4f, 16f)
                close()
                moveTo(10f, 16f)
                horizontalLineTo(16f)
                lineTo(20f, 19f)
                verticalLineTo(10f)
                horizontalLineTo(18f)
            }
        }
    }

    val BurstFrames: ImageVector by lazy {
        strokeIcon("BurstFrames") {
            path(
                stroke = SolidColor(Color.White),
                strokeLineWidth = 2f,
                strokeLineCap = StrokeCap.Round,
                strokeLineJoin = StrokeJoin.Round,
            ) {
                moveTo(10f, 6f)
                horizontalLineTo(20f)
                verticalLineTo(18f)
                horizontalLineTo(10f)
                close()
                moveTo(7f, 8f)
                verticalLineTo(16f)
                moveTo(4f, 10f)
                verticalLineTo(14f)
            }
        }
    }

    fun forBucket(bucket: SmartBucket): ImageVector = when (bucket) {
        SmartBucket.SOCIAL -> SocialApps
        SmartBucket.MEMES -> MemesChat
        SmartBucket.BURSTS -> BurstFrames
        SmartBucket.DUPLICATES -> DuplicatesStack
        SmartBucket.SCREENSHOTS -> ScreenshotPhone
        SmartBucket.POCKET_BLUR -> PocketBlur
        SmartBucket.GHOST_DIET -> GhostDietCompress
    }
}
