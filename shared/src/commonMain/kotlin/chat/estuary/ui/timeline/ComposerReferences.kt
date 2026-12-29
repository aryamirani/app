package chat.estuary.ui.timeline

import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import chat.estuary.ui.common.asUiText
import chat.estuary.app.AppServices
import chat.estuary.app.LocalApp
import org.jetbrains.compose.resources.stringResource
import chat.estuary.resources.*
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import chat.estuary.core.ChatKind
import chat.estuary.core.ChatRef
import chat.estuary.core.CoreException
import chat.estuary.core.CoreState
import chat.estuary.core.ImagePack
import chat.estuary.core.InboxQuery
import chat.estuary.core.MatrixRoomSuggestion
import chat.estuary.core.Mention
import chat.estuary.core.NetworkKind
import chat.estuary.core.PackImage
import chat.estuary.core.inboxFlow
import chat.estuary.core.userMessage
import chat.estuary.ui.common.InitialsAvatar
import chat.estuary.ui.common.with
import chat.estuary.ui.media.rememberAvatarPath
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch

// References typed in the composer, besides "@" mentions: in Matrix chats "#" for the account's
// rooms and spaces and ":" for custom emoji of the image packs, passed to the core as [Mention]s
// (sent as links and images); everywhere "#" for the other accounts' chats, typed in as a link to
// them, and ":" for standard emoji by shortcode, typed in as emoji.

/** The "#word" being typed at the end of [text] (without the "#"), if any. */
fun roomQuery(text: String): String? {
    val hash = text.lastIndexOf('#')
    if (hash < 0 || hash < text.lastIndexOf('@')) return null
    if (hash > 0 && !text[hash - 1].isWhitespace()) return null
    val query = text.substring(hash + 1)
    // "# Title" is a Markdown heading; "#room:server" is written out in full.
    if (query.firstOrNull()?.isWhitespace() == true) return null
    return query.takeIf { it.length <= 32 && '\n' !in it && ':' !in it && it.count { c -> c == ' ' } <= 1 }
}

/** The ":word" (at least two characters) being typed at the end of the text, if any. */
fun shortcodeQuery(text: String): String? {
    val colon = text.lastIndexOf(':')
    if (colon < 0 || colon < text.lastIndexOf('@') || colon < text.lastIndexOf('#')) return null
    if (colon > 0 && !text[colon - 1].isWhitespace()) return null
    val query = text.substring(colon + 1)
    return query.takeIf { it.length in 2..32 && it.all { c -> c.isLetterOrDigit() || c in "_-+" } }
}

/** The word of a whole ":word:" just typed at the end of [text], if any. */
fun closedShortcode(text: String): String? =
    if (text.endsWith(':')) shortcodeQuery(text.dropLast(1)) else null

/** The custom emoji of [packs] whose shortcode contains [query]: those starting with it first. */
fun matchingEmoji(packs: List<ImagePack>, query: String, limit: Int = 30): List<PackImage> {
    val wanted = query.lowercase()
    return packs.asSequence()
        .flatMap { it.images.asSequence() }
        .filter { it.isEmoticon && it.shortcode.lowercase().contains(wanted) }
        .distinctBy { it.shortcode }
        .sortedBy { if (it.shortcode.lowercase().startsWith(wanted)) 0 else 1 }
        .take(limit)
        .toList()
}

/** The text a custom emoji stands for in a message. */
fun shortcodeText(image: PackImage) = ":${image.shortcode}:"

/**
 * A chat suggested for "#" that others can only be given a link to: a Matrix room of another
 * account ([alias]: its address), or a WhatsApp group.
 */
data class LinkedChat(
    val chat: ChatRef,
    val name: String,
    val avatarUrl: String?,
    val alias: String? = null,
    val isSpace: Boolean = false,
)

/** What's suggested for the "#" or ":" being typed. */
data class ReferenceSuggestions(
    val rooms: List<MatrixRoomSuggestion> = emptyList(),
    /** Chats to add a link to, after [rooms]. */
    val links: List<LinkedChat> = emptyList(),
    val emoji: List<PackImage> = emptyList(),
    /** Standard emoji by shortcode (both networks). */
    val standard: List<StandardEmoji> = emptyList(),
) {
    val isEmpty: Boolean get() = rooms.isEmpty() && links.isEmpty() && emoji.isEmpty() && standard.isEmpty()
    val onlyLinks: Boolean get() = links.isNotEmpty() && rooms.isEmpty()
}

