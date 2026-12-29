package chat.estuary.ui.timeline

import chat.estuary.core.NetworkKind
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class KeyboardCommandsTest {
    @Test
    fun walkingMessages() {
        // ↑ with none highlighted: the newest.
        assertEquals(4, targetStep(count = 5, at = -1, step = -1))
        // ↓ with none highlighted, or no messages at all: nothing.
        assertNull(targetStep(count = 5, at = -1, step = 1))
        assertNull(targetStep(count = 0, at = -1, step = -1))
        // Up and down from one.
        assertEquals(2, targetStep(count = 5, at = 3, step = -1))
        assertEquals(4, targetStep(count = 5, at = 3, step = 1))
        // ↓ from the newest: past it (none highlighted).
        assertEquals(5, targetStep(count = 5, at = 4, step = 1))
        // ↑ from the oldest loaded: stays (older ones load).
        assertEquals(0, targetStep(count = 5, at = 0, step = -1))
    }

    @Test
    fun messageCommands() {
        assertEquals(Slash.Message(MessageCommand.Edit, "", null, 5), parseSlash("/edit", NetworkKind.MATRIX, emptyList()))
        assertEquals(Slash.Message(MessageCommand.Edit, "fixed it", null, 6), parseSlash("/edit fixed it", NetworkKind.MATRIX, emptyList()))
        assertEquals(Slash.Message(MessageCommand.Pin, "", true, 4), parseSlash("/pin", NetworkKind.WHATS_APP, emptyList()))
        assertEquals(Slash.Message(MessageCommand.Pin, "", false, 6), parseSlash("/unpin", NetworkKind.WHATS_APP, emptyList()))
        assertEquals(Slash.Message(MessageCommand.Delete, "", null, 7), parseSlash("/delete", NetworkKind.MATRIX, emptyList()))
        // /react: with an emoji it reacts; without, the picker.
        assertEquals(Slash.Run(SlashAction.React("👍")), parseSlash("/react 👍", NetworkKind.MATRIX, emptyList()))
        assertEquals(Slash.Message(MessageCommand.React, "", null, 6), parseSlash("/react", NetworkKind.MATRIX, emptyList()))
        // Matrix only: sent as typed on WhatsApp.
        assertEquals(Slash.None, parseSlash("/link", NetworkKind.WHATS_APP, emptyList()))
        assertTrue(parseSlash("/link", NetworkKind.MATRIX, emptyList()) is Slash.Message)
    }

    @Test
    fun chatCommands() {
        assertEquals(Slash.Run(SlashAction.Attach), parseSlash("/attach", NetworkKind.MATRIX, emptyList()))
        assertEquals(Slash.Run(SlashAction.Mute(true)), parseSlash("/mute", NetworkKind.WHATS_APP, emptyList()))
        assertEquals(Slash.Run(SlashAction.Mute(false)), parseSlash("/unmute", NetworkKind.WHATS_APP, emptyList()))
        assertEquals(Slash.Run(SlashAction.MarkUnread), parseSlash("/unread", NetworkKind.MATRIX, emptyList()))
        assertEquals(Slash.Run(SlashAction.Call(video = true)), parseSlash("/video", NetworkKind.MATRIX, emptyList()))
        assertEquals(Slash.Run(SlashAction.SearchChat), parseSlash("/search", NetworkKind.MATRIX, emptyList()))
        assertEquals(Slash.Usage(CommandSpec.Attach), parseSlash("/attach now", NetworkKind.MATRIX, emptyList()))
    }

    @Test
    fun suggestions() {
        // With no message chosen: what can be done now, /edit (the last one) and /info (the chat's) too.
        val none = matchingCommands("", NetworkKind.MATRIX, onMessage = false)
        assertEquals(listOf(CommandSpec.Edit, CommandSpec.Info), none.filter { it.message != null })
        // Once typing, the rest as well, last.
        assertEquals(listOf(CommandSpec.Edit), matchingCommands("ed", NetworkKind.MATRIX))
        assertEquals(listOf(CommandSpec.Pin), matchingCommands("pi", NetworkKind.MATRIX))
        assertEquals(CommandSpec.Pin, matchingCommands("p", NetworkKind.MATRIX).last())
        // With one, they come first.
        val chosen = matchingCommands("", NetworkKind.MATRIX, onMessage = true)
        val firstOther = chosen.indexOfFirst { it.message == null }
        assertTrue(chosen.take(firstOther).all { it.message != null })
        assertTrue(chosen.drop(firstOther).none { it.message != null })
        // "/pi" with a message chosen: /pin.
        assertEquals(CommandSpec.Pin, matchingCommands("p", NetworkKind.MATRIX, onMessage = true).first())
    }

    @Test
    fun mailCommands() {
        val mail = NetworkKind.EMAIL
        // A name is one command per network.
        NetworkKind.entries.forEach { network ->
            val names = CommandSpec.available(network).map { it.command }
            assertEquals(names.distinct(), names)
        }
        assertEquals(listOf(CommandSpec.Forward), matchingCommands("fo", mail))
        // Deleting is moving it to the bin.
        assertEquals(Slash.Message(MessageCommand.DeleteForMe, "", null, 7), parseSlash("/delete", mail, emptyList()))
        assertEquals(Slash.Run(SlashAction.React("👍")), parseSlash("/react 👍", mail, emptyList()))
        // What it lacks isn't suggested, nor sent by mistake; other text with a "/" is text.
        assertTrue(matchingCommands("edit", mail).isEmpty())
        assertEquals(Slash.NotInMail("edit"), parseSlash("/edit fixed it", mail, emptyList()))
        assertEquals(Slash.NotInMail("promote"), parseSlash("/promote", mail, emptyList()))
        assertEquals(Slash.None, parseSlash("/etc/hosts", mail, emptyList()))
        assertTrue(parseSlash("/send /edit fixed it", mail, emptyList()) is Slash.Send)
    }

    @Test
    fun commandsThatNeedNothingElse() {
        listOf(CommandSpec.Edit, CommandSpec.React, CommandSpec.Mute, CommandSpec.Topic).forEach { assertTrue(it.runsAlone) }
        listOf(CommandSpec.Me, CommandSpec.Invite, CommandSpec.Op).forEach { assertFalse(it.runsAlone) }
    }
}
