package chat.estuary.links

import chat.estuary.resources.*
import chat.estuary.app.AppServices
import chat.estuary.platform.toast
import org.jetbrains.compose.resources.StringResource
import chat.estuary.core.Account
import chat.estuary.core.ChatRef
import chat.estuary.core.CoreException
import chat.estuary.core.CoreState
import chat.estuary.core.NetworkKind
import chat.estuary.core.userMessage
import chat.estuary.notifications.target
import chat.estuary.prefs.AppPrefs
import chat.estuary.prefs.LinkRoute
import chat.estuary.share.SharePayload
import chat.estuary.ui.timeline.MatrixLink
import chat.estuary.ui.timeline.PillLink
import chat.estuary.ui.timeline.matrixToLink
import chat.estuary.ui.timeline.pillLinkOf
import chat.estuary.ui.timeline.parseMatrixLink
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import java.util.concurrent.atomic.AtomicReference

/**
 * Links from other apps and the browser that Estuary opens (see the intent filters in the
 * manifest):
 * - Matrix: `matrix:` URIs (`matrix:u/alice:example.org`, `matrix:r/room:example.org`,
 *   `matrix:roomid/…/e/…`) and `https://matrix.to/#/…` links: the person (a direct chat), room or
 *   message; a room the user isn't in shows what it is in a sheet before joining;
 * - WhatsApp: every link [parseWhatsAppLink] reads (a chat with a number, with text for the
 *   composer; text to share; contact QR and business message links; group invites, previewed in
 *   a sheet before joining; sticker packs, added from a sheet). Other WhatsApp links (channels, call links) open in the browser;
 * - `estuary://` with any of those after it: `estuary://matrix.to/#/@alice:example.org`,
 *   `estuary://wa.me/91…`, or `estuary://matrix/u/alice:example.org` for a `matrix:` URI.
 *
 * Both ask which account opens the link when there are several of its network, unless the user
 * said which one always does for links from there ([AppPrefs.linkAccounts]). Links clicked inside
 * Estuary come here too, with the chat they were in ([cameFrom]).
 */
object DeepLinks {

    private val _prompt = MutableStateFlow<LinkPrompt?>(null)

    /** A question about a link for the main UI to ask (see [LinkPrompt]). */
    val prompt: StateFlow<LinkPrompt?> = _prompt.asStateFlow()

    /** The prompt was answered or dismissed. */
    fun dismissPrompt(prompt: LinkPrompt) {
        _prompt.compareAndSet(prompt, null)
    }

    /** The link tapped last in a chat and the chat's account, until it's opened. */
    private val tapped = AtomicReference<Pair<String, String>?>(null)

    /**
     * Notes that [link], about to be opened, is in a chat of [accountId]. It may reach [handle] by
     * way of the system (from an Android bubble), which only passes on the link.
     */
    fun cameFrom(link: String, accountId: String) {
        tapped.set(link to accountId)
    }

    /**
     * Whether [uri] is a link this handles (then it is opened). [ask]: which account opens it is
     * asked even if the user has said which one always does.
     */
    fun handle(app: AppServices, uri: String, ask: Boolean = false): Boolean {
        val from = tapped.getAndSet(null)?.takeIf { it.first == uri }?.second
        val link = normalize(uri) ?: return false
        val whatsApp = parseWhatsAppLink(link)
        when {
            parseMatrixLink(link) != null -> app.appScope.launch { openMatrix(app, link, accountId = null, from, ask) }
            whatsApp != null -> app.appScope.launch { openWhatsApp(app, whatsApp, link, accountId = null, from, ask) }
            // A WhatsApp link Estuary can't open (a channel, a call link): the browser, not back here.
            isWhatsAppHost(link) -> app.platform.openInBrowser(link)
            else -> return false
        }
        return true
    }

    /** The link without the `estuary://` wrapper. */
    private fun normalize(raw: String): String? {
        val estuary = "estuary://"
        if (!raw.startsWith(estuary, ignoreCase = true)) return raw
        val rest = raw.substring(estuary.length)
        return when {
            rest.isEmpty() -> null
            rest.startsWith("matrix/", ignoreCase = true) -> "matrix:" + rest.substring("matrix/".length)
            rest.startsWith("whatsapp/", ignoreCase = true) -> "whatsapp://" + rest.substring("whatsapp/".length)
            else -> "https://$rest"
        }
    }

