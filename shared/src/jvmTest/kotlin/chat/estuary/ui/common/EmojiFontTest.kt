package chat.estuary.ui.common

import androidx.compose.material3.Text
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.ImageComposeScene
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.sp
import chat.estuary.platform.systemEmojiFont
import org.jetbrains.skia.Bitmap
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeNotNull
import org.junit.Assume.assumeTrue
import org.junit.Test

@OptIn(ExperimentalComposeUiApi::class)
class EmojiFontTest {

    private fun emojiIn(text: String): List<String> =
        AnnotatedString(text).withEmojiFont(FontFamily.Serif).spanStyles.map { text.substring(it.start, it.end) }

    @Test
    fun onlyEmojiGetTheFont() {
        assertEquals(listOf("😀😂", "🤣"), emojiIn("Hi 😀😂 there 🤣!"))
        // Whole characters: tones, families, flags, keycaps, hearts, tag flags.
        listOf("👍🏽", "☝🏽", "👨‍👩‍👧", "🏃🏽‍♀️", "🇮🇳", "1️⃣", "❤️", "🏴󠁧󠁢󠁳󠁣󠁴󠁿").forEach {
            assertEquals(listOf(it), emojiIn("a $it b"))
        }
        val plain = AnnotatedString("Room #1 → 漢字 ✔ © 2026 ❤︎ 😀︎")
        assertSame(plain, plain.withEmojiFont(FontFamily.Serif))
        val emoji = AnnotatedString("😀")
        assertSame(emoji, emoji.withEmojiFont(null))
    }

    /** Text in the system's font, as it has outlines of older emoji itself on many Linux systems. */
    @Test
    fun olderEmojiAreInColourOnLinux() {
        val font = systemEmojiFont
        assumeNotNull(font)
        // One that DejaVu Sans doesn't have: in colour if the system has a colour emoji font at all.
        assumeTrue(coloured(AnnotatedString("🤣"), font))
        listOf("😀", "😂", "😍", "❤️").forEach { emoji ->
            assertTrue(emoji, coloured(AnnotatedString(emoji), font))
            assertTrue("$emoji in a message", coloured(AnnotatedString("Hi $emoji").withEmojiFont(font), FontFamily.Default))
        }
    }

    /** Whether [text], written in white, has any colour. */
    private fun coloured(text: AnnotatedString, family: FontFamily?): Boolean {
        val scene = ImageComposeScene(200, 80, Density(1f)) {
            Text(text, style = TextStyle(fontSize = 32.sp, color = Color.White, fontFamily = family))
        }
        try {
            val bitmap = Bitmap.makeFromImage(scene.render())
            return (0 until 80).any { y ->
                (0 until 200).any { x ->
                    val color = bitmap.getColor(x, y)
                    val parts = listOf(color shr 16 and 0xFF, color shr 8 and 0xFF, color and 0xFF)
                    parts.max() - parts.min() > 60
                }
            }
        } finally {
            scene.close()
        }
    }
}
