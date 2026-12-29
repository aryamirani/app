package chat.estuary.links

import chat.estuary.core.ChatRef
import chat.estuary.core.Membership
import chat.estuary.core.NetworkKind
import chat.estuary.core.RoomAccess
import chat.estuary.prefs.LinkRoute
import chat.estuary.prefs.readLinkAccount
import chat.estuary.prefs.writeLinkAccount
import chat.estuary.ui.chatinfo.RoomFacts
import chat.estuary.ui.timeline.LinkReference
import chat.estuary.ui.timeline.LinkedChat
import chat.estuary.ui.timeline.MatrixLink
import chat.estuary.ui.timeline.PillLink
import chat.estuary.ui.timeline.PillSource
import chat.estuary.ui.timeline.PillTexts
import chat.estuary.ui.timeline.ReferenceSuggestions
import chat.estuary.ui.timeline.pillFor
import chat.estuary.ui.timeline.pillLinkOf
import chat.estuary.ui.timeline.referencePicks
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CrossNetworkLinksTest {
    private val texts = PillTexts(
        message = "Message",
        room = "Room",
        messageIn = "Message in %1\$s",
        messageFrom = "Message from %1\$s",
        withExcerpt = "%1\$s: “%2\$s”",
        whatsAppGroup = "WhatsApp group",
        whatsAppChannel = "WhatsApp channel",
        whatsAppCall = "WhatsApp call",
        whatsAppVideoCall = "WhatsApp video call",
        whatsAppStickers = "WhatsApp stickers",
        whatsAppContact = "WhatsApp contact",
    )
    private val whatsAppChat = ChatRef("wa", NetworkKind.WHATS_APP, "1@g.us")
    private val matrixChat = ChatRef("mx", NetworkKind.MATRIX, "!room:example.org")

    private fun pill(url: String, chat: ChatRef, known: LinkReference? = null) =
        pillFor(PillSource(pillLinkOf(url)!!, anchorText = null), known, chat, texts)

    @Test
    fun linksToBothNetworksArePillsOthersAndTextsToSendAreNot() {
        assertTrue(pillLinkOf("https://matrix.to/#/#estuary:example.org") is PillLink.Matrix)
        // However WhatsApp wrote it, an invite is the same one.
        val invite = PillLink.Chat(WhatsAppLink.Invite("https://chat.whatsapp.com/AbCdEfGhIjKlMnOpQrStUv"))
        assertEquals(invite, pillLinkOf("https://chat.whatsapp.com/AbCdEfGhIjKlMnOpQrStUv"))
        assertEquals(invite, pillLinkOf("https://chat.whatsapp.com/AbCdEfGhIjKlMnOpQrStUv?mode=ac_t"))
        assertEquals(PillLink.Chat(WhatsAppLink.Person("14155550123")), pillLinkOf("https://wa.me/14155550123"))
        assertNull(pillLinkOf("https://wa.me/?text=hello"))
        assertNull(pillLinkOf("https://example.org/chat"))
    }

    @Test
    fun aPillHasTheLogoOfANetworkOtherThanItsChats() {
        val room = "https://matrix.to/#/#estuary:example.org"
        assertEquals(NetworkKind.MATRIX, pill(room, whatsAppChat).logo)
        assertNull(pill(room, matrixChat).logo)
        val group = "https://chat.whatsapp.com/AbCdEfGhIjKlMnOpQrStUv"
        assertEquals(NetworkKind.WHATS_APP, pill(group, matrixChat).logo)
        // In WhatsApp itself, only while there's no name to show.
        assertEquals(NetworkKind.WHATS_APP, pill(group, whatsAppChat).logo)
        assertNull(pill(group, whatsAppChat, LinkReference("Climbing", null)).logo)
    }

    @Test
    fun aPillSaysWhatIsKnownOrWhatKindOfLinkItIs() {
        assertEquals("#estuary:example.org", pill("https://matrix.to/#/#estuary:example.org", whatsAppChat).label)
        assertEquals("+14155550123", pill("https://wa.me/14155550123", matrixChat).label)
        val group = "https://chat.whatsapp.com/AbCdEfGhIjKlMnOpQrStUv"
        assertEquals("WhatsApp group", pill(group, matrixChat).label)
        assertEquals("Climbing", pill(group, matrixChat, LinkReference("Climbing", null)).label)
    }

    @Test
    fun addressesAndLinksToRoomsAndGroupsAreFound() {
        assertEquals(MatrixLink.Room::class, matrix(roomLinkOf(" #estuary:example.org ", "other.org"))::class)
        assertEquals(matrix(roomLinkOf("#estuary:example.org", "")), matrix(roomLinkOf("#estuary", "example.org")))
        assertEquals("https://matrix.to/#/#a:example.org", roomLinkOf("matrix.to/#/#a:example.org", ""))
        assertTrue(roomLinkOf("chat.whatsapp.com/AbCdEfGhIjKlMnOpQrStUv", "") != null)
        // People aren't rooms, nor is anything else.
        assertNull(roomLinkOf("https://matrix.to/#/@ada:example.org", ""))
        assertNull(roomLinkOf("https://wa.me/14155550123", ""))
        assertNull(roomLinkOf("Ada", "example.org"))
    }

    private fun matrix(link: String?) = (pillLinkOf(link!!) as PillLink.Matrix).link

    @Test
    fun theAccountForLinksIsKeptAndReadBack() {
        for (route in listOf(LinkRoute("wa", NetworkKind.MATRIX), LinkRoute(null, NetworkKind.WHATS_APP))) {
            assertEquals(route to "mx", readLinkAccount(writeLinkAccount(route, "mx")))
        }
        assertNull(readLinkAccount("MATRIX\nwa"))
        assertNull(readLinkAccount("PIGEON\nwa\nmx"))
    }

    @Test
    fun onlyRoomsThatLetPeopleInCanBeJoined() {
        fun facts(access: RoomAccess, chat: ChatRef = matrixChat, membership: Membership = Membership.NOT_JOINED) =
            RoomFacts(chat, "Room", access = access, membership = membership)
        assertTrue(facts(RoomAccess.OPEN).canJoin)
        assertTrue(facts(RoomAccess.SPACE_MEMBERS).canJoin)
        assertTrue(facts(RoomAccess.UNKNOWN).canJoin)
        assertFalse(facts(RoomAccess.INVITE_ONLY).canJoin)
        assertTrue(facts(RoomAccess.INVITE_ONLY, membership = Membership.INVITED).canJoin)
        assertFalse(facts(RoomAccess.ASK).canJoin)
        assertTrue(facts(RoomAccess.ASK, chat = whatsAppChat).canJoin)
    }

    @Test
    fun aChatOfAnotherAccountBecomesALinkWhereTheHashWas() {
        val chat = LinkedChat(whatsAppChat, "Climbing", null)
        val pick = referencePicks(ReferenceSuggestions(links = listOf(chat)), "Come to #clim").single()!!
        assertEquals(8, pick.start)
        assertEquals(chat, pick.link)
        assertNull(pick.mention)
    }
}
