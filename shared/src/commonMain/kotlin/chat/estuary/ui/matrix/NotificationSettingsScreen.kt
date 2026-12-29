package chat.estuary.ui.matrix

import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import chat.estuary.resources.*
import chat.estuary.ui.common.SheetDialog
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Person
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import chat.estuary.core.CoreException
import chat.estuary.core.DefaultNotificationMode
import chat.estuary.core.MatrixNotificationSettings
import chat.estuary.core.userMessage
import chat.estuary.ui.chatinfo.Card
import chat.estuary.ui.chatinfo.ChoiceDialog
import chat.estuary.ui.chatinfo.InfoRow
import chat.estuary.ui.chatinfo.SwitchRow
import chat.estuary.ui.common.coreViewModel
import chat.estuary.app.AppServices
import chat.estuary.app.LocalApp
import chat.estuary.core.EstuaryCore
import chat.estuary.ui.common.SavingRing
import chat.estuary.ui.common.ServerChanges
import chat.estuary.ui.common.dimmedWhile
import chat.estuary.ui.common.save
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlin.time.Duration
import kotlin.time.TimeSource
import org.jetbrains.compose.resources.stringResource

data class NotificationSettingsState(
    /** `null` while loading. */
    val settings: MatrixNotificationSettings? = null,
    /** Changes being saved: [settings] is what the server still has. */
    val saving: List<NotificationChange> = emptyList(),
    val error: String? = null,
)

sealed interface NotificationChange {
    data class Enabled(val on: Boolean) : NotificationChange

    data class Default(val oneToOne: Boolean, val mode: DefaultNotificationMode) : NotificationChange

    data class RoomMentions(val on: Boolean) : NotificationChange

    data class AddKeyword(val keyword: String) : NotificationChange

    data class RemoveKeyword(val keyword: String) : NotificationChange
}

private val notificationChanges = ServerChanges<String, NotificationChange>()

private fun MatrixNotificationSettings.with(change: NotificationChange) = when (change) {
    is NotificationChange.Enabled -> copy(enabled = change.on)
    is NotificationChange.Default -> if (change.oneToOne) copy(oneToOne = change.mode) else copy(group = change.mode)
    is NotificationChange.RoomMentions -> copy(roomMentions = change.on)
    is NotificationChange.AddKeyword -> copy(keywords = (keywords + change.keyword).distinct())
    is NotificationChange.RemoveKeyword -> copy(keywords = keywords - change.keyword)
}

/** The notification settings (push rules) of Matrix account [accountId]. */
class NotificationSettingsViewModel(private val app: AppServices, private val accountId: String) : ViewModel() {
    private val holder = app.core
    private val _state = MutableStateFlow(NotificationSettingsState())

    /** When what's in [_state] was asked for. */
    private var asked = TimeSource.Monotonic.markNow()

    val state: StateFlow<NotificationSettingsState> = combine(_state, snapshotFlow { notificationChanges[accountId] }) { read, changes ->
        val made = changes.since(asked, catchingUp = Duration.ZERO)
        read.copy(settings = read.settings?.let { made.fold(it) { settings, change -> settings.with(change) } }, saving = changes.saving)
    }.stateIn(viewModelScope, SharingStarted.Eagerly, _state.value)

    init {
        reload()
    }

    private fun reload() {
        viewModelScope.launch {
            try {
                val core = holder.get()
                val now = TimeSource.Monotonic.markNow()
                val settings = core.matrixNotificationSettings(accountId)
                asked = now
                _state.update { it.copy(settings = settings, error = null) }
            } catch (e: CoreException) {
                _state.update { it.copy(error = e.userMessage()) }
            }
        }
    }

    /** Saves [change] with [send], then reads the settings back. */
    private fun change(change: NotificationChange, send: suspend EstuaryCore.() -> Unit) {
        val saved = app.save(notificationChanges, accountId, change, send = send)
        viewModelScope.launch {
            saved.await()
            reload()
        }
    }

    fun setEnabled(enabled: Boolean) = change(NotificationChange.Enabled(enabled)) {
        matrixSetNotificationsEnabled(accountId, enabled)
    }

    fun setDefault(oneToOne: Boolean, mode: DefaultNotificationMode) = change(NotificationChange.Default(oneToOne, mode)) {
        matrixSetDefaultNotificationMode(accountId, oneToOne, mode)
    }

    fun setRoomMentions(enabled: Boolean) = change(NotificationChange.RoomMentions(enabled)) {
        matrixSetRoomMentionNotifications(accountId, enabled)
    }

    fun addKeyword(keyword: String) = change(NotificationChange.AddKeyword(keyword.trim())) {
        matrixAddNotificationKeyword(accountId, keyword)
    }

    fun removeKeyword(keyword: String) = change(NotificationChange.RemoveKeyword(keyword)) {
        matrixRemoveNotificationKeyword(accountId, keyword)
    }
}