/**
 * Picking a suggestion: the text from [start] (the "#" or ":") becomes [replacement], and [mention]
 * goes along; or it becomes a link to [link], once there is one ([ChatLinker]).
 */
data class ReferencePick(val start: Int, val replacement: String, val mention: Mention?, val link: LinkedChat? = null)

/**
 * The picks of [suggestions] in the order they show (rooms, chats to link to, emoji, custom
 * emoji), for [text] up to the cursor: what ↑, ↓ and Enter go through.
 */
fun referencePicks(suggestions: ReferenceSuggestions, text: String): List<ReferencePick?> =
    suggestions.rooms.map { pickOf(it, text) } +
        suggestions.links.map { pickOf(it, text) } +
        suggestions.standard.map { pickOf(it, text) } +
        suggestions.emoji.map { pickOf(it, text) }

private fun pickOf(emoji: StandardEmoji, text: String): ReferencePick? =
    text.lastIndexOf(':').takeIf { it >= 0 }?.let { ReferencePick(it, emoji.emoji, null) }

private fun pickOf(image: PackImage, text: String): ReferencePick? =
    text.lastIndexOf(':').takeIf { it >= 0 }?.let {
        val code = shortcodeText(image)
        ReferencePick(it, "$code ", Mention(image.url, code))
    }

private fun pickOf(room: MatrixRoomSuggestion, text: String): ReferencePick? =
    text.lastIndexOf('#').takeIf { it >= 0 }?.let {
        val label = "#" + room.name
        ReferencePick(it, "$label ", Mention(room.canonicalAlias ?: room.roomId, label))
    }

private fun pickOf(chat: LinkedChat, text: String): ReferencePick? =
    text.lastIndexOf('#').takeIf { it >= 0 }?.let { ReferencePick(it, "", mention = null, link = chat) }

/** Gets the links to [LinkedChat]s, one at a time. */
class ChatLinker(private val app: AppServices, private val scope: CoroutineScope) {
    /** The one whose link is being fetched. */
    var linking by mutableStateOf<LinkedChat?>(null)
        private set

    /** Gives [onLink] a link to [chat]: its address, or an invite link its network makes. */
    fun link(chat: LinkedChat, onLink: (String) -> Unit) {
        if (linking != null) return
        linking = chat
        scope.launch {
            try {
                val link = chat.alias?.let { matrixToLink(it) } ?: app.core.get().inviteLink(chat.chat, false)
                // The link then shows with the group's name here, without asking WhatsApp.
                (pillLinkOf(link) as? PillLink.Chat)?.let {
                    LinkReferences.remember(it.link, LinkReference(chat.name, chat.avatarUrl, chat.chat.accountId, chat.chat.id))
                }
                onLink(link)
            } catch (e: CoreException) {
                // WhatsApp gives a group's link to its admins only, unless they let everyone have it.
                if (chat.chat.network == NetworkKind.WHATS_APP && e !is CoreException.Network) {
                    app.platform.toast(Res.string.reference_no_link.with(chat.name), long = true)
                } else {
                    app.platform.toast(e.userMessage().asUiText(), long = true)
                }
            } finally {
                linking = null
            }
        }
    }
}

@Composable
fun rememberChatLinker(): ChatLinker {
    val app = LocalApp.current
    val scope = rememberCoroutineScope()
    return remember(app, scope) { ChatLinker(app, scope) }
}

/** The Matrix rooms of accounts other than [accountId] and the WhatsApp groups that [query] finds. */
private suspend fun chatsToLink(app: AppServices, accountId: String, query: String): List<LinkedChat> {
    val core = app.core.get()
    val accounts = (app.core.state.value as? CoreState.Running)?.accounts.orEmpty()
    val rooms = accounts.filter { it.network == NetworkKind.MATRIX && it.id != accountId }.flatMap { account ->
        try {
            core.matrixRoomSuggestions(account.id, query, LINKED_CHATS.toUInt())
        } catch (_: CoreException) {
            emptyList()
        }.map { LinkedChat(ChatRef(account.id, NetworkKind.MATRIX, it.roomId), it.name, it.avatarUrl, it.canonicalAlias, it.isSpace) }
    }
    val groups = if (accounts.none { it.network == NetworkKind.WHATS_APP }) {
        emptyList()
    } else {
        core.inboxFlow(InboxQuery(network = NetworkKind.WHATS_APP, kind = ChatKind.GROUPS, name = query), LINKED_CHATS).first().chats
            .filter { !it.isChannel && it.invite == null }
            .map { LinkedChat(it.chat, it.name, it.avatarUrl) }
    }
    return (rooms + groups).distinctBy { it.chat.id }
}

