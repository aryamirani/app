package chat.estuary.core

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class NetworkFeaturesTest {
    @Test
    fun mailHasNoneOfWhatOnlyChatsHave() {
        val mail = NetworkKind.EMAIL.features
        assertFalse(
            mail.mentions || mail.cards || mail.voiceMessages || mail.stickers ||
                mail.pins || mail.privateReplies || mail.scheduling || mail.blocking || mail.encryption || mail.profiles,
        )
        assertTrue(mail.previews && mail.reactions)
    }

    @Test
    fun chatNetworksKeepAllTheyHad() {
        for (network in listOf(NetworkKind.MATRIX, NetworkKind.WHATS_APP)) {
            val chat = network.features
            assertTrue(
                chat.reactions && chat.mentions && chat.cards && chat.voiceMessages && chat.stickers &&
                    chat.pins && chat.privateReplies && chat.scheduling && chat.blocking && chat.encryption && chat.profiles,
            )
            assertFalse(chat.previews)
        }
    }
}
