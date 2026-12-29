package chat.estuary.ui.common

import chat.estuary.core.OwnProfile
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Test

class OwnProfilesTest {
    @Test
    fun asksTheServerOnceUntilItIsOld() = runBlocking {
        var asked = 0
        val read: suspend () -> OwnProfile = {
            asked++
            delay(10)
            OwnProfile(name = "Me", avatarUrl = null, about = null, username = null, usernameKey = null)
        }
        // Several places at once, then again later.
        List(5) { async { recentProfile("a", 60_000, read) } }.awaitAll()
        recentProfile("a", 60_000, read)
        assertEquals(1, asked)
        // After a change.
        recentProfile("a", 0, read)
        assertEquals(2, asked)
        assertEquals("Me", lastOwnProfile("a")?.name)
    }

    @Test
    fun whatCouldNotBeReadStaysAsItWas() = runBlocking {
        val profile = OwnProfile(name = "Me", avatarUrl = null, about = "Busy", username = null, usernameKey = null)
        recentProfile("b", 0) { profile }
        val unread = recentProfile("b", 0) { profile.copy(about = null, aboutKnown = false) }
        assertEquals("Busy", unread.about)
        assertEquals(false, unread.aboutKnown)
        // Read, and there is none any more.
        assertEquals(null, recentProfile("b", 0) { profile.copy(about = null) }.about)
    }
}
