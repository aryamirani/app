package chat.estuary.desktop

import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import chat.estuary.links.DeepLinks
import chat.estuary.links.parseWhatsAppLink
import chat.estuary.prefs.AppPrefs
import chat.estuary.ui.timeline.parseMatrixLink

/**
 * Opens links for everything in [content]: Matrix links, and the WhatsApp links Estuary can open
 * (unless [AppPrefs.whatsAppLinksInBrowser] is on), in Estuary's main window, [toFront] bringing it
 * forward; others as the system does. Android's counterpart is `AppLinks`.
 */
@Composable
internal fun DesktopLinks(app: DesktopApp, toFront: () -> Unit, content: @Composable () -> Unit) {
    val system = LocalUriHandler.current
    val handler = remember(app, system, toFront) {
        object : UriHandler {
            override fun openUri(uri: String) {
                val here = parseMatrixLink(uri) != null ||
                    (parseWhatsAppLink(uri) != null && !app.prefs.current.whatsAppLinksInBrowser)
                if (here && DeepLinks.handle(app, uri)) toFront() else system.openUri(uri)
            }
        }
    }
    CompositionLocalProvider(LocalUriHandler provides handler, content = content)
}
