package chat.estuary.ui.media

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toPixelMap
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.font.createFontFamilyResolver
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.LayoutDirection
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ViewOnceTextTest {
    private val measurer = TextMeasurer(createFontFamilyResolver(), Density(1f), LayoutDirection.Ltr)

    @Test
    fun rendersMultilineTextAgainstAnOpaqueBackground() {
        val singleLine = checkNotNull(viewOnceTextImage("Hello Zoë", measurer))
        val picture = checkNotNull(viewOnceTextImage("Hello Zoë\nمرحبا", measurer))
        assertEquals(768, picture.width)
        assertTrue(picture.height > singleLine.height)
        val pixels = picture.toPixelMap()
        assertEquals(Color.White, pixels[0, 0])
        assertTrue((0 until picture.height).any { y ->
            (0 until picture.width).any { x -> pixels[x, y].red < 0.25f }
        })
    }

    @Test
    fun rejectsTextThatWouldBeClipped() {
        assertNull(viewOnceTextImage("Another line\n".repeat(25), measurer))
    }
}
