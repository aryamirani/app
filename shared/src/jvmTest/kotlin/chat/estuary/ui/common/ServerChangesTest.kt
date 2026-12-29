package chat.estuary.ui.common

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.yield
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.time.Duration.Companion.minutes
import kotlin.time.TimeSource

class ServerChangesTest {
    private val changes = ServerChanges<String, String>()
    private val before = TimeSource.Monotonic.markNow()

    @Test
    fun aChangeIsSavingUntilTheServerHasIt() = runBlocking {
        val answer = CompletableDeferred<Unit>()
        val change = launch(start = CoroutineStart.UNDISPATCHED) { changes.make("chat", "mute") { answer.await() } }
        assertEquals(listOf("mute"), changes["chat"].saving)
        assertEquals(emptyList<String>(), changes["chat"].since(before))
        assertEquals(emptyList<String>(), changes["other"].saving)
        answer.complete(Unit)
        change.join()
        assertEquals(emptyList<String>(), changes["chat"].saving)
        assertEquals(listOf("mute"), changes["chat"].since(before))
        // Read just after it: the answer may still lack it. Read much later: it says how it is now.
        assertEquals(listOf("mute"), changes["chat"].since(TimeSource.Monotonic.markNow()))
        assertEquals(emptyList<String>(), changes["chat"].since(TimeSource.Monotonic.markNow() + 5.minutes))
    }

    @Test
    fun aRefusedChangeLeavesThingsAsTheyWere() = runBlocking {
        val refused = async(start = CoroutineStart.UNDISPATCHED) {
            runCatching { changes.make("chat", "mute") { error("no") } }
        }
        assertTrue(refused.await().isFailure)
        assertEquals(emptyList<String>(), changes["chat"].saving)
        assertEquals(emptyList<String>(), changes["chat"].since(before))
    }

    @Test
    fun oneOwnersChangesGoOneAtATime() = runBlocking {
        val sent = mutableListOf<String>()
        val answer = CompletableDeferred<Unit>()
        val first = launch(start = CoroutineStart.UNDISPATCHED) {
            changes.make("chat", "name") {
                sent += "name"
                answer.await()
            }
        }
        val second = launch(start = CoroutineStart.UNDISPATCHED) { changes.make("chat", "topic") { sent += "topic" } }
        val elsewhere = launch(start = CoroutineStart.UNDISPATCHED) { changes.make("other", "name") { sent += "other" } }
        yield()
        assertEquals(listOf("name", "other"), sent)
        assertEquals(listOf("name", "topic"), changes["chat"].saving)
        answer.complete(Unit)
        listOf(first, second, elsewhere).forEach { it.join() }
        assertEquals(listOf("name", "other", "topic"), sent)
        assertEquals(listOf("name", "topic"), changes["chat"].since(before))
    }
}