/** The most rooms of an account, and the most groups, suggested to link to. */
private const val LINKED_CHATS = 10

/**
 * Suggestions for [text] (the composer's) in a chat of [accountId]: standard emoji for ":", and
 * when [enabled] (Matrix) rooms and spaces for "#" and custom emoji of [packs] for ":" too.
 * [linkOthers]: "#" also finds chats of the other accounts, to add a link to.
 */
@Composable
fun rememberReferenceSuggestions(
    text: String,
    accountId: String,
    enabled: Boolean,
    packs: (suspend () -> List<ImagePack>)?,
    linkOthers: Boolean = false,
): ReferenceSuggestions {
    val app = LocalApp.current
    var suggestions by remember { mutableStateOf(ReferenceSuggestions()) }
    // Loaded once, when the first ":" is typed.
    var loadedPacks by remember(accountId) { mutableStateOf<List<ImagePack>?>(null) }
    val rooms = if (enabled || linkOthers) roomQuery(text)?.takeIf { enabled || it.isNotBlank() } else null
    val shortcode = shortcodeQuery(text)
    LaunchedEffect(rooms, shortcode, accountId, linkOthers) {
        when {
            rooms != null -> {
                delay(150)
                val own = try {
                    if (enabled) app.core.get().matrixRoomSuggestions(accountId, rooms, 20u) else emptyList()
                } catch (_: CoreException) {
                    emptyList()
                }
                val others = try {
                    if (linkOthers && rooms.isNotBlank()) chatsToLink(app, accountId, rooms) else emptyList()
                } catch (_: CoreException) {
                    emptyList()
                }
                suggestions = ReferenceSuggestions(rooms = own, links = others.filter { other -> own.none { it.roomId == other.chat.id } })
            }
            shortcode != null -> {
                delay(150)
                val custom = if (enabled && packs != null) {
                    matchingEmoji(loadedPacks ?: loadPacks(packs).also { loadedPacks = it }, shortcode)
                } else {
                    emptyList()
                }
                suggestions = ReferenceSuggestions(emoji = custom, standard = EmojiShortcodes.search(shortcode))
            }
            else -> suggestions = ReferenceSuggestions()
        }
    }
    return if (rooms == null && shortcode == null) ReferenceSuggestions() else suggestions
}

/** The image packs (each once), or none if they can't be loaded. */
suspend fun loadPacks(packs: suspend () -> List<ImagePack>): List<ImagePack> = try {
    packs().distinctBy { it.id }
} catch (_: CoreException) {
    emptyList()
}

/**
 * The [suggestions] above the composer, for [text] (the composer's, up to the cursor), to [onPick].
 */
@Composable
fun ReferenceSuggestionList(
    suggestions: ReferenceSuggestions,
    text: String,
    accountId: String,
    onPick: (ReferencePick) -> Unit,
    /** The row the keyboard is on (in [referencePicks]' order). */
    highlighted: Int? = null,
    /** The chat whose link is being fetched. */
    linking: LinkedChat? = null,
) {
    if (suggestions.isEmpty) return
    val rooms = suggestions.rooms.size
    val links = suggestions.links.size
    val standard = suggestions.standard.size
    Surface(
        shape = RoundedCornerShape(16.dp),
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        modifier = Modifier.fillMaxWidth().padding(bottom = 6.dp),
    ) {
        val list = rememberLazyListState()
        LaunchedEffect(highlighted) { highlighted?.let { list.animateScrollToItem(it) } }
        LazyColumn(Modifier.heightIn(max = 220.dp), state = list) {
            items(rooms, key = { "room:" + suggestions.rooms[it].roomId }) { i ->
                val room = suggestions.rooms[i]
                RoomSuggestionRow(room, accountId, Modifier.highlighted(highlighted == i)) { pickOf(room, text)?.let(onPick) }
            }
            items(links, key = { "link:" + suggestions.links[it].chat.id }) { i ->
                val chat = suggestions.links[i]
                LinkedChatRow(chat, linking == chat, Modifier.highlighted(highlighted == rooms + i)) { pickOf(chat, text)?.let(onPick) }
            }
            items(standard, key = { "standard:" + suggestions.standard[it].emoji }) { i ->
                val emoji = suggestions.standard[i]
                StandardEmojiRow(emoji, Modifier.highlighted(highlighted == rooms + links + i)) { pickOf(emoji, text)?.let(onPick) }
            }
            items(suggestions.emoji.size, key = { "emoji:" + suggestions.emoji[it].shortcode }) { i ->
                val image = suggestions.emoji[i]
                EmojiSuggestionRow(image, accountId, Modifier.highlighted(highlighted == rooms + links + standard + i)) {
                    pickOf(image, text)?.let(onPick)
                }
            }
        }
    }
}

