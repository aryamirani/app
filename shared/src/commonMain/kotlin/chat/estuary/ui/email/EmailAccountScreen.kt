package chat.estuary.ui.email

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import chat.estuary.ui.common.ScrollColumn
import chat.estuary.app.LocalApp
import chat.estuary.core.CoreException
import chat.estuary.core.EmailAccountSettings
import chat.estuary.core.EmailProvider
import chat.estuary.core.EmailServer
import chat.estuary.core.userMessage
import chat.estuary.resources.*
import chat.estuary.ui.chatinfo.ChoiceDialog
import chat.estuary.ui.chatinfo.InfoRow
import chat.estuary.ui.settings.SectionTitle
import chat.estuary.ui.settings.SettingsCard
import chat.estuary.ui.settings.foundSetting
import kotlinx.coroutines.launch
import org.jetbrains.compose.resources.getString
import org.jetbrains.compose.resources.stringResource

/** How far back mail can be kept on this device, in days (`null`: all of it). */
private val keptDays: List<UInt?> = listOf(30u, 90u, 365u, null)

/** An email account's own settings: the name on sent mails, how much is kept here, signing in. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun EmailAccountScreen(accountId: String, onBack: () -> Unit, onSignIn: () -> Unit, modifier: Modifier = Modifier) {
    val app = LocalApp.current
    val scope = rememberCoroutineScope()
    val snackbar = remember { SnackbarHostState() }
    var account by remember { mutableStateOf<EmailAccountSettings?>(null) }
    var name by remember { mutableStateOf("") }
    var choosingDays by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var reload by remember { mutableIntStateOf(0) }
    LaunchedEffect(accountId, reload) {
        try {
            val read = app.core.get().emailAccountSettings(accountId)
            // What the user typed meanwhile stays.
            if (name == account?.senderName.orEmpty()) name = read.senderName.orEmpty()
            account = read
        } catch (e: CoreException) {
            snackbar.showSnackbar(e.userMessage())
        }
    }
    fun change(action: suspend () -> Unit) {
        busy = true
        scope.launch {
            val said = try {
                action()
                account = app.core.get().emailAccountSettings(accountId)
                getString(Res.string.email_saved)
            } catch (e: CoreException) {
                reload++
                e.userMessage()
            }
            busy = false
            snackbar.showSnackbar(said)
        }
    }
    val current = account
    if (choosingDays && current != null) {
        ChoiceDialog(
            title = stringResource(Res.string.email_days),
            options = keptDays.map { daysLabel(it) },
            selected = keptDays.indexOf(current.days),
            onDismiss = { choosingDays = false },
        ) { i ->
            choosingDays = false
            if (keptDays[i] != current.days) change { app.core.get().setEmailDays(accountId, keptDays[i]) }
        }
    }
    Scaffold(
        modifier = modifier,
        topBar = {
            TopAppBar(
                title = { Text(stringResource(Res.string.email_account_title)) },
                navigationIcon = {
                    IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(Res.string.action_back)) }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        if (current == null) {
            Box(Modifier.fillMaxSize().padding(padding), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
            return@Scaffold
        }
        ScrollColumn(
            verticalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier.fillMaxSize().padding(padding),
            inside = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
        ) {
            val isMicrosoft = current.settings.provider == EmailProvider.MICROSOFT
            val changed = name.trim() != current.senderName.orEmpty()
            val saveName = { change { app.core.get().setOwnProfile(accountId, name.trim(), null, null) } }
            Column(Modifier.foundSetting(stringResource(Res.string.email_sender_name))) {
                SenderNameField(name, { name = it }, enabled = !busy, onDone = { if (changed) saveName() })
                if (changed) {
                    TextButton(onClick = saveName, enabled = !busy, modifier = Modifier.align(Alignment.End)) {
                        Text(stringResource(Res.string.action_save))
                    }
                }
            }
            SettingsCard {
                Box(Modifier.foundSetting(stringResource(Res.string.email_days))) {
                    InfoRow(
                        painterIcon = Res.drawable.ic_history,
                        title = stringResource(Res.string.email_days),
                        subtitle = daysLabel(current.days) + "\n" + stringResource(Res.string.email_days_hint),
                        enabled = !busy,
                    ) { choosingDays = true }
                }
                Box(Modifier.foundSetting(stringResource(Res.string.email_change_password))) {
                    val again = if (isMicrosoft) Res.string.email_change_title else Res.string.email_change_password
                    InfoRow(Icons.Default.Lock, stringResource(again), enabled = !busy, onClick = onSignIn)
                }
            }
            SectionTitle(stringResource(Res.string.email_servers))
            SettingsCard {
                InfoRow(title = stringResource(Res.string.email_username), subtitle = current.settings.username)
                if (isMicrosoft) {
                    InfoRow(title = stringResource(Res.string.email_server), subtitle = serverText(current.settings.incoming))
                } else {
                    InfoRow(title = stringResource(Res.string.email_incoming), subtitle = serverText(current.settings.incoming))
                    InfoRow(title = stringResource(Res.string.email_outgoing), subtitle = serverText(current.settings.outgoing))
                }
            }
            Text(
                stringResource(Res.string.email_not_encrypted_account),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
            )
        }
    }
}

private fun serverText(server: EmailServer) = "${server.host}:${server.port}"

@Composable
private fun daysLabel(days: UInt?): String = when (days) {
    null -> stringResource(Res.string.email_days_all)
    30u -> stringResource(Res.string.email_days_30)
    365u -> stringResource(Res.string.email_days_365)
    else -> stringResource(Res.string.email_days_90)
}
