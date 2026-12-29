package chat.estuary.ui.create

import chat.estuary.app.LocalApp
import chat.estuary.platform.AppPermission
import chat.estuary.platform.rememberPermission
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import chat.estuary.core.Account
import chat.estuary.core.ChatSummary
import chat.estuary.core.CoreException
import chat.estuary.core.CoreHolder
import chat.estuary.core.CoreState
import chat.estuary.core.NetworkKind
import chat.estuary.core.userMessage
import chat.estuary.links.DeepLinks
import chat.estuary.links.roomLinkOf
import chat.estuary.resources.*
import chat.estuary.ui.email.MailLink
import chat.estuary.ui.email.mailLink
import chat.estuary.ui.common.coreViewModel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.launch
import org.jetbrains.compose.resources.stringResource

/** Which network a scanned code is for, from its text. */
fun networkOfCode(text: String): NetworkKind? {
    val t = text.trim().lowercase()
    return when {
        t.startsWith("https://matrix.to/") || t.startsWith("matrix:") || t.startsWith("@") -> NetworkKind.MATRIX
        t.contains("wa.me/") || t.contains("chat.whatsapp.com/") || t.startsWith("whatsapp://") -> NetworkKind.WHATS_APP
        t.startsWith("mailto:") -> NetworkKind.EMAIL
        else -> null
    }
}

class ScanQrViewModel(private val holder: CoreHolder) : ViewModel() {
    private val _busy = MutableStateFlow(false)
    val busy: StateFlow<Boolean> = _busy.asStateFlow()

    private val _opened = Channel<ChatSummary>(Channel.BUFFERED)
    val opened: Flow<ChatSummary> = _opened.receiveAsFlow()

    private val _messages = Channel<String>(Channel.BUFFERED)
    val messages: Flow<String> = _messages.receiveAsFlow()

    /** The last code acted on, so a code held in view isn't handled again and again. */
    private var last: String? = null

    private val _mails = Channel<Pair<Account, MailLink>>(Channel.BUFFERED)

    /** Addresses to write a mail to, from an account of the user's. */
    val mails: Flow<Pair<Account, MailLink>> = _mails.receiveAsFlow()

    /**
     * Opens the chat a scanned code points to, on the first account of its network. A mail is
     * written on a screen of its own, where another mailbox can be picked.
     */
    /** Rooms and groups to look at before joining: the account, and the scanned link. */
    private val _rooms = Channel<Pair<String, String>>(Channel.BUFFERED)
    val rooms: Flow<Pair<String, String>> = _rooms.receiveAsFlow()

    fun onScanned(text: String, unsupported: String, noAccount: String) {
        if (_busy.value || text == last) return
        last = text
        val network = networkOfCode(text)
        if (network == null) {
            viewModelScope.launch { _messages.send(unsupported) }
            return
        }
        _busy.value = true
        viewModelScope.launch {
            try {
                val accounts = (holder.state.value as? CoreState.Running)?.accounts.orEmpty()
                val account = accounts.firstOrNull { it.network == network }
                val mail = mailLink(text.trim())
                if (account == null) {
                    _messages.send(noAccount)
                } else if (network == NetworkKind.EMAIL) {
                    if (mail != null) _mails.send(account to mail) else _messages.send(unsupported)
                } else if (roomLinkOf(text, server = "") != null) {
                    _rooms.send(account.id to text.trim())
                } else {
                    _opened.send(holder.get().startChat(account.id, text.trim()))
                }
            } catch (e: CoreException) {
                _messages.send(e.userMessage())
                last = null
            } finally {
                _busy.value = false
            }
        }
    }
}

/**
 * Scans a QR code with the camera: a matrix.to link (person, room or space), a WhatsApp
 * `wa.me` number or a group invite link, and opens the chat; or an email address to write to.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ScanQrScreen(
    onBack: () -> Unit,
    onOpenChat: (ChatSummary) -> Unit,
    onNewMail: (Account, MailLink) -> Unit,
    modifier: Modifier = Modifier,
) {
    val viewModel = coreViewModel { ScanQrViewModel(it) }
    val busy by viewModel.busy.collectAsStateWithLifecycle()
    val snackbar = remember { SnackbarHostState() }
    var granted by remember { mutableStateOf(false) }
    val request = rememberPermission(AppPermission.Camera) { granted = it }
    LaunchedEffect(Unit) { if (request.granted) granted = true else request.request() }
    LaunchedEffect(viewModel) { viewModel.opened.collect(onOpenChat) }
    val app = LocalApp.current
    LaunchedEffect(viewModel) { viewModel.rooms.collect { (account, room) -> DeepLinks.openRoom(app, account, room) } }
    LaunchedEffect(viewModel) { viewModel.mails.collect { (account, link) -> onNewMail(account, link) } }
    LaunchedEffect(viewModel) { viewModel.messages.collect { snackbar.showSnackbar(it) } }
    val unsupported = stringResource(Res.string.scan_unsupported)
    val noAccount = stringResource(Res.string.scan_no_account)

    Scaffold(
        modifier = modifier,
        snackbarHost = { SnackbarHost(snackbar) },
        topBar = {
            TopAppBar(
                title = { Text(stringResource(Res.string.scan_title)) },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(Res.string.action_back))
                    }
                },
            )
        },
    ) { padding ->
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(16.dp),
            modifier = Modifier.fillMaxSize().padding(padding).padding(16.dp),
        ) {
            if (granted) {
                Box(contentAlignment = Alignment.Center, modifier = Modifier.fillMaxWidth().weight(1f)) {
                    CameraPreview(
                        onCode = { viewModel.onScanned(it.text, unsupported, noAccount) },
                        modifier = Modifier.fillMaxSize(),
                    )
                    // A frame to aim with.
                    Box(
                        Modifier
                            .size(240.dp)
                            .border(BorderStroke(3.dp, Color.White.copy(alpha = 0.9f)), RoundedCornerShape(24.dp)),
                    )
                    if (busy) CircularProgressIndicator()
                }
                Text(
                    stringResource(Res.string.scan_hint),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
            } else {
                Text(
                    stringResource(Res.string.scan_permission),
                    style = MaterialTheme.typography.bodyLarge,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.padding(top = 48.dp),
                )
                Button(onClick = { request.request() }) {
                    Text(stringResource(Res.string.scan_allow_camera))
                }
            }
        }
    }
}
