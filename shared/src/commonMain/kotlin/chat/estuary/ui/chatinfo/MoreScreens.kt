package chat.estuary.ui.chatinfo

import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import chat.estuary.app.LocalApp
import chat.estuary.resources.*
import chat.estuary.ui.common.CATCHING_UP
import chat.estuary.ui.common.InitialsAvatar
import chat.estuary.ui.common.SavingRing
import chat.estuary.ui.common.ServerChanges
import chat.estuary.ui.common.save
import chat.estuary.ui.common.SheetDialog
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Star
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.PrimaryTabRow
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Tab
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import chat.estuary.core.AccountPrefs
import chat.estuary.core.BlockedPerson
import chat.estuary.core.ChatRef
import chat.estuary.core.CoreException
import chat.estuary.core.EstuaryCore
import chat.estuary.core.GalleryItem
import chat.estuary.core.GalleryKind
import chat.estuary.core.MediaKind
import chat.estuary.core.MessageBody
import chat.estuary.core.NetworkKind
import chat.estuary.core.PrivacyChoice
import chat.estuary.core.PrivacyContact
import chat.estuary.core.PrivacyKey
import chat.estuary.core.PrivacySetting
import chat.estuary.core.StarredMessage
import chat.estuary.core.ThreadSummary
import chat.estuary.core.userMessage
import chat.estuary.ui.common.formatChatTimestamp
import chat.estuary.ui.common.messageBodyText
import chat.estuary.ui.media.LoadBadge
import chat.estuary.ui.media.MediaLoad
import chat.estuary.ui.media.PdfListPreview
import chat.estuary.ui.media.formatSize
import chat.estuary.ui.media.rememberTile
import chat.estuary.ui.settings.SeekFoundSetting
import chat.estuary.ui.timeline.PreviewPrefs
import kotlinx.coroutines.launch
import kotlin.time.Duration
import kotlin.time.TimeSource
import org.jetbrains.compose.resources.pluralStringResource
import org.jetbrains.compose.resources.stringResource

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SimpleScaffold(title: String, onBack: () -> Unit, snackbar: SnackbarHostState? = null, content: @Composable (PaddingValues) -> Unit) {
    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = { IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(Res.string.action_back)) } },
                title = { Text(title) },
            )
        },
        snackbarHost = { snackbar?.let { SnackbarHost(it) } },
        content = content,
    )
}