    /**
     * Opens Matrix [link], found in a chat of [from], with [accountId], or the only Matrix
     * account, or the one the user chose for such links (else asking which one).
     */
    suspend fun openMatrix(app: AppServices, link: String, accountId: String?, from: String? = null, ask: Boolean = false) {
        val account = accountId ?: run {
            val accounts = accountsOf(app, NetworkKind.MATRIX)
            if (accounts.isEmpty()) return complain(app, Res.string.link_no_matrix_account)
            chosen(app, LinkRoute(from, NetworkKind.MATRIX), accounts, ask) ?: run {
                _prompt.value = LinkPrompt.PickAccount(NetworkKind.MATRIX, link, ownFirst(accounts, from), whatsApp = null, from)
                return
            }
        }
        when (val target = parseMatrixLink(link)) {
            is MatrixLink.User -> open(app, account, target.userId) { }
            is MatrixLink.Room -> openRoom(app, account, target, target.target)
            is MatrixLink.Event -> openRoom(app, account, target, target.room)
            null -> return
        }
    }

    /** Opens [room] ([target]) if the user is in it; else shows what it is first ([LinkPrompt.Room]). */
    private suspend fun openRoom(app: AppServices, account: String, target: MatrixLink, room: String) {
        val joined = try {
            app.core.get().matrixRoomReference(account, room, null, emptyList(), askServer = false).isJoined
        } catch (_: CoreException) {
            false
        }
        if (joined) joinRoom(app, account, target) else _prompt.value = LinkPrompt.Room(account, target)
    }

    /** Joins the room of [target] (if the user isn't in it) and shows it, at the message it's about. */
    suspend fun joinRoom(app: AppServices, accountId: String, target: MatrixLink) = when (target) {
        is MatrixLink.User -> Unit
        is MatrixLink.Room -> open(app, accountId, target.address()) { }
        is MatrixLink.Event -> open(app, accountId, target.address(), isSpace = false) { app.pendingFocus.value = it to target.eventId }
    }

    /**
     * Opens [address], typed, pasted or scanned, with [accountId] if it's a Matrix room or a
     * WhatsApp group: those are looked at before joining. `false` for anything else.
     */
    fun openRoom(app: AppServices, accountId: String, address: String): Boolean {
        val server = (app.core.state.value as? CoreState.Running)?.accounts?.firstOrNull { it.id == accountId }?.userId?.substringAfter(':', "")
        val link = roomLinkOf(address, server.orEmpty()) ?: return false
        app.appScope.launch {
            when (val target = pillLinkOf(link)) {
                is PillLink.Chat -> openWhatsApp(app, target.link, link, accountId)
                else -> openMatrix(app, link, accountId)
            }
        }
        return true
    }

    /**
     * Opens WhatsApp [link] ([raw] as it came), found in a chat of [from], with [accountId], or as
     * [openMatrix] does. Without a WhatsApp account it opens in the browser.
     */
    suspend fun openWhatsApp(
        app: AppServices,
        link: WhatsAppLink,
        raw: String,
        accountId: String?,
        from: String? = null,
        ask: Boolean = false,
    ) {
        if (link is WhatsAppLink.Share) {
            app.requestShare(SharePayload(link.text, emptyList(), null))
            return
        }
        val account = accountId ?: run {
            val accounts = accountsOf(app, NetworkKind.WHATS_APP)
            if (accounts.isEmpty()) {
                complain(app, Res.string.link_no_whatsapp_account)
                app.platform.openInBrowser(raw)
                return
            }
            chosen(app, LinkRoute(from, NetworkKind.WHATS_APP), accounts, ask) ?: run {
                _prompt.value = LinkPrompt.PickAccount(NetworkKind.WHATS_APP, raw, ownFirst(accounts, from), whatsApp = link, from)
                return
            }
        }
        when (link) {
            is WhatsAppLink.Person -> open(app, account, "+" + link.number) { chat ->
                if (link.text != null) app.putPendingShare(chat, SharePayload(link.text, emptyList(), null))
            }
            is WhatsAppLink.Coded -> try {
                val opened = app.core.get().whatsappOpenLink(account, link.link)
                opened.text?.let { app.putPendingShare(opened.chat.chat, SharePayload(it, emptyList(), null)) }
                app.requestOpenChat(opened.chat.target())
            } catch (e: CoreException) {
                app.platform.toast(e.userMessage(), long = true)
            }
            is WhatsAppLink.Invite -> _prompt.value = LinkPrompt.Invite(account, link.link)
            is WhatsAppLink.StickerPack -> _prompt.value = LinkPrompt.StickerPack(account, link.link)
            is WhatsAppLink.Channel -> _prompt.value = LinkPrompt.Channel(account, link.link)
            is WhatsAppLink.CallLink -> _prompt.value = LinkPrompt.CallLink(account, link.link, raw, link.video)
            is WhatsAppLink.Share -> Unit
        }
    }

