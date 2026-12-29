package chat.estuary.ui.email

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import chat.estuary.core.CoreException
import chat.estuary.core.CoreHolder
import chat.estuary.core.CoreState
import chat.estuary.core.EmailProvider
import chat.estuary.core.EmailSecurity
import chat.estuary.core.EmailServer
import chat.estuary.core.EmailSettings
import chat.estuary.core.MicrosoftLogin
import chat.estuary.core.SignInWith
import chat.estuary.core.userMessage
import chat.estuary.platform.Platform
import chat.estuary.resources.Res
import chat.estuary.resources.email_microsoft_expired
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.jetbrains.compose.resources.getString

/** One of a mailbox's servers as it's being typed. */
data class ServerFields(val host: String = "", val port: String = "", val security: EmailSecurity = EmailSecurity.TLS) {
    fun toServer(): EmailServer? {
        val number = port.trim().toUShortOrNull()?.takeIf { it > 0u } ?: return null
        val name = host.trim().ifEmpty { return null }
        return EmailServer(name, number, security)
    }

    companion object {
        fun of(server: EmailServer) = ServerFields(server.host, server.port.toString(), server.security)
    }
}

/** How a mailbox is reached, as it's being typed. */
data class ServersForm(
    val provider: EmailProvider = EmailProvider.OTHER,
    val username: String = "",
    val incoming: ServerFields = ServerFields(port = "993"),
    val outgoing: ServerFields = ServerFields(port = "465"),
) {
    /** `null` while something is missing. */
    fun toSettings(): EmailSettings? {
        val name = username.trim().ifEmpty { return null }
        return EmailSettings(provider, name, incoming.toServer() ?: return null, outgoing.toServer() ?: return null)
    }

    companion object {
        fun of(settings: EmailSettings) =
            ServersForm(settings.provider, settings.username, ServerFields.of(settings.incoming), ServerFields.of(settings.outgoing))
    }
}

/** [Provider]: nothing says where the mailbox is, so the user does. */
enum class EmailStep { Address, Provider, SignIn }

data class EmailSignInState(
    val step: EmailStep = EmailStep.Address,
    val address: String = "",
    val senderName: String = "",
    val password: String = "",
    val servers: ServersForm = ServersForm(),
    /** The servers were found out (else the user has to say). */
    val found: Boolean = false,
    val serversShown: Boolean = false,
    val busy: Boolean = false,
    /** The user is signing in on Microsoft's page, in the browser. */
    val inBrowser: Boolean = false,
    /** That page's link, shown to open by hand when no browser could be opened. */
    val signInUrl: String? = null,
    val error: String? = null,
) {
    val isMicrosoft: Boolean get() = servers.provider == EmailProvider.MICROSOFT
}

/**
 * Adds a mailbox: its address, from which the core finds out the servers, then the password, or for
 * a mailbox at Microsoft signing in on their page. For an account that is here already ([accountId])
 * only its password and servers change, and the password may be left empty to keep it.
 */
