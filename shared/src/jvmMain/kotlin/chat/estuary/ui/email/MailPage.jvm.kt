package chat.estuary.ui.email

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import chat.estuary.app.LocalApp
import chat.estuary.resources.*
import chat.estuary.widgets.EmbeddedMailPage
import chat.estuary.widgets.NativeWebViews
import chat.estuary.widgets.WidgetHostServer
import org.jetbrains.compose.resources.stringResource

/*
 * The desktop: the page is served by the app to this computer only, at an address nobody can
 * guess and only while it's shown (WidgetHostServer), and laid over the window in the system's
 * web view; where there's none, the same address opens in the browser.
 */
@Composable
actual fun MailPage(html: String, pictures: Boolean, background: Color, onOpenLink: (String) -> Unit, modifier: Modifier) {
    val openLink by rememberUpdatedState(onOpenLink)
    key(html, pictures) {
        val served = remember { WidgetHostServer.publish(html, pictures) }
        val embedded = remember { if (NativeWebViews.available) EmbeddedMailPage(served.address, background) { openLink(it) } else null }
        DisposableEffect(served) {
            onDispose {
                embedded?.close()
                served.close()
            }
        }
        // (Not `return@key` in the first case: Kotlin makes a class of it that the JVM refuses.)
        if (embedded != null && !embedded.failed) embedded.Show(modifier) else InBrowser(served.address, modifier)
    }
}

/** Without a web view: the mail opens in the browser, from [address]. */
@Composable
private fun InBrowser(address: String, modifier: Modifier) {
    val platform = LocalApp.current.platform
    Column(
        verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
        modifier = modifier.padding(24.dp),
    ) {
        Text(
            stringResource(Res.string.email_original_browser),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
        FilledTonalButton(onClick = { platform.openInBrowser(address) }) {
            Text(stringResource(Res.string.email_original_browser_open))
        }
    }
}
