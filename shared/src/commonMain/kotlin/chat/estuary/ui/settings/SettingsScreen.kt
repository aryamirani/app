package chat.estuary.ui.settings

import chat.estuary.ui.common.ScrollColumn
import chat.estuary.ui.common.lastOwnProfile
import chat.estuary.ui.common.ownProfile
import chat.estuary.app.LocalApp
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import chat.estuary.resources.*
import chat.estuary.ui.common.AppBackHandler
import chat.estuary.mcp.McpStatus
import chat.estuary.ui.common.SheetDialog
import chat.estuary.contacts.Phonebook
import chat.estuary.platform.AppPermission
import chat.estuary.platform.rememberPermission
import androidx.compose.material3.Switch
import androidx.compose.material.icons.filled.Person
import androidx.compose.material.icons.filled.Star
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.ExitToApp
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Email
import androidx.compose.material.icons.filled.Build
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.produceState
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import chat.estuary.core.Account
import chat.estuary.core.AccountDetails
import chat.estuary.core.ConnectionState
import chat.estuary.core.CoreException
import chat.estuary.core.CoreHolder
import chat.estuary.core.CoreState
import chat.estuary.core.NetworkKind
import chat.estuary.core.features
import chat.estuary.core.isAtMicrosoft
import chat.estuary.core.userMessage
import chat.estuary.ui.common.InitialsAvatar
import chat.estuary.ui.common.LocalAccountLooks
import chat.estuary.ui.common.coreViewModel
import chat.estuary.ui.common.networkName
import chat.estuary.ui.create.PillSearchField
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import androidx.compose.runtime.rememberCoroutineScope
import chat.estuary.platform.toast
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.jetbrains.compose.resources.painterResource
import org.jetbrains.compose.resources.stringResource

class SettingsViewModel(private val holder: CoreHolder) : ViewModel() {

