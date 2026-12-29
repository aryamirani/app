package chat.estuary.ui.chatinfo

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Person
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import chat.estuary.app.LocalApp
import chat.estuary.core.BusinessInfo
import chat.estuary.core.ChatRef
import chat.estuary.core.ChatSummary
import chat.estuary.core.CoreException
import chat.estuary.core.NetworkKind
import chat.estuary.core.UserInfo
import chat.estuary.core.UserTrust
import chat.estuary.core.userMessage
import chat.estuary.notifications.ChatTarget
import chat.estuary.platform.toast
import chat.estuary.resources.*
import chat.estuary.ui.common.InitialsAvatar
import chat.estuary.ui.common.LruCache
import chat.estuary.ui.common.SheetDialog
import chat.estuary.ui.matrix.needsAction
import chat.estuary.ui.matrix.trustLabel
import kotlinx.coroutines.launch
import org.jetbrains.compose.resources.stringResource
import kotlin.time.TimeSource

/** People as last read, by chat and id: who they are shows from it while they're read again. Main thread. */
private val lastPeople = LruCache<Pair<ChatRef, String>, UserInfo>(64)

/** Who someone is, as their profile and the info of their direct chat show it. */
@Stable
class Person(val chat: ChatRef, val userId: String) {
    /** Read now: their role, and whether they're blocked, are never from the last time. */
    var info by mutableStateOf<UserInfo?>(null)
        private set
    private val last = lastPeople[chat to userId]

    /** For who they are, which may be from the last time. */
    val known: UserInfo? get() = info ?: last

    /** When [info] was asked for. */
    var asked by mutableStateOf(TimeSource.Monotonic.markNow())
        private set

    /** They couldn't be read. */
    var failed by mutableStateOf(false)
        private set

    /** Matrix: whether they are verified. */
    var trust by mutableStateOf<UserTrust?>(null)
        private set

    /** Groups (WhatsApp) or rooms (Matrix) both are in. */
    var common by mutableStateOf<List<ChatSummary>>(emptyList())
        private set

    private var reads by mutableIntStateOf(0)

    fun reload() {
        reads++
    }

    /** Their phone number or Matrix ID, as people write it. */
    val address: String?
        get() = when {
            chat.network != NetworkKind.WHATS_APP -> userId
            else -> known?.phone ?: userId.takeIf { it.endsWith("@s.whatsapp.net") }?.let { "+" + it.substringBefore('@') }
        }

    @Composable
    internal fun Read() {
        val app = LocalApp.current
        LaunchedEffect(this, reads) {
            val now = TimeSource.Monotonic.markNow()
            info = try {
                app.core.get().userInfo(chat, userId).also { lastPeople.put(chat to userId, it) }
            } catch (_: CoreException) {
                null
            }
            asked = now
            failed = info == null
        }
        LaunchedEffect(this) {
            if (chat.network != NetworkKind.MATRIX) return@LaunchedEffect
            trust = try {
                app.core.get().matrixUserTrust(chat.accountId, userId)
            } catch (_: CoreException) {
                null
            }
        }
        LaunchedEffect(this) {
            common = try {
                app.core.get().commonChats(chat.accountId, userId)
            } catch (_: CoreException) {
                emptyList()
            }
        }
    }
}

@Composable
fun rememberPerson(chat: ChatRef, userId: String): Person = remember(chat, userId) { Person(chat, userId) }.also { it.Read() }

/** Copies their number, Matrix ID or address. */
@Composable
fun copyAddressLabel(network: NetworkKind): String = stringResource(
    when (network) {
        NetworkKind.WHATS_APP -> Res.string.profile_copy_number
        NetworkKind.MATRIX -> Res.string.profile_copy_id
        NetworkKind.EMAIL -> Res.string.profile_copy_address
    },
)

/** "3 groups in common". */
@Composable
fun commonChatsLabel(network: NetworkKind, count: Int): String = stringResource(
    when (network) {
        NetworkKind.WHATS_APP -> Res.string.profile_common_groups
        NetworkKind.MATRIX -> Res.string.profile_common_rooms
        NetworkKind.EMAIL -> Res.string.profile_common_mails
    },
    count,
)

/** What a WhatsApp business's profile says. */
@Composable
fun BusinessLines(business: BusinessInfo, modifier: Modifier = Modifier) {
    Column(modifier, verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(
            business.category ?: stringResource(Res.string.profile_business),
            style = MaterialTheme.typography.labelLarge,
            color = MaterialTheme.colorScheme.primary,
        )
        listOfNotNull(business.description, business.address, business.website, business.email).forEach {
            Text(it, style = MaterialTheme.typography.bodyMedium)
        }
    }
}

/** A chat both are in; a tap opens it. */
@Composable
fun CommonChatRow(group: ChatSummary, modifier: Modifier = Modifier) {
    Row(verticalAlignment = Alignment.CenterVertically, modifier = modifier) {
        InitialsAvatar(group.name, group.chat.id, size = 36.dp, avatarUrl = group.avatarUrl, accountId = group.chat.accountId)
        Text(
            group.name,
            style = MaterialTheme.typography.bodyLarge,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(start = 12.dp),
        )
    }
}

