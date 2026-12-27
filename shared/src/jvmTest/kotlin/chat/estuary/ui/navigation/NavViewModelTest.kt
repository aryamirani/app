package chat.estuary.ui.navigation

import chat.estuary.core.ChatRef
import chat.estuary.core.NetworkKind
import org.junit.Assert.assertEquals
import org.junit.Test

class NavViewModelTest {
    private val chat = Route.Chat(ChatRef("acc", NetworkKind.MATRIX, "!room"), "Room", false)

    @Test
    fun closingTheShareScreenLateKeepsTheChatItOpened() {
        val nav = NavViewModel(Route.Home, Route.Share)
        nav.openChat(chat)
        nav.close(Route.Share)
        assertEquals(listOf(Route.Home, chat), nav.backStack.toList())
    }

    @Test
    fun closingTheShareScreenTwiceGoesBackOnce() {
        val nav = NavViewModel(Route.Home)
        nav.openChat(chat)
        nav.show(Route.Share)
        nav.close(Route.Share)
        nav.close(Route.Share)
        assertEquals(listOf(Route.Home, chat), nav.backStack.toList())
    }
}
