package chat.estuary.media

import androidx.compose.ui.graphics.toComposeImageBitmap
import chat.estuary.core.MediaKind
import kotlinx.coroutines.runBlocking
import org.jetbrains.skia.Bitmap
import org.jetbrains.skia.Color
import org.jetbrains.skia.EncodedImageFormat
import org.jetbrains.skia.Image
import org.jetbrains.skia.Paint
import org.jetbrains.skia.Rect
import org.jetbrains.skia.Surface
import org.junit.Assert.assertEquals
import org.junit.Test
import java.nio.file.Files

class DesktopMediaToolsTest {

    @Test
    fun squarePictureIsACentredSquareJpeg() = runBlocking {
        val dir = Files.createTempDirectory("estuary-media").toFile()
        try {
            val surface = Surface.makeRasterN32Premul(900, 600)
            surface.canvas.clear(Color.RED)
            val png = dir.resolve("wide.png").apply { writeBytes(surface.makeImageSnapshot().encodeToData(EncodedImageFormat.PNG)!!.bytes) }
            val out = DesktopMediaTools(dir.resolve("outgoing")).squarePicture(png.toURI().toString())
            val image = Image.makeFromEncoded(java.io.File(out).readBytes())
            assertEquals(600 to 600, image.width to image.height)
            assertEquals(listOf(0xFF.toByte(), 0xD8.toByte()), java.io.File(out).readBytes().take(2))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun aVideoIsSentWithItsPictureSizeAndLength() = runBlocking {
        val dir = Files.createTempDirectory("estuary-media").toFile()
        try {
            val video = dir.resolve("clip.mp4").apply { writeText("video") }
            val still = Surface.makeRasterN32Premul(640, 1280).run {
                canvas.clear(Color.RED)
                VideoStill(makeImageSnapshot().toComposeImageBitmap(), 720, 1440, 3_000)
            }
            val upload = DesktopMediaTools(dir.resolve("outgoing")) { still }.prepare(video.toURI().toString(), "hi", false, null, null)
            assertEquals(MediaKind.VIDEO, upload.kind)
            assertEquals(listOf(720u, 1440u, 160u, 320u), listOf(upload.width, upload.height, upload.thumbnailWidth, upload.thumbnailHeight))
            assertEquals(3_000uL, upload.durationMs)
            assertEquals(160, Image.makeFromEncoded(java.io.File(upload.thumbnailPath!!).readBytes()).width)

            // Without a player that opens it, it still goes.
            val plain = DesktopMediaTools(dir.resolve("outgoing")).prepare(video.toURI().toString(), null, false, null, null)
            assertEquals(MediaKind.VIDEO, plain.kind)
            assertEquals(null, plain.thumbnailPath)
        } finally {
            dir.deleteRecursively()
        }
    }

    /** Skia turns a photo the way its camera was held (EXIF) as it decodes: turned once, not again. */
    @Test
    fun aPhotoIsSentTheWayTheCameraWasHeld() = runBlocking {
        val dir = Files.createTempDirectory("estuary-media").toFile()
        try {
            // Red on the left, blue on the right.
            val surface = Surface.makeRasterN32Premul(80, 40)
            surface.canvas.clear(Color.BLUE)
            surface.canvas.drawRect(Rect(0f, 0f, 40f, 40f), Paint().apply { color = Color.RED })
            val jpeg = surface.makeImageSnapshot().encodeToData(EncodedImageFormat.JPEG, 100)!!.bytes
            // By orientation: the size, and whether red comes first (at the left or the top).
            val upright = mapOf(1 to (80 to 40), 3 to (80 to 40), 6 to (40 to 80), 8 to (40 to 80))
            for ((orientation, size) in upright) {
                val photo = dir.resolve("photo$orientation.jpg").apply { writeBytes(withOrientation(jpeg, orientation)) }
                val upload = DesktopMediaTools(dir.resolve("outgoing")).prepare(photo.toURI().toString(), null, false, null, null)
                val sent = Image.makeFromEncoded(java.io.File(upload.path).readBytes())
                assertEquals("orientation $orientation", size, sent.width to sent.height)
                val first = Bitmap.makeFromImage(sent).getColor(10, 10)
                assertEquals("orientation $orientation", orientation in listOf(1, 6), Color.getR(first) > Color.getB(first))
            }
        } finally {
            dir.deleteRecursively()
        }
    }
}

/** [jpeg] with an EXIF block saying how the camera was held. */
internal fun withOrientation(jpeg: ByteArray, orientation: Int): ByteArray {
    val exif = "Exif".toByteArray() + byteArrayOf(0, 0) +
        "MM".toByteArray() + byteArrayOf(0, 42, 0, 0, 0, 8, 0, 1) +
        byteArrayOf(0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, orientation.toByte(), 0, 0) + ByteArray(4)
    val length = exif.size + 2
    val marker = byteArrayOf(0xFF.toByte(), 0xE1.toByte(), (length shr 8).toByte(), length.toByte())
    return jpeg.copyOfRange(0, 2) + marker + exif + jpeg.copyOfRange(2, jpeg.size)
}