@Composable
private fun RoomSuggestionRow(room: MatrixRoomSuggestion, accountId: String, modifier: Modifier, onClick: () -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier.fillMaxWidth().then(modifier).clickable(onClick = onClick).padding(horizontal = 12.dp, vertical = 8.dp),
    ) {
        InitialsAvatar(
            room.name,
            room.roomId,
            size = 32.dp,
            shape = if (room.isSpace) RoundedCornerShape(8.dp) else null,
            avatarUrl = room.avatarUrl,
            accountId = accountId,
        )
        Spacer(Modifier.width(10.dp))
        Column {
            Text(room.name, style = MaterialTheme.typography.bodyLarge, maxLines = 1)
            Text(
                room.canonicalAlias ?: stringResource(if (room.isSpace) Res.string.reference_space else Res.string.reference_room),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
            )
        }
    }
}

/** A chat to add a link to, its network on the picture. [fetching]: its link is on its way. */
@Composable
private fun LinkedChatRow(chat: LinkedChat, fetching: Boolean, modifier: Modifier, onClick: () -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier.fillMaxWidth().then(modifier).clickable(onClick = onClick).padding(horizontal = 12.dp, vertical = 8.dp),
    ) {
        InitialsAvatar(
            chat.name,
            chat.chat.id,
            size = 32.dp,
            network = chat.chat.network,
            shape = if (chat.isSpace) RoundedCornerShape(8.dp) else null,
            avatarUrl = chat.avatarUrl,
            accountId = chat.chat.accountId,
        )
        Spacer(Modifier.width(10.dp))
        Column(Modifier.weight(1f)) {
            Text(chat.name, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(
                stringResource(
                    when {
                        chat.chat.network == NetworkKind.WHATS_APP -> Res.string.reference_link_wa_group
                        chat.isSpace -> Res.string.reference_link_space
                        else -> Res.string.reference_link_room
                    },
                ),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (fetching) CircularProgressIndicator(Modifier.padding(start = 10.dp).size(18.dp), strokeWidth = 2.dp)
    }
}

@Composable
private fun EmojiSuggestionRow(image: PackImage, accountId: String, modifier: Modifier, onClick: () -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier.fillMaxWidth().then(modifier).clickable(onClick = onClick).padding(horizontal = 12.dp, vertical = 6.dp),
    ) {
        PackImagePicture(image, accountId, Modifier.size(28.dp))
        Spacer(Modifier.width(10.dp))
        Text(shortcodeText(image), style = MaterialTheme.typography.bodyLarge, maxLines = 1)
    }
}

@Composable
private fun StandardEmojiRow(emoji: StandardEmoji, modifier: Modifier, onClick: () -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier.fillMaxWidth().then(modifier).clickable(onClick = onClick).padding(horizontal = 12.dp, vertical = 6.dp),
    ) {
        Text(emoji.emoji, fontSize = 22.sp, modifier = Modifier.width(28.dp))
        Spacer(Modifier.width(10.dp))
        Text(":${emoji.shortcode}:", style = MaterialTheme.typography.bodyLarge, maxLines = 1)
    }
}

/** A pack image (custom emoji or sticker), once loaded. */
@Composable
fun PackImagePicture(image: PackImage, accountId: String, modifier: Modifier = Modifier) {
    val file = rememberAvatarPath(accountId, image.url)
    if (file != null) {
        coil3.compose.AsyncImage(
            model = file,
            contentDescription = shortcodeText(image),
            contentScale = ContentScale.Fit,
            modifier = modifier,
        )
    } else {
        Spacer(modifier)
    }
}
