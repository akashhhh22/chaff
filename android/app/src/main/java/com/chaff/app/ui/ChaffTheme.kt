package com.chaff.app.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp

private val DarkScheme = darkColorScheme(
    primary = Color(0xFFE9C46A),
    onPrimary = Color(0xFF231A00),
    primaryContainer = Color(0xFF3A3014),
    onPrimaryContainer = Color(0xFFF9E3A6),
    secondary = Color(0xFFA7D7B8),
    onSecondary = Color(0xFF0F2A1B),
    secondaryContainer = Color(0xFF1D3B2A),
    onSecondaryContainer = Color(0xFFC9F0D6),
    background = Color(0xFF0F1512),
    onBackground = Color(0xFFECF2EE),
    surface = Color(0xFF161E1A),
    onSurface = Color(0xFFECF2EE),
    surfaceVariant = Color(0xFF212C26),
    onSurfaceVariant = Color(0xFFBDCBC2),
    outline = Color(0xFF33423A),
    error = Color(0xFFFFB4AB),
    onError = Color(0xFF561E19),
)

private val LightScheme = lightColorScheme(
    primary = Color(0xFF1B4332),
    onPrimary = Color(0xFFFFFFFF),
    primaryContainer = Color(0xFFD8EFE2),
    onPrimaryContainer = Color(0xFF0B2419),
    secondary = Color(0xFF7A5901),
    onSecondary = Color(0xFFFFFFFF),
    secondaryContainer = Color(0xFFF8E5B0),
    onSecondaryContainer = Color(0xFF261900),
    background = Color(0xFFF7F6F1),
    onBackground = Color(0xFF161D19),
    surface = Color(0xFFFFFFFF),
    onSurface = Color(0xFF161D19),
    surfaceVariant = Color(0xFFECEBE4),
    onSurfaceVariant = Color(0xFF3E4B43),
    outline = Color(0xFFCDD3CD),
    error = Color(0xFF9E2A2B),
    onError = Color(0xFFFFFFFF),
)

private val ChaffTypography = Typography(
    headlineMedium = TextStyle(
        fontSize = 26.sp,
        lineHeight = 32.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.5).sp,
        fontFeatureSettings = "tnum",
    ),
    titleLarge = TextStyle(
        fontSize = 20.sp,
        lineHeight = 26.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = (-0.3).sp,
        fontFeatureSettings = "tnum",
    ),
    titleMedium = TextStyle(
        fontSize = 16.sp,
        lineHeight = 22.sp,
        fontWeight = FontWeight.SemiBold,
        fontFeatureSettings = "tnum",
    ),
    bodyMedium = TextStyle(
        fontSize = 14.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.Normal,
        fontFeatureSettings = "tnum",
    ),
    labelLarge = TextStyle(
        fontSize = 14.sp,
        lineHeight = 18.sp,
        fontWeight = FontWeight.SemiBold,
        fontFeatureSettings = "tnum",
    ),
    labelMedium = TextStyle(
        fontSize = 12.sp,
        lineHeight = 16.sp,
        fontWeight = FontWeight.Medium,
        fontFeatureSettings = "tnum",
    ),
)

@Composable
fun ChaffTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    content: @Composable () -> Unit,
) {
    MaterialTheme(
        colorScheme = if (darkTheme) DarkScheme else LightScheme,
        typography = ChaffTypography,
        content = content,
    )
}
