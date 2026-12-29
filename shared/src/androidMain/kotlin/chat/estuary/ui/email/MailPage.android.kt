package chat.estuary.ui.email

import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import chat.estuary.resources.*
import org.jetbrains.compose.resources.stringResource

@Composable
actual fun MailPage(html: String, pictures: Boolean, background: Color, onOpenLink: (String) -> Unit, modifier: Modifier) {
    val openLink by rememberUpdatedState(onOpenLink)
    // A new view for each page: what a view may load is settled before it loads anything.
    key(html, pictures) {
        var failed by remember { mutableStateOf(false) }
        // (Not `return@key` after the first case: Kotlin makes a class of it that can't be loaded.)
        if (failed) {
            Box(modifier, contentAlignment = Alignment.Center) {
                Text(
                    stringResource(Res.string.email_original_failed),
                    color = MaterialTheme.colorScheme.error,
                    modifier = Modifier.padding(24.dp),
                )
            }
        } else AndroidView(
            modifier = modifier,
            factory = { context ->
                WebView(context).apply {
                    // Until the page is there.
                    setBackgroundColor(background.toArgb())
                    layoutParams = ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
                    settings.apply {
                        javaScriptEnabled = false
                        domStorageEnabled = false
                        allowFileAccess = false
                        allowContentAccess = false
                        blockNetworkLoads = !pictures
                        cacheMode = WebSettings.LOAD_NO_CACHE
                        setGeolocationEnabled(false)
                        // Mails are laid out for a wide window: shown whole, then zoomed by hand.
                        useWideViewPort = true
                        loadWithOverviewMode = true
                        builtInZoomControls = true
                        displayZoomControls = false
                    }
                    CookieManager.getInstance().setAcceptThirdPartyCookies(this, false)
                    webViewClient = object : WebViewClient() {
                        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                            openLink(request.url.toString())
                            return true
                        }

                        override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
                            failed = true
                            return true
                        }
                    }
                    loadDataWithBaseURL(null, html, "text/html", "utf-8", null)
                }
            },
            onRelease = { it.destroy() },
        )
    }
}