    val accounts: StateFlow<List<Account>> = holder.state
        .map { (it as? CoreState.Running)?.accounts.orEmpty() }
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5_000), emptyList())

    private val _signingOut = MutableStateFlow<Set<String>>(emptySet())

    /** Ids of accounts with a sign-out in flight. */
    val signingOut: StateFlow<Set<String>> = _signingOut.asStateFlow()

    private val _errors = MutableStateFlow<Map<String, String>>(emptyMap())

    /** Last sign-out error per account id. */
    val errors: StateFlow<Map<String, String>> = _errors.asStateFlow()

    /** The account disappears from [accounts] once done; without accounts the app shows onboarding. */
    fun signOut(accountId: String) {
        if (accountId in _signingOut.value) return
        _signingOut.update { it + accountId }
        _errors.update { it - accountId }
        viewModelScope.launch {
            try {
                holder.get().signOut(accountId)
            } catch (e: CoreException) {
                _errors.update { it + (accountId to e.userMessage()) }
            } finally {
                _signingOut.update { it - accountId }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsScreen(
    onBack: () -> Unit,
    onAddAccount: () -> Unit,
    /** Links WhatsApp again, or gives a mailbox its new password. */
    onSignInAgain: (Account) -> Unit,
    onOpenDiagnostics: () -> Unit,
    onOpenAppearance: () -> Unit,
    onOpenSecurity: (accountId: String) -> Unit,
    onOpenProfile: (accountId: String, network: NetworkKind) -> Unit = { _, _ -> },
    modifier: Modifier = Modifier,
    onOpenPrivacy: (accountId: String, network: NetworkKind) -> Unit = { _, _ -> },
    /** Email: the account's own settings. */
    onOpenMailbox: (accountId: String) -> Unit = {},
    /** Matrix: the account's notification settings. */
    onOpenNotifications: (accountId: String) -> Unit = {},
    onOpenStarred: () -> Unit = {},
    onOpenEvents: () -> Unit = {},
    onOpenPacks: () -> Unit = {},
    onOpenAbout: () -> Unit = {},
    onOpenPreferences: (PreferenceSection) -> Unit = {},
    onOpenBackup: () -> Unit = {},
    onOpenStorage: () -> Unit = {},
    onOpenMcp: () -> Unit = {},
) {
    val viewModel = coreViewModel { SettingsViewModel(it) }
    val accounts by viewModel.accounts.collectAsStateWithLifecycle()
    val signingOut by viewModel.signingOut.collectAsStateWithLifecycle()
    val errors by viewModel.errors.collectAsStateWithLifecycle()
    var expanded by rememberSaveable { mutableStateOf<String?>(null) }
    var confirmSignOut by rememberSaveable { mutableStateOf<String?>(null) }
    val app = LocalApp.current
    var query by rememberSaveable { mutableStateOf("") }
    var searching by rememberSaveable { mutableStateOf(false) }
    val closeSearch = {
        searching = false
        query = ""
    }
    AppBackHandler(enabled = searching, onBack = closeSearch)
    val index by produceState(emptyList<FoundSetting>(), accounts, searching) {
        // Only once it's searched, and off the main thread: it goes through every text of the app.
        if (searching) value = withContext(Dispatchers.Default) {
            settingsIndex(accounts, app.prefs.current, app.platformSettings, app.phonebook != null, app.backup != null, app.mcp != null, app.platform.mouseAndKeyboard)
        }
    }
    // Back from a page that didn't have the row: nothing to look for any more.
    LaunchedEffect(Unit) { app.pendingSetting.value = null }

    fun open(setting: FoundSetting) {
        app.pendingSetting.value = setting.title
        val account = setting.place.account
        setting.place.section?.let(onOpenPreferences)
        when (setting.place.page) {
            SettingsPage.Main -> closeSearch()
            SettingsPage.Appearance -> onOpenAppearance()
            SettingsPage.Backup -> onOpenBackup()
            SettingsPage.Storage -> onOpenStorage()
            SettingsPage.Mcp -> onOpenMcp()
            SettingsPage.About -> onOpenAbout()
            SettingsPage.AccountPrivacy -> account?.let { onOpenPrivacy(it.id, it.network) }
            SettingsPage.AccountNotifications -> account?.let { onOpenNotifications(it.id) }
            SettingsPage.AccountSecurity -> account?.let { onOpenSecurity(it.id) }
            SettingsPage.AccountProfile -> account?.let { onOpenProfile(it.id, it.network) }
            SettingsPage.AccountMailbox -> account?.let { onOpenMailbox(it.id) }
            null -> Unit
        }
    }

    Scaffold(
        modifier = modifier,
        topBar = {
            TopAppBar(
                title = {
                    if (searching) {
                        val focus = remember { FocusRequester() }
                        // Not when back from a result: its page was opened from a finished search.
                        LaunchedEffect(Unit) { if (query.isEmpty()) focus.requestFocus() }
                        PillSearchField(query, { query = it }, stringResource(Res.string.settings_search), Modifier.fillMaxWidth().padding(end = 12.dp).focusRequester(focus))
                    } else {
                        Text(stringResource(Res.string.settings_title))
                    }
                },
                navigationIcon = {
                    IconButton(onClick = if (searching) closeSearch else onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(Res.string.action_back))
                    }
                },
                actions = {
                    if (!searching) {
                        IconButton(onClick = { searching = true }) {
                            Icon(Icons.Default.Search, stringResource(Res.string.settings_search))
                        }
                    }
                },
            )
        },
    ) { padding ->
        if (query.isNotBlank()) {
            SettingsResults(remember(index, query) { findSettings(index, query) }, padding, ::open)
            return@Scaffold
        }
        ScrollColumn(
            verticalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier.fillMaxSize().padding(padding),
            inside = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
        ) {
            SectionTitle(stringResource(Res.string.settings_accounts))
            SettingsCard {
                accounts.forEachIndexed { index, account ->
                    if (index > 0) HorizontalDivider(Modifier.padding(horizontal = 16.dp))
                    AccountRow(
                        account = account,
                        expanded = expanded == account.id,
                        onToggle = { expanded = if (expanded == account.id) null else account.id },
                        signingOut = account.id in signingOut,
                        error = errors[account.id],
                        onSignInAgain = { onSignInAgain(account) },
                        onSecurity = { onOpenSecurity(account.id) },
                        onProfile = { onOpenProfile(account.id, account.network) },
                        onPrivacy = { onOpenPrivacy(account.id, account.network) },
                        onNotifications = { onOpenNotifications(account.id) },
                        onMailbox = { onOpenMailbox(account.id) },
                        onSignOut = { confirmSignOut = account.id },
                    )
                }
                if (accounts.isNotEmpty()) HorizontalDivider(Modifier.padding(horizontal = 16.dp))
                ListItem(
                    leadingContent = { Icon(Icons.Default.Add, contentDescription = null) },
                    colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                    modifier = Modifier.foundSetting(stringResource(Res.string.settings_add_account)).clickable(onClick = onAddAccount),
                ) { Text(stringResource(Res.string.settings_add_account)) }
            }

            SectionTitle(stringResource(Res.string.settings_section_messages))
            SettingsCard {
                ListItem(
                    supportingContent = { Text(stringResource(Res.string.starred_summary)) },
                    leadingContent = { Icon(Icons.Default.Star, contentDescription = null) },
                    colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                    modifier = Modifier.clickable(onClick = onOpenStarred),
                ) { Text(stringResource(Res.string.starred_title)) }
                ListItem(
                    supportingContent = { Text(stringResource(Res.string.events_summary)) },
                    leadingContent = { Icon(painterResource(Res.drawable.ic_schedule), contentDescription = null) },
                    colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                    modifier = Modifier.clickable(onClick = onOpenEvents),
                ) { Text(stringResource(Res.string.events_title)) }
                ListItem(
                    supportingContent = { Text(stringResource(Res.string.packs_summary)) },
                    leadingContent = { Icon(painterResource(Res.drawable.ic_sticker), contentDescription = null) },
                    colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                    modifier = Modifier.clickable(onClick = onOpenPacks),
                ) { Text(stringResource(Res.string.packs_title)) }
            }

            SectionTitle(stringResource(Res.string.preferences_title))
            SettingsCard {
                ListItem(
                    supportingContent = { Text(stringResource(Res.string.settings_appearance_summary)) },
                    leadingContent = { Icon(painterResource(Res.drawable.ic_palette), contentDescription = null) },
                    colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                    modifier = Modifier.clickable(onClick = onOpenAppearance),
                ) { Text(stringResource(Res.string.settings_appearance_open)) }
                val whatsApp = accounts.any { it.network == NetworkKind.WHATS_APP }
                PreferenceSection.entries.forEach { section ->
                    // Nothing to set there without a WhatsApp account.
                    if (section == PreferenceSection.WhatsApp && !whatsApp) return@forEach
                    ListItem(
                        supportingContent = { Text(stringResource(section.summary)) },
                        leadingContent = { Icon(painterResource(section.icon), contentDescription = null, modifier = Modifier.size(24.dp)) },
                        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                        modifier = Modifier.clickable { onOpenPreferences(section) },
                    ) { Text(stringResource(section.title)) }
                }
            }

            SectionTitle(stringResource(Res.string.settings_section_data))
            SettingsCard {
                if (LocalApp.current.backup != null) {
                    ListItem(
                        supportingContent = { Text(stringResource(Res.string.settings_backup_summary)) },
                        leadingContent = { Icon(painterResource(Res.drawable.ic_backup), contentDescription = null) },
                        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                        modifier = Modifier.clickable(onClick = onOpenBackup),
                    ) { Text(stringResource(Res.string.settings_backup)) }
                }
                ListItem(
                    supportingContent = { Text(stringResource(Res.string.storage_settings_summary)) },
                    leadingContent = { Icon(painterResource(Res.drawable.ic_storage), contentDescription = null) },
                    colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                    modifier = Modifier.clickable(onClick = onOpenStorage),
                ) { Text(stringResource(Res.string.storage_title)) }
            }

            LocalApp.current.mcp?.let { mcp ->
                val status by mcp.status.collectAsStateWithLifecycle()
                SectionTitle(stringResource(Res.string.settings_section_assistants))
                SettingsCard {
                    ListItem(
                        supportingContent = {
                            Text(
                                when (val now = status) {
                                    is McpStatus.Running -> stringResource(Res.string.mcp_row_on, now.url)
                                    is McpStatus.Failed -> stringResource(Res.string.mcp_row_failed)
                                    McpStatus.Off -> stringResource(Res.string.mcp_row_off)
                                },
                            )
                        },
                        leadingContent = { Icon(painterResource(Res.drawable.ic_code), contentDescription = null) },
                        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                        modifier = Modifier.clickable(onClick = onOpenMcp),
                    ) { Text(stringResource(Res.string.mcp_title)) }
                }
            }

            LocalApp.current.platformSettings.BackgroundSection()

            SectionTitle(stringResource(Res.string.settings_about))
            SettingsCard {
                ListItem(
                    supportingContent = { Text(stringResource(Res.string.about_summary)) },
                    leadingContent = { Icon(Icons.Default.Info, contentDescription = null) },
                    colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                    modifier = Modifier.clickable(onClick = onOpenAbout),
                ) { Text(stringResource(Res.string.about_title)) }
                ListItem(
                    supportingContent = { Text(stringResource(Res.string.settings_diagnostics_summary)) },
                    leadingContent = { Icon(Icons.Default.Build, contentDescription = null) },
                    colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                    modifier = Modifier.clickable(onClick = onOpenDiagnostics),
                ) { Text(stringResource(Res.string.settings_diagnostics)) }
            }
            Spacer(Modifier.height(16.dp))
        }
    }

    val pending = confirmSignOut?.let { id -> accounts.firstOrNull { it.id == id } }
    if (pending != null) {
        SheetDialog(
            onDismissRequest = { confirmSignOut = null },
            title = {
                Text(
                    when (pending.network) {
                        NetworkKind.MATRIX -> stringResource(Res.string.settings_sign_out_title_matrix, pending.userId)
                        NetworkKind.WHATS_APP -> stringResource(Res.string.settings_unlink_title_whatsapp, pending.userId)
                        NetworkKind.EMAIL -> stringResource(Res.string.email_remove_title, pending.userId)
                    },
                )
            },
            text = {
                Text(
                    when (pending.network) {
                        NetworkKind.MATRIX -> stringResource(Res.string.settings_sign_out_message)
                        NetworkKind.WHATS_APP -> stringResource(Res.string.settings_unlink_message)
                        NetworkKind.EMAIL -> stringResource(Res.string.email_remove_message)
                    },
                )
            },
            confirmButton = {
                TextButton(onClick = {
                    confirmSignOut = null
                    viewModel.signOut(pending.id)
                }) { Text(signOutLabel(pending.network)) }
            },
            dismissButton = {
                TextButton(onClick = { confirmSignOut = null }) { Text(stringResource(Res.string.action_cancel)) }
            },
        )
    }
}

/** Names from the phone's contacts for WhatsApp people: asks for the contacts permission. */
@Composable
fun PhoneContactsRow(phonebook: Phonebook) {
    val enabled by phonebook.enabled.collectAsStateWithLifecycle()
    var permitted by remember { mutableStateOf(phonebook.hasPermission()) }
    val ask = rememberPermission(AppPermission.Contacts) { granted ->
        permitted = granted
        if (granted) phonebook.setEnabled(true)
    }
    val on = enabled && permitted
    val toggle = { value: Boolean ->
        if (value && !permitted) ask.request() else phonebook.setEnabled(value)
    }
    ListItem(
        supportingContent = { Text(stringResource(Res.string.settings_phone_contacts_summary)) },
        leadingContent = { Icon(Icons.Default.Person, contentDescription = null) },
        trailingContent = { Switch(checked = on, onCheckedChange = toggle) },
        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
        modifier = Modifier.foundSetting(stringResource(Res.string.settings_phone_contacts)).clickable { toggle(!on) },
    ) { Text(stringResource(Res.string.settings_phone_contacts)) }
}

/** An account in one line (avatar, name, network and status); tap to show details and actions. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun AccountRow(
    account: Account,
    expanded: Boolean,
    onToggle: () -> Unit,
    signingOut: Boolean,
    error: String?,
    onSignInAgain: () -> Unit,
    onSecurity: () -> Unit,
    onSignOut: () -> Unit,
    onProfile: () -> Unit = {},
    onPrivacy: () -> Unit = {},
    onNotifications: () -> Unit = {},
    onMailbox: () -> Unit = {},
) {
    val chevron by animateFloatAsState(if (expanded) 180f else 0f, label = "chevron")
    val app = LocalApp.current
    var editingLook by remember { mutableStateOf(false) }
    if (editingLook) AccountLookDialog(account, onDismiss = { editingLook = false })
    // WhatsApp: asking the phone for all the history again.
    var askingHistory by remember { mutableStateOf(false) }
    val historyScope = rememberCoroutineScope()
    if (askingHistory) {
        SheetDialog(
            onDismissRequest = { askingHistory = false },
            title = { Text(stringResource(Res.string.full_history_title)) },
            text = { Text(stringResource(Res.string.full_history_text)) },
            confirmButton = {
                TextButton(onClick = {
                    askingHistory = false
                    historyScope.launch {
                        try {
                            app.core.get().whatsappRequestFullHistory(account.id)
                            app.platform.toast(Res.string.full_history_asked)
                        } catch (e: CoreException) {
                            app.platform.toast(e.userMessage())
                        }
                    }
                }) { Text(stringResource(Res.string.full_history_ask)) }
            },
            dismissButton = { TextButton(onClick = { askingHistory = false }) { Text(stringResource(Res.string.action_cancel)) } },
        )
    }
    val look = LocalAccountLooks.current.of(account.id)
    // The user's own picture on this account.
    val ownAvatar by produceState(lastOwnProfile(account.id)?.avatarUrl, account.id, account.displayName) {
        value = try {
            app.ownProfile(account.id).avatarUrl
        } catch (_: CoreException) {
            value
        }
    }
    Column {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier
                .fillMaxWidth()
                .clickable(onClick = onToggle)
                .padding(horizontal = 16.dp, vertical = 12.dp),
        ) {
            InitialsAvatar(
                name = account.displayName ?: account.userId,
                id = account.userId,
                size = 44.dp,
                network = account.network,
                avatarUrl = ownAvatar,
                accountId = account.id,
            )
            Spacer(Modifier.width(14.dp))
            Column(Modifier.weight(1f)) {
                Text(
                    account.displayName ?: account.userId,
                    style = MaterialTheme.typography.titleMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Row(verticalAlignment = Alignment.CenterVertically) {
                    StatusDot(account.connection)
                    Spacer(Modifier.width(6.dp))
                    val address = if (account.displayName != null) account.userId else networkName(account.network)
                    Text(
                        if (look?.hasOwnLabel == true) "${look.label} · $address" else address,
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            Icon(
                Icons.Default.KeyboardArrowDown,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.rotate(chevron),
            )
        }
        AnimatedVisibility(expanded) {
            Column(Modifier.padding(start = 74.dp, end = 16.dp, bottom = 8.dp)) {
                Detail(stringResource(Res.string.settings_network), networkName(account.network))
                if (account.displayName != null) Detail(stringResource(Res.string.settings_address), account.userId)
                when (val details = account.details) {
                    is AccountDetails.Matrix -> {
                        Detail(stringResource(Res.string.settings_homeserver), details.homeserverUrl)
                        Detail(stringResource(Res.string.settings_device), details.deviceId)
                    }
                    is AccountDetails.WhatsApp -> Unit
                    is AccountDetails.Email -> Detail(stringResource(Res.string.email_server), details.host)
                }
                Detail(stringResource(Res.string.settings_connection), connectionLabel(account.connection))
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    itemVerticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier.padding(top = 4.dp),
                ) {
                    TextButton(onClick = { editingLook = true }) {
                        Box(Modifier.size(14.dp).background(look?.color ?: MaterialTheme.colorScheme.primary, CircleShape))
                        Spacer(Modifier.width(8.dp))
                        Text(stringResource(Res.string.account_look_action))
                    }
                    if (account.network == NetworkKind.EMAIL) {
                        TextButton(onClick = onMailbox) {
                            Icon(Icons.Default.Email, contentDescription = null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(6.dp))
                            Text(stringResource(Res.string.email_account_title))
                        }
                    }
                    if (account.network.features.profiles && account.connection !is ConnectionState.SignedOut) {
                        TextButton(onClick = onProfile) {
                            Icon(Icons.Default.Person, contentDescription = null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(6.dp))
                            Text(stringResource(Res.string.profile_title))
                        }
                        TextButton(onClick = onPrivacy) {
                            Icon(Icons.Default.Lock, contentDescription = null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(6.dp))
                            Text(stringResource(Res.string.privacy_title))
                        }
                    }
                    if (account.network == NetworkKind.MATRIX) {
                        TextButton(onClick = onSecurity) {
                            Icon(Icons.Default.Lock, contentDescription = null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(6.dp))
                            Text(stringResource(Res.string.settings_security))
                        }
                        if (account.connection !is ConnectionState.SignedOut) {
                            TextButton(onClick = onNotifications) {
                                Icon(Icons.Default.Notifications, contentDescription = null, modifier = Modifier.size(18.dp))
                                Spacer(Modifier.width(6.dp))
                                Text(stringResource(Res.string.matrix_notif_title))
                            }
                        }
                    }
                    if (account.network == NetworkKind.WHATS_APP && account.connection == ConnectionState.Connected) {
                        TextButton(onClick = { askingHistory = true }) {
                            Icon(painterResource(Res.drawable.ic_history), contentDescription = null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(6.dp))
                            Text(stringResource(Res.string.settings_full_history))
                        }
                    }
                    if (account.network != NetworkKind.MATRIX && account.connection is ConnectionState.SignedOut) {
                        TextButton(onClick = onSignInAgain) {
                            Icon(Icons.Default.Refresh, contentDescription = null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(6.dp))
                            val again = when {
                                account.isAtMicrosoft -> Res.string.email_change_title
                                account.network == NetworkKind.EMAIL -> Res.string.email_new_password
                                else -> Res.string.settings_relink
                            }
                            Text(stringResource(again))
                        }
                    }
                    if (signingOut) {
                        CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                    } else {
                        TextButton(onClick = onSignOut) {
                            Icon(
                                Icons.AutoMirrored.Filled.ExitToApp,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.error,
                                modifier = Modifier.size(18.dp),
                            )
                            Spacer(Modifier.width(6.dp))
                            Text(signOutLabel(account.network), color = MaterialTheme.colorScheme.error)
                        }
                    }
                }
                error?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
                }
            }
        }
    }
}

@Composable
private fun Detail(label: String, value: String) {
    Column(Modifier.padding(vertical = 4.dp)) {
        Text(label, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(value, style = MaterialTheme.typography.bodyMedium)
    }
}

@Composable
private fun StatusDot(connection: ConnectionState) {
    val colors = MaterialTheme.colorScheme
    val color = when (connection) {
        ConnectionState.Connected -> Color(0xFF2E9E5B)
        ConnectionState.Connecting, ConnectionState.Offline -> colors.outline
        is ConnectionState.SignedOut, is ConnectionState.Error -> colors.error
    }
    Box(Modifier.size(8.dp).background(color, CircleShape))
}

@Composable
internal fun signOutLabel(network: NetworkKind): String = when (network) {
    NetworkKind.MATRIX -> stringResource(Res.string.settings_sign_out)
    NetworkKind.WHATS_APP -> stringResource(Res.string.settings_unlink)
    NetworkKind.EMAIL -> stringResource(Res.string.email_remove)
}

@Composable
private fun connectionLabel(state: ConnectionState): String = when (state) {
    ConnectionState.Connected -> stringResource(Res.string.connection_connected)
    ConnectionState.Connecting -> stringResource(Res.string.connection_connecting)
    ConnectionState.Offline -> stringResource(Res.string.connection_offline)
    is ConnectionState.SignedOut -> stringResource(Res.string.connection_signed_out)
    is ConnectionState.Error -> stringResource(Res.string.connection_error, state.message)
}
