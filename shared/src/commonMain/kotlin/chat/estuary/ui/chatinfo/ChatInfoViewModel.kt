package chat.estuary.ui.chatinfo

import chat.estuary.media.MediaTools
import androidx.compose.runtime.snapshotFlow
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import chat.estuary.app.AppServices
import chat.estuary.core.ChatChange
import chat.estuary.core.ChatDetails
import chat.estuary.core.ChatMember
import chat.estuary.core.ChatRef
import chat.estuary.core.CoreException
import chat.estuary.core.EstuaryCore
import chat.estuary.core.MemberAction
import chat.estuary.core.userMessage
import chat.estuary.ui.common.LruCache
import chat.estuary.ui.common.save
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlin.time.TimeSource

data class ChatInfoState(
    val details: ChatDetails? = null,
    val members: List<ChatMember>? = null,
    /** Changes being saved: until the server has them, [details] and [members] say what it still has. */
    val saving: List<InfoChange> = emptyList(),
    /** The person of a direct chat is being blocked, or unblocked. */
    val savesBlock: Boolean = false,
    val busy: Boolean = false,
    val error: String? = null,
    /** The chat was left: close the screens. */
    val left: Boolean = false,
) {
    /** Whether a change of kind [T] is being saved. */
    inline fun <reified T : ChatChange> saves(): Boolean = saving.any { it is InfoChange.Setting && it.change is T }

    fun saves(change: ChatChange): Boolean = InfoChange.Setting(change) in saving

    val savesNotifications: Boolean get() = saves<ChatChange.Notifications>() || saves<ChatChange.MuteUntil>()
}

/**
 * Chats' info as last read, for the picture, name and description while it's read again: never for
 * a setting, which may have changed since. Main thread.
 */
private val lastDetails = LruCache<ChatRef, ChatDetails>(32)

/** One chat's info and settings, for the chat info screens (each has its own copy). */
class ChatInfoViewModel(private val app: AppServices, val chat: ChatRef) : ViewModel() {
    private val holder = app.core
    private val _state = MutableStateFlow(ChatInfoState())

    /** When what's in [_state] was asked for. */
    private var asked = TimeSource.Monotonic.markNow()

    /** The chat as it was when last looked at, until [state] has its details. */
    val last: ChatDetails? = lastDetails[chat]

    val state: StateFlow<ChatInfoState> = combine(
        _state,
        snapshotFlow { infoChanges[chat] },
        snapshotFlow { blockChanges[chat.accountId] },
    ) { read, changes, blocks ->
        val peer = read.details?.peerId
        val blocked = blocks.since(asked).lastOrNull { it.userId == peer }?.on ?: read.details?.peerBlocked
        read.with(changes.since(asked)).let { it.copy(details = it.details?.copy(peerBlocked = blocked)) }
            .copy(saving = changes.saving, savesBlock = blocks.saving.any { it.userId == peer })
    }.stateIn(viewModelScope, SharingStarted.Eagerly, _state.value)

    private val _messages = Channel<String>(Channel.BUFFERED)
    val messages: Flow<String> = _messages.receiveAsFlow()

    init {
        reload()
    }

    fun reload() {
        viewModelScope.launch {
            try {
                val core = holder.get()
                val now = TimeSource.Monotonic.markNow()
                val details = core.chatDetails(chat)
                asked = now
                lastDetails.put(chat, details)
                _state.update { it.copy(details = details, error = null) }
                val members = core.chatMembers(chat)
                _state.update { it.copy(members = members) }
            } catch (e: CoreException) {
                _state.update { it.copy(error = e.userMessage()) }
            }
        }
    }

    private fun act(done: String? = null, block: suspend () -> Unit) {
        if (_state.value.busy) return
        _state.update { it.copy(busy = true) }
        viewModelScope.launch {
            try {
                block()
                done?.let { _messages.send(it) }
                reload()
            } catch (e: CoreException) {
                _messages.send(e.userMessage())
            } finally {
                _state.update { it.copy(busy = false) }
            }
        }
    }

    /** [reads]: what [change] does shows only once the info is read again. */
    private fun save(change: InfoChange, reads: Boolean, send: suspend EstuaryCore.() -> Unit) {
        val saved = app.save(infoChanges, chat, change, send = send)
        // (Refused, or no answer: what the server has now is asked too.)
        viewModelScope.launch { if (!saved.await() || reads) reload() }
    }

    fun change(change: ChatChange) =
        save(InfoChange.Setting(change), reads = _state.value.details?.with(change) == null) { changeChat(chat, change) }

    fun member(userId: String, action: MemberAction) =
        save(InfoChange.Member(userId, action), reads = true) { memberAction(chat, userId, action) }

    fun block(userId: String, blocked: Boolean) {
        val saved = app.setBlocked(chat.accountId, userId, blocked)
        viewModelScope.launch { if (!saved.await()) reload() }
    }

    /** The user's own tag in the group (WhatsApp member tags); empty removes it. */
    fun setOwnLabel(label: String, done: String) = act(done) { holder.get().setMemberLabel(chat, label) }

    fun report(reason: String, done: String) = act(done) { holder.get().report(chat, null, reason) }

    fun leave() = act {
        holder.get().leave(chat)
        _state.update { it.copy(left = true) }
    }

    /** Deletes the chat's messages here and on the phone (WhatsApp); [delete]: the chat goes too. */
    fun clearChat(delete: Boolean, done: String) = act(if (delete) null else done) {
        holder.get().clearChat(chat, delete)
        if (delete) _state.update { it.copy(left = true) }
    }

    suspend fun inviteLink(reset: Boolean): String? = try {
        holder.get().inviteLink(chat, reset)
    } catch (e: CoreException) {
        _messages.send(e.userMessage())
        null
    }

    /** A new picture for the chat: cropped square and re-encoded. */
    fun changeAvatar(tools: MediaTools, uri: String) {
        viewModelScope.launch {
            try {
                change(ChatChange.Avatar(tools.squarePicture(uri), "image/jpeg"))
            } catch (e: CoreException) {
                _messages.send(e.userMessage())
            }
        }
    }
}