@Composable
private fun Loading(padding: PaddingValues) {
    Box(Modifier.fillMaxSize().padding(padding), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
}

@Composable
private fun Empty(text: String, padding: PaddingValues = PaddingValues()) {
    Box(Modifier.fillMaxWidth().padding(padding).padding(32.dp), contentAlignment = Alignment.Center) {
        Text(text, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

// --- Media, links and docs ---------------------------------------------------------------

/** A chat's pictures and videos, files and links; tapping one shows it in the chat. */
@Composable
fun GalleryScreen(chat: ChatRef, onBack: () -> Unit, onJump: (String) -> Unit) {
    val app = LocalApp.current
    var tab by remember { mutableIntStateOf(0) }
    val kinds = listOf(GalleryKind.MEDIA, GalleryKind.FILES, GalleryKind.LINKS)
    SimpleScaffold(stringResource(Res.string.gallery_title), onBack) { padding ->
        Column(Modifier.padding(padding)) {
            PrimaryTabRow(selectedTabIndex = tab) {
                listOf(Res.string.gallery_media, Res.string.gallery_files, Res.string.gallery_links).forEachIndexed { i, label ->
                    Tab(selected = tab == i, onClick = { tab = i }, text = { Text(stringResource(label)) })
                }
            }
            val kind = kinds[tab]
            val items = remember(kind) { mutableStateListOf<GalleryItem>() }
            var next by remember(kind) { mutableStateOf<String?>(null) }
            var done by remember(kind) { mutableStateOf(false) }
            var loading by remember(kind) { mutableStateOf(false) }
            var error by remember(kind) { mutableStateOf<String?>(null) }
            val scope = rememberCoroutineScope()
            val loadMore: () -> Unit = {
                if (!loading && !done) {
                    loading = true
                    scope.launch {
                        try {
                            val page = app.core.get().chatGallery(chat, kind, next, 60u)
                            items += page.items.filter { new -> items.none { it.eventId == new.eventId } }
                            next = page.next
                            done = page.next == null
                        } catch (e: CoreException) {
                            error = e.userMessage()
                            done = true
                        } finally {
                            loading = false
                        }
                    }
                }
            }
            LaunchedEffect(kind) { loadMore() }
            LazyVerticalGrid(
                columns = if (kind == GalleryKind.MEDIA) GridCells.Adaptive(110.dp) else GridCells.Fixed(1),
                contentPadding = PaddingValues(4.dp),
                modifier = Modifier.fillMaxSize(),
            ) {
                items(items, key = { it.eventId }) { item ->
                    when (kind) {
                        GalleryKind.MEDIA -> MediaCell(item, chat.accountId) { onJump(item.eventId) }
                        else -> GalleryRow(item, kind, chat.accountId) { onJump(item.eventId) }
                    }
                }
                item(span = { GridItemSpan(maxLineSpan) }) {
                    when {
                        loading -> Box(Modifier.fillMaxWidth().padding(16.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
                        error != null && items.isEmpty() -> Empty(error!!)
                        done && items.isEmpty() -> Empty(stringResource(Res.string.gallery_empty))
                        !done -> TextButton(onClick = loadMore, modifier = Modifier.fillMaxWidth()) { Text(stringResource(Res.string.gallery_more)) }
                        else -> Unit
                    }
                }
            }
        }
    }
}

@Composable
private fun MediaCell(item: GalleryItem, accountId: String, onClick: () -> Unit) {
    val body = (item.body as? MessageBody.Media)
    val media = body?.media
    val video = body?.kind == MediaKind.VIDEO
    val handle = media?.let { rememberTile(accountId, it, video) }
    Box(
        contentAlignment = Alignment.Center,
        modifier = Modifier
            .padding(2.dp)
            .aspectRatio(1f)
            .background(if (video) Color.Black else MaterialTheme.colorScheme.surfaceVariant)
            .clickable(onClick = onClick),
    ) {
        val file = handle?.path
        when {
            file != null ->
                coil3.compose.AsyncImage(model = file, contentDescription = null, contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize())
            // A video without a preview: only its play icon.
            media == null || handle == null -> Unit
            // The photo itself can be big, or not downloaded by itself; and a failure can be retried.
            media.thumbnail == null || handle.state is MediaLoad.Failed -> LoadBadge(handle, media)
            else -> CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
        }
        if (video) {
            Icon(Icons.Default.PlayArrow, null, tint = Color.White, modifier = Modifier.size(36.dp))
        }
    }
}

@Composable
private fun GalleryRow(item: GalleryItem, kind: GalleryKind, accountId: String, onClick: () -> Unit) {
    val media = (item.body as? MessageBody.Media)?.media
    Column(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 16.dp, vertical = 10.dp)) {
        if (kind == GalleryKind.FILES) PdfListPreview(accountId, media)
        val title = if (kind == GalleryKind.FILES) media?.filename ?: messageBodyText(item.body) else messageBodyText(item.body)
        Text(title, style = MaterialTheme.typography.bodyLarge, maxLines = 3, overflow = TextOverflow.Ellipsis)
        val details = listOfNotNull(
            if (item.isOwn) stringResource(Res.string.timeline_you) else item.senderName,
            formatChatTimestamp(item.timestampMs),
            if (kind == GalleryKind.FILES) formatSize(media?.size) else null,
        )
        Text(details.joinToString(" · "), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

// --- Starred messages --------------------------------------------------------------------

/** Starred messages of one chat, or of all chats (`chat` `null`). */
@Composable
fun StarredScreen(chat: ChatRef?, onBack: () -> Unit, onOpen: (StarredMessage) -> Unit) {
    val app = LocalApp.current
    val scope = rememberCoroutineScope()
    var messages by remember { mutableStateOf<List<StarredMessage>?>(null) }
    var reload by remember { mutableIntStateOf(0) }
    LaunchedEffect(reload) {
        messages = try {
            app.core.get().starredMessages(chat)
        } catch (_: CoreException) {
            emptyList()
        }
    }
    SimpleScaffold(stringResource(Res.string.starred_title), onBack) { padding ->
        val list = messages
        when {
            list == null -> Loading(padding)
            list.isEmpty() -> Empty(stringResource(Res.string.starred_empty), padding)
            else -> LazyColumn(contentPadding = padding) {
                items(list, key = { "${it.chat.accountId}/${it.chat.id}/${it.eventId}" }) { message ->
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.fillMaxWidth().clickable { onOpen(message) }.padding(start = 16.dp, top = 8.dp, bottom = 8.dp),
                    ) {
                        Column(Modifier.weight(1f)) {
                            val who = if (message.isOwn) stringResource(Res.string.timeline_you) else message.senderName.orEmpty()
                            val where = if (chat == null) message.chatName else null
                            Text(
                                listOfNotNull(who.takeIf { it.isNotEmpty() }, where).joinToString(" · "),
                                style = MaterialTheme.typography.labelLarge,
                                maxLines = 1,
                            )
                            Text(messageBodyText(message.body), style = MaterialTheme.typography.bodyMedium, maxLines = 4, overflow = TextOverflow.Ellipsis)
                            Text(formatChatTimestamp(message.timestampMs), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        IconButton(onClick = {
                            scope.launch {
                                val _ = runCatching { app.core.get().unstarMessage(message.chat, message.eventId) }
                                reload++
                            }
                        }) { Icon(Icons.Default.Star, stringResource(Res.string.message_unstar), tint = MaterialTheme.colorScheme.primary) }
                    }
                }
            }
        }
    }
}

// --- Threads -----------------------------------------------------------------------------

/** A Matrix room's threads, most recently active first. */
@Composable
fun ThreadsScreen(chat: ChatRef, onBack: () -> Unit, onOpenThread: (String) -> Unit) {
    val app = LocalApp.current
    val scope = rememberCoroutineScope()
    val threads = remember { mutableStateListOf<ThreadSummary>() }
    var next by remember { mutableStateOf<String?>(null) }
    var done by remember { mutableStateOf(false) }
    var loading by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val loadMore: () -> Unit = {
        if (!loading && !done) {
            loading = true
            scope.launch {
                try {
                    val page = app.core.get().threadList(chat, next)
                    threads += page.threads.filter { new -> threads.none { it.rootEventId == new.rootEventId } }
                    next = page.next
                    done = page.next == null
                } catch (e: CoreException) {
                    error = e.userMessage()
                    done = true
                } finally {
                    loading = false
                }
            }
        }
    }
    LaunchedEffect(Unit) { loadMore() }
    SimpleScaffold(stringResource(Res.string.threads_title), onBack) { padding ->
        LazyColumn(contentPadding = padding) {
            items(threads, key = { it.rootEventId }) { thread ->
                Column(Modifier.fillMaxWidth().clickable { onOpenThread(thread.rootEventId) }.padding(horizontal = 16.dp, vertical = 10.dp)) {
                    Text(thread.rootSenderName ?: "", style = MaterialTheme.typography.labelLarge, maxLines = 1)
                    Text(
                        thread.rootBody?.let { messageBodyText(it) } ?: stringResource(Res.string.threads_unreadable),
                        style = MaterialTheme.typography.bodyMedium,
                        maxLines = 3,
                        overflow = TextOverflow.Ellipsis,
                    )
                    val count = thread.replyCount.toInt()
                    val latest = listOfNotNull(thread.latestSenderName, thread.latestBody?.let { messageBodyText(it) }).joinToString(": ")
                    Text(
                        listOfNotNull(
                            pluralStringResource(Res.plurals.threads_replies, count, count),
                            thread.latestMs?.let { formatChatTimestamp(it) },
                            latest.takeIf { it.isNotEmpty() },
                        ).joinToString(" · "),
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.primary,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            item {
                when {
                    loading -> Box(Modifier.fillMaxWidth().padding(16.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
                    error != null && threads.isEmpty() -> Empty(error!!)
                    done && threads.isEmpty() -> Empty(stringResource(Res.string.threads_empty))
                    !done -> TextButton(onClick = loadMore, modifier = Modifier.fillMaxWidth()) { Text(stringResource(Res.string.gallery_more)) }
                    else -> Unit
                }
            }
        }
    }
}

// --- Privacy -----------------------------------------------------------------------------

private sealed interface PrivacyChange {
    data class ReadReceipts(val on: Boolean) : PrivacyChange

    data class Typing(val on: Boolean) : PrivacyChange

    data class Who(val key: PrivacyKey, val choice: PrivacyChoice) : PrivacyChange

    /** "My contacts except" these. */
    data class Except(val key: PrivacyKey, val userIds: List<String>) : PrivacyChange

    data class DefaultTimer(val seconds: UInt) : PrivacyChange

    fun isAbout(key: PrivacyKey): Boolean = (this is Who && this.key == key) || (this is Except && this.key == key)
}

private val privacyChanges = ServerChanges<String, PrivacyChange>()

/**
 * One account's privacy: read receipts and typing; WhatsApp's who-sees-what settings; link
 * previews in encrypted Matrix rooms; and the people blocked. Always read when it opens, and
 * what couldn't be read isn't shown: nobody should think they're hidden when they aren't.
 */
@Composable
fun PrivacyScreen(accountId: String, network: NetworkKind, onBack: () -> Unit) {
    val app = LocalApp.current
    val scope = rememberCoroutineScope()
    val whatsApp = network == NetworkKind.WHATS_APP
    // What was read, and when it was asked for; `null` while it isn't known.
    var readPrefs by remember { mutableStateOf<AccountPrefs?>(null) }
    var readSettings by remember { mutableStateOf<List<PrivacySetting>?>(null) }
    var readTimer by remember { mutableStateOf<UInt?>(null) }
    var readBlocked by remember { mutableStateOf<List<BlockedPerson>?>(null) }
    var asked by remember { mutableStateOf(TimeSource.Monotonic.markNow()) }
    var loading by remember { mutableStateOf(true) }
    var error by remember { mutableStateOf<String?>(null) }
    var choosing by remember { mutableStateOf<PrivacySetting?>(null) }
    // WhatsApp: the setting whose "My contacts except…" list is being picked.
    var excepting by remember { mutableStateOf<PrivacyKey?>(null) }
    var previews by remember { mutableStateOf(PreviewPrefs.inEncrypted(app)) }
    // WhatsApp: the timer new chats start with (seconds; 0 = off).
    var choosingTimer by remember { mutableStateOf(false) }
    var reload by remember { mutableIntStateOf(0) }
    LaunchedEffect(reload) {
        loading = true
        val core = app.core.get()
        val now = TimeSource.Monotonic.markNow()
        var failure: String? = null
        suspend fun <T> read(what: suspend EstuaryCore.() -> T): T? = try {
            core.what()
        } catch (e: CoreException) {
            failure = failure ?: e.userMessage()
            null
        }
        if (whatsApp) {
            // First: read receipts are one of them, and may have been changed on the phone.
            readSettings = read { privacySettings(accountId) }
            readTimer = try {
                core.whatsappDefaultTimer(accountId)
            } catch (_: CoreException) {
                null
            }
        }
        readPrefs = if (whatsApp && readSettings == null) null else read { accountPrefs(accountId) }
        readBlocked = read { blockedPeople(accountId) }
        asked = now
        error = failure
        loading = false
    }
    val changes = privacyChanges[accountId]
    // (WhatsApp's are asked of the server itself, so they have every change before.)
    val made = changes.since(asked, if (whatsApp) Duration.ZERO else CATCHING_UP)
    val settings = readSettings?.map { setting ->
        // (What leaving people out makes of it was read right after.)
        val change = made.lastOrNull { it.isAbout(setting.key) } as? PrivacyChange.Who
        if (change == null) setting else setting.copy(value = change.choice)
    }
    val defaultTimer = made.filterIsInstance<PrivacyChange.DefaultTimer>().lastOrNull()?.seconds ?: readTimer
    val blocks = blockChanges[accountId]
    val unblocked = blocks.since(asked).groupBy { it.userId }.mapNotNull { (id, all) -> id.takeIf { !all.last().on } }
    val blocked = readBlocked?.filter { it.userId !in unblocked }

    /** Saves [change]; if that didn't work, everything is read again. */
    fun change(change: PrivacyChange, settle: suspend EstuaryCore.() -> Unit = {}, send: suspend EstuaryCore.() -> Unit) {
        val saved = app.save(privacyChanges, accountId, change, settle, send)
        scope.launch { if (!saved.await()) reload++ }
    }
    val list = rememberLazyListState()
    SeekFoundSetting(list, loaded = !loading)
    SimpleScaffold(stringResource(Res.string.privacy_title), onBack) { padding ->
        LazyColumn(state = list, contentPadding = padding) {
            error?.let { reason ->
                item {
                    Card(null) {
                        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(start = 16.dp, end = 8.dp, top = 8.dp, bottom = 8.dp)) {
                            Text(stringResource(Res.string.privacy_unchecked, reason), modifier = Modifier.weight(1f))
                            if (loading) {
                                SavingRing(Modifier.padding(horizontal = 16.dp))
                            } else {
                                TextButton(onClick = { reload++ }) { Text(stringResource(Res.string.media_retry)) }
                            }
                        }
                    }
                }
            }
            item {
                Card(stringResource(Res.string.privacy_section_activity)) {
                    val receipts = made.filterIsInstance<PrivacyChange.ReadReceipts>().lastOrNull()?.on ?: readPrefs?.sendReadReceipts
                    val typing = made.filterIsInstance<PrivacyChange.Typing>().lastOrNull()?.on ?: readPrefs?.sendTyping
                    if ((receipts == null || typing == null) && loading) LoadingRow()
                    if (receipts != null) {
                        SwitchRow(
                            stringResource(Res.string.privacy_read_receipts),
                            stringResource(if (network == NetworkKind.MATRIX) Res.string.privacy_read_receipts_matrix else Res.string.privacy_read_receipts_wa),
                            receipts,
                            enabled = true,
                            saving = changes.saving.any { it is PrivacyChange.ReadReceipts },
                        ) { on ->
                            // (Both are saved together: the other one as it is by then.)
                            change(PrivacyChange.ReadReceipts(on)) { setAccountPrefs(accountId, accountPrefs(accountId).copy(sendReadReceipts = on)) }
                        }
                    }
                    if (typing != null) {
                        SwitchRow(
                            stringResource(Res.string.privacy_typing),
                            stringResource(Res.string.privacy_typing_hint),
                            typing,
                            enabled = true,
                            saving = changes.saving.any { it is PrivacyChange.Typing },
                        ) { on ->
                            change(PrivacyChange.Typing(on)) { setAccountPrefs(accountId, accountPrefs(accountId).copy(sendTyping = on)) }
                        }
                    }
                    if (network == NetworkKind.MATRIX) {
                        SwitchRow(
                            stringResource(Res.string.privacy_previews_encrypted),
                            stringResource(Res.string.privacy_previews_encrypted_hint),
                            previews,
                            true,
                        ) { on ->
                            PreviewPrefs.setInEncrypted(app, on)
                            previews = on
                        }
                    }
                }
            }
            val visible = settings.orEmpty().filter { it.key != PrivacyKey.READ_RECEIPTS }
            if (visible.isNotEmpty()) {
                item {
                    Card(stringResource(Res.string.privacy_section_who)) {
                        visible.forEach { setting ->
                            InfoRow(
                                title = privacyKeyLabel(setting.key),
                                subtitle = privacyChoiceLabel(setting.value),
                                saving = changes.saving.any { it.isAbout(setting.key) },
                            ) { choosing = setting }
                        }
                    }
                }
            }
            if (whatsApp && defaultTimer != null) {
                item {
                    Card(stringResource(Res.string.ci_disappearing)) {
                        InfoRow(
                            title = stringResource(Res.string.privacy_default_timer),
                            subtitle = timerLabel(defaultTimer),
                            saving = changes.saving.any { it is PrivacyChange.DefaultTimer },
                        ) { choosingTimer = true }
                    }
                }
            }
            if (blocked != null || loading) item {
                Card(stringResource(Res.string.privacy_section_blocked)) {
                    when {
                        blocked == null -> LoadingRow()
                        blocked.isEmpty() -> Text(
                            stringResource(Res.string.privacy_blocked_none),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(16.dp),
                        )
                        else -> blocked.forEach { person ->
                            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(start = 16.dp, end = 8.dp, top = 4.dp, bottom = 4.dp)) {
                                Column(Modifier.weight(1f)) {
                                    Text(person.name ?: person.userId, style = MaterialTheme.typography.bodyLarge, maxLines = 1)
                                    if (person.name != null) {
                                        Text(person.userId, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1)
                                    }
                                }
                                if (blocks.saving.any { it.userId == person.userId }) {
                                    SavingRing(Modifier.padding(horizontal = 24.dp, vertical = 14.dp))
                                } else {
                                    TextButton(onClick = {
                                        val saved = app.setBlocked(accountId, person.userId, false)
                                        scope.launch { if (!saved.await()) reload++ }
                                    }) { Text(stringResource(Res.string.ci_unblock)) }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if (choosingTimer) {
        val values = listOf(0u, 86_400u, 604_800u, 7_776_000u)
        ChoiceDialog(
            title = stringResource(Res.string.privacy_default_timer),
            options = values.map { timerLabel(it) },
            selected = values.indexOf(defaultTimer ?: 0u).coerceAtLeast(0),
            onDismiss = { choosingTimer = false },
        ) { i ->
            choosingTimer = false
            change(PrivacyChange.DefaultTimer(values[i])) { setWhatsappDefaultTimer(accountId, values[i]) }
        }
    }
    choosing?.let { setting ->
        SheetDialog(
            onDismissRequest = { choosing = null },
            title = { Text(privacyKeyLabel(setting.key)) },
            text = {
                Column {
                    setting.options.forEach { option ->
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            modifier = Modifier
                                .fillMaxWidth()
                                .selectable(selected = option == setting.value) {
                                    choosing = null
                                    if (option == PrivacyChoice.CONTACTS_EXCEPT) {
                                        excepting = setting.key
                                    } else {
                                        change(PrivacyChange.Who(setting.key, option)) { setPrivacy(accountId, setting.key, option) }
                                    }
                                }
                                .padding(vertical = 4.dp),
                        ) {
                            RadioButton(selected = option == setting.value, onClick = null)
                            Spacer(Modifier.width(8.dp))
                            Text(privacyChoiceLabel(option))
                        }
                    }
                }
            },
            confirmButton = { TextButton(onClick = { choosing = null }) { Text(stringResource(Res.string.action_cancel)) } },
        )
    }
    excepting?.let { key ->
        ExceptDialog(accountId, key, onDismiss = { excepting = null }) { userIds ->
            excepting = null
            change(PrivacyChange.Except(key, userIds), settle = { readSettings = privacySettings(accountId) }) {
                setPrivacyExceptions(accountId, key, userIds)
            }
        }
    }
}

@Composable
private fun LoadingRow() {
    Box(Modifier.fillMaxWidth().padding(16.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
}

/** Picking who "My contacts except…" leaves out of [setting]. */
@Composable
private fun ExceptDialog(accountId: String, setting: PrivacyKey, onDismiss: () -> Unit, onSave: (List<String>) -> Unit) {
    val app = LocalApp.current
    var contacts by remember { mutableStateOf<List<PrivacyContact>?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    val picked = remember { mutableStateListOf<String>() }
    var query by remember { mutableStateOf("") }
    LaunchedEffect(setting) {
        try {
            val found = app.core.get().privacyContacts(accountId, setting)
            picked.addAll(found.filter { it.excluded }.map { it.userId })
            contacts = found
        } catch (e: CoreException) {
            error = e.userMessage()
        }
    }
    SheetDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(Res.string.privacy_contacts_except)) },
        text = {
            val all = contacts
            when {
                error != null -> Text(error!!)
                all == null -> Box(Modifier.fillMaxWidth().padding(16.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
                else -> Column {
                    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(bottom = 8.dp)) {
                        OutlinedTextField(
                            value = query,
                            onValueChange = { query = it },
                            placeholder = { Text(stringResource(Res.string.privacy_except_search)) },
                            singleLine = true,
                            shape = RoundedCornerShape(24.dp),
                            modifier = Modifier.weight(1f),
                        )
                        val everyone = all.isNotEmpty() && picked.size == all.size
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            modifier = Modifier
                                .toggleable(value = everyone, enabled = all.isNotEmpty(), role = Role.Checkbox) { on ->
                                    picked.clear()
                                    if (on) picked.addAll(all.map { it.userId })
                                }
                                .padding(start = 12.dp, top = 12.dp, bottom = 12.dp),
                        ) {
                            Text(stringResource(Res.string.storage_select_all), Modifier.padding(end = 8.dp))
                            Checkbox(checked = everyone, onCheckedChange = null)
                        }
                    }
                    val shown = all.filter { (it.name ?: "").contains(query.trim(), ignoreCase = true) || it.userId.contains(query.trim()) }
                    if (shown.isEmpty()) Text(stringResource(Res.string.search_no_results), modifier = Modifier.padding(16.dp))
                    LazyColumn(Modifier.heightIn(max = 420.dp)) {
                        items(shown, key = { it.userId }) { contact ->
                            val name = contact.name ?: contact.userId.substringBefore('@')
                            val chosen = contact.userId in picked
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .toggleable(value = chosen, role = Role.Checkbox) { on ->
                                        if (on) picked.add(contact.userId) else picked.remove(contact.userId)
                                    }
                                    .padding(vertical = 6.dp),
                            ) {
                                InitialsAvatar(name, contact.userId, size = 40.dp, avatarUrl = contact.userId, accountId = accountId)
                                Text(name, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f).padding(horizontal = 12.dp))
                                Checkbox(checked = chosen, onCheckedChange = null)
                            }
                        }
                    }
                }
            }
        },
        confirmButton = {
            TextButton(
                onClick = { onSave(picked.toList()) },
                // Leaving out nobody is "My contacts".
                enabled = contacts != null && (picked.isNotEmpty() || contacts!!.any { it.excluded }),
            ) { Text(stringResource(Res.string.action_save)) }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(Res.string.action_cancel)) } },
    )
}

@Composable
private fun privacyKeyLabel(key: PrivacyKey): String = stringResource(
    when (key) {
        PrivacyKey.LAST_SEEN -> Res.string.privacy_last_seen
        PrivacyKey.ONLINE -> Res.string.privacy_online
        PrivacyKey.PROFILE_PHOTO -> Res.string.privacy_photo
        PrivacyKey.ABOUT -> Res.string.privacy_about
        PrivacyKey.GROUPS -> Res.string.privacy_groups
        PrivacyKey.READ_RECEIPTS -> Res.string.privacy_read_receipts
        PrivacyKey.CALLS -> Res.string.privacy_calls
    },
)

@Composable
private fun privacyChoiceLabel(choice: PrivacyChoice): String = stringResource(
    when (choice) {
        PrivacyChoice.EVERYONE -> Res.string.privacy_everyone
        PrivacyChoice.CONTACTS -> Res.string.privacy_contacts
        PrivacyChoice.CONTACTS_EXCEPT -> Res.string.privacy_contacts_except
        PrivacyChoice.NOBODY -> Res.string.privacy_nobody
        PrivacyChoice.MATCH_LAST_SEEN -> Res.string.privacy_match_last_seen
        PrivacyChoice.KNOWN -> Res.string.privacy_known
        PrivacyChoice.ON -> Res.string.privacy_on
        PrivacyChoice.OFF -> Res.string.privacy_off
        PrivacyChoice.UNKNOWN -> Res.string.privacy_unknown
    },
)

/** "Off", "24 hours", "7 days" or "90 days" for a disappearing-messages timer in seconds. */
@Composable
private fun timerLabel(seconds: UInt): String = stringResource(
    when {
        seconds == 0u -> Res.string.ci_disappearing_off
        seconds <= 86_400u -> Res.string.ci_disappearing_24h
        seconds <= 604_800u -> Res.string.ci_disappearing_7d
        else -> Res.string.ci_disappearing_90d
    },
)
