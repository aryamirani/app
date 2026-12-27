package chat.estuary.desktop

import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import java.awt.Dimension
import java.awt.Window
import kotlin.math.roundToInt

/** The user's interface size, for the windows' own sizes (what's in them: EstuaryTheme). */
@Composable
internal fun interfaceScale(app: DesktopApp): Float {
    val appearance by app.appearance.state.collectAsState()
    return appearance.interfaceScale
}

/** Keeps the window at least [width] × [height] at interface size [scale], or nearly the screen's size if that's less. */
internal fun Window.keepAtLeast(width: Int, height: Int, scale: Float) {
    val screen = graphicsConfiguration?.bounds
    fun fitting(size: Int, most: Int?) = (size * scale).roundToInt().coerceAtMost(most?.let { it * 9 / 10 } ?: Int.MAX_VALUE)
    val least = Dimension(fitting(width, screen?.width), fitting(height, screen?.height))
    if (minimumSize != least) minimumSize = least
}
