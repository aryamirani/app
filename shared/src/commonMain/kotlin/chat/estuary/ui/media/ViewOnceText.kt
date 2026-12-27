package chat.estuary.ui.media

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Canvas
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.drawscope.CanvasDrawScope
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.sp

/** WhatsApp's view-once format takes media. Render the text into a single readable photo. */
internal fun viewOnceTextImage(text: String, measurer: TextMeasurer): ImageBitmap? {
    val width = 768
    val padding = 36
    val density = Density(1f)
    val layout = measurer.measure(
        text,
        style = TextStyle(fontSize = 36.sp, lineHeight = 48.sp),
        constraints = Constraints(maxWidth = width - 2 * padding),
        density = density,
        maxLines = 24,
        skipCache = true,
    )
    if (layout.hasVisualOverflow) return null
    val height = layout.size.height + 2 * padding
    val bitmap = ImageBitmap(width, height)
    CanvasDrawScope().draw(density, LayoutDirection.Ltr, Canvas(bitmap), Size(width.toFloat(), height.toFloat())) {
        drawRect(Color.White)
        drawText(layout, color = Color.Black, topLeft = Offset(padding.toFloat(), padding.toFloat()))
    }
    return bitmap
}
