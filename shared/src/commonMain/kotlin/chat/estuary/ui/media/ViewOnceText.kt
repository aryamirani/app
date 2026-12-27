package chat.estuary.ui.media

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Canvas
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.drawscope.CanvasDrawScope
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.sp
import chat.estuary.core.ChatTimeline
import chat.estuary.core.MediaUpload
import chat.estuary.media.MediaTools
import chat.estuary.scheduled.ScheduledMessage
import chat.estuary.ui.timeline.ReplyTarget
import chat.estuary.ui.timeline.replying

/**
 * [text] as a photo that opens once, ready to send (WhatsApp's view once takes only media): `null`
 * if it doesn't fit in one ([fitsViewOnce]). [discard] removes its files once it's sent.
 */
internal suspend fun MediaTools.viewOnceText(text: String, reply: ReplyTarget?): MediaUpload? {
    val image = viewOnceTextImage(text, textMeasurer) ?: return null
    return prepare("view-once-text.jpg", null, true, image, null).copy(viewOnce = true).replying(reply)
}

/** Whether [text] fits in one photo ([viewOnceText]). */
internal fun MediaTools.fitsViewOnce(text: String): Boolean = viewOnceLayout(text, textMeasurer) != null

/** Sends [message], due now, in [timeline] as a photo that opens once. */
suspend fun MediaTools.sendViewOnce(timeline: ChatTimeline, message: ScheduledMessage) {
    val upload = checkNotNull(viewOnceText(message.text.body, message.replyTo?.let { ReplyTarget(it) })) { "too long for one photo" }
    try {
        timeline.sendMedia(upload)
    } finally {
        discard(upload)
    }
}

/** Removes the files of [upload]. */
internal fun MediaTools.discard(upload: MediaUpload) {
    discard(upload.path)
    upload.thumbnailPath?.let { discard(it) }
}

/** [text] in black on white, large enough to read on a phone; `null` if it's too long. */
internal fun viewOnceTextImage(text: String, measurer: TextMeasurer): ImageBitmap? {
    val layout = viewOnceLayout(text, measurer) ?: return null
    val height = layout.size.height + 2 * PADDING
    val bitmap = ImageBitmap(WIDTH, height)
    CanvasDrawScope().draw(onePixel, LayoutDirection.Ltr, Canvas(bitmap), Size(WIDTH.toFloat(), height.toFloat())) {
        drawRect(Color.White)
        drawText(layout, color = Color.Black, topLeft = Offset(PADDING.toFloat(), PADDING.toFloat()))
    }
    return bitmap
}

private fun viewOnceLayout(text: String, measurer: TextMeasurer): TextLayoutResult? = measurer.measure(
    text,
    style = TextStyle(fontSize = 36.sp, lineHeight = 48.sp, textDirection = TextDirection.Content),
    // As wide as the photo, so that text from right to left starts at its right edge.
    constraints = Constraints.fixedWidth(WIDTH - 2 * PADDING),
    density = onePixel,
    maxLines = 24,
    skipCache = true,
).takeIf { !it.hasVisualOverflow }

private const val WIDTH = 768
private const val PADDING = 36
private val onePixel = Density(1f)
