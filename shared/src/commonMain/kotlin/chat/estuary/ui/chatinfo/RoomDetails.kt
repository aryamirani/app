package chat.estuary.ui.chatinfo

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import chat.estuary.core.ChatRef
import chat.estuary.core.DirectoryRoom
import chat.estuary.core.Membership
import chat.estuary.core.NetworkKind
import chat.estuary.core.RoomAccess
import chat.estuary.core.RoomPreview
import chat.estuary.core.SpaceChild
import chat.estuary.resources.*
import chat.estuary.ui.common.AppPopup
import chat.estuary.ui.common.InitialsAvatar
import chat.estuary.ui.timeline.MessageText
import org.jetbrains.compose.resources.pluralStringResource
import org.jetbrains.compose.resources.stringResource

/** What a room, space or group says about itself to someone who may join it. */
data class RoomFacts(
    val chat: ChatRef,
    val name: String,
    val avatarUrl: String? = null,
    val about: String? = null,
    /** Its address, if it isn't its name already. */
    val address: String? = null,
    /** How many people are in it, where that's known. */
    val members: Int? = null,
    /** How many rooms a space has. */
    val rooms: Int? = null,
    val isSpace: Boolean = false,
    val access: RoomAccess = RoomAccess.UNKNOWN,
    val membership: Membership = Membership.NOT_JOINED,
) {
    /** Whether asking the network to join makes sense: WhatsApp takes requests, Estuary makes none on Matrix. */
    val canJoin: Boolean
        get() = membership != Membership.NOT_JOINED || when (access) {
            RoomAccess.INVITE_ONLY -> false
            RoomAccess.ASK -> chat.network == NetworkKind.WHATS_APP
            else -> true
        }
}

fun SpaceChild.facts() = RoomFacts(
    chat = chat,
    name = name,
    avatarUrl = avatarUrl,
    about = topic,
    address = alias?.takeIf { it != name },
    members = memberCount.toInt().takeIf { it > 0 },
    rooms = childrenCount.toInt().takeIf { isSpace && it > 0 },
    isSpace = isSpace,
    access = access,
    membership = membership,
)

fun DirectoryRoom.facts(accountId: String) = RoomFacts(
    chat = ChatRef(accountId, NetworkKind.MATRIX, id),
    name = name ?: alias ?: id,
    avatarUrl = avatarUrl,
    about = topic,
    address = alias?.takeIf { name != null },
    members = memberCount.toInt(),
    isSpace = isSpace,
    access = access,
    membership = if (isJoined) Membership.JOINED else Membership.NOT_JOINED,
)

fun RoomPreview.facts() = RoomFacts(
    chat = chat,
    name = name ?: alias ?: chat.id,
    avatarUrl = avatarUrl,
    about = topic,
    address = alias?.takeIf { it != name && name != null },
    members = memberCount.toInt().takeIf { it > 0 },
    isSpace = isSpace,
    access = access,
    membership = membership,
)

/** [RoomDetails] in a sheet of its own. */
@Composable
fun RoomDetailsSheet(
    facts: RoomFacts,
    onJoin: () -> Unit,
    onOpen: () -> Unit,
    onDismiss: () -> Unit,
    onBrowse: (() -> Unit)? = null,
) {
    AppPopup(onDismissRequest = onDismiss, scrollable = true) {
        RoomDetails(facts, joining = false, onJoin = onJoin, onOpen = onOpen, onDismiss = onDismiss, onBrowse = onBrowse)
    }
}

/**
 * A room, space or group to look at before joining: its picture, name, how many are in it, what
 * it's about and who can join; then [onJoin], or [onOpen] for one the user is in. [onBrowse]: a
 * space's rooms, which can be seen without joining it.
 */
@Composable
fun RoomDetails(
    facts: RoomFacts,
    joining: Boolean,
    onJoin: () -> Unit,
    onOpen: () -> Unit,
    onDismiss: () -> Unit,
    onBrowse: (() -> Unit)? = null,
) {
    val whatsApp = facts.chat.network == NetworkKind.WHATS_APP
    val colors = MaterialTheme.colorScheme
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp).padding(top = 8.dp, bottom = 16.dp).navigationBarsPadding(),
    ) {
        InitialsAvatar(
            name = facts.name,
            id = facts.chat.id,
            size = 72.dp,
            network = facts.chat.network,
            shape = if (facts.isSpace) RoundedCornerShape(percent = 28) else null,
            avatarUrl = facts.avatarUrl,
            accountId = facts.chat.accountId,
        )
        Spacer(Modifier.height(12.dp))
        Text(facts.name, style = MaterialTheme.typography.headlineSmall, textAlign = TextAlign.Center)
        val kind = stringResource(
            when {
                whatsApp -> if (facts.isSpace) Res.string.wa_invite_community else Res.string.wa_invite_group
                else -> if (facts.isSpace) Res.string.reference_space else Res.string.reference_room
            },
        )
        Text(
            listOfNotNull(
                kind,
                facts.members?.let { pluralStringResource(Res.plurals.space_members, it, it) },
                facts.rooms?.let { pluralStringResource(Res.plurals.space_rooms, it, it) },
            ).joinToString(" · "),
            color = colors.onSurfaceVariant,
        )
        facts.address?.let {
            SelectionContainer { Text(it, style = MaterialTheme.typography.bodyMedium, color = colors.onSurfaceVariant, textAlign = TextAlign.Center) }
        }
        facts.about?.let {
            Spacer(Modifier.height(12.dp))
            MessageText(it, html = null, style = MaterialTheme.typography.bodyMedium, maxLines = 12)
        }
        if (facts.membership == Membership.NOT_JOINED) {
            val note = when (facts.access) {
                RoomAccess.OPEN -> Res.string.room_access_open
                RoomAccess.SPACE_MEMBERS -> Res.string.room_access_space_members
                RoomAccess.ASK -> if (whatsApp) Res.string.wa_invite_approval else Res.string.room_access_ask
                RoomAccess.INVITE_ONLY -> Res.string.room_access_invite_only
                RoomAccess.UNKNOWN -> null
            }
            note?.let {
                Spacer(Modifier.height(12.dp))
                Text(stringResource(it), style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant, textAlign = TextAlign.Center)
            }
        }
        Spacer(Modifier.height(20.dp))
        Column(verticalArrangement = Arrangement.spacedBy(4.dp), modifier = Modifier.fillMaxWidth()) {
            val joined = facts.membership == Membership.JOINED
            Button(
                enabled = !joining && facts.canJoin,
                onClick = if (joined) onOpen else onJoin,
                modifier = Modifier.fillMaxWidth(),
            ) {
                if (joining) {
                    CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                } else {
                    Text(
                        stringResource(
                            when {
                                joined -> if (facts.isSpace) Res.string.room_open_space else Res.string.directory_open
                                facts.membership == Membership.INVITED -> Res.string.invite_accept
                                whatsApp && facts.access == RoomAccess.ASK -> Res.string.wa_invite_ask
                                else -> Res.string.space_join
                            },
                        ),
                    )
                }
            }
            if (onBrowse != null && !joined) {
                TextButton(onClick = onBrowse, modifier = Modifier.fillMaxWidth()) { Text(stringResource(Res.string.room_browse_space)) }
            }
            TextButton(onClick = onDismiss, modifier = Modifier.fillMaxWidth()) { Text(stringResource(Res.string.action_cancel)) }
        }
    }
}
