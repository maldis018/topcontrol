package dev.aldis.topcontrol.ui

import android.os.Build
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext

/** Colors Material 3 has no role for. */
data class StatusColors(
    /** Muted, standby or outside the limits (the desktop app's amber). */
    val warning: Color,
    /** A live session. */
    val ok: Color,
)

val LocalStatusColors = staticCompositionLocalOf { StatusColors(Color.Unspecified, Color.Unspecified) }

private val FallbackLight = lightColorScheme(
    primary = Color(0xFF2F5D8A),
    secondary = Color(0xFF55606E),
    tertiary = Color(0xFF6B5778),
)
private val FallbackDark = darkColorScheme(
    primary = Color(0xFFA2C9FA),
    secondary = Color(0xFFBCC7DB),
    tertiary = Color(0xFFD6BEE4),
)

/**
 * Material 3 with the wallpaper's colors on Android 12 and up, a fixed
 * blue scheme before that, following the system's dark mode.
 */
@Composable
fun TopControlTheme(content: @Composable () -> Unit) {
    val dark = isSystemInDarkTheme()
    val context = LocalContext.current
    val scheme = when {
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.S ->
            if (dark) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
        dark -> FallbackDark
        else -> FallbackLight
    }
    val status = if (dark) {
        StatusColors(warning = Color(0xFFF2B84B), ok = Color(0xFF5FCB6B))
    } else {
        StatusColors(warning = Color(0xFFA85D00), ok = Color(0xFF2E8B3A))
    }
    CompositionLocalProvider(LocalStatusColors provides status) {
        MaterialTheme(colorScheme = scheme, content = content)
    }
}
