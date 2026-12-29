package chat.estuary.ui.links

import chat.estuary.app.LocalApp
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import chat.estuary.resources.*
import chat.estuary.ui.common.AppPopup
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import chat.estuary.app.AppServices
import chat.estuary.core.Account
import chat.estuary.core.ChatRef
import chat.estuary.core.CoreException
import chat.estuary.core.CoreState
import chat.estuary.core.NetworkKind
import chat.estuary.core.Membership
import chat.estuary.core.RoomAccess
import chat.estuary.core.userMessage
import chat.estuary.links.DeepLinks
import chat.estuary.links.LinkPrompt
import chat.estuary.links.WhatsAppLink
import chat.estuary.prefs.LinkRoute
import chat.estuary.ui.common.title
import chat.estuary.ui.timeline.LinkReference
import chat.estuary.ui.timeline.LinkReferences
import chat.estuary.ui.timeline.MatrixLink
import chat.estuary.ui.timeline.parseMatrixLink
import chat.estuary.prefs.WhatsAppCallOption
import chat.estuary.prefs.whatsAppCallsInEstuary
import chat.estuary.ui.chatinfo.RoomDetails
import chat.estuary.ui.chatinfo.RoomFacts
import chat.estuary.ui.chatinfo.facts
import chat.estuary.ui.common.SheetDialog
import androidx.compose.material3.Icon
import org.jetbrains.compose.resources.painterResource
import chat.estuary.notifications.ChatTarget
import chat.estuary.ui.common.AccountAvatar
import chat.estuary.ui.common.accountName
import kotlinx.coroutines.launch
import org.jetbrains.compose.resources.stringResource

/** The questions WhatsApp links ask ([DeepLinks.prompt]): which account, and whether to join a group. */
@Composable
fun LinkPrompts() {
    val prompt by DeepLinks.prompt.collectAsStateWithLifecycle()
    when (val current = prompt) {
        is LinkPrompt.PickAccount -> AccountSheet(current)
        is LinkPrompt.Room -> RoomSheet(current)
        is LinkPrompt.Invite -> InviteSheet(current)
        is LinkPrompt.StickerPack -> chat.estuary.ui.timeline.AddStickerPackSheet(
            current.accountId,
            current.link,
            onDismiss = { DeepLinks.dismissPrompt(current) },
        )
        is LinkPrompt.Channel -> {
            val app = LocalApp.current
            chat.estuary.ui.channels.ChannelLinkSheet(
                current.accountId,
                current.link,
                onDismiss = { DeepLinks.dismissPrompt(current) },
                onOpenChat = { chat, name -> app.requestOpenChat(ChatTarget(chat, name, isDirect = false)) },
            )
        }
        is LinkPrompt.CallLink -> CallLinkSheet(current)
        null -> Unit
    }
}

/**
 * A WhatsApp call link: joined in Estuary when WhatsApp calls are made here, else opened in
 * WhatsApp.
 */
