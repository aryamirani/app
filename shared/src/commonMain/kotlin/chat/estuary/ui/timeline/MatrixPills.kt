package chat.estuary.ui.timeline

import chat.estuary.app.AppServices
import chat.estuary.platform.elapsedRealtimeMillis
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.unit.em
import chat.estuary.core.ChatKind
import chat.estuary.core.ChatRef
import chat.estuary.core.CoreException
import chat.estuary.core.CoreState
import chat.estuary.core.EstuaryCore
import chat.estuary.core.InboxQuery
import chat.estuary.core.NetworkKind
import chat.estuary.core.RoomReference
import chat.estuary.core.inboxFlow
import chat.estuary.links.WhatsAppLink
import chat.estuary.links.parseWhatsAppLink
import chat.estuary.ui.common.InitialsAvatar
import chat.estuary.ui.common.NetworkBadge
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** What a link to a person, chat or message points at, as far as Estuary can tell. */
data class LinkReference(
    /** The person's or chat's name. */
    val name: String?,
    val avatarUrl: String?,
    /** The account that knows it, to load the picture with; `null`: the one whose chat the link is in. */
    val accountId: String? = null,
    /** Matrix rooms: the room's ID (for links with an alias, once resolved). */
    val roomId: String? = null,
    /** Messages the user can read: who sent it and how it starts. */
    val senderId: String? = null,
    val senderName: String? = null,
    val senderAvatarUrl: String? = null,
    val excerpt: String? = null,
)

/**
 * Names, pictures and excerpts for the links in messages, looked up once per app run and kept in
 * memory, so showing a message again asks nothing. Lookups of rooms the user can't see (or done
 * offline) are tried again after a while.
 */
object LinkReferences {
    private const val RETRY_MS = 5 * 60_000L
    private const val KEPT = 500

    /** Read in composition, so links update when their lookup finishes. Written on the main thread. */
    private val found = mutableStateMapOf<String, LinkReference>()

    /** When each link was last looked up, the oldest first (main thread only). */
    private val asked = LinkedHashMap<String, Long>()

    private fun key(chat: ChatRef, link: PillLink): String? = when (link) {
        is PillLink.WhatsApp -> null
        is PillLink.Chat -> key(link.link)
        is PillLink.Matrix -> {
            // Elsewhere any Matrix account may know it; a mail asks less ([elsewhere]).
            val seenFrom = if (chat.network == NetworkKind.MATRIX) chat.accountId else chat.network.name
            when (val target = link.link) {
                // People are shown as they appear in the chat the link is in.
                is MatrixLink.User -> "$seenFrom\n${if (chat.network == NetworkKind.MATRIX) chat.id else ""}\n${target.userId}"
                is MatrixLink.Room -> "$seenFrom\n${target.target}"
                is MatrixLink.Event -> "$seenFrom\n${target.room}\n${target.eventId}"
            }
        }
    }

    private fun key(link: WhatsAppLink): String? = when (link) {
        is WhatsAppLink.Person -> "wa\n${link.number}"
        is WhatsAppLink.Invite -> "wa\n${link.link}"
        // Nothing says what these lead to but WhatsApp, which is asked when they're opened.
        else -> null
    }

    /** What is known about [link], seen from [chat]. */
    fun peek(chat: ChatRef, link: PillLink): LinkReference? = key(chat, link)?.let(found::get)

    /** Notes where [link] leads, learnt by opening or making it. Call on the main thread. */
    fun remember(link: WhatsAppLink, reference: LinkReference) {
        key(link)?.let { keep(it, reference) }
    }

    /** Looks [link] up, unless that's known or was tried lately. Call on the main thread. */
    fun request(app: AppServices, chat: ChatRef, link: PillLink) {
        // WhatsApp isn't asked about invites that nobody opened.
        if ((link as? PillLink.Chat)?.link is WhatsAppLink.Invite) return
        val key = key(chat, link) ?: return
        if (found[key]?.name != null) return
        val now = elapsedRealtimeMillis()
        val last = asked.remove(key)
        asked[key] = last?.takeIf { now - it < RETRY_MS } ?: now
        if (asked[key] == last) return
        app.appScope.launch {
            val reference = try {
                lookup(app, chat, link)
            } catch (_: CoreException) {
                null
            } ?: return@launch
            withContext(Dispatchers.Main) { keep(key, reference) }
        }
    }

    private fun keep(key: String, reference: LinkReference) {
        found[key] = reference
        if (key !in asked) asked[key] = elapsedRealtimeMillis()
        while (asked.size > KEPT) asked.keys.first().let { oldest -> asked.remove(oldest); found.remove(oldest) }
    }

    private suspend fun lookup(app: AppServices, chat: ChatRef, link: PillLink): LinkReference? {
        val core = app.core.get()
        return when (link) {
            is PillLink.WhatsApp -> null
            is PillLink.Chat -> (link.link as? WhatsAppLink.Person)?.let { person(core, it.number) }
            is PillLink.Matrix -> if (chat.network == NetworkKind.MATRIX) {
                matrix(core, chat, link.link)
            } else {
                elsewhere(core, matrixAccounts(app), chat.network, link.link)
            }
        }
    }

