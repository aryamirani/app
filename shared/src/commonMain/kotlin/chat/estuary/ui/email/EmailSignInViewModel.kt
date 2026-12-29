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
import chat.estuary.core.userMessage
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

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

enum class EmailStep { Address, Password }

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
    val error: String? = null,
)

/**
 * Adds a mailbox: its address, from which the core finds out the servers, then the password. For
 * an account that is here already ([accountId]) only its password and servers change, and the
 * password may be left empty to keep it.
 */
class EmailSignInViewModel(private val holder: CoreHolder, private val accountId: String?) : ViewModel() {

    private val _state = MutableStateFlow(EmailSignInState(step = if (accountId == null) EmailStep.Address else EmailStep.Password))
    val state: StateFlow<EmailSignInState> = _state.asStateFlow()

    private val _done = Channel<Unit>(Channel.BUFFERED)

    /** The mailbox was added, or its sign-in changed. */
    val done: Flow<Unit> = _done.receiveAsFlow()

    /** What the servers were when this opened, to tell a change. */
    private var before: EmailSettings? = null

    init {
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
                step = EmailStep.Password,
                address = address,
                servers = settings?.let(ServersForm::of) ?: ServersForm(username = address),
                found = settings != null,
                serversShown = settings == null,
            )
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
        _state.update { it.copy(step = EmailStep.Address, password = "", busy = false, error = null) }
        return true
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
