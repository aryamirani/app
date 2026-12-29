package chat.estuary.ui.email

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import chat.estuary.app.LocalApp
import chat.estuary.core.EmailProvider
import chat.estuary.core.EmailSecurity
import chat.estuary.core.NetworkKind
import chat.estuary.resources.*
import chat.estuary.ui.chatinfo.InfoRow
import chat.estuary.ui.common.AppBackHandler
import chat.estuary.ui.common.AuthScaffold
import chat.estuary.ui.common.PasswordField
import chat.estuary.ui.common.coreViewModel
import chat.estuary.ui.login.BusyButton
import chat.estuary.ui.login.WaitingForBrowser
import chat.estuary.ui.settings.SettingsCard
import org.jetbrains.compose.resources.stringResource

/**
 * Adds a mailbox, or ([accountId]) gives one that's here a new password or other servers.
 * [onBack] leaves the screen from its first step; [onDone] runs once the servers accepted it.
 */
@Composable
fun EmailSignInScreen(onBack: () -> Unit, onDone: () -> Unit, modifier: Modifier = Modifier, accountId: String? = null) {
    val platform = LocalApp.current.platform
    val viewModel = coreViewModel(key = "email-sign-in:${accountId.orEmpty()}") { EmailSignInViewModel(it, platform, accountId) }
    val state by viewModel.state.collectAsStateWithLifecycle()
    LaunchedEffect(viewModel) { viewModel.done.collect { onDone() } }
    LaunchedEffect(viewModel) {
        viewModel.openBrowser.collect { if (!platform.openSignInPage(it)) viewModel.onBrowserUnavailable(it) }
    }
    AppBackHandler(enabled = accountId == null && state.step != EmailStep.Address) { viewModel.back() }

    val again = accountId != null
    AuthScaffold(
        network = NetworkKind.EMAIL,
        title = when {
            again -> stringResource(Res.string.email_change_title)
            else -> stringResource(Res.string.email_sign_in_title)
        },
        subtitle = when {
            again -> state.address + "\n" + stringResource(Res.string.email_change_subtitle)
            state.step != EmailStep.Address -> state.address
            else -> stringResource(Res.string.email_sign_in_subtitle)
        },
        onBack = { if (!viewModel.back()) onBack() },
        modifier = modifier,
    ) {
        when (state.step) {
            EmailStep.Address -> AddressStep(state, viewModel)
            EmailStep.Provider -> ProviderStep(state, viewModel)
            EmailStep.SignIn -> when {
                state.isMicrosoft -> MicrosoftStep(state, viewModel, again)
                // How this mailbox is signed in to isn't known yet.
                again && !state.found && state.busy -> CircularProgressIndicator()
                else -> PasswordStep(state, viewModel, again)
            }
        }
        state.error?.let { error ->
            Text(error, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodyMedium)
        }
    }
}

@Composable
private fun AddressStep(state: EmailSignInState, viewModel: EmailSignInViewModel) {
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        OutlinedTextField(
            value = state.address,
            onValueChange = viewModel::onAddressChange,
            label = { Text(stringResource(Res.string.email_address)) },
            singleLine = true,
            enabled = !state.busy,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Email, imeAction = ImeAction.Next),
            modifier = Modifier.fillMaxWidth(),
        )
        SenderNameField(state.senderName, viewModel::onSenderNameChange, enabled = !state.busy, onDone = viewModel::findServers)
        BusyButton(
            text = stringResource(Res.string.action_continue),
            busy = state.busy,
            enabled = looksLikeAddress(state.address),
            onClick = viewModel::findServers,
        )
        if (state.busy) {
            Text(
                stringResource(Res.string.email_finding),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
internal fun SenderNameField(value: String, onValueChange: (String) -> Unit, enabled: Boolean, onDone: () -> Unit) {
    OutlinedTextField(
        value = value,
        onValueChange = onValueChange,
        label = { Text(stringResource(Res.string.email_sender_name)) },
        supportingText = { Text(stringResource(Res.string.email_sender_name_hint)) },
        singleLine = true,
        enabled = enabled,
        keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Words, imeAction = ImeAction.Done),
        keyboardActions = KeyboardActions(onDone = { onDone() }),
        modifier = Modifier.fillMaxWidth(),
    )
}

@Composable
private fun PasswordStep(state: EmailSignInState, viewModel: EmailSignInViewModel, again: Boolean) {
    val provider = state.servers.provider
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        ProviderGuide(provider, state.servers.incoming.host)
        if (!state.found && !state.busy) {
            Text(stringResource(Res.string.email_not_found), style = MaterialTheme.typography.bodyMedium)
        }
        val ready = state.servers.toSettings() != null && (again || state.password.isNotEmpty())
        PasswordField(
            value = state.password,
            onValueChange = viewModel::onPasswordChange,
            label = stringResource(if (provider == EmailProvider.OTHER) Res.string.email_password else Res.string.email_app_password),
            leadingIcon = { Icon(Icons.Default.Lock, contentDescription = null) },
            enabled = !state.busy,
            onDone = { if (ready) viewModel.signIn() },
            modifier = Modifier.fillMaxWidth(),
        )
        FlowRow {
            TextButton(onClick = viewModel::toggleServers) { Text(stringResource(Res.string.email_servers_show)) }
            // The servers of a work or school can be in front of a mailbox at Microsoft.
            if (!again && provider == EmailProvider.OTHER) {
                TextButton(onClick = { viewModel.choose(EmailProvider.MICROSOFT) }, enabled = !state.busy) {
                    Text(stringResource(Res.string.email_is_microsoft))
                }
            }
        }
        AnimatedVisibility(state.serversShown) {
            ServersFields(state.servers, viewModel::onServersChange, enabled = !state.busy)
        }
        BusyButton(
            text = stringResource(Res.string.email_sign_in),
            busy = state.busy,
            enabled = ready,
            onClick = viewModel::signIn,
        )
    }
}

