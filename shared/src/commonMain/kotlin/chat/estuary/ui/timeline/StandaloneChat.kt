package chat.estuary.ui.timeline

import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import chat.estuary.notifications.ChatTarget
import chat.estuary.ui.chatinfo.ThreadsScreen
import chat.estuary.ui.common.AppBackHandler
import chat.estuary.ui.email.EmailOriginalScreen

/** What a [StandaloneChat] shows: the chat, or over it the list of its threads, a thread, or a mail as it was sent. */
@Stable
class StandaloneChatState internal constructor(thread: String?, listing: Boolean, original: String?) {
    /** The thread shown, by its first message. */
    internal var thread by mutableStateOf(thread)

    /** The list of threads is open (under [thread], if one was opened from it). */
    internal var listing by mutableStateOf(listing)

    /** The mail shown as it was sent. */
    internal var original by mutableStateOf(original)

    internal val canGoBack get() = thread != null || listing || original != null

    /** Closes what's on top; `false` if that's the chat itself. */
    fun back(): Boolean {
        when {
            thread != null -> thread = null
            listing -> listing = false
            original != null -> original = null
            else -> return false
        }
        return true
    }
}

@Composable
fun rememberStandaloneChatState(): StandaloneChatState = rememberSaveable(
    saver = listSaver(
        save = { listOf(it.thread, it.listing, it.original) },
        restore = { StandaloneChatState(it[0] as String?, it[1] as Boolean, it[2] as String?) },
    ),
) { StandaloneChatState(thread = null, listing = false, original = null) }

/**
 * One chat outside the app's main screen: in an Android bubble ([inBubble]) or a desktop window of
 * its own. Its threads, the list of them, and a mail as it was sent open in its place; Back returns
 * to it, where it was.
 */
@Composable
fun StandaloneChat(target: ChatTarget, state: StandaloneChatState = rememberStandaloneChatState(), inBubble: Boolean = false) {
    val saved = rememberSaveableStateHolder()
    val back: () -> Unit = {
        // Opened again, a thread starts at its newest messages.
        state.thread?.let { saved.removeState(threadKey(it)) }
        state.back()
    }
    // Before the screens, whose own (a selection, an open panel) come first.
    AppBackHandler(enabled = state.canGoBack, onBack = back)
    val thread = state.thread
    val original = state.original
    when {
        thread != null -> saved.SaveableStateProvider(threadKey(thread)) {
            TimelineScreen(
                chat = target.chat,
                name = target.name,
                isDirect = false,
                onBack = back,
                inBubble = inBubble,
                threadRoot = thread,
            )
        }
        state.listing -> saved.SaveableStateProvider("threads") {
            ThreadsScreen(target.chat, onBack = back, onOpenThread = { state.thread = it })
        }
        original != null -> EmailOriginalScreen(target.chat, original, onBack = back)
        else -> saved.SaveableStateProvider("chat") {
            TimelineScreen(
                chat = target.chat,
                name = target.name,
                isDirect = target.isDirect,
                onBack = null,
                inBubble = inBubble,
                onOpenThread = { state.thread = it },
                onOpenThreads = { state.listing = true },
                onOpenOriginal = { state.original = it },
            )
        }
    }
}

private fun threadKey(root: String) = "thread:$root"