    /** Who [number] is to the user: from the chats on this device, nobody is asked. */
    private suspend fun person(core: EstuaryCore, number: String): LinkReference? {
        val query = InboxQuery(network = NetworkKind.WHATS_APP, kind = ChatKind.PEOPLE, chatIds = listOf("$number@s.whatsapp.net"))
        val chat = core.inboxFlow(query, 1).first().chats.firstOrNull() ?: return null
        return LinkReference(name = chat.name, avatarUrl = chat.avatarUrl, accountId = chat.chat.accountId, roomId = chat.chat.id)
    }

    private suspend fun matrix(core: EstuaryCore, chat: ChatRef, link: MatrixLink): LinkReference = when (link) {
        is MatrixLink.User -> core.matrixPersonReference(chat, link.userId).let {
            LinkReference(name = it.name?.takeIf(String::isNotBlank), avatarUrl = it.avatarUrl)
        }
        is MatrixLink.Room -> room(core.matrixRoomReference(chat.accountId, link.target, null, link.via, askServer = true))
        is MatrixLink.Event -> room(core.matrixRoomReference(chat.accountId, link.room, link.eventId, link.via, askServer = true))
    }

    /**
     * A Matrix link in a chat of another [network], as one of [accounts] knows it. Only then is a
     * server asked, and never for a mail: like a picture in it, that could tell its sender that it
     * was opened.
     */
    private suspend fun elsewhere(core: EstuaryCore, accounts: List<String>, network: NetworkKind, link: MatrixLink): LinkReference? {
        val (target, event, via) = when (link) {
            is MatrixLink.User -> Triple(null, null, emptyList())
            is MatrixLink.Room -> Triple(link.target, null, link.via)
            is MatrixLink.Event -> Triple(link.room, link.eventId, link.via)
        }
        if (target != null) {
            for (account in accounts) {
                val known = room(core.matrixRoomReference(account, target, event, via, askServer = false))
                if (known.name != null) return known.copy(accountId = account)
            }
        }
        val account = accounts.firstOrNull()?.takeIf { network != NetworkKind.EMAIL } ?: return null
        return matrix(core, ChatRef(account, NetworkKind.MATRIX, ""), link).copy(accountId = account)
    }

    private fun matrixAccounts(app: AppServices): List<String> =
        (app.core.state.value as? CoreState.Running)?.accounts.orEmpty().filter { it.network == NetworkKind.MATRIX }.map { it.id }

    private fun room(room: RoomReference) = LinkReference(
        name = room.name?.takeIf(String::isNotBlank),
        avatarUrl = room.avatarUrl,
        roomId = room.roomId,
        senderId = room.senderId,
        senderName = room.senderName?.takeIf(String::isNotBlank),
        senderAvatarUrl = room.senderAvatarUrl,
        excerpt = room.excerpt?.takeIf(String::isNotBlank),
    )
}

/**
 * A link to show as a pill, and the text of its `<a>` when it had its own. [written]: a Matrix ID
 * written out in the text, shown as a pill only once it's found.
 */
data class PillSource(val link: PillLink, val anchorText: String?, val written: Boolean = false)

/** What a pill opens. */
sealed interface PillLink {
    data class Matrix(val link: MatrixLink) : PillLink

    /** A WhatsApp person or group a message mentions. */
    data class WhatsApp(val mention: WhatsAppMention) : PillLink

    /** A link to a WhatsApp person, group, channel, call, … */
    data class Chat(val link: WhatsAppLink) : PillLink
}

/** What pill [url] can show as; `null` for other links, and those that only bring a text to send. */
fun pillLinkOf(url: String): PillLink? =
    parseMatrixLink(url)?.let(PillLink::Matrix)
        ?: parseWhatsAppLink(url)?.takeIf { it !is WhatsAppLink.Share }?.let(PillLink::Chat)

/** A reference shown as a pill: a small picture and [label]. */
data class Pill(
    val link: PillLink,
    val label: String,
    val avatarName: String,
    val avatarId: String,
    val avatarUrl: String?,
    /** The account to load the picture with; `null`: the chat's own. */
    val avatarAccount: String? = null,
    /** Its network's logo is in front: it leads to another network than the chat's, or nothing else can be shown. */
    val logo: NetworkKind? = null,
)

/** The words pills are made of (string resources). */
data class PillTexts(
    val message: String,
    val room: String,
    /** "Message in %1$s" */
    val messageIn: String,
    /** "Message from %1$s" */
    val messageFrom: String,
    /** "%1$s: “%2$s”" */
    val withExcerpt: String,
    val whatsAppGroup: String,
    val whatsAppChannel: String,
    val whatsAppCall: String,
    val whatsAppVideoCall: String,
    val whatsAppStickers: String,
    /** A code that leads to a person or business. */
    val whatsAppContact: String,
)