/** For an address that doesn't say where its mailbox is, as those of schools and companies. */
@Composable
private fun ProviderStep(state: EmailSignInState, viewModel: EmailSignInViewModel) {
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(stringResource(Res.string.email_provider_question), style = MaterialTheme.typography.titleMedium)
        Text(
            stringResource(Res.string.email_provider_hint),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        SettingsCard {
            listOf(
                Triple(EmailProvider.MICROSOFT, Res.string.email_provider_microsoft, Res.string.email_provider_microsoft_hint),
                Triple(EmailProvider.GOOGLE, Res.string.email_provider_google, Res.string.email_provider_google_hint),
                Triple(EmailProvider.OTHER, Res.string.email_provider_other, Res.string.email_provider_other_hint),
            ).forEach { (provider, name, hint) ->
                InfoRow(title = stringResource(name), subtitle = stringResource(hint), enabled = !state.busy) { viewModel.choose(provider) }
            }
        }
    }
}

/** A mailbox at Microsoft: signing in happens on their page. */
@Composable
private fun MicrosoftStep(state: EmailSignInState, viewModel: EmailSignInViewModel, again: Boolean) {
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(stringResource(Res.string.email_microsoft_text), style = MaterialTheme.typography.bodyMedium)
        if (state.inBrowser) {
            WaitingForBrowser(state.signInUrl, onOpenAgain = viewModel::signInWithMicrosoft, onCancel = viewModel::cancelBrowser)
        } else {
            BusyButton(
                text = stringResource(Res.string.email_microsoft_sign_in),
                busy = state.busy,
                enabled = true,
                onClick = viewModel::signInWithMicrosoft,
            )
        }
        Guide(
            stringResource(Res.string.email_microsoft_work_title),
            listOf(stringResource(Res.string.email_microsoft_work_text)),
            open = stringResource(Res.string.email_microsoft_work_open) to MICROSOFT_HELP,
        )
        if (!again) {
            TextButton(onClick = { viewModel.choose(EmailProvider.OTHER) }, enabled = !state.busy && !state.inBrowser) {
                Text(stringResource(Res.string.email_not_microsoft))
            }
        }
    }
}

/** What a work or school has to do before its people can sign in, and how to ask for it. */
private const val MICROSOFT_HELP = "https://estuary.chat/microsoft"

