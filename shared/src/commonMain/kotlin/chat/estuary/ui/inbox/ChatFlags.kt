package chat.estuary.ui.inbox

import chat.estuary.app.AppServices
import chat.estuary.core.ChatRef
import chat.estuary.core.ChatSummary
import chat.estuary.core.InboxQuery
import chat.estuary.core.inboxFlow
import chat.estuary.ui.common.ServerChanges
import chat.estuary.ui.common.save
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeoutOrNull
import kotlin.time.Duration.Companion.seconds

/** What a chat's long-press options and swipes switch, on its network. */
enum class ChatFlag { Favourite, LowPriority, Muted, Unread }

data class FlagChange(val flag: ChatFlag, val on: Boolean)

/** Those on their way: a chat's row shows a ring until the list has them. */
val flagChanges = ServerChanges<ChatRef, FlagChange>()

/** Switches [flag] of [chat]; the result says whether it worked (a failure is told here). */
@IgnorableReturnValue
fun AppServices.setFlag(chat: ChatRef, flag: ChatFlag, on: Boolean): Deferred<Boolean> {
    val settle: (ChatSummary) -> Boolean = when (flag) {
        ChatFlag.Favourite -> { c -> c.isFavourite == on }
        ChatFlag.LowPriority -> { c -> c.isLowPriority == on }
        ChatFlag.Muted -> { c -> c.isMuted == on }
        // Read shows at once.
        ChatFlag.Unread -> { c -> !on || c.isMarkedUnread }
    }
    return save(
        flagChanges,
        chat,
        FlagChange(flag, on),
        settle = {
            // The network's own update brings it to the list, a moment after its answer.
            val _ = withTimeoutOrNull(10.seconds) {
                inboxFlow(InboxQuery(accountId = chat.accountId, chatIds = listOf(chat.id)), 1).first { it.chats.all(settle) }
            }
        },
    ) {
        when (flag) {
            ChatFlag.Favourite -> setFavourite(chat, on)
            ChatFlag.LowPriority -> setLowPriority(chat, on)
            ChatFlag.Muted -> setMuted(chat, on)
            ChatFlag.Unread -> if (on) setMarkedUnread(chat, true) else markChatRead(chat)
        }
    }
}

/** Marks [chat] as read if it has anything unread, else as unread. */
@IgnorableReturnValue
fun AppServices.switchUnread(chat: ChatSummary): Deferred<Boolean> =
    setFlag(chat.chat, ChatFlag.Unread, on = !(chat.isMarkedUnread || chat.unreadCount > 0u))
