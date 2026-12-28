package chat.estuary.mcp

import chat.estuary.core.NetworkKind
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class McpSettingsTest {
    @Test
    fun mailIsLeftOutUntilItsOwnPermissionIsOn() {
        val settings = McpSettings(enabled = true)
        assertTrue(settings.shows("m", NetworkKind.MATRIX))
        assertFalse(settings.shows("e", NetworkKind.EMAIL))
        // Picking the account isn't enough either.
        assertFalse(settings.copy(accounts = setOf("e")).shows("e", NetworkKind.EMAIL))
        val allowed = settings.copy(permissions = settings.permissions + McpPermission.Email)
        assertTrue(allowed.shows("e", NetworkKind.EMAIL))
        assertFalse(allowed.copy(accounts = setOf("m")).shows("e", NetworkKind.EMAIL))
    }
}