/** What signing in takes with [provider], and where to get it. */
@Composable
private fun ProviderGuide(provider: EmailProvider, host: String) {
    when (provider) {
        EmailProvider.GOOGLE -> Guide(
            stringResource(Res.string.email_google_title),
            listOf(
                "1. " + stringResource(Res.string.email_google_step1),
                "2. " + stringResource(Res.string.email_google_step2),
                "3. " + stringResource(Res.string.email_google_step3),
            ),
            note = stringResource(Res.string.email_google_note),
            open = stringResource(Res.string.email_google_open) to "https://myaccount.google.com/apppasswords",
        )
        EmailProvider.APPLE -> Guide(
            stringResource(Res.string.email_apple_title),
            listOf(stringResource(Res.string.email_apple_text)),
            open = stringResource(Res.string.email_apple_open) to "https://account.apple.com/account/manage",
        )
        EmailProvider.YAHOO -> Guide(
            stringResource(Res.string.email_yahoo_title),
            listOf(stringResource(Res.string.email_yahoo_text)),
            open = stringResource(Res.string.email_yahoo_open) to
                if ("aol" in host) "https://login.aol.com/account/security" else "https://login.yahoo.com/account/security",
        )
        EmailProvider.FASTMAIL -> Guide(
            stringResource(Res.string.email_fastmail_title),
            listOf(stringResource(Res.string.email_fastmail_text)),
            open = stringResource(Res.string.email_fastmail_open) to "https://app.fastmail.com/settings/security",
        )
        // Has a step of its own.
        EmailProvider.MICROSOFT, EmailProvider.OTHER -> Unit
    }
}

@Composable
private fun Guide(title: String, steps: List<String>, note: String? = null, open: Pair<String, String>? = null) {
    val platform = LocalApp.current.platform
    Surface(
        shape = MaterialTheme.shapes.large,
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(16.dp)) {
            Text(title, style = MaterialTheme.typography.titleMedium)
            steps.forEach { Text(it, style = MaterialTheme.typography.bodyMedium) }
            open?.let { (label, url) ->
                FilledTonalButton(onClick = { platform.openInBrowser(url) }) { Text(label) }
            }
            note?.let {
                Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

@Composable
private fun ServersFields(servers: ServersForm, onChange: (ServersForm) -> Unit, enabled: Boolean) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        OutlinedTextField(
            value = servers.username,
            onValueChange = { onChange(servers.copy(username = it)) },
            label = { Text(stringResource(Res.string.email_username)) },
            singleLine = true,
            enabled = enabled,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Email, imeAction = ImeAction.Next),
            modifier = Modifier.fillMaxWidth(),
        )
        ServerRow(stringResource(Res.string.email_incoming), servers.incoming, enabled) { onChange(servers.copy(incoming = it)) }
        ServerRow(stringResource(Res.string.email_outgoing), servers.outgoing, enabled) { onChange(servers.copy(outgoing = it)) }
    }
}

@Composable
private fun ServerRow(title: String, server: ServerFields, enabled: Boolean, onChange: (ServerFields) -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(title, style = MaterialTheme.typography.titleSmall, modifier = Modifier.padding(top = 8.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedTextField(
                value = server.host,
                onValueChange = { onChange(server.copy(host = it)) },
                label = { Text(stringResource(Res.string.email_server)) },
                singleLine = true,
                enabled = enabled,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Next),
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = server.port,
                onValueChange = { typed -> onChange(server.copy(port = typed.filter(Char::isDigit).take(5))) },
                label = { Text(stringResource(Res.string.email_port)) },
                singleLine = true,
                enabled = enabled,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number, imeAction = ImeAction.Next),
                modifier = Modifier.width(96.dp),
            )
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            // Unencrypted only ever for a server on this same device (a mail bridge): the core
            // refuses it elsewhere.
            val offered = listOfNotNull(
                EmailSecurity.TLS,
                EmailSecurity.START_TLS,
                EmailSecurity.NONE.takeIf { isThisDevice(server.host) || server.security == EmailSecurity.NONE },
            )
            offered.forEach { security ->
                FilterChip(
                    selected = server.security == security,
                    onClick = { onChange(server.copy(security = security)) },
                    enabled = enabled,
                    label = {
                        Text(
                            stringResource(
                                when (security) {
                                    EmailSecurity.TLS -> Res.string.email_security_tls
                                    EmailSecurity.START_TLS -> Res.string.email_security_starttls
                                    EmailSecurity.NONE -> Res.string.email_security_none
                                },
                            ),
                        )
                    },
                )
            }
        }
    }
}

private fun isThisDevice(host: String) = host.trim().lowercase().let { it == "localhost" || it.startsWith("127.") || it == "::1" }

private val ADDRESS = Regex("^[^\\s@<>,;\"]+@[^\\s@<>,;\"]+\\.[^\\s@<>,;\".]+$")

/** Whether [text] could be an email address (the core has the last word). */
fun looksLikeAddress(text: String): Boolean = ADDRESS.matches(text.trim())