/** Names someone in the user's WhatsApp contacts, or names them anew. */
@Composable
fun SaveContactDialog(person: Person, name: String?, onDismiss: () -> Unit) {
    val app = LocalApp.current
    var contactName by remember { mutableStateOf(person.info?.name ?: name.orEmpty()) }
    SheetDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(if (person.info?.isContact == true) Res.string.profile_rename_contact else Res.string.profile_save_contact)) },
        text = {
            OutlinedTextField(
                value = contactName,
                onValueChange = { contactName = it },
                label = { Text(stringResource(Res.string.profile_contact_name)) },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
        },
        confirmButton = {
            TextButton(enabled = contactName.isNotBlank(), onClick = {
                onDismiss()
                app.appScope.launch {
                    try {
                        app.core.get().whatsappSaveContact(person.chat.accountId, person.userId, contactName.trim())
                        app.platform.toast(Res.string.profile_contact_saved)
                        person.reload()
                    } catch (e: CoreException) {
                        app.platform.toast(e.userMessage())
                    }
                }
            }) { Text(stringResource(Res.string.action_save)) }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(Res.string.action_cancel)) } },
    )
}

/** Opens the security code of a WhatsApp chat, to compare it with theirs: call the result to ask for it. */
@Composable
fun rememberSecurityCode(person: Person, name: String): () -> Unit {
    val app = LocalApp.current
    val scope = rememberCoroutineScope()
    var code by remember(person) { mutableStateOf<String?>(null) }
    code?.let {
        SheetDialog(
            onDismissRequest = { code = null },
            title = { Text(stringResource(Res.string.security_code_title)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    // Twelve groups of five, four to a line, as WhatsApp shows them.
                    Text(
                        it.split(' ').chunked(4).joinToString("\n") { line -> line.joinToString("   ") },
                        style = MaterialTheme.typography.titleMedium,
                        fontFamily = FontFamily.Monospace,
                        textAlign = TextAlign.Center,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Text(stringResource(Res.string.security_code_text, name), style = MaterialTheme.typography.bodyMedium)
                }
            },
            confirmButton = { TextButton(onClick = { code = null }) { Text(stringResource(Res.string.action_done)) } },
        )
    }
    return {
        scope.launch {
            try {
                code = app.core.get().whatsappSecurityCode(person.chat.accountId, person.userId)
            } catch (e: CoreException) {
                app.platform.toast(e.userMessage())
            }
        }
    }
}

/** The rows about the other person in a direct chat's info: their address, contact, and verification. */
@Composable
internal fun PersonCard(person: Person, name: String, onVerify: () -> Unit) {
    val platform = LocalApp.current.platform
    val whatsApp = person.chat.network == NetworkKind.WHATS_APP
    val askCode = rememberSecurityCode(person, name)
    var savingContact by remember { mutableStateOf(false) }
    if (savingContact) SaveContactDialog(person, name) { savingContact = false }
    Card(null) {
        person.address?.let { address ->
            InfoRow(painterIcon = Res.drawable.ic_copy, title = copyAddressLabel(person.chat.network), subtitle = address) {
                platform.copyText(address, "id")
                platform.toast(Res.string.profile_copied)
            }
        }
        if (whatsApp) {
            person.info?.takeIf { it.phone != null }?.let { info ->
                InfoRow(
                    if (info.isContact) Icons.Default.Edit else Icons.Default.Person,
                    stringResource(if (info.isContact) Res.string.profile_rename_contact else Res.string.profile_save_contact),
                ) { savingContact = true }
            }
            InfoRow(Icons.Default.Lock, stringResource(Res.string.security_code_title), stringResource(Res.string.security_code_hint), onClick = askCode)
        } else {
            val trust = person.trust
            InfoRow(
                Icons.Default.Lock,
                if (trust?.needsAction == true) stringResource(Res.string.matrix_verify_person, name) else stringResource(Res.string.matrix_verification),
                trust?.let { trustLabel(it) },
                danger = trust == UserTrust.IDENTITY_CHANGED || trust == UserTrust.VERIFICATION_BROKEN,
                onClick = onVerify,
            )
        }
    }
}

/** The groups or rooms both are in: a few, then all of them on a tap. */
@Composable
internal fun CommonChatsCard(person: Person) {
    val app = LocalApp.current
    val common = person.common
    if (common.isEmpty()) return
    var all by remember(person) { mutableStateOf(false) }
    Card(commonChatsLabel(person.chat.network, common.size)) {
        (if (all || common.size <= FEW + 1) common else common.take(FEW)).forEach { group ->
            CommonChatRow(
                group,
                Modifier
                    .fillMaxWidth()
                    .clickable { app.requestOpenChat(ChatTarget(group.chat, group.name, group.isDirect)) }
                    .padding(horizontal = 16.dp, vertical = 8.dp),
            )
        }
        if (!all && common.size > FEW + 1) {
            InfoRow(Icons.Default.MoreVert, stringResource(Res.string.profile_common_all, common.size)) { all = true }
        }
    }
}

private const val FEW = 4
