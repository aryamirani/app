package chat.estuary.ui.timeline

import org.junit.Assert.assertEquals
import org.junit.Test

/** Where the sign at the end of a message's text goes. */
class LineEndTest {
    private fun spot(width: Int, height: Int, line: LastLine?, hasMore: Boolean = false) =
        lineEndSpot(width, height, line, hasMore, sign = 20, signHeight = 16, maxWidth = 300)

    @Test
    fun aShortTextMakesRoomBesideIt() {
        assertEquals(LineEndSpot(width = 120, height = 24, y = 4), spot(100, 24, LastLine(end = 100, top = 0, bottom = 24)))
    }

    @Test
    fun aShortLastLineHasRoomAlready() {
        assertEquals(LineEndSpot(width = 300, height = 48, y = 28), spot(300, 48, LastLine(end = 80, top = 24, bottom = 48)))
    }

    @Test
    fun aFullLastLineLeavesTheSignItsOwn() {
        assertEquals(LineEndSpot(width = 300, height = 64, y = 48), spot(300, 48, LastLine(end = 290, top = 24, bottom = 48)))
    }

    @Test
    fun besideReadMoreAndBesideLargeEmoji() {
        assertEquals(LineEndSpot(width = 300, height = 460, y = 444), spot(300, 460, line = null, hasMore = true))
        assertEquals(LineEndSpot(width = 80, height = 50, y = 34), spot(60, 50, line = null))
    }
}