class EmailSignInViewModel(
    private val holder: CoreHolder,
    private val platform: Platform,
    private val accountId: String?,
) : ViewModel() {

    private val _state = MutableStateFlow(EmailSignInState(step = if (accountId == null) EmailStep.Address else EmailStep.SignIn))
    val state: StateFlow<EmailSignInState> = _state.asStateFlow()

    private val _done = Channel<Unit>(Channel.BUFFERED)

    /** The mailbox was added, or its sign-in changed. */
    val done: Flow<Unit> = _done.receiveAsFlow()

    private val _openBrowser = Channel<String>(Channel.BUFFERED)

    /** Pages to open for signing in. */
    val openBrowser: Flow<String> = _openBrowser.receiveAsFlow()

    /** What the servers were when this opened, to tell a change. */
    private var before: EmailSettings? = null

    private var microsoft: MicrosoftLogin? = null

    init {
        // The browser returns to the app, which parks the address it returned to in the holder.
        viewModelScope.launch {
            holder.pendingOAuthRedirect.filterNotNull().collect { finishMicrosoft() }
        }
        if (accountId != null) {
            run {
                val settings = holder.get().emailAccountSettings(accountId).settings
                val account = (holder.state.value as? CoreState.Running)?.accounts?.firstOrNull { it.id == accountId }
                before = settings
                _state.update { it.copy(address = account?.userId.orEmpty(), servers = ServersForm.of(settings), found = true) }
            }
        }
    }

    fun onAddressChange(value: String) = _state.update { it.copy(address = value, error = null) }
    fun onSenderNameChange(value: String) = _state.update { it.copy(senderName = value, error = null) }
    fun onPasswordChange(value: String) = _state.update { it.copy(password = value, error = null) }
    fun onServersChange(value: ServersForm) = _state.update { it.copy(servers = value, error = null) }
    fun toggleServers() = _state.update { it.copy(serversShown = !it.serversShown) }

    fun findServers() = run {
        val address = _state.value.address.trim()
        val settings = holder.get().findEmailSettings(address)
        _state.update {
            it.copy(
                step = if (settings == null) EmailStep.Provider else EmailStep.SignIn,
                address = address,
                servers = settings?.let(ServersForm::of) ?: ServersForm(username = address),
                found = settings != null,
                serversShown = false,
            )
        }
    }

    /** The user says that [provider] runs the mailbox; [EmailProvider.OTHER]: another one. */
    fun choose(provider: EmailProvider) = run {
        val address = _state.value.address
        val settings = holder.get().emailSettingsAt(provider, address)
        _state.update {
            it.copy(
                step = EmailStep.SignIn,
                servers = settings?.let(ServersForm::of) ?: ServersForm(username = address),
                found = settings != null,
                serversShown = settings == null,
            )
        }
    }

    /** Opens Microsoft's page; [finishMicrosoft] goes on when the browser returns. */
    fun signInWithMicrosoft() {
        if (_state.value.busy) return
        _state.update { it.copy(inBrowser = true, signInUrl = null, error = null) }
        viewModelScope.launch {
            try {
                val redirect = platform.prepareSignInReturn(SignInWith.Microsoft, holder::deliverOAuthRedirect)
                val login = holder.get().microsoftBeginLogin(_state.value.address.ifEmpty { null }, redirect)
                microsoft?.close()
                microsoft = login
                _openBrowser.send(login.url())
            } catch (e: CoreException) {
                cancelBrowser()
                _state.update { it.copy(error = e.userMessage()) }
            }
        }
    }

    /** No browser could be opened for [url]: it's shown, to open by hand. */
    fun onBrowserUnavailable(url: String) = _state.update { it.copy(signInUrl = url) }

    fun cancelBrowser() {
        platform.endSignIn()
        _state.update { it.copy(inBrowser = false, signInUrl = null) }
    }

    private fun finishMicrosoft() {
        val returned = holder.consumeOAuthRedirect() ?: return
        cancelBrowser()
        run {
            // Android may have ended the app while the browser was in front.
            val login = microsoft ?: throw CoreException.Authentication(getString(Res.string.email_microsoft_expired))
            if (accountId == null) {
                login.finish(returned, _state.value.senderName.trim().ifEmpty { null })
            } else {
                login.finishAgain(returned, accountId)
            }
            _done.send(Unit)
        }
    }

    fun signIn() = run {
        val current = _state.value
        val settings = current.servers.toSettings() ?: return@run
        if (accountId == null) {
            holder.get().signInEmail(current.address, current.password, current.senderName.trim().ifEmpty { null }, settings)
        } else {
            holder.get().changeEmailSignIn(accountId, current.password.ifEmpty { null }, settings.takeIf { it != before })
        }
        _state.update { it.copy(password = "") }
        _done.send(Unit)
    }

    /** Back to the address; `false` if there's no step to go back to. */
    fun back(): Boolean {
        val current = _state.value
        if (accountId != null || current.step == EmailStep.Address) return false
        cancelBrowser()
        _state.update { it.copy(step = EmailStep.Address, password = "", busy = false, error = null) }
        return true
    }

    override fun onCleared() {
        platform.endSignIn()
        microsoft?.close()
    }

    private fun run(action: suspend () -> Unit) {
        if (_state.value.busy) return
        _state.update { it.copy(busy = true, error = null) }
        viewModelScope.launch {
            try {
                action()
            } catch (e: CoreException) {
                _state.update { it.copy(error = e.userMessage()) }
            } finally {
                _state.update { it.copy(busy = false) }
            }
        }
    }
}
