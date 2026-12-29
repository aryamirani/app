package chat.estuary.ui.inbox

import chat.estuary.core.ChatKind
import chat.estuary.core.NetworkKind
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatFilterTest {
    private val chatNetworks = setOf(NetworkKind.MATRIX, NetworkKind.WHATS_APP)

    @Test
    fun emailIsOfferedWithAnEmailAccount() {
        val without = offeredFilters(chatNetworks, oneAccount = false, channels = false)
        assertFalse(ChatFilter.Email in without)
        // Nothing else changes.
        val with = offeredFilters(chatNetworks + NetworkKind.EMAIL, oneAccount = false, channels = false)
        assertEquals(without.toSet() + ChatFilter.Email, with.toSet())
    }

    @Test
    fun oneAccountHasNoNetworksToPick() {
        val offered = offeredFilters(chatNetworks + NetworkKind.EMAIL, oneAccount = true, channels = false)
        assertFalse(offered.any { it == ChatFilter.Email || it == ChatFilter.Matrix || it == ChatFilter.WhatsApp })
        assertTrue(ChatFilter.LowPriority in offered)
    }

    @Test
    fun emailGoesWithTheOtherFilters() {
        val query = setOf(ChatFilter.Email, ChatFilter.LowPriority, ChatFilter.Unread).toQuery()
        assertEquals(NetworkKind.EMAIL, query.network)
        assertTrue(query.lowPriorityOnly && query.unreadOnly)
        assertEquals(ChatKind.PEOPLE, setOf(ChatFilter.Email, ChatFilter.People).toQuery().kind)
    }

    @Test
    fun excludingGoesBothWays() {
        for (one in ChatFilter.entries) {
            for (other in ChatFilter.entries) {
                assertEquals("$one, $other", one.excludes(other), other.excludes(one))
            }
        }
        assertTrue(ChatFilter.Email.excludes(ChatFilter.WhatsApp))
        assertFalse(ChatFilter.Email.excludes(ChatFilter.LowPriority))
    }
}
