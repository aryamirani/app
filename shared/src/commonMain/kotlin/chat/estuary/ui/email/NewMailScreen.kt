package chat.estuary.ui.email

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import chat.estuary.app.LocalApp
import chat.estuary.core.ChatSummary
import chat.estuary.core.CoreException
import chat.estuary.core.CoreState
import chat.estuary.core.EmailPerson
import chat.estuary.core.EmailRecipients
import chat.estuary.core.NetworkKind
import chat.estuary.core.userMessage
import chat.estuary.resources.*
import chat.estuary.ui.create.AccountPicker
import kotlinx.coroutines.launch
import org.jetbrains.compose.resources.stringResource

/**
 * A new mail: who it goes to and what it's about. Its chat then opens, where it is written like
 * any other message. [to]: the person it was started for; [accountId]: the mailbox it goes out from,
 * unless the user picks another of theirs.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NewMailScreen(
    accountId: String,
    to: EmailPerson,
    subject: String,
    onBack: () -> Unit,
    onOpenChat: (ChatSummary) -> Unit,
    modifier: Modifier = Modifier,
) {
    val app = LocalApp.current
    val scope = rememberCoroutineScope()
    val snackbar = remember { SnackbarHostState() }
    val focus = remember { FocusRequester() }
    val edit = remember { RecipientsEdit(EmailRecipients(listOf(to), isCustom = true)) }
    var about by remember { mutableStateOf(subject) }
    // From another of the user's mailboxes, if they pick one.
    val core by app.core.state.collectAsStateWithLifecycle()
    val mailboxes = (core as? CoreState.Running)?.accounts.orEmpty().filter { it.network == NetworkKind.EMAIL }
    var fromId by remember { mutableStateOf(accountId) }
    val from = mailboxes.firstOrNull { it.id == fromId }
    var busy by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) { focus.requestFocus() }
    val ready = !busy && edit.hasAnyone
    fun write() {
        if (!edit.addTyped()) return
        val recipients = edit.people
        busy = true
        scope.launch {
            try {
                onOpenChat(app.core.get().startEmail(fromId, recipients, about.trim()))
            } catch (e: CoreException) {
                busy = false
                snackbar.showSnackbar(e.userMessage())
            }
        }
    }
    Scaffold(
        modifier = modifier,
        topBar = {
            TopAppBar(
                title = { Text(stringResource(Res.string.email_new_title)) },
                navigationIcon = {
                    IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(Res.string.action_back)) }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        Column(
            verticalArrangement = Arrangement.spacedBy(12.dp),
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 24.dp, vertical = 8.dp),
        ) {
            if (mailboxes.size > 1) {
                Text(
                    stringResource(Res.string.email_new_from),
                    style = MaterialTheme.typography.titleSmall,
                    color = MaterialTheme.colorScheme.primary,
                )
                AccountPicker(mailboxes, from, onSelect = { fromId = it.id }, contentPadding = PaddingValues(0.dp))
            } else if (from != null) {
                Text(
                    stringResource(Res.string.email_new_from) + ": " + from.userId,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            OutlinedTextField(
                value = about,
                onValueChange = { about = it },
                label = { Text(stringResource(Res.string.email_new_subject)) },
                singleLine = true,
                keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences, imeAction = ImeAction.Go),
                keyboardActions = KeyboardActions(onGo = { if (ready) write() }),
                modifier = Modifier.fillMaxWidth().focusRequester(focus),
            )
            RecipientsEditor(fromId, edit)
            Button(onClick = { write() }, enabled = ready, modifier = Modifier.fillMaxWidth().height(52.dp)) {
                Text(stringResource(Res.string.email_new_write))
            }
        }
    }
}
