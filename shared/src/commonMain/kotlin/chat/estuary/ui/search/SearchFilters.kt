package chat.estuary.ui.search

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.DatePickerDefaults
import androidx.compose.material3.DatePickerDialog
import androidx.compose.material3.DateRangePicker
import androidx.compose.material3.DateRangePickerDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.SelectableDates
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberDateRangePickerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import chat.estuary.core.CoreState
import chat.estuary.app.LocalApp
import chat.estuary.core.ChatKind
import chat.estuary.core.MessageFilter
import chat.estuary.core.MessageKind
import chat.estuary.core.NetworkKind
import chat.estuary.platform.localShortDateText
import chat.estuary.resources.*
import chat.estuary.ui.common.FilterButton
import chat.estuary.ui.common.NetworkBadge
import chat.estuary.ui.common.networkName
import kotlinx.datetime.DateTimeUnit
import kotlinx.datetime.LocalDate
import kotlinx.datetime.TimeZone
import kotlinx.datetime.atStartOfDayIn
import kotlinx.datetime.minus
import kotlinx.datetime.plus
import kotlinx.datetime.toLocalDateTime
import kotlinx.datetime.todayIn
import org.jetbrains.compose.resources.stringResource
import kotlin.time.Clock
import kotlin.time.ExperimentalTime
import kotlin.time.Instant

/** What the Search tab can be narrowed down to. The kinds add up; one of each other group. */
enum class SearchFilter(val group: Group, val kind: MessageKind? = null) {
    Photos(Group.Kind, MessageKind.PHOTO),
    Videos(Group.Kind, MessageKind.VIDEO),
    Gifs(Group.Kind, MessageKind.GIF),
    Documents(Group.Kind, MessageKind.DOCUMENT),
    Audio(Group.Kind, MessageKind.AUDIO),
    Links(Group.Kind, MessageKind.LINK),
    Polls(Group.Kind, MessageKind.POLL),
    Locations(Group.Kind, MessageKind.LOCATION),
    Contacts(Group.Kind, MessageKind.CONTACT),
    /** Only WhatsApp has them. */
    Events(Group.Kind, MessageKind.EVENT),
    Today(Group.Date),
    LastWeek(Group.Date),
    LastMonth(Group.Date),
    ThisYear(Group.Date),
    /** Days the user picks ([SearchFilters.days]). */
    Days(Group.Date),
    FromMe(Group.Sender),
    FromOthers(Group.Sender),
    People(Group.Chat),
    Rooms(Group.Chat),
    Matrix(Group.Network),
    WhatsApp(Group.Network),
    Email(Group.Network),
    ;

    enum class Group { Kind, Date, Sender, Chat, Network }

    /** Whether both can't be on. */
    fun excludes(other: SearchFilter): Boolean = other != this &&
        ((group != Group.Kind && group == other.group) || (Events in setOf(this, other) && (Matrix in setOf(this, other) || Email in setOf(this, other))))
}

/** The filters on, in the order they were picked, and the days for [SearchFilter.Days]. */
data class SearchFilters(
    val selected: List<SearchFilter> = emptyList(),
    val days: ClosedRange<LocalDate>? = null,
) {
    /** They pick out messages: a chat has no kind, date or sender. */
    val messagesOnly: Boolean
        get() = selected.any { it.group in setOf(SearchFilter.Group.Kind, SearchFilter.Group.Date, SearchFilter.Group.Sender) }

    val network: NetworkKind?
        get() = when {
            SearchFilter.Matrix in selected -> NetworkKind.MATRIX
            SearchFilter.WhatsApp in selected -> NetworkKind.WHATS_APP
            SearchFilter.Email in selected -> NetworkKind.EMAIL
            else -> null
        }

    val chatKind: ChatKind?
        get() = when {
            SearchFilter.People in selected -> ChatKind.PEOPLE
            SearchFilter.Rooms in selected -> ChatKind.GROUPS
            else -> null
        }

    /** Turns [filter] on or off. A date takes the place of the one before. */
    fun toggle(filter: SearchFilter): SearchFilters = when {
        filter in selected -> without(filter)
        else -> {
            val kept = selected.filterNot { it.excludes(filter) }
            SearchFilters(kept + filter, days.takeIf { SearchFilter.Days in kept })
        }
    }

    /** Only messages from these days, both included. */
    fun onDays(range: ClosedRange<LocalDate>): SearchFilters =
        without(SearchFilter.Days).toggle(SearchFilter.Days).copy(days = range)

    private fun without(filter: SearchFilter) =
        SearchFilters(selected - filter, days.takeIf { filter != SearchFilter.Days })

    /** For the core, with the dates counted from [today]. */
    @OptIn(ExperimentalTime::class)
    fun toMessageFilter(today: LocalDate, zone: TimeZone): MessageFilter {
        fun LocalDate.start() = atStartOfDayIn(zone).toEpochMilliseconds().coerceAtLeast(0).toULong()
        val since = when (selected.firstOrNull { it.group == SearchFilter.Group.Date }) {
            SearchFilter.Today -> today
            SearchFilter.LastWeek -> today.minus(6, DateTimeUnit.DAY)
            SearchFilter.LastMonth -> today.minus(29, DateTimeUnit.DAY)
            SearchFilter.ThisYear -> LocalDate(today.year, 1, 1)
            SearchFilter.Days -> days?.start
            else -> null
        }
        val until = if (SearchFilter.Days in selected) days?.endInclusive?.plus(1, DateTimeUnit.DAY) else null
        return MessageFilter(
            kinds = selected.mapNotNull { it.kind },
            fromMe = when {
                SearchFilter.FromMe in selected -> true
                SearchFilter.FromOthers in selected -> false
                else -> null
            },
            network = network,
            chatKind = chatKind,
            sinceMs = since?.start(),
            untilMs = until?.start(),
        )
    }
}

