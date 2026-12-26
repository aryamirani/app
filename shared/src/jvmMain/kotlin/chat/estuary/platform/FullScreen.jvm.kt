package chat.estuary.platform

import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.runtime.Composable
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import chat.estuary.app.LocalApp

// The desktop: a layer over the whole window, closed with Escape or a click outside the picture.

@Composable
actual fun FullScreenDialog(onDismissRequest: () -> Unit, systemBarsShown: Boolean, content: @Composable () -> Unit) {
    Dialog(onDismissRequest = onDismissRequest, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        // Its toasts too ("Copied", "Saved"): the window's own are drawn behind this layer.
        val toasts = (LocalApp.current.platform as? DesktopPlatform)?.toasts
        if (toasts != null) ToastHost(toasts) { content() } else content()
    }
}

@Composable
actual fun viewerInsets(): WindowInsets = WindowInsets(0.dp)

@Composable
actual fun rememberChangingConfiguration(): () -> Boolean = { false }
