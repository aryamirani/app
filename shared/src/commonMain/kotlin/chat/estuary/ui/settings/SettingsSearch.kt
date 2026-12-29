package chat.estuary.ui.settings

import chat.estuary.ui.common.ListColumn
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import chat.estuary.app.LocalApp
import chat.estuary.core.Account
import chat.estuary.core.ConnectionState
import chat.estuary.core.NetworkKind
import chat.estuary.prefs.AppPrefs
import chat.estuary.prefs.ReplySwipe
import chat.estuary.prefs.SwipeAction
import chat.estuary.prefs.whatsAppCallsInEstuary
import chat.estuary.resources.*
import chat.estuary.ui.common.ownName
import chat.estuary.ui.common.title
import org.jetbrains.compose.resources.ExperimentalResourceApi
import org.jetbrains.compose.resources.StringResource
import org.jetbrains.compose.resources.getString
import org.jetbrains.compose.resources.stringResource

/** The pages settings are on, besides the [PreferenceSection]s. */
enum class SettingsPage { Main, Appearance, Backup, Storage, Mcp, About, AccountPrivacy, AccountNotifications, AccountSecurity, AccountProfile, AccountMailbox }

/** Where a setting is: its [page] or [section], and whose it is when each account has its own. */
data class SettingPlace(val page: SettingsPage? = null, val section: PreferenceSection? = null, val account: Account? = null)

/** A setting as the search shows it. [words]: its description and choices, searched too. */
data class FoundSetting(val title: String, val path: String, val words: String, val place: SettingPlace)

/** The [settings] with every word of [query]: those with all of them in the title first. */
fun findSettings(settings: List<FoundSetting>, query: String): List<FoundSetting> {
    val words = query.trim().split(Regex("\\s+"))
    fun String.hasAll() = words.all { contains(it, ignoreCase = true) }
    return settings.filter { "${it.title} ${it.path} ${it.words}".hasAll() }
        .sortedBy {
            when {
                it.title.startsWith(query.trim(), ignoreCase = true) -> 0
                it.title.hasAll() -> 1
                else -> 2
            }
        }
}

private fun appearanceRows(mouse: Boolean) = listOfNotNull(
    Res.string.appearance_theme, Res.string.appearance_pure_black, Res.string.appearance_color,
    Res.string.appearance_interface_size, Res.string.appearance_text, Res.string.appearance_text_size,
    Res.string.appearance_density, Res.string.appearance_preview_lines, Res.string.appearance_avatar_shape,
    Res.string.appearance_badges, Res.string.appearance_info_badge, Res.string.appearance_bubble_color, Res.string.appearance_bubble_corners,
    Res.string.appearance_times, Res.string.prefs_section_wallpaper, Res.string.appearance_tab_labels,
    Res.string.appearance_auto_hide_rail.takeIf { mouse },
)

/** The rows of [section] that are on its page with these [prefs]: some only show while another setting is on. */
private fun rows(section: PreferenceSection, prefs: AppPrefs) = when (section) {
    PreferenceSection.Messages -> listOfNotNull(
        Res.string.prefs_enter_sends, Res.string.prefs_room_events, Res.string.prefs_large_emoji, Res.string.prefs_mark_forwarded,
        Res.string.prefs_jump_to_unread, Res.string.prefs_map_previews, Res.string.prefs_unsupported_whatsapp, Res.string.prefs_unsupported_matrix,
        Res.string.prefs_hide_widget_data.takeIf { prefs.showUnsupportedMatrix }, Res.string.prefs_hidden_types.takeIf { prefs.showUnsupportedMatrix },
    )
    PreferenceSection.ChatList -> listOf(
        Res.string.prefs_start_tab, Res.string.prefs_pin_favourites, Res.string.prefs_show_chat_space, Res.string.prefs_group_space_chats,
    )
    PreferenceSection.Gestures -> listOfNotNull(
        Res.string.prefs_swipe_reply, Res.string.prefs_double_tap, Res.string.swipe_right_title, Res.string.swipe_left_title,
        Res.string.prefs_swipe_vibration,
        Res.string.prefs_swipe_distance.takeIf {
            prefs.replySwipe != ReplySwipe.Off || prefs.swipeLeft != SwipeAction.None || prefs.swipeRight != SwipeAction.None
        },
    )
    PreferenceSection.Emoji -> listOf(Res.string.preferences_skin_tone, Res.string.quick_reactions_title, Res.string.quick_reactions_by_use)
    PreferenceSection.Media -> listOf(
        Res.string.prefs_auto_photos, Res.string.prefs_auto_videos, Res.string.prefs_auto_files, Res.string.prefs_send_hd,
        Res.string.prefs_save_gallery,
    )
    PreferenceSection.Notifications -> listOf(
        Res.string.prefs_notify_matrix, Res.string.prefs_notify_whatsapp, Res.string.prefs_notify_email,
        Res.string.prefs_hide_text, Res.string.prefs_mentions_only, Res.string.prefs_reaction_notifications,
    )
    PreferenceSection.Privacy -> listOf(Res.string.prefs_block_screenshots, Res.string.prefs_incognito_keyboard)
    PreferenceSection.Calls -> listOfNotNull(
        Res.string.prefs_matrix_calls, Res.string.prefs_whatsapp_call_button,
        Res.string.prefs_whatsapp_ring_with_app.takeIf { prefs.whatsAppCallsInEstuary },
    )
    PreferenceSection.Links -> listOf(
        Res.string.prefs_links_shown, Res.string.prefs_chat_links, Res.string.prefs_link_other_chats,
        Res.string.prefs_links_in_app, Res.string.prefs_link_previews, Res.string.prefs_whatsapp_links_browser,
    )
    PreferenceSection.WhatsApp -> listOf(
        Res.string.prefs_whatsapp_status, Res.string.prefs_whatsapp_channels, Res.string.prefs_whatsapp_sync_deletes,
    )
}

