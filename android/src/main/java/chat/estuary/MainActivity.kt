package chat.estuary

import chat.estuary.notifications.from
import android.content.Intent
import android.os.BadParcelableException
import android.os.Bundle
import android.widget.Toast
import java.util.UUID
import androidx.activity.enableEdgeToEdge
import chat.estuary.core.OAuthClient
import chat.estuary.links.DeepLinks
import chat.estuary.notifications.ChatTarget
import chat.estuary.share.sharePayloadFrom
import chat.estuary.ui.EstuaryApp

class MainActivity : EstuaryActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        if (savedInstanceState == null ||
            (savedInstanceState.getString(PENDING_SHARE_PROCESS)?.let { it != processId } == true)
        ) {
            handleIntent(intent)
        }
        setAppContent { EstuaryApp() }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIntent(intent)
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        if (intent.isShare() && (app.shareRequests.value != null || app.activeShare.value != null)) {
            outState.putString(PENDING_SHARE_PROCESS, processId)
        }
    }

    private fun Intent?.isShare(): Boolean = this?.action == Intent.ACTION_SEND || this?.action == Intent.ACTION_SEND_MULTIPLE

    private fun handleIntent(intent: Intent?) {
        if (intent.isShare()) {
            val share = try {
                sharePayloadFrom(this, intent)
            } catch (_: BadParcelableException) {
                null
            }
            if (share != null) app.requestShare(share)
            else Toast.makeText(this, R.string.share_empty, Toast.LENGTH_SHORT).show()
            return
        }
        // A notification or conversation shortcut asks for a chat.
        ChatTarget.from(intent)?.let {
            app.requestOpenChat(it)
            return
        }
        // The browser returns from OAuth sign-in to `chat.estuary:/oauth/callback?...`.
        val uri = intent?.data ?: return
        if (uri.scheme == OAuthClient.REDIRECT_SCHEME) {
            app.core.deliverOAuthRedirect(uri.toString())
            return
        }
        // Matrix, WhatsApp and estuary:// links from other apps and the browser.
        DeepLinks.handle(app, uri.toString())
    }

    private companion object {
        const val PENDING_SHARE_PROCESS = "pending_share_process"
        val processId = UUID.randomUUID().toString()
    }
}
