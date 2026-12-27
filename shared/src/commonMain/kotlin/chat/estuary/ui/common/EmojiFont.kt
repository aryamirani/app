package chat.estuary.ui.common

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontFamily

/**
 * Runs of emoji: pictographs, and older characters shown as emoji (with U+FE0F, a keycap or a skin
 * tone), each with its tones, joined parts and tags. Characters asked for as text (U+FE0E), and
 * plain ones like → and ✔, are left out.
 */
private val EMOJI = Regex(
    """(?:(?:[\x{1F000}-\x{1FAFF}](?!\x{FE0E})|[\x{A9}\x{AE}\x{203C}-\x{3299}0-9#*]\x{FE0F}\x{20E3}?""" +
        """|[\x{2190}-\x{2BFF}](?=[\x{1F3FB}-\x{1F3FF}]))(?:[\x{FE0F}\x{E0020}-\x{E007F}]|\x{200D}\S)*)+""",
)

/** The text with its emoji in [font]; as it is without one. */
fun AnnotatedString.withEmojiFont(font: FontFamily?): AnnotatedString {
    if (font == null) return this
    val runs = EMOJI.findAll(text).map { it.range }.toList()
    if (runs.isEmpty()) return this
    return AnnotatedString.Builder(this).apply {
        runs.forEach { addStyle(SpanStyle(fontFamily = font), it.first, it.last + 1) }
    }.toAnnotatedString()
}
