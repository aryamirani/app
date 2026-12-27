package chat.estuary.platform

import androidx.compose.material3.ColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.core.view.WindowCompat

@Composable
actual fun systemColorScheme(dark: Boolean): ColorScheme? {
    val context = LocalContext.current
    // The same scheme until the system's colours (a configuration change) or darkness change: a
    // new one each time would recompose everything under the theme (its colours are a static local).
    val configuration = LocalConfiguration.current
    return remember(context, configuration, dark) {
        if (dark) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
    }
}

actual val systemColorsFromAccent: Boolean = false

actual val interfaceScales: ClosedFloatingPointRange<Float> = 0.85f..1.3f

/** The activity's view is made at that scale (EstuaryActivity): a pop-up starts from its context's, not from what's set here. */
@Composable
actual fun InterfaceScale(scale: Float, content: @Composable () -> Unit) = content()

actual val hasSystemColors: Boolean = true

@Composable
actual fun SystemBarsAppearance(dark: Boolean) {
    val view = LocalView.current
    if (view.isInEditMode) return
    SideEffect {
        val window = view.context.findActivity()?.window ?: return@SideEffect
        WindowCompat.getInsetsController(window, view).apply {
            isAppearanceLightStatusBars = !dark
            isAppearanceLightNavigationBars = !dark
        }
    }
}
