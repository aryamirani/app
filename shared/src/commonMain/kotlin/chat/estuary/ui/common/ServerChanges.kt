package chat.estuary.ui.common

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import chat.estuary.app.AppServices
import chat.estuary.core.CoreException
import chat.estuary.core.EstuaryCore
import chat.estuary.core.userMessage
import chat.estuary.resources.Res
import chat.estuary.resources.change_failed
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlin.time.Duration
import kotlin.time.Duration.Companion.seconds
import kotlin.time.TimeSource
import kotlin.time.TimeSource.Monotonic.ValueTimeMark

/** How long after a change what's read may still lack it: Matrix rooms are read from the last sync. */
internal val CATCHING_UP = 30.seconds

/**
 * Changes to what a server keeps, by whose it is ([K]: a chat, an account). Until the server has
 * one, its setting shows what the server still has, and that it's being saved; then it switches.
 * They outlive the screen: one opened meanwhile shows them too. Compose state, changed on the
 * main thread, by [save].
 */
class ServerChanges<K : Any, C : Any> {
    private var all by mutableStateOf<Map<K, Changes<C>>>(emptyMap())
    private val turns = HashMap<K, Mutex>()

    operator fun get(owner: K): Changes<C> = all[owner] ?: Changes()

    /**
     * Makes [change] with [send], after the [owner]'s earlier ones. [settle] then waits for what
     * shows it to catch up, where that isn't corrected with [Changes.since].
     */
    suspend fun make(owner: K, change: C, settle: suspend () -> Unit = {}, send: suspend () -> Unit) {
        update(owner) { Changes(it.saving + change, it.saved) }
        var saved = emptyList<Saved<C>>()
        try {
            turns.getOrPut(owner) { Mutex() }.withLock { send() }
            settle()
            saved = listOf(Saved(change, TimeSource.Monotonic.markNow()))
        } finally {
            update(owner) { Changes(it.saving - change, (it.saved + saved).takeLast(50)) }
        }
    }

    private fun update(owner: K, change: (Changes<C>) -> Changes<C>) {
        all = all + (owner to change(get(owner)))
    }
}

/** One owner's [ServerChanges]. */
class Changes<C> internal constructor(
    /** Those the server doesn't have yet. */
    val saving: List<C> = emptyList(),
    internal val saved: List<Saved<C>> = emptyList(),
) {
    /**
     * Those the server took that what was read at [asked] may lack, oldest first. [catchingUp]:
     * how long after a change that can be (none, where the server itself was asked).
     */
    fun since(asked: ValueTimeMark, catchingUp: Duration = CATCHING_UP): List<C> =
        saved.filter { it.at + catchingUp > asked }.map { it.change }
}

internal class Saved<C>(val change: C, val at: ValueTimeMark)

/**
 * Makes [change] to what [owner] has on a server with [send] ([ServerChanges.make]). It goes on
 * when the screen closes, and a failure is told to the user; the result says whether it worked.
 */
@IgnorableReturnValue
fun <K : Any, C : Any> AppServices.save(
    changes: ServerChanges<K, C>,
    owner: K,
    change: C,
    settle: suspend EstuaryCore.() -> Unit = {},
    send: suspend EstuaryCore.() -> Unit,
): Deferred<Boolean> = appScope.async(Dispatchers.Main, CoroutineStart.UNDISPATCHED) {
    try {
        val core = core.get()
        val settled = suspend {
            try {
                core.settle()
            } catch (_: CoreException) {
                // Saved all the same.
            }
        }
        changes.make(owner, change, settled) { core.send() }
        true
    } catch (e: CoreException) {
        platform.tellFailed(Res.string.change_failed.with(), e.userMessage().asUiText())
        false
    }
}