@Composable
private fun CallLinkSheet(prompt: LinkPrompt.CallLink) {
    val app = LocalApp.current
    val prefs by app.prefs.prefs.collectAsStateWithLifecycle()
    val here = prefs.whatsAppCallsInEstuary &&
        app.calls.whatsAppOptions.any { it == WhatsAppCallOption.Voice || it == WhatsAppCallOption.Video }
    val name = stringResource(Res.string.call_link_name)
    SheetDialog(
        onDismissRequest = { DeepLinks.dismissPrompt(prompt) },
        icon = { Icon(painterResource(if (prompt.video) Res.drawable.ic_videocam else Res.drawable.ic_call), null) },
        title = { Text(stringResource(Res.string.call_link_join_title)) },
        text = {
            Text(
                stringResource(
                    when {
                        !here -> Res.string.call_link_calls_off
                        prompt.video -> Res.string.call_link_join_video
                        else -> Res.string.call_link_join_voice
                    },
                ),
            )
        },
        confirmButton = {
            TextButton(onClick = {
                DeepLinks.dismissPrompt(prompt)
                if (here) {
                    app.calls.joinWhatsAppLink(prompt.accountId, prompt.link, name, video = false)
                } else {
                    app.platform.openInBrowser(prompt.raw)
                }
            }) { Text(stringResource(if (here) Res.string.call_join else Res.string.call_link_open)) }
        },
        dismissButton = {
            TextButton(onClick = { DeepLinks.dismissPrompt(prompt) }) { Text(stringResource(Res.string.action_cancel)) }
        },
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun AccountSheet(prompt: LinkPrompt.PickAccount) {
    val app = LocalApp.current
    AppPopup(onDismissRequest = { DeepLinks.dismissPrompt(prompt) }, scrollable = true) {
        Column(Modifier.padding(bottom = 16.dp).navigationBarsPadding()) {
            Text(
                stringResource(
                    if (prompt.network == NetworkKind.MATRIX) Res.string.link_pick_matrix_account else Res.string.wa_link_pick_account,
                ),
                style = MaterialTheme.typography.titleLarge,
                modifier = Modifier.padding(horizontal = 24.dp, vertical = 8.dp),
            )
            Text(
                prompt.raw,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(horizontal = 24.dp).padding(bottom = 8.dp),
            )
            // For a Matrix room: which of the accounts are in it.
            var inRoom by remember(prompt) { mutableStateOf(emptySet<String>()) }
            LaunchedEffect(prompt) {
                if (prompt.network == NetworkKind.MATRIX) inRoom = accountsIn(app, prompt.raw, prompt.accounts)
            }
            var always by remember(prompt) { mutableStateOf(false) }
            prompt.accounts.forEach { account ->
                AccountRow(account, note = if (account.id in inRoom) stringResource(Res.string.link_account_in_room) else null) {
                    DeepLinks.dismissPrompt(prompt)
                    if (always) {
                        val route = LinkRoute(prompt.from, prompt.network)
                        app.prefs.update { it.copy(linkAccounts = it.linkAccounts + (route to account.id)) }
                    }
                    app.appScope.launch {
                        val whatsApp = prompt.whatsApp
                        if (whatsApp != null) {
                            DeepLinks.openWhatsApp(app, whatsApp, prompt.raw, account.id)
                        } else {
                            DeepLinks.openMatrix(app, prompt.raw, account.id)
                        }
                    }
                }
            }
            val accounts = (app.core.state.collectAsStateWithLifecycle().value as? CoreState.Running)?.accounts.orEmpty()
            val from = accounts.firstOrNull { it.id == prompt.from }
            val network = stringResource(prompt.network.title)
            ListItem(
                leadingContent = { Checkbox(checked = always, onCheckedChange = null) },
                supportingContent = {
                    Text(
                        if (from != null) {
                            stringResource(Res.string.link_dont_ask_from_account, network, accountName(from), stringResource(from.network.title))
                        } else {
                            stringResource(Res.string.link_dont_ask_from_apps, network)
                        },
                    )
                },
                colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                modifier = Modifier.toggleable(value = always, role = Role.Checkbox) { always = it }.padding(horizontal = 8.dp),
            ) { Text(stringResource(Res.string.link_dont_ask)) }
        }
    }
}

/** Which of [accounts] are in the room Matrix [link] leads to, as far as this device knows. */
private suspend fun accountsIn(app: AppServices, link: String, accounts: List<Account>): Set<String> {
    val room = when (val target = parseMatrixLink(link)) {
        is MatrixLink.Room -> target.target
        is MatrixLink.Event -> target.room
        else -> return emptySet()
    }
    return accounts.filter { account ->
        try {
            app.core.get().matrixRoomReference(account.id, room, null, emptyList(), askServer = false).isJoined
        } catch (_: CoreException) {
            false
        }
    }.map { it.id }.toSet()
}

@Composable
private fun AccountRow(account: Account, note: String?, onClick: () -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
            .padding(horizontal = 24.dp, vertical = 12.dp),
    ) {
        val name = accountName(account)
        AccountAvatar(account, size = 40.dp)
        Spacer(Modifier.width(16.dp))
        Column {
            Text(name, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (name != account.userId) {
                Text(account.userId, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            note?.let { Text(it, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.primary) }
        }
    }
}

/** What the sheet of a room or group shows while it loads, once loaded, or when that fails. */
private sealed interface Look {
    data object Loading : Look
    data class Loaded(val facts: RoomFacts, val joined: ChatRef? = null) : Look
    data class Failed(val message: String) : Look
}

/** Where a Matrix link leads, when the user isn't in that room yet: joining is up to them. */
@Composable
private fun RoomSheet(prompt: LinkPrompt.Room) {
    val app = LocalApp.current
    var look by remember(prompt) { mutableStateOf<Look>(Look.Loading) }
    val (room, via) = when (val link = prompt.link) {
        is MatrixLink.Room -> link.target to link.via
        is MatrixLink.Event -> link.room to link.via
        is MatrixLink.User -> link.userId to emptyList()
    }
    LaunchedEffect(prompt) {
        look = try {
            Look.Loaded(app.core.get().matrixRoomPreview(prompt.accountId, room, via).facts())
        } catch (e: CoreException) {
            Look.Failed(e.userMessage())
        }
    }
    LookSheet(
        look,
        title = room,
        onJoin = { DeepLinks.joinRoom(app, prompt.accountId, prompt.link) },
        onOpen = { app.appScope.launch { DeepLinks.joinRoom(app, prompt.accountId, prompt.link) } },
        onDismiss = { DeepLinks.dismissPrompt(prompt) },
    ) { message ->
        Text(message, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center)
        Spacer(Modifier.height(8.dp))
        Text(stringResource(Res.string.room_unknown), style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.Center)
        Spacer(Modifier.height(16.dp))
        // Its server may still let the user in.
        Button(
            onClick = {
                DeepLinks.dismissPrompt(prompt)
                app.appScope.launch { DeepLinks.joinRoom(app, prompt.accountId, prompt.link) }
            },
            modifier = Modifier.fillMaxWidth(),
        ) { Text(stringResource(Res.string.space_join)) }
        TextButton(onClick = { DeepLinks.dismissPrompt(prompt) }, modifier = Modifier.fillMaxWidth()) {
            Text(stringResource(Res.string.action_cancel))
        }
    }
}

@Composable
private fun InviteSheet(prompt: LinkPrompt.Invite) {
    val app = LocalApp.current
    var look by remember(prompt) { mutableStateOf<Look>(Look.Loading) }
    LaunchedEffect(prompt) {
        look = try {
            val invite = app.core.get().whatsappInvitePreview(prompt.accountId, prompt.link)
            // From now on the link shows with its name.
            LinkReferences.remember(WhatsAppLink.Invite(prompt.link), LinkReference(invite.name, avatarUrl = null, prompt.accountId))
            Look.Loaded(
                RoomFacts(
                    chat = invite.joined ?: ChatRef(prompt.accountId, NetworkKind.WHATS_APP, prompt.link),
                    name = invite.name,
                    about = invite.description,
                    members = invite.memberCount?.toInt(),
                    isSpace = invite.isCommunity,
                    access = if (invite.needsApproval) RoomAccess.ASK else RoomAccess.UNKNOWN,
                    membership = if (invite.joined != null) Membership.JOINED else Membership.NOT_JOINED,
                ),
                invite.joined,
            )
        } catch (e: CoreException) {
            Look.Failed(e.userMessage())
        }
    }
    val dismiss = { DeepLinks.dismissPrompt(prompt) }
    val loaded = look as? Look.Loaded
    LookSheet(
        look,
        title = stringResource(Res.string.wa_invite_title),
        onJoin = { DeepLinks.joinInvite(app, prompt.accountId, prompt.link, isCommunity = loaded?.facts?.isSpace == true) },
        onOpen = {
            loaded?.joined?.let { app.requestOpenChat(ChatTarget(it, loaded.facts.name, isDirect = false, isSpace = loaded.facts.isSpace)) }
        },
        onDismiss = dismiss,
    ) { message ->
        Text(message, color = MaterialTheme.colorScheme.error)
        Spacer(Modifier.height(16.dp))
        TextButton(onClick = {
            dismiss()
            app.platform.openInBrowser(prompt.link)
        }) { Text(stringResource(Res.string.wa_link_open_browser)) }
    }
}

/**
 * [look] in a sheet, named [title] until it's loaded. [onJoin] goes on if the sheet is closed
 * meanwhile. [failed]: what to show under the title when nothing could be loaded.
 */
@Composable
private fun LookSheet(
    look: Look,
    title: String,
    onJoin: suspend () -> Unit,
    onOpen: () -> Unit,
    onDismiss: () -> Unit,
    failed: @Composable (message: String) -> Unit,
) {
    val app = LocalApp.current
    var joining by remember { mutableStateOf(false) }
    AppPopup(onDismissRequest = onDismiss, scrollable = true) {
        when (look) {
            is Look.Loaded -> RoomDetails(
                look.facts,
                joining = joining,
                onJoin = {
                    joining = true
                    app.appScope.launch {
                        onJoin()
                        onDismiss()
                    }
                },
                onOpen = {
                    onDismiss()
                    onOpen()
                },
                onDismiss = onDismiss,
            )
            else -> Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp).padding(bottom = 16.dp).navigationBarsPadding(),
            ) {
                Text(title, style = MaterialTheme.typography.titleLarge, textAlign = TextAlign.Center)
                Spacer(Modifier.height(8.dp))
                if (look is Look.Failed) failed(look.message) else CircularProgressIndicator(Modifier.padding(32.dp))
            }
        }
    }
}
