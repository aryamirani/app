package chat.estuary.ui.email

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import chat.estuary.app.LocalApp
import chat.estuary.core.ChatRef
import chat.estuary.core.CoreException
import chat.estuary.core.EmailSenders
import chat.estuary.core.userMessage
import chat.estuary.platform.toast
import chat.estuary.resources.*
import chat.estuary.ui.chatinfo.InfoRow
import chat.estuary.ui.common.SheetDialog
import kotlinx.coroutines.launch
import org.jetbrains.compose.resources.stringResource

/**
 * Makes all mail from whoever wrote in [chat] low priority, or not, now and from now on.
 * Not there while only the user has written in it.
 */
@Composable
fun SenderPriorityRow(chat: ChatRef, onMoved: () -> Unit = {}) {
    val app = LocalApp.current
    var senders by remember(chat) { mutableStateOf<EmailSenders?>(null) }
    var saving by remember(chat) { mutableStateOf(false) }
    LaunchedEffect(chat) {
        senders = try {
            app.core.get().emailSenders(chat)
        } catch (_: CoreException) {
            null
        }
    }
    val now = senders?.takeIf { it.people.isNotEmpty() } ?: return
    val low = !now.isLowPriority
    InfoRow(
        painterIcon = Res.drawable.ic_forward,
        title = stringResource(if (low) Res.string.email_senders_low else Res.string.email_senders_kept),
        subtitle = stringResource(if (low) Res.string.email_senders_low_hint else Res.string.email_senders_kept_hint),
        saving = saving,
    ) {
        saving = true
        app.appScope.launch {
            try {
                val core = app.core.get()
                core.setEmailSendersLowPriority(chat.accountId, now.people.map { it.address }, low)
                app.platform.toast(
                    if (low) Res.string.email_senders_low_done else Res.string.email_senders_kept_done,
                    now.people.joinToString(", ") { it.shownName },
                )
                senders = core.emailSenders(chat)
            } catch (e: CoreException) {
                app.platform.toast(e.userMessage(), long = true)
            } finally {
                saving = false
            }
        }
        onMoved()
    }
}

/** Moves every mail of [chat] to the mailbox's bin, once confirmed. */
@Composable
fun MoveChatToBinRow(chat: ChatRef, onMoved: () -> Unit) {
    val app = LocalApp.current
    var asking by remember { mutableStateOf(false) }
    InfoRow(Icons.Default.Delete, stringResource(Res.string.email_move_all_to_bin), danger = true) { asking = true }
    if (asking) {
        SheetDialog(
            onDismissRequest = { asking = false },
            title = { Text(stringResource(Res.string.email_bin_title)) },
            text = { Text(stringResource(Res.string.email_bin_text)) },
            confirmButton = {
                TextButton(onClick = {
                    asking = false
                    app.appScope.launch {
                        try {
                            app.core.get().clearChat(chat, true)
                        } catch (e: CoreException) {
                            app.platform.toast(e.userMessage(), long = true)
                        }
                    }
                    onMoved()
                }) { Text(stringResource(Res.string.email_move_to_bin), color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = { TextButton(onClick = { asking = false }) { Text(stringResource(Res.string.action_cancel)) } },
        )
    }
}
