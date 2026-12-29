package chat.estuary.ui.search

import chat.estuary.core.ChatKind
import chat.estuary.core.MessageFilter
import chat.estuary.core.MessageKind
import chat.estuary.core.NetworkKind
import kotlinx.datetime.LocalDate
import kotlinx.datetime.TimeZone
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SearchFiltersTest {
    private val today = LocalDate(2026, 3, 10)

    private fun of(vararg filters: SearchFilter) = filters.fold(SearchFilters()) { all, f -> all.toggle(f) }

    private fun SearchFilters.core() = toMessageFilter(today, TimeZone.UTC)

    private fun ms(day: LocalDate) = (day.toEpochDays() * 86_400_000).toULong()

    @Test
    fun kindsAddUp() {
        val filters = of(SearchFilter.Photos, SearchFilter.Videos, SearchFilter.Photos, SearchFilter.Documents)
        assertEquals(listOf(MessageKind.VIDEO, MessageKind.DOCUMENT), filters.core().kinds)
    }

    @Test
    fun oneOfEachOtherGroup() {
        assertEquals(listOf(SearchFilter.LastWeek), of(SearchFilter.Today, SearchFilter.LastWeek).selected)
        assertTrue(SearchFilter.People.excludes(SearchFilter.Rooms))
        assertTrue(SearchFilter.Events.excludes(SearchFilter.Matrix))
        assertFalse(SearchFilter.Photos.excludes(SearchFilter.Links))
        val filter = of(SearchFilter.FromMe, SearchFilter.Rooms, SearchFilter.WhatsApp).core()
        assertEquals(
            MessageFilter(fromMe = true, chatKind = ChatKind.GROUPS, network = NetworkKind.WHATS_APP),
            filter,
        )
        assertEquals(MessageFilter(), SearchFilters().core())
        assertEquals(NetworkKind.EMAIL, of(SearchFilter.WhatsApp, SearchFilter.Email).network)
        assertTrue(SearchFilter.Events.excludes(SearchFilter.Email) && SearchFilter.Email.excludes(SearchFilter.Events))
        assertFalse(SearchFilter.Events.excludes(SearchFilter.WhatsApp))
    }

    @Test
    fun datesCoverWholeDays() {
        assertEquals(ms(today), of(SearchFilter.Today).core().sinceMs)
        assertEquals(ms(LocalDate(2026, 3, 4)), of(SearchFilter.LastWeek).core().sinceMs)
        assertEquals(ms(LocalDate(2026, 2, 9)), of(SearchFilter.LastMonth).core().sinceMs)
        assertEquals(ms(LocalDate(2026, 1, 1)), of(SearchFilter.ThisYear).core().sinceMs)

        val days = of(SearchFilter.Today, SearchFilter.Links).onDays(LocalDate(2026, 2, 27)..LocalDate(2026, 2, 28))
        assertEquals(listOf(SearchFilter.Links, SearchFilter.Days), days.selected)
        assertEquals(ms(LocalDate(2026, 2, 27)), days.core().sinceMs)
        assertEquals(ms(LocalDate(2026, 3, 1)), days.core().untilMs)
        // Another filter keeps the days; another date takes their place.
        assertEquals(days.days, days.toggle(SearchFilter.Photos).days)
        assertNull(days.toggle(SearchFilter.Today).days)
        assertNull(days.toggle(SearchFilter.Today).core().untilMs)
    }

    @Test
    fun chatsAreListedOnlyForFiltersTheyHave() {
        assertFalse(of(SearchFilter.People, SearchFilter.Matrix).messagesOnly)
        assertTrue(of(SearchFilter.People, SearchFilter.Photos).messagesOnly)
        assertTrue(of(SearchFilter.Today).messagesOnly)
    }
}