    /** Joins the group or community of invite [link] (or opens it, if the user is in it) and shows it. */
    suspend fun joinInvite(app: AppServices, accountId: String, link: String, isCommunity: Boolean) {
        open(app, accountId, link, isSpace = isCommunity) { }
    }

    /**
     * Opens (starting or joining if needed) the chat [target] of [accountId]. [isSpace]: as a
     * space or as a chat, whatever the core says it is.
     */
    private suspend fun open(
        app: AppServices,
        accountId: String,
        target: String,
        isSpace: Boolean? = null,
        then: (ChatRef) -> Unit,
    ) {
        try {
            val chat = app.core.get().startChat(accountId, target)
            then(chat.chat)
            app.requestOpenChat(chat.target().let { if (isSpace == null) it else it.copy(isSpace = isSpace) })
        } catch (e: CoreException) {
            app.platform.toast(e.userMessage(), long = true)
        }
    }

    /** The one of [accounts] that opens links of [route] without asking: the only one, or the user's choice. */
    private fun chosen(app: AppServices, route: LinkRoute, accounts: List<Account>, ask: Boolean): String? =
        accounts.singleOrNull()?.id
            ?: app.prefs.current.linkAccounts[route]?.takeIf { id -> !ask && accounts.any { it.id == id } }

    /** [accounts] with the one the link was sent to on top. */
    private fun ownFirst(accounts: List<Account>, from: String?) = accounts.sortedBy { it.id != from }

    /** The accounts of [network], once the core runs (links can start the app). */
    private suspend fun accountsOf(app: AppServices, network: NetworkKind): List<Account> {
        val running = app.core.state.first { it is CoreState.Running } as CoreState.Running
        return running.accounts.filter { it.network == network }
    }

    private fun complain(app: AppServices, message: StringResource) {
        app.platform.toast(message, long = true)
    }
}

/**
 * The link to the Matrix room or WhatsApp group that [address] is (a link, or `#room:server`;
 * without a server it's on [server]); `null` for people and anything else.
 */
internal fun roomLinkOf(address: String, server: String): String? {
    val text = address.trim()
    val link = when {
        text.startsWith('#') || text.startsWith('!') -> matrixToLink(if (':' in text || server.isEmpty()) text else "$text:$server")
        "://" in text || text.startsWith("matrix:", ignoreCase = true) -> text
        else -> "https://$text"
    }
    return when (val target = pillLinkOf(link)) {
        is PillLink.Matrix -> link.takeIf { target.link !is MatrixLink.User }
        is PillLink.Chat -> link.takeIf { target.link is WhatsAppLink.Invite }
        else -> null
    }
}

/** A question about a link that the main UI asks (DeepLinks.prompt). */
sealed interface LinkPrompt {
    /**
     * Which of the [accounts] of [network] opens link [raw]: a Matrix link, or WhatsApp link
     * [whatsApp] as read from it. [from]: the account it was sent to, if it was in a chat.
     */
    data class PickAccount(
        val network: NetworkKind,
        val raw: String,
        val accounts: List<Account>,
        val whatsApp: WhatsAppLink?,
        val from: String?,
    ) : LinkPrompt

    /** A Matrix room or space [accountId] isn't in, to look at before joining: where [link] leads. */
    data class Room(val accountId: String, val link: MatrixLink) : LinkPrompt

    /** A group invite to look at before joining, from [accountId]. */
    data class Invite(val accountId: String, val link: String) : LinkPrompt

    /** A WhatsApp sticker pack to add to [accountId]'s stickers. */
    data class StickerPack(val accountId: String, val link: String) : LinkPrompt

    /** A WhatsApp channel to look at and follow, from [accountId]. */
    data class Channel(val accountId: String, val link: String) : LinkPrompt

    /** A WhatsApp call to join with [accountId] by its [link] ([raw] as it came). */
    data class CallLink(val accountId: String, val link: String, val raw: String, val video: Boolean) : LinkPrompt
}