/** An account's pages: the page, its title and its rows. */
private fun accountPages(network: NetworkKind) = when (network) {
    NetworkKind.WHATS_APP -> listOf(
        Triple(
            SettingsPage.AccountPrivacy,
            Res.string.privacy_title,
            listOf(
                Res.string.privacy_read_receipts, Res.string.privacy_typing, Res.string.privacy_last_seen, Res.string.privacy_online,
                Res.string.privacy_photo, Res.string.privacy_about, Res.string.privacy_groups, Res.string.privacy_calls,
                Res.string.privacy_default_timer, Res.string.privacy_section_blocked,
            ),
        ),
        Triple(SettingsPage.AccountProfile, Res.string.profile_title, emptyList()),
    )
    NetworkKind.EMAIL -> listOf(
        Triple(
            SettingsPage.AccountMailbox,
            Res.string.email_account_title,
            listOf(Res.string.email_sender_name, Res.string.email_days, Res.string.email_change_password, Res.string.email_servers),
        ),
    )
    NetworkKind.MATRIX -> listOf(
        Triple(
            SettingsPage.AccountPrivacy,
            Res.string.privacy_title,
            listOf(
                Res.string.privacy_read_receipts, Res.string.privacy_typing, Res.string.privacy_previews_encrypted,
                Res.string.privacy_section_blocked,
            ),
        ),
        Triple(SettingsPage.AccountProfile, Res.string.profile_title, emptyList()),
        Triple(
            SettingsPage.AccountSecurity,
            Res.string.settings_security,
            emptyList(),
        ),
        Triple(
            SettingsPage.AccountNotifications,
            Res.string.matrix_notif_title,
            listOf(
                Res.string.matrix_notif_enabled, Res.string.matrix_notif_one_to_one, Res.string.matrix_notif_groups,
                Res.string.matrix_notif_room, Res.string.matrix_notif_section_keywords,
            ),
        ),
    )
}

/** What the security page may have, found as the page itself: which of them it shows depends on how this device is verified. */
private val securityWords = listOf(
    Res.string.matrix_sessions_title, Res.string.security_recovery_key, Res.string.security_change_key, Res.string.security_reset_identity,
)

