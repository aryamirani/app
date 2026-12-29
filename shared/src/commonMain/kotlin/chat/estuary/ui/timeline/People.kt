package chat.estuary.ui.timeline

import chat.estuary.ui.common.ListColumn
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import chat.estuary.core.EmailPerson
import chat.estuary.app.NewMailRequest
import chat.estuary.platform.toast
import chat.estuary.app.LocalApp
import chat.estuary.resources.*
import chat.estuary.ui.common.SheetDialog
import chat.estuary.ui.common.AppPopup
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.draw.clip
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import chat.estuary.core.ChatRef
import chat.estuary.core.CoreException
import chat.estuary.core.NetworkKind
import chat.estuary.core.features
import chat.estuary.core.UserTrust
import chat.estuary.core.userMessage
import chat.estuary.notifications.ChatTarget
import chat.estuary.ui.chatinfo.roleLabel
import chat.estuary.ui.common.InitialsAvatar
import chat.estuary.ui.matrix.TrustBadge
import chat.estuary.ui.matrix.needsAction
import chat.estuary.ui.chatinfo.blockChanges
import chat.estuary.ui.chatinfo.BusinessLines
import chat.estuary.ui.chatinfo.CommonChatRow
import chat.estuary.ui.chatinfo.SaveContactDialog
import chat.estuary.ui.chatinfo.commonChatsLabel
import chat.estuary.ui.chatinfo.copyAddressLabel
import chat.estuary.ui.chatinfo.rememberPerson
import chat.estuary.ui.chatinfo.rememberSecurityCode
import chat.estuary.ui.chatinfo.setBlocked
import chat.estuary.ui.common.SavingRing
import kotlinx.coroutines.launch
import org.jetbrains.compose.resources.stringResource

