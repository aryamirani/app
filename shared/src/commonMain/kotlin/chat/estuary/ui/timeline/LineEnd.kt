package chat.estuary.ui.timeline

import androidx.compose.runtime.Composable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import kotlin.math.ceil
import kotlin.math.roundToInt

/** A small sign for the end of the text of the message around it (null: none). */
internal val LocalLineEndSign = compositionLocalOf<(@Composable () -> Unit)?> { null }

/**
 * [body] with [sign] at the end of its last line: in the room left there, or in more of the
 * message's width. Only when that line is full does the sign get one of its own. [text]: the
 * latest layout of the body's text, if it has one.
 */
@Composable
internal fun WithLineEnd(sign: @Composable () -> Unit, text: () -> TextLayoutResult?, body: @Composable () -> Unit) {
    Layout(
        contents = listOf(body, sign),
    ) { (bodies, signs), constraints ->
        val loose = constraints.copy(minWidth = 0, minHeight = 0)
        val shown = bodies.map { it.measure(loose) }
        val mark = signs.first().measure(loose)
        val width = shown.maxOfOrNull { it.width } ?: 0
        val height = shown.maxOfOrNull { it.height } ?: 0
        // Read after the text was measured, so it's this layout and not the one before.
        val lines = text()
        val line = lines?.let {
            // Something is below a text that's cut short, or taller than what shows of it.
            if (it.size.height == height && it.lineCount > 0) lastLine(it, width, layoutDirection) else null
        }
        val spot = lineEndSpot(
            width = width,
            height = height,
            line = line,
            hasMore = lines != null && line == null,
            sign = mark.width + SIGN_GAP.roundToPx(),
            signHeight = mark.height,
            maxWidth = constraints.maxWidth,
        )
        layout(spot.width, spot.height) {
            shown.forEach { it.placeRelative(0, 0) }
            mark.placeRelative(spot.width - mark.width, spot.y)
        }
    }
}

private val SIGN_GAP = 4.dp

/** Where a text's last line ends, from the side it starts at, and what it takes of the height. */
internal data class LastLine(val end: Int, val top: Int, val bottom: Int)

private fun lastLine(text: TextLayoutResult, width: Int, direction: LayoutDirection): LastLine {
    val last = text.lineCount - 1
    // A line written the other way ends at the far side, which leaves no room there.
    val end = if (direction == LayoutDirection.Ltr) text.getLineRight(last) else width - text.getLineLeft(last)
    return LastLine(ceil(end).toInt(), text.getLineTop(last).roundToInt(), text.getLineBottom(last).roundToInt())
}

internal data class LineEndSpot(val width: Int, val height: Int, val y: Int)

/**
 * How large a message's body of [width] and [height] gets with a sign ([sign] wide with its gap,
 * [signHeight] high) at its end, and how far down that goes. [line]: the last line; null: something
 * without lines, or a text with [hasMore] below it ("Read more", which leaves room beside it).
 */
internal fun lineEndSpot(
    width: Int,
    height: Int,
    line: LastLine?,
    hasMore: Boolean,
    sign: Int,
    signHeight: Int,
    maxWidth: Int,
): LineEndSpot {
    val end = line?.end ?: if (hasMore) 0 else width
    if (end + sign > maxWidth) return LineEndSpot(maxOf(width, minOf(sign, maxWidth)), height + signHeight, height)
    val middle = if (line != null) (line.top + line.bottom - signHeight) / 2 else height - signHeight
    val tall = maxOf(height, signHeight)
    return LineEndSpot(maxOf(width, end + sign), tall, middle.coerceIn(0, tall - signHeight))
}
