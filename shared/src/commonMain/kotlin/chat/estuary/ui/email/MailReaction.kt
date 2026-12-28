package chat.estuary.ui.email

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import chat.estuary.app.LocalApp
import chat.estuary.core.ChatRef
import chat.estuary.core.CoreException
import chat.estuary.core.EmailRecipients
import chat.estuary.core.TimelineEvent
import chat.estuary.core.userMessage
import chat.estuary.platform.toast
import chat.estuary.resources.*
import chat.estuary.ui.common.SheetDialog
import kotlinx.coroutines.launch
import org.jetbrains.compose.resources.stringResource

/** Whether reactions make sense for this message: a newsletter's sender wouldn't get them. */
val TimelineEvent.takesReactions: Boolean get() = email?.canReact ?: true

/**
 * Before reacting to the mail [event] with [emoji]: who gets it, as a reaction is a mail of its own
 * that can't be taken back.
 */
@Composable
fun MailReactionSheet(chat: ChatRef, event: TimelineEvent, emoji: String, onDismiss: () -> Unit) {
    val app = LocalApp.current
    val id = event.eventId
    var recipients by remember(id) { mutableStateOf<EmailRecipients?>(null) }
    LaunchedEffect(id, emoji) {
        if (id == null || !event.takesReactions) return@LaunchedEffect onDismiss()
        if (event.reactions.any { it.isOwn && it.key == emoji }) {
            app.platform.toast(Res.string.email_react_already)
            return@LaunchedEffect onDismiss()
        }
        try {
            recipients = app.core.get().emailReactionRecipients(chat, id)
        } catch (e: CoreException) {
            app.platform.toast(e.userMessage(), long = true)
            onDismiss()
        }
    }
    val people = recipients ?: return
    if (id == null) return
    SheetDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(Res.string.email_react_title, emoji)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.verticalScroll(rememberScrollState())) {
                Text(
                    stringResource(Res.string.email_react_to, (people.to + people.cc).joinToString(", ") { it.nameAndAddress }),
                    color = MaterialTheme.colorScheme.onSurface,
                )
                Text(stringResource(Res.string.email_react_text))
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(Res.string.action_cancel)) } },
        confirmButton = {
            Button(
                onClick = {
                    onDismiss()
                    app.appScope.launch {
                        try {
                            app.core.get().reactToEmail(chat, id, emoji)
                        } catch (e: CoreException) {
                            app.platform.toast(e.userMessage(), long = true)
                        }
                    }
                },
            ) { Text(stringResource(Res.string.email_react_send)) }
        },
    )
}
