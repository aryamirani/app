package chat.estuary.notifications

import chat.estuary.core.ChatRef
import chat.estuary.core.ChatSummary

/**
 * A chat as seen from outside the app's navigation: notifications, conversation shortcuts and
 * bubbles open chats through this.
 */
data class ChatTarget(
    val chat: ChatRef,
    val name: String,
    val isDirect: Boolean,
    /** A space or community: it opens as one, with its rooms, rather than as the chat it also is. */
    val isSpace: Boolean = false,
) {

    /** Shortcut id, locus id and notification tag of the conversation. */
    val key: String get() = "${chat.accountId}/${chat.id}"

    /** Each platform adds its own readers and writers (Android: intents, notification extras). */
    companion object
}

/** This chat, to open it. */
fun ChatSummary.target() = ChatTarget(chat, name, isDirect, isSpace)
