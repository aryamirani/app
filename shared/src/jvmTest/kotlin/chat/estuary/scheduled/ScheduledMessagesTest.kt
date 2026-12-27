package chat.estuary.scheduled

import chat.estuary.core.ChatRef
import chat.estuary.core.ChatTimeline
import chat.estuary.core.CoreHolder
import chat.estuary.core.CoreState
import chat.estuary.core.EstuaryCore
import chat.estuary.core.FormattedText
import chat.estuary.core.Mention
import chat.estuary.core.NetworkKind
import chat.estuary.core.NoHandle
import chat.estuary.prefs.PropertiesFileStore
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.util.concurrent.CopyOnWriteArrayList

/** Sending with the desktop's timer ([TimerWakeups]), to a core that only notes what it's given. */
class ScheduledMessagesTest {
    @get:Rule
    val folder = TemporaryFolder()

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val core = FakeCore()
    private val scheduled: ScheduledMessages by lazy {
        ScheduledMessages(
            PropertiesFileStore(folder.root.resolve("scheduled.properties")),
            core,
            TimerWakeups(scope) { scheduled.sendDue() },
        )
    }

    @After
    fun stop() = scope.cancel()

    private fun message(text: String, atMs: Long) = ScheduledMessage(
        id = text,
        chat = ChatRef("acc", NetworkKind.MATRIX, "!room"),
        atMs = atMs,
        text = FormattedText(text, null, false, false),
        mentions = emptyList(),
    )

    private suspend fun allSent() = withTimeout(5_000) { scheduled.flow.first { it.isEmpty() } }

    @Test
    fun messagesDueTogetherAllGoOutOnce() = runBlocking {
        val at = System.currentTimeMillis() + 300
        listOf("one", "two", "three").forEach { scheduled.put(message(it, at)) }
        allSent()
        // Nothing left to send them again.
        delay(200)
        assertEquals(listOf("one", "three", "two"), core.sent.sorted())
    }

    @Test
    fun oneScheduledDuringASendStillGoesOut() = runBlocking {
        core.onSend = { if (it == "one") scheduled.put(message("late", System.currentTimeMillis() + 50)) }
        scheduled.put(message("one", System.currentTimeMillis()))
        withTimeout(5_000) { while (core.sent.size < 2) delay(10) }
        allSent()
        assertEquals(listOf("one", "late"), core.sent)
    }

    @Test
    fun aFailureIsKeptForLaterAndDoesNotHoldUpTheOthers() = runBlocking {
        core.onSend = { if (it == "one") error("offline") }
        val at = System.currentTimeMillis() + 200
        scheduled.put(message("one", at))
        scheduled.put(message("two", at))
        val left = withTimeout(5_000) { scheduled.flow.first { list -> list.singleOrNull()?.attempts == 1 } }.single()
        assertEquals("one", left.id)
        assertTrue(left.retryAtMs!! > System.currentTimeMillis())
        assertEquals(listOf("two"), core.sent)
    }

    @Test
    fun oneToBeSeenOnceNeverGoesOutAsAnOrdinaryText() = runBlocking {
        scheduled.put(message("secret", System.currentTimeMillis()).copy(viewOnce = true))
        allSent()
        assertEquals(listOf("secret"), core.once)
        assertEquals(emptyList<String>(), core.sent)
    }

    private class FakeCore : CoreHolder {
        val sent = CopyOnWriteArrayList<String>()
        val once = CopyOnWriteArrayList<String>()
        var onSend: (String) -> Unit = {}

        private val core = object : EstuaryCore(NoHandle) {
            override suspend fun openTimeline(chat: ChatRef): ChatTimeline = object : ChatTimeline(NoHandle) {
                override suspend fun sendFormatted(text: FormattedText, inReplyTo: String?, mentions: List<Mention>) {
                    delay(20) // As the network would: a cancelled send stops here.
                    onSend(text.body)
                    sent += text.body
                }

                override suspend fun sendViewOnceText(body: String, inReplyTo: String?, mentions: List<Mention>) {
                    once += body
                }
            }
        }

        override suspend fun get(): EstuaryCore = core
        override val state: StateFlow<CoreState> = MutableStateFlow(CoreState.Starting)
        override val pendingOAuthRedirect: StateFlow<String?> = MutableStateFlow(null)
        override fun deliverOAuthRedirect(url: String) = Unit
        override fun consumeOAuthRedirect(): String? = null
    }
}