/** The filters to pick from: Email only for those who have an email account. */
@Composable
private fun offeredSearchFilters(): List<SearchFilter> {
    val state by LocalApp.current.core.state.collectAsStateWithLifecycle()
    val email = (state as? CoreState.Running)?.accounts.orEmpty().any { it.network == NetworkKind.EMAIL }
    return if (email) SearchFilter.entries else SearchFilter.entries - SearchFilter.Email
}

/** The phone's search filters: chips under the search box, as in the Chats list. */
@Composable
fun SearchFilterRow(filters: SearchFilters, onChange: (SearchFilters) -> Unit, modifier: Modifier = Modifier) {
    val selected = filters.selected
    val available = offeredSearchFilters().filter { it !in selected && selected.none { s -> s.excludes(it) } }
    var picking by remember { mutableStateOf(false) }
    val rowState = rememberLazyListState()
    // Selected filters move to the front: show them (and the clear button).
    LaunchedEffect(selected) { rowState.animateScrollToItem(0) }
    LazyRow(
        state = rowState,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 4.dp),
        modifier = modifier,
    ) {
        if (selected.isNotEmpty()) {
            item(key = "clear") {
                FilledTonalIconButton(
                    onClick = { onChange(SearchFilters()) },
                    modifier = Modifier.size(32.dp).animateItem(),
                ) {
                    Icon(Icons.Default.Close, stringResource(Res.string.filter_clear), Modifier.size(18.dp))
                }
            }
        }
        items(selected + available, key = { it.name }) { filter ->
            FilterChip(
                selected = filter in selected,
                onClick = {
                    if (filter == SearchFilter.Days && filter !in selected) picking = true else onChange(filters.toggle(filter))
                },
                leadingIcon = networkIcon(filter),
                label = { Text(filterLabel(filter, filters.days)) },
                modifier = Modifier.animateItem(),
            )
        }
    }
    if (picking) PickDays(filters.days, { onChange(filters.onDays(it)) }, { picking = false })
}

/** The desktop's search filters: a menu behind a [FilterButton], where they tick on and off. */
@Composable
fun SearchFilterMenu(filters: SearchFilters, onChange: (SearchFilters) -> Unit, modifier: Modifier = Modifier) {
    val selected = filters.selected
    val offered = offeredSearchFilters()
    var open by remember { mutableStateOf(false) }
    var picking by remember { mutableStateOf(false) }
    Box(modifier) {
        FilterButton(active = selected.map { filterLabel(it, filters.days) }, onClick = { open = true })
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            val tick: @Composable (Boolean) -> Unit = { on ->
                if (on) Icon(Icons.Default.Check, null) else Spacer(Modifier.size(24.dp))
            }
            DropdownMenuItem(
                text = { Text(stringResource(Res.string.search_filter_all)) },
                leadingIcon = { tick(selected.isEmpty()) },
                onClick = {
                    open = false
                    onChange(SearchFilters())
                },
            )
            offered.groupBy { it.group }.forEach { (group, entries) ->
                HorizontalDivider()
                entries.forEach { filter ->
                    val on = filter in selected
                    DropdownMenuItem(
                        text = { Text(filterLabel(filter, filters.days)) },
                        leadingIcon = { tick(on) },
                        trailingIcon = networkIcon(filter),
                        // Filters that can't go with one already on wait; dates take turns.
                        enabled = on || group == SearchFilter.Group.Date || selected.none { it.excludes(filter) },
                        onClick = {
                            if (filter == SearchFilter.Days && !on) {
                                open = false
                                picking = true
                            } else {
                                onChange(filters.toggle(filter))
                            }
                        },
                    )
                }
            }
        }
    }
    if (picking) PickDays(filters.days, { onChange(filters.onDays(it)) }, { picking = false })
}