/** Every setting there is to find now for these [accounts] with these [prefs], in the order of the screens. */
@OptIn(ExperimentalResourceApi::class)
suspend fun settingsIndex(
    accounts: List<Account>,
    prefs: AppPrefs,
    platform: PlatformSettings,
    contacts: Boolean,
    backup: Boolean,
    mcp: Boolean,
    mouse: Boolean,
): List<FoundSetting> {
    // A setting's texts share its name: prefs_enter_sends, prefs_enter_sends_summary, prefs_enter_sends_always, …
    suspend fun words(title: StringResource) =
        Res.allStringResources.filterKeys { it.startsWith("${title.key}_") }.values.map { getString(it) }.joinToString(" ")

    suspend fun MutableList<FoundSetting>.page(path: String, place: SettingPlace, titles: List<StringResource>, also: List<StringResource> = emptyList()) =
        titles.forEach { add(FoundSetting(getString(it), path, (listOf(words(it)) + also.map { word -> getString(word) }).joinToString(" "), place)) }

    return buildList {
        page(getString(Res.string.settings_accounts), SettingPlace(SettingsPage.Main), listOf(Res.string.settings_add_account))
        for (account in accounts) {
            val name = account.ownName
            val network = getString(account.network.title)
            for ((page, title, rows) in accountPages(account.network)) {
                // Signed out, an account has only its security page, or its mailbox's.
                if (account.connection is ConnectionState.SignedOut && page != SettingsPage.AccountSecurity && page != SettingsPage.AccountMailbox) continue
                val place = SettingPlace(page, account = account)
                page("$network · $name", place, listOf(title), if (page == SettingsPage.AccountSecurity) securityWords else emptyList())
                page("$network · $name › ${getString(title)}", place, rows)
            }
        }
        val appearance = getString(Res.string.settings_appearance)
        page(getString(Res.string.preferences_title), SettingPlace(SettingsPage.Appearance), listOf(Res.string.settings_appearance_open))
        page(appearance, SettingPlace(SettingsPage.Appearance), appearanceRows(mouse))
        val sections = PreferenceSection.entries.filter { section ->
            section != PreferenceSection.WhatsApp || accounts.any { it.network == NetworkKind.WHATS_APP }
        }
        for (section in sections) {
            val place = SettingPlace(section = section)
            page(getString(Res.string.preferences_title), place, listOf(section.title))
            page(getString(section.title), place, rows(section, prefs) + platform.searchable(section, prefs))
            if (section == PreferenceSection.Links) page(getString(section.title), place, linkNetworks(accounts).map(::linkAccountsTitle))
            if (section == PreferenceSection.Privacy && contacts) page(getString(section.title), place, listOf(Res.string.settings_phone_contacts))
        }
        val data = getString(Res.string.settings_section_data)
        if (backup) page(data, SettingPlace(SettingsPage.Backup), listOf(Res.string.settings_backup, Res.string.backup_export, Res.string.backup_restore))
        page(data, SettingPlace(SettingsPage.Storage), listOf(Res.string.storage_title, Res.string.storage_media, Res.string.storage_avatars, Res.string.storage_maps))
        if (mcp) {
            page(
                getString(Res.string.settings_section_assistants),
                SettingPlace(SettingsPage.Mcp),
                listOf(Res.string.mcp_title, Res.string.mcp_enable, Res.string.mcp_permissions, Res.string.mcp_confirm_sends, Res.string.mcp_accounts, Res.string.mcp_port),
            )
        }
        page(getString(Res.string.settings_title), SettingPlace(SettingsPage.Main), platform.searchable(null, prefs))
        page(getString(Res.string.settings_about), SettingPlace(SettingsPage.About), listOf(Res.string.about_title, Res.string.report_title, Res.string.licenses_title))
    }
}

@Composable
internal fun SettingsResults(found: List<FoundSetting>, padding: PaddingValues, onOpen: (FoundSetting) -> Unit) {
    if (found.isEmpty()) {
        Text(
            stringResource(Res.string.search_no_results),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(padding).padding(24.dp),
        )
        return
    }
    ListColumn(Modifier.fillMaxSize(), contentPadding = padding) {
        items(found) { setting ->
            ListItem(
                supportingContent = { Text(setting.path) },
                colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                modifier = Modifier.clickable { onOpen(setting) },
            ) { Text(setting.title) }
        }
    }
}

/** On the row titled [title]: scrolls to it and lights it up once, when the search opened its page for it. */
@Composable
fun Modifier.foundSetting(title: String): Modifier {
    val pending = LocalApp.current.pendingSetting
    val wanted by pending.collectAsStateWithLifecycle()
    var found by remember { mutableStateOf(false) }
    val view = remember { BringIntoViewRequester() }
    val light = remember { Animatable(0f) }
    LaunchedEffect(wanted) {
        if (wanted == title) {
            found = true
            pending.value = null
        }
    }
    LaunchedEffect(found) {
        if (!found) return@LaunchedEffect
        light.snapTo(1f)
        view.bringIntoView()
        light.animateTo(0f, tween(durationMillis = 1200, delayMillis = 600))
        found = false
    }
    val color = MaterialTheme.colorScheme.primary
    return bringIntoViewRequester(view).drawBehind { if (light.value > 0f) drawRect(color, alpha = light.value * 0.2f) }
}

/** Scrolls a lazy page, once [loaded], until the row the search is after is there ([foundSetting] does the rest). */
@Composable
fun SeekFoundSetting(list: LazyListState, loaded: Boolean) {
    val pending = LocalApp.current.pendingSetting
    LaunchedEffect(loaded) {
        // The rows already there take it first.
        repeat(2) { withFrameNanos { } }
        while (loaded && pending.value != null && list.canScrollForward) {
            list.scrollBy(300f)
            withFrameNanos { }
        }
    }
}