/** Longest excerpt of a linked message shown in its pill. */
private const val PILL_EXCERPT_CHARS = 60

/** How [source] shows in a message of [chat] (null outside a chat), given what's [known] about it. */
fun pillFor(source: PillSource, known: LinkReference?, chat: ChatRef?, texts: PillTexts): Pill {
    val ownText = source.anchorText?.trim()?.takeIf { it.isNotEmpty() }
    return when (val link = source.link) {
        is PillLink.WhatsApp -> link.mention.pill()
        is PillLink.Chat -> whatsAppPill(link, ownText, known, chat, texts)
        is PillLink.Matrix -> matrixPill(link.link, ownText, known, chat, texts)
            .copy(avatarAccount = known?.accountId, logo = NetworkKind.MATRIX.takeIf { chat != null && chat.network != it })
    }
}

private fun whatsAppPill(link: PillLink.Chat, ownText: String?, known: LinkReference?, chat: ChatRef?, texts: PillTexts): Pill {
    val label = known?.name ?: ownText ?: when (val target = link.link) {
        is WhatsAppLink.Person -> "+" + target.number
        is WhatsAppLink.Invite -> texts.whatsAppGroup
        is WhatsAppLink.Channel -> texts.whatsAppChannel
        is WhatsAppLink.CallLink -> if (target.video) texts.whatsAppVideoCall else texts.whatsAppCall
        is WhatsAppLink.StickerPack -> texts.whatsAppStickers
        is WhatsAppLink.Coded, is WhatsAppLink.Share -> texts.whatsAppContact
    }
    val logo = NetworkKind.WHATS_APP.takeIf { chat?.network != it || known?.name == null }
    return Pill(link, label, label, known?.roomId ?: label, known?.avatarUrl, known?.accountId, logo)
}

private fun matrixPill(link: MatrixLink, ownText: String?, known: LinkReference?, chat: ChatRef?, texts: PillTexts): Pill {
    return when (link) {
        is MatrixLink.User -> {
            val label = known?.name ?: ownText ?: link.userId
            Pill(PillLink.Matrix(link), label, label, link.userId, known?.avatarUrl)
        }
        is MatrixLink.Room -> {
            val label = known?.name ?: ownText ?: link.target.takeIf { it.startsWith('#') } ?: texts.room
            Pill(PillLink.Matrix(link), label, label, known?.roomId ?: link.target, known?.avatarUrl)
        }
        is MatrixLink.Event -> {
            val sameRoom = chat != null && (link.room == chat.id || known?.roomId == chat.id)
            val sender = known?.senderName ?: known?.senderId
            val roomName = known?.name ?: link.room.takeIf { it.startsWith('#') }
            val base = when {
                sameRoom && sender != null -> texts.messageFrom.format(sender)
                !sameRoom && roomName != null -> texts.messageIn.format(roomName)
                else -> texts.message
            }
            val excerpt = known?.excerpt?.let {
                if (it.length > PILL_EXCERPT_CHARS) it.take(PILL_EXCERPT_CHARS).trimEnd() + "…" else it
            }
            val label = if (excerpt != null) texts.withExcerpt.format(base, excerpt) else base
            val senderId = known?.senderId
            if (sameRoom && senderId != null) {
                Pill(PillLink.Matrix(link), label, sender ?: label, senderId, known.senderAvatarUrl)
            } else {
                Pill(PillLink.Matrix(link), label, roomName ?: label, known?.roomId ?: link.room, known?.avatarUrl)
            }
        }
    }
}

/** The inline content id of pill number [index] of a message. */
fun pillContentId(index: Int) = "matrix-pill-$index"

/** The pictures of a message's [pills] (`null`: not shown as a pill), drawn inline before their labels. */
fun pillPictures(pills: List<Pill?>, accountId: String?): Map<String, InlineTextContent> =
    pills.withIndex().mapNotNull { (index, pill) ->
        pill ?: return@mapNotNull null
        val width = if (pill.logo != null && pill.avatarUrl != null) 2.7.em else 1.25.em
        pillContentId(index) to InlineTextContent(
            Placeholder(width, 1.25.em, PlaceholderVerticalAlign.TextCenter),
        ) { PillPicture(pill, accountId) }
    }.toMap()

/** The network's logo and the picture; initials only where there's no logo to show instead. */
@Composable
private fun PillPicture(pill: Pill, accountId: String?) {
    BoxWithConstraints {
        val size = maxHeight
        Row(horizontalArrangement = Arrangement.SpaceBetween, modifier = Modifier.fillMaxWidth()) {
            pill.logo?.let { NetworkBadge(it, Modifier.size(size)) }
            if (pill.logo == null || pill.avatarUrl != null) {
                InitialsAvatar(
                    name = pill.avatarName,
                    id = pill.avatarId,
                    size = size,
                    shape = CircleShape,
                    avatarUrl = pill.avatarUrl,
                    accountId = pill.avatarAccount ?: accountId,
                )
            }
        }
    }
}