/**
 * A Matrix account's notification settings, kept on the server for all the user's Matrix apps:
 * on or off, the defaults for one-to-one and group chats, @room mentions and keywords.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NotificationSettingsScreen(accountId: String, onBack: () -> Unit, modifier: Modifier = Modifier) {
    val app = LocalApp.current
    val viewModel = coreViewModel(key = "notifications:$accountId") { NotificationSettingsViewModel(app, accountId) }
    val state by viewModel.state.collectAsStateWithLifecycle()
    var choosing by remember { mutableStateOf<Boolean?>(null) }
    var adding by remember { mutableStateOf(false) }
    val settings = state.settings

    Scaffold(
        modifier = modifier,
        topBar = {
            TopAppBar(
                title = { Text(stringResource(Res.string.matrix_notif_title)) },
                navigationIcon = {
                    IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(Res.string.action_back)) }
                },
            )
        },
    ) { padding ->
        if (settings == null) {
            Box(Modifier.fillMaxSize().padding(padding), contentAlignment = Alignment.Center) {
                val error = state.error
                if (error != null) Text(error, textAlign = TextAlign.Center, modifier = Modifier.padding(24.dp)) else CircularProgressIndicator()
            }
            return@Scaffold
        }
        val on = settings.enabled
        LazyColumn(contentPadding = PaddingValues(bottom = 24.dp), modifier = Modifier.padding(padding)) {
            item {
                Text(
                    stringResource(Res.string.matrix_notif_subtitle),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(horizontal = 24.dp, vertical = 4.dp),
                )
            }
            item {
                Card(null) {
                    SwitchRow(
                        stringResource(Res.string.matrix_notif_enabled),
                        stringResource(Res.string.matrix_notif_enabled_summary),
                        checked = on,
                        enabled = true,
                        saving = state.saving.any { it is NotificationChange.Enabled },
                        onChange = viewModel::setEnabled,
                    )
                }
            }
            item {
                Card(stringResource(Res.string.matrix_notif_section_defaults)) {
                    InfoRow(
                        Icons.Default.Person,
                        stringResource(Res.string.matrix_notif_one_to_one),
                        modeLabel(settings.oneToOne),
                        enabled = on,
                        saving = state.saving.any { it is NotificationChange.Default && it.oneToOne },
                    ) { choosing = true }
                    InfoRow(
                        painterIcon = Res.drawable.ic_tab_chats,
                        title = stringResource(Res.string.matrix_notif_groups),
                        subtitle = modeLabel(settings.group),
                        enabled = on,
                        saving = state.saving.any { it is NotificationChange.Default && !it.oneToOne },
                    ) { choosing = false }
                    Text(
                        stringResource(Res.string.matrix_notif_defaults_note),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(start = 16.dp, end = 16.dp, bottom = 12.dp),
                    )
                }
            }
            item {
                Card(stringResource(Res.string.matrix_notif_section_mentions)) {
                    SwitchRow(
                        stringResource(Res.string.matrix_notif_room),
                        stringResource(Res.string.matrix_notif_room_summary),
                        checked = settings.roomMentions,
                        enabled = on,
                        saving = state.saving.any { it is NotificationChange.RoomMentions },
                        onChange = viewModel::setRoomMentions,
                    )
                }
            }
            item {
                Card(stringResource(Res.string.matrix_notif_section_keywords)) {
                    Text(
                        stringResource(if (settings.keywords.isEmpty()) Res.string.matrix_notif_no_keywords else Res.string.matrix_notif_keywords_hint),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 12.dp),
                    )
                    val added = state.saving.filterIsInstance<NotificationChange.AddKeyword>().map { it.keyword }
                    (settings.keywords + added).distinct().forEach { keyword ->
                        val saving = keyword in added || NotificationChange.RemoveKeyword(keyword) in state.saving
                        ListItem(
                            trailingContent = {
                                if (saving) {
                                    SavingRing(Modifier.padding(end = 14.dp))
                                } else {
                                    IconButton(onClick = { viewModel.removeKeyword(keyword) }) {
                                        Icon(Icons.Default.Close, stringResource(Res.string.matrix_notif_remove_keyword, keyword))
                                    }
                                }
                            },
                            colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                        ) { Text(keyword, modifier = Modifier.dimmedWhile(saving)) }
                    }
                    InfoRow(Icons.Default.Add, stringResource(Res.string.matrix_notif_add_keyword)) { adding = true }
                }
            }
        }
    }

    choosing?.let { oneToOne ->
        val current = if (oneToOne) settings?.oneToOne else settings?.group
        val modes = listOf(DefaultNotificationMode.ALL_MESSAGES, DefaultNotificationMode.MENTIONS_AND_KEYWORDS)
        ChoiceDialog(
            title = stringResource(if (oneToOne) Res.string.matrix_notif_one_to_one else Res.string.matrix_notif_groups),
            options = modes.map { modeLabel(it) },
            selected = current?.let { modes.indexOf(it) } ?: -1,
            onDismiss = { choosing = null },
        ) { i ->
            choosing = null
            viewModel.setDefault(oneToOne, modes[i])
        }
    }
    if (adding) {
        KeywordDialog(onDismiss = { adding = false }) { keyword ->
            adding = false
            viewModel.addKeyword(keyword)
        }
    }
}

@Composable
private fun modeLabel(mode: DefaultNotificationMode?): String = stringResource(
    when (mode) {
        DefaultNotificationMode.ALL_MESSAGES -> Res.string.matrix_notif_mode_all
        DefaultNotificationMode.MENTIONS_AND_KEYWORDS -> Res.string.matrix_notif_mode_mentions
        null -> Res.string.matrix_notif_mixed
    },
)

@Composable
private fun KeywordDialog(onDismiss: () -> Unit, onAdd: (String) -> Unit) {
    var keyword by remember { mutableStateOf("") }
    SheetDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(Res.string.matrix_notif_add_keyword)) },
        text = {
            OutlinedTextField(
                value = keyword,
                onValueChange = { keyword = it },
                label = { Text(stringResource(Res.string.matrix_notif_keyword)) },
                singleLine = true,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                keyboardActions = KeyboardActions(onDone = { if (keyword.isNotBlank()) onAdd(keyword.trim()) }),
                modifier = Modifier.fillMaxWidth(),
            )
        },
        confirmButton = {
            TextButton(onClick = { onAdd(keyword.trim()) }, enabled = keyword.isNotBlank()) {
                Text(stringResource(Res.string.matrix_notif_add))
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(Res.string.action_cancel)) } },
    )
}
