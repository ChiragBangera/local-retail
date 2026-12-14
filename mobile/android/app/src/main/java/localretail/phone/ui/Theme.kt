package localretail.phone.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

// The phone app's look (UI/UX foundation §18): the product's own colours on Material 3, in soft
// clay shapes (Clay.kt), with big icons and few words. Light or dark follows the phone; the
// phone's own font, and its font size setting, are used as they are.

val LocalColours = staticCompositionLocalOf { Light }

/** True when the phone is in dark mode. */
val LocalDark = staticCompositionLocalOf { false }

/** The product's colours by their own names, for what Material's roles do not cover. */
val colours: Colours
    @Composable get() = LocalColours.current

private fun scheme(c: Colours, dark: Boolean): ColorScheme {
    val base = if (dark) darkColorScheme() else lightColorScheme()
    return base.copy(
        primary = c.accent, onPrimary = c.onAccent,
        primaryContainer = c.accentSoft, onPrimaryContainer = c.textPrimary, inversePrimary = c.accentSoft,
        secondary = c.textSecondary, onSecondary = c.surface,
        secondaryContainer = c.surfaceSunken, onSecondaryContainer = c.textPrimary,
        tertiary = c.info, onTertiary = c.onAccent, tertiaryContainer = c.infoSoft, onTertiaryContainer = c.textPrimary,
        background = c.canvas, onBackground = c.textPrimary,
        surface = c.canvas, onSurface = c.textPrimary,
        surfaceVariant = c.surfaceSunken, onSurfaceVariant = c.textSecondary,
        surfaceTint = Color.Transparent, inverseSurface = c.textPrimary, inverseOnSurface = c.canvas,
        error = c.danger, onError = c.onDanger, errorContainer = c.dangerSoft, onErrorContainer = c.textPrimary,
        outline = c.borderStrong, outlineVariant = c.border, scrim = Color.Black,
        surfaceBright = c.surfaceRaised, surfaceDim = c.canvas,
        surfaceContainerLowest = c.surface, surfaceContainerLow = c.surface, surfaceContainer = c.surface,
        surfaceContainerHigh = c.surfaceRaised, surfaceContainerHighest = c.surfaceRaised,
    )
}

/** Money, codes and timings line up digit under digit. */
val Figures = TextStyle(fontFeatureSettings = "tnum")

private val type = Typography().let { t ->
    t.copy(
        displayLarge = t.displayLarge.copy(fontSize = 72.sp, lineHeight = 76.sp, fontWeight = FontWeight.ExtraBold, letterSpacing = (-2).sp),
        displaySmall = t.displaySmall.copy(fontSize = 40.sp, lineHeight = 46.sp, fontWeight = FontWeight.ExtraBold, letterSpacing = (-1).sp),
        headlineMedium = t.headlineMedium.copy(fontSize = 28.sp, lineHeight = 34.sp, fontWeight = FontWeight.Bold),
        headlineSmall = t.headlineSmall.copy(fontSize = 24.sp, lineHeight = 32.sp, fontWeight = FontWeight.Bold),
        titleLarge = t.titleLarge.copy(fontSize = 20.sp, lineHeight = 28.sp, fontWeight = FontWeight.Bold),
        titleMedium = t.titleMedium.copy(fontSize = 17.sp, lineHeight = 24.sp, fontWeight = FontWeight.Bold),
        bodyLarge = t.bodyLarge.copy(fontSize = 16.sp, lineHeight = 24.sp),
        bodyMedium = t.bodyMedium.copy(fontSize = 15.sp, lineHeight = 22.sp),
        bodySmall = t.bodySmall.copy(fontSize = 13.sp, lineHeight = 18.sp),
        labelLarge = t.labelLarge.copy(fontSize = 16.sp, lineHeight = 22.sp, fontWeight = FontWeight.Bold),
    )
}

private val shapes = Shapes(
    extraSmall = RoundedCornerShape(4.dp),
    small = RoundedCornerShape(8.dp),
    medium = RoundedCornerShape(12.dp),
    large = RoundedCornerShape(16.dp),
    extraLarge = RoundedCornerShape(24.dp),
)

@Composable
fun OwnerTheme(dark: Boolean = isSystemInDarkTheme(), content: @Composable () -> Unit) {
    val c = if (dark) Dark else Light
    CompositionLocalProvider(LocalColours provides c, LocalDark provides dark) {
        MaterialTheme(colorScheme = scheme(c, dark), typography = type, shapes = shapes) {
            // Words drawn straight on the page, not in a Material surface, take the text colour too.
            CompositionLocalProvider(LocalContentColor provides c.textPrimary, content = content)
        }
    }
}