/**
 * A chat member's profile: picture, name, ID or number, About / status and their role here, with
 * Message (their direct chat), Mention, Copy ID and Block. Matrix: also whether they are
 * verified, and [onVerify] (when given) to verify them.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun UserProfileSheet(
    chat: ChatRef,
    userId: String,
    name: String?,
    avatarUrl: String?,
    onDismiss: () -> Unit,
    onMention: (() -> Unit)? = null,
    onVerify: (() -> Unit)? = null,
) {
    val platform = LocalApp.current.platform
    val app = LocalApp.current
    val scope = rememberCoroutineScope()
    val person = rememberPerson(chat, userId)
    val info = person.info
    val known = person.known
    val trust = person.trust
    val common = person.common
    var confirmBlock by remember { mutableStateOf(false) }
    // WhatsApp: naming them in the contacts, and the chat's security code.
    var savingContact by remember { mutableStateOf(false) }
    val shownName = known?.name ?: name ?: userId
    val whatsApp = chat.network == NetworkKind.WHATS_APP
    val askSecurityCode = rememberSecurityCode(person, shownName)
    val toast = { text: String -> platform.toast(text) }
    fun setBlocked(on: Boolean) {
        val saved = app.setBlocked(chat.accountId, userId, on)
        scope.launch { if (!saved.await()) person.reload() }
    }
    AppPopup(onDismissRequest = onDismiss) {
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(6.dp),
            modifier = Modifier.fillMaxWidth().padding(start = 24.dp, end = 24.dp, bottom = 32.dp),
        ) {
            InitialsAvatar(shownName, userId, size = 96.dp, avatarUrl = known?.avatarUrl ?: avatarUrl, accountId = chat.accountId)
            Text(shownName, style = MaterialTheme.typography.headlineSmall, textAlign = TextAlign.Center)
            val address = person.address
            address?.takeUnless { it == shownName }?.let {
                Text(it, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            known?.username?.let {
                Text("@$it", style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.primary)
            }
            trust?.takeIf { it != UserTrust.YOURSELF }?.let { TrustBadge(it) }
            info?.role?.let { role -> roleLabel(role, chat.network) }?.let { label ->
                val level = info.level?.takeIf { chat.network == NetworkKind.MATRIX }
                Surface(shape = RoundedCornerShape(8.dp), color = MaterialTheme.colorScheme.secondaryContainer) {
                    Text(
                        if (level != null) "$label · $level" else label,
                        style = MaterialTheme.typography.labelMedium,
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                    )
                }
            }
            known?.about?.let {
                MessageText(
                    it,
                    html = null,
                    style = MaterialTheme.typography.bodyMedium.copy(textAlign = TextAlign.Center),
                    modifier = Modifier.padding(top = 4.dp),
                )
            }
            // A WhatsApp business: what its profile says.
            known?.business?.let { business ->
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = MaterialTheme.colorScheme.surfaceContainerHigh,
                    modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
                ) {
                    BusinessLines(business, Modifier.padding(12.dp))
                }
            }
            Row(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.padding(top = 12.dp),
            ) {
                FilledTonalButton(onClick = {
                    if (chat.network == NetworkKind.EMAIL) {
                        // A mail of its own, with a subject.
                        onDismiss()
                        app.requestNewMail(NewMailRequest(chat.accountId, EmailPerson(userId, info?.name ?: name)))
                        return@FilledTonalButton
                    }
                    scope.launch {
                        try {
                            val direct = app.core.get().openDirectChat(chat.accountId, userId)
                            onDismiss()
                            app.requestOpenChat(ChatTarget(direct.chat, direct.name, direct.isDirect))
                        } catch (e: CoreException) {
                            toast(e.userMessage())
                        }
                    }
                }) { Text(stringResource(Res.string.contact_message)) }
                if (onMention != null) {
                    OutlinedButton(onClick = {
                        onMention()
                        onDismiss()
                    }) { Text(stringResource(Res.string.profile_mention)) }
                }
                if (onVerify != null && trust?.needsAction == true) {
                    OutlinedButton(onClick = {
                        onDismiss()
                        onVerify()
                    }) { Text(stringResource(Res.string.matrix_verify)) }
                }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                TextButton(onClick = {
                    val id = address ?: userId
                    platform.copyText(id, "id")
                    platform.toast(Res.string.profile_copied)
                }) { Text(copyAddressLabel(chat.network)) }
                // Not for the user's own profile, and (saving) only with their number known.
                if (whatsApp && info?.phone != null && trust != UserTrust.YOURSELF) {
                    TextButton(onClick = { savingContact = true }) {
                        Text(stringResource(if (info.isContact) Res.string.profile_rename_contact else Res.string.profile_save_contact))
                    }
                }
                val blocks = blockChanges[chat.accountId]
                val blocking = blocks.saving.any { it.userId == userId }
                val blocked = blocks.since(person.asked).lastOrNull { it.userId == userId }?.on ?: info?.isBlocked
                // Whether they're blocked is said once it's known.
                if (chat.network.features.blocking && (blocking || (info == null && !person.failed))) {
                    SavingRing(Modifier.align(Alignment.CenterVertically).padding(horizontal = 16.dp))
                } else if (chat.network.features.blocking && blocked != null) TextButton(onClick = {
                    if (blocked) setBlocked(false) else confirmBlock = true
                }) {
                    Text(
                        stringResource(if (blocked) Res.string.ci_unblock else Res.string.ci_block),
                        color = if (blocked) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.error,
                    )
                }
            }
            if (whatsApp && info != null) {
                TextButton(onClick = askSecurityCode) { Text(stringResource(Res.string.profile_security_code)) }
            }
            if (common.isNotEmpty()) {
                Text(
                    commonChatsLabel(chat.network, common.size),
                    style = MaterialTheme.typography.titleSmall,
                    modifier = Modifier.fillMaxWidth().padding(top = 12.dp),
                )
                // A short list of its own that scrolls, so the popup stays a popup.
                ListColumn(
                    modifier = Modifier.fillMaxWidth().heightIn(max = 232.dp),
                ) {
                    items(common, key = { it.chat.id }) { group ->
                        CommonChatRow(
                            group,
                            Modifier
                                .fillMaxWidth()
                                .clip(RoundedCornerShape(12.dp))
                                .clickable {
                                    onDismiss()
                                    app.requestOpenChat(ChatTarget(group.chat, group.name, group.isDirect))
                                }
                                .padding(vertical = 6.dp),
                        )
                    }
                }
            }
        }
    }
    if (savingContact) SaveContactDialog(person, name) { savingContact = false }
    if (confirmBlock) {
        SheetDialog(
            onDismissRequest = { confirmBlock = false },
            title = { Text(stringResource(Res.string.profile_block_title, shownName)) },
            text = { Text(stringResource(Res.string.ci_block_text)) },
            confirmButton = {
                TextButton(onClick = {
                    confirmBlock = false
                    setBlocked(true)
                }) { Text(stringResource(Res.string.ci_block), color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = { TextButton(onClick = { confirmBlock = false }) { Text(stringResource(Res.string.action_cancel)) } },
        )
    }
}
