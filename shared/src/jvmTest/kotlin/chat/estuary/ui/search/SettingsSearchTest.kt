package chat.estuary.ui.search

import org.jetbrains.compose.resources.getString
import org.jetbrains.compose.resources.ExperimentalResourceApi
import java.io.File
import chat.estuary.resources.allStringResources
import chat.estuary.resources.Res
import chat.estuary.core.Account
import chat.estuary.core.AccountDetails
import chat.estuary.core.ConnectionState
import chat.estuary.core.EmailProvider
import chat.estuary.core.NetworkKind
import chat.estuary.prefs.AppPrefs
import chat.estuary.prefs.ReplySwipe
import chat.estuary.prefs.SwipeAction
import chat.estuary.prefs.WhatsAppCallOption
import chat.estuary.resources.*
import chat.estuary.ui.settings.NoPlatformSettings
import chat.estuary.ui.settings.PlatformSettings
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

    /** Where every setting shows. */
    private val lockable = object : PlatformSettings {
        override fun searchable(section: PreferenceSection?, prefs: AppPrefs) =
            if (section == PreferenceSection.Privacy) listOf(Res.string.prefs_app_lock, Res.string.prefs_app_lock_delay) else emptyList()
    }
    private val allOn = AppPrefs(showUnsupportedMatrix = true, whatsAppCallOptions = WhatsAppCallOption.entries.toSet())
    private val index = index(accounts, allOn, lockable, mouse = true)

    private fun index(accounts: List<Account>, prefs: AppPrefs, platform: PlatformSettings = NoPlatformSettings, mouse: Boolean = false) =
        runBlocking { settingsIndex(accounts, prefs, platform, contacts = true, backup = true, mcp = true, mouse = mouse) }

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

    @Test
    fun leavesOutWhatIsNotShownNow() {
        val off = allOn.copy(
            showUnsupportedMatrix = false, whatsAppCallOptions = setOf(WhatsAppCallOption.WhatsApp),
            replySwipe = ReplySwipe.Off, swipeLeft = SwipeAction.None, swipeRight = SwipeAction.None,
        )
        val all = index.map { it.title }.toSet()
        val hidden = runBlocking {
            listOf(
                Res.string.prefs_hide_widget_data, Res.string.prefs_hidden_types, Res.string.prefs_whatsapp_ring_with_app,
                Res.string.prefs_swipe_distance, Res.string.appearance_auto_hide_rail, Res.string.prefs_app_lock,
            ).map { getString(it) }.toSet()
        }
        assertEquals(emptySet<String>(), hidden - all)
        assertEquals(emptySet<String>(), hidden.intersect(index(accounts, off).map { it.title }.toSet()))
    }

    @Test
    fun aSignedOutAccountHasOnlyItsSecurityPage() {
        val signedOut = index(accounts.map { it.copy(connection = ConnectionState.SignedOut("")) }, allOn)
        assertEquals(listOf(SettingsPage.AccountSecurity), signedOut.filter { it.place.account != null }.map { it.place.page })
    }

    @Test
    fun aMailboxHasItsOwnPageAlsoSignedOut() {
        val email = Account("e", NetworkKind.EMAIL, "me@example.org", null, ConnectionState.Connected, AccountDetails.Email(EmailProvider.OTHER, "imap.example.org"))
        assertEquals(SettingsPage.AccountMailbox, findSettings(index(accounts + email, allOn), "mail kept").first().place.page)
        // Nothing of a chat network's: no privacy settings, sessions or profile.
        val pages = index(listOf(email), allOn).filter { it.place.account != null }.map { it.place.page }.toSet()
        assertTrue(SettingsPage.AccountMailbox in pages)
        assertTrue(pages.none { it == SettingsPage.AccountPrivacy || it == SettingsPage.AccountSecurity || it == SettingsPage.AccountProfile })
        val signedOut = index(listOf(email.copy(connection = ConnectionState.SignedOut(""))), allOn)
        assertEquals(setOf(SettingsPage.AccountMailbox), signedOut.mapNotNull { row -> row.place.page.takeIf { row.place.account != null } }.toSet())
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
        // A list's "all" switch and a storage figure.
        val left = onScreens - setOf("mcp_accounts_all", "storage_sending")
        assertTrue(left.size > 30)
        val titles = index.map { it.title }.toSet()
        val missing = runBlocking { left.filter { getString(Res.allStringResources.getValue(it)) !in titles } }
        assertEquals("Add these to SettingsSearch.kt", emptyList<String>(), missing)
    }
}