private fun networkIcon(filter: SearchFilter): (@Composable () -> Unit)? = when (filter) {
    SearchFilter.Matrix -> { { NetworkBadge(NetworkKind.MATRIX, Modifier.size(18.dp)) } }
    SearchFilter.WhatsApp -> { { NetworkBadge(NetworkKind.WHATS_APP, Modifier.size(18.dp)) } }
    SearchFilter.Email -> { { NetworkBadge(NetworkKind.EMAIL, Modifier.size(18.dp)) } }
    else -> null
}

@OptIn(ExperimentalTime::class)
@Composable
private fun filterLabel(filter: SearchFilter, days: ClosedRange<LocalDate>?): String = when (filter) {
    SearchFilter.Photos -> stringResource(Res.string.search_filter_photos)
    SearchFilter.Videos -> stringResource(Res.string.search_filter_videos)
    SearchFilter.Gifs -> stringResource(Res.string.search_filter_gifs)
    SearchFilter.Documents -> stringResource(Res.string.search_filter_documents)
    SearchFilter.Audio -> stringResource(Res.string.media_audio)
    SearchFilter.Links -> stringResource(Res.string.search_filter_links)
    SearchFilter.Polls -> stringResource(Res.string.search_filter_polls)
    SearchFilter.Locations -> stringResource(Res.string.search_filter_locations)
    SearchFilter.Contacts -> stringResource(Res.string.search_filter_contacts)
    SearchFilter.Events -> stringResource(Res.string.search_filter_events)
    SearchFilter.Today -> stringResource(Res.string.search_filter_today)
    SearchFilter.LastWeek -> stringResource(Res.string.search_filter_week)
    SearchFilter.LastMonth -> stringResource(Res.string.search_filter_month)
    SearchFilter.ThisYear -> stringResource(Res.string.search_filter_year)
    SearchFilter.Days -> if (days == null) {
        stringResource(Res.string.search_filter_days)
    } else {
        val zone = TimeZone.currentSystemDefault()
        listOf(days.start, days.endInclusive).distinct()
            .joinToString(" – ") { localShortDateText(it.atStartOfDayIn(zone).toEpochMilliseconds()) }
    }
    SearchFilter.FromMe -> stringResource(Res.string.search_filter_from_me)
    SearchFilter.FromOthers -> stringResource(Res.string.search_filter_from_others)
    SearchFilter.People -> stringResource(Res.string.filter_people)
    SearchFilter.Rooms -> stringResource(Res.string.filter_rooms)
    SearchFilter.Matrix -> networkName(NetworkKind.MATRIX)
    SearchFilter.WhatsApp -> networkName(NetworkKind.WHATS_APP)
    SearchFilter.Email -> networkName(NetworkKind.EMAIL)
}

/** Picks the first and last day to search, up to today. One day alone is both. */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalTime::class)
@Composable
private fun PickDays(
    initial: ClosedRange<LocalDate>?,
    onPicked: (ClosedRange<LocalDate>) -> Unit,
    onDismiss: () -> Unit,
) {
    // The date picker counts in UTC days.
    fun LocalDate.utc() = atStartOfDayIn(TimeZone.UTC).toEpochMilliseconds()
    fun Long.day() = Instant.fromEpochMilliseconds(this).toLocalDateTime(TimeZone.UTC).date
    val today = remember { Clock.System.todayIn(TimeZone.currentSystemDefault()) }
    val state = rememberDateRangePickerState(
        initialSelectedStartDateMillis = initial?.start?.utc(),
        initialSelectedEndDateMillis = initial?.endInclusive?.utc(),
        initialDisplayedMonthMillis = (initial?.start ?: today).utc(),
        yearRange = 2009..today.year,
        selectableDates = object : SelectableDates {
            override fun isSelectableDate(utcTimeMillis: Long) = utcTimeMillis <= today.utc()
            override fun isSelectableYear(year: Int) = year <= today.year
        },
    )
    DatePickerDialog(
        onDismissRequest = onDismiss,
        confirmButton = {
            val start = state.selectedStartDateMillis
            TextButton(
                enabled = start != null,
                onClick = {
                    if (start != null) onPicked(start.day()..(state.selectedEndDateMillis ?: start).day())
                    onDismiss()
                },
            ) { Text(stringResource(Res.string.poll_set)) }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(Res.string.action_cancel)) } },
    ) {
        // Placed as in the picker for one day.
        DateRangePicker(
            state = state,
            title = {
                DateRangePickerDefaults.DateRangePickerTitle(
                    state.displayMode,
                    Modifier.padding(start = 24.dp, end = 12.dp, top = 16.dp),
                )
            },
            headline = {
                DateRangePickerDefaults.DateRangePickerHeadline(
                    selectedStartDateMillis = state.selectedStartDateMillis,
                    selectedEndDateMillis = state.selectedEndDateMillis,
                    displayMode = state.displayMode,
                    dateFormatter = remember { DatePickerDefaults.dateFormatter() },
                    modifier = Modifier.padding(start = 24.dp, end = 12.dp, bottom = 12.dp),
                )
            },
            modifier = Modifier.weight(1f),
        )
    }
}
