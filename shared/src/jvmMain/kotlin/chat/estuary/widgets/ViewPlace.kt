package chat.estuary.widgets

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.awt.ComposeWindow
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import chat.estuary.app.LocalApp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import java.security.SecureRandom
import kotlin.math.roundToInt

/** What a view of the system's shows, told what the view says ([NativeWebViews.tell]). */
internal interface NativePage {
    fun onNative(kind: Int, text: String)
}

/** A random name nobody can guess. */
internal fun newSecret(): String = ByteArray(32).also { SecureRandom().nextBytes(it) }.joinToString("") { "%02x".format(it) }

/** Where a view goes when it's made: the window, where the engine keeps its data, and its place in it. */
internal class ViewStart(val window: Long, val dataDir: String, val x: Int, val y: Int, val width: Int, val height: Int, val visible: Boolean)

/**
 * Keeps view [id] over the part of the window where [Show] is (one place at a time; moving it only
 * moves the view, nothing reloads). It hides while nothing shows it, or while something of the
 * app's covers it ([NativeOverlays]). [create] makes the view, the first time it has a place. All
 * of it on the UI thread.
 */
internal class ViewPlace(
    private val host: WebViewHost,
    private val id: Long,
    /** In a widget's dialog: over the other pages, not hidden by its own dialog. */
    private val inDialog: Boolean,
    private val create: (ViewStart) -> Unit,
) {
    var created = false
        private set
    private var bounds: Rect? = null
    private var shown = false
    private var closed = false

    /** Which [Show] places the view: the newest. */
    private var placer = 0

    private fun place(window: ComposeWindow, rect: Rect, dataDir: String) {
        if (closed || rect.width < 1f || rect.height < 1f) return
        if (rect == bounds && created) return
        bounds = rect
        val x = rect.left.roundToInt()
        val y = rect.top.roundToInt()
        val width = rect.width.roundToInt()
        val height = rect.height.roundToInt()
        if (!created) {
            created = true
            // Shown from the start unless something covers it: WebView2 made hidden, then shown
            // without a resize, could stay blank (the side pane's first open).
            shown = !NativeOverlays.covers(inDialog)
            create(ViewStart(NativeWebViews.handleOf(window), dataDir, x, y, width, height, shown))
        } else {
            host.bounds(id, x, y, width, height)
        }
    }

    private fun setShown(visible: Boolean) {
        if (shown == visible) return
        shown = visible
        if (created && !closed) host.visible(id, visible)
    }

    /** [background]: what shows until the view does. */
    @Composable
    fun Show(modifier: Modifier, background: Color = MaterialTheme.colorScheme.surfaceContainerLowest) {
        val window = LocalWidgetWindow.current
        val dataDir = LocalApp.current.platform.dataDir("webview")
        val token = remember { ++placer }
        val covered = NativeOverlays.covers(inDialog)
        Box(
            modifier
                .background(background)
                .onGloballyPositioned { coordinates ->
                    if (window != null && token == placer) place(window, coordinates.boundsInWindow(), dataDir)
                },
        )
        LaunchedEffect(covered, token) {
            if (token == placer) setShown(!covered)
        }
        DisposableEffect(token) {
            onDispose {
                // Another place may already have it; only the last one hides it.
                if (token == placer) setShown(false)
            }
        }
    }

    fun close() {
        if (closed) return
        closed = true
        if (created) host.destroy(id)
    }
}

/**
 * A mail's page (at [address], served by [WidgetHostServer]) in a view that runs no scripts, keeps
 * nothing, and never leaves the page: a link in it goes to [onOpenLink]. [background]: the page's.
 */
internal class EmbeddedMailPage(
    private val address: String,
    private val background: Color,
    private val onOpenLink: (String) -> Unit,
) : NativePage {
    private val host = checkNotNull(NativeWebViews.host)
    private val id = NativeWebViews.register(this)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private val place = ViewPlace(host, id, inDialog = false) { start ->
        host.create(
            id, start.window, address, address, newSecret(), start.dataDir,
            start.x, start.y, start.width, start.height, start.visible,
            page = background.copy(alpha = 1f).toArgb(),
        )
    }

    /** The view couldn't be made. */
    var failed by mutableStateOf(false)
        private set

    override fun onNative(kind: Int, text: String) {
        scope.launch {
            when (kind) {
                NativeWebViews.OPEN -> onOpenLink(text)
                NativeWebViews.FAILED -> {
                    NativeWebViews.broken = true
                    failed = true
                }
            }
        }
    }

    @Composable
    fun Show(modifier: Modifier) = place.Show(modifier, background)

    fun close() {
        NativeWebViews.unregister(id)
        place.close()
        scope.cancel()
    }
}
