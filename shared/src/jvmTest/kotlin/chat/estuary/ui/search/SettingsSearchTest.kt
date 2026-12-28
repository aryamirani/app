package chat.estuary.ui.search

import org.jetbrains.compose.resources.getString
import org.jetbrains.compose.resources.ExperimentalResourceApi
import java.io.File
import chat.estuary.resources.allStringResources
import chat.estuary.resources.Res
import chat.estuary.core.Account
import chat.estuary.core.AccountDetails
import chat.estuary.core.ConnectionState
import chat.estuary.core.NetworkKind
import chat.estuary.ui.settings.NoPlatformSettings
import chat.estuary.ui.settings.PreferenceSection
import chat.estuary.ui.settings.SettingsPage
import chat.estuary.ui.settings.findSettings
import chat.estuary.ui.settings.settingsIndex
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class SettingsSearchTest {
    private val accounts = listOf(
        Account("m", NetworkKind.MATRIX, "@me:example.org", null, ConnectionState.Connected, AccountDetails.Matrix("D", "https://example.org")),
        Account("w", NetworkKind.WHATS_APP, "+15550000001", null, ConnectionState.Connected, AccountDetails.WhatsApp(1u)),
    )
    private val index = runBlocking { settingsIndex(accounts, NoPlatformSettings, contacts = true, backup = true, mcp = true) }

    @Test
    fun findsWhatsAppsOwnPrivacySettings() {
        val found = findSettings(index, "last seen").first()
        assertEquals("Last seen", found.title)
        assertEquals(SettingsPage.AccountPrivacy, found.place.page)
        assertEquals(NetworkKind.WHATS_APP, found.place.account?.network)
    }

    @Test
    fun findsASettingEachAccountHasForEachOfThem() {
        val found = findSettings(index, "read receipts").filter { it.place.page == SettingsPage.AccountPrivacy }
        assertEquals(accounts.toSet(), found.take(2).mapNotNull { it.place.account }.toSet())
        assertTrue(findSettings(index, "matrix receipts").all { it.place.account?.network != NetworkKind.WHATS_APP })
    }

    @Test
    fun findsByChoiceAndInAnyWordOrder() {
        assertTrue(findSettings(index, "dark").any { it.title == "Theme" })
        assertEquals(PreferenceSection.Messages, findSettings(index, "sends ENTER ").first().place.section)
        assertTrue(findSettings(index, "no such setting").isEmpty())
    }

    /** The search lists the settings by hand: this reads the screens' code for one left out. */
    @OptIn(ExperimentalResourceApi::class)
    @Test
    fun findsEverySettingOnTheScreens() {
        val ui = File("src/commonMain/kotlin/chat/estuary/ui")
        val files = File(ui, "settings").listFiles().orEmpty().toList() +
            File(ui, "chatinfo/MoreScreens.kt") + File(ui, "matrix/NotificationSettingsScreen.kt")
        val row = Regex("""(?:Row|Toggle)\(\s*(?:title = )?stringResource\((?:if \([^)]*\) )?Res\.string\.(\w+)""")
        val onScreens = files.flatMap { file -> row.findAll(file.readText()).map { it.groupValues[1] } }.toSet()
        // A list's "all" switch, a storage figure, and one only shown with a mouse.
        val left = onScreens - setOf("mcp_accounts_all", "storage_sending", "appearance_auto_hide_rail")
        assertTrue(left.size > 30)
        val titles = index.map { it.title }.toSet()
        val missing = runBlocking { left.filter { getString(Res.allStringResources.getValue(it)) !in titles } }
        assertEquals("Add these to SettingsSearch.kt", emptyList<String>(), missing)
    }
}
