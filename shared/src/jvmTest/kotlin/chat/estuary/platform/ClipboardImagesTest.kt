package chat.estuary.platform

import chat.estuary.media.withOrientation
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.jetbrains.skia.Color
import org.jetbrains.skia.EncodedImageFormat
import org.jetbrains.skia.Paint
import org.jetbrains.skia.Rect
import org.jetbrains.skia.Surface
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.awt.datatransfer.Clipboard
import java.awt.datatransfer.DataFlavor
import java.awt.datatransfer.StringSelection
import java.awt.datatransfer.Transferable
import java.awt.image.BufferedImage
import java.io.File
import java.util.concurrent.TimeUnit
import javax.imageio.ImageIO

class ClipboardImagesTest {
    @get:Rule
    val folder = TemporaryFolder()

    /** Red on the left, blue on the right (or see-through, where [seeThrough]). */
    private fun picture(format: EncodedImageFormat, seeThrough: Boolean = false): ByteArray {
        val surface = Surface.makeRasterN32Premul(80, 40)
        surface.canvas.clear(Color.TRANSPARENT)
        surface.canvas.drawRect(Rect(0f, 0f, 40f, 40f), Paint().apply { color = Color.RED })
        if (!seeThrough) surface.canvas.drawRect(Rect(40f, 0f, 80f, 40f), Paint().apply { color = Color.BLUE })
        return surface.makeImageSnapshot().encodeToData(format, 100)!!.bytes
    }

    private fun file(bytes: ByteArray): File = folder.newFile().apply { writeBytes(bytes) }

    private fun assertRed(argb: Int) =
        assertTrue(Integer.toHexString(argb), argb ushr 24 == 255 && (argb shr 16 and 255) > 200 && (argb and 255) < 60)

    private fun assertBlue(argb: Int) =
        assertTrue(Integer.toHexString(argb), argb ushr 24 == 255 && (argb and 255) > 200 && (argb shr 16 and 255) < 60)

    @Test
    fun aCopiedPicturePastesBackAsItWas() {
        val clipboard = Clipboard("test")
        clipboard.setContents(imageClipboardContents(file(picture(EncodedImageFormat.PNG, seeThrough = true))), null)
        assertTrue(clipboard.holdsOnlyPicture())

        val pasted = folder.newFile("pasted.png")
        clipboard.writeClipboardImage(pasted)
        val image = ImageIO.read(pasted)
        assertEquals(80 to 40, image.width to image.height)
        assertRed(image.getRGB(10, 20))
        assertEquals("stays see-through", 0, image.getRGB(70, 20) ushr 24)
    }

    @Test
    fun aPhotoIsCopiedTheWayTheCameraWasHeld() {
        val photo = file(withOrientation(picture(EncodedImageFormat.JPEG), orientation = 6))
        val image = imageClipboardContents(photo).getTransferData(DataFlavor.imageFlavor) as BufferedImage
        assertEquals(40 to 80, image.width to image.height)
        assertRed(image.getRGB(20, 10))
        assertBlue(image.getRGB(20, 70))
    }

    @Test
    fun aPictureBesideTextPastesAsText() {
        val image = imageClipboardContents(file(picture(EncodedImageFormat.PNG)))
        val both = object : Transferable {
            override fun getTransferDataFlavors() = arrayOf(DataFlavor.imageFlavor, DataFlavor.stringFlavor)
            override fun isDataFlavorSupported(flavor: DataFlavor) = flavor in transferDataFlavors
            override fun getTransferData(flavor: DataFlavor): Any =
                if (flavor == DataFlavor.stringFlavor) "text" else image.getTransferData(flavor)
        }
        val clipboard = Clipboard("test")
        clipboard.setContents(both, null)
        assertFalse(clipboard.holdsOnlyPicture())
        clipboard.setContents(StringSelection("text"), null)
        assertFalse(clipboard.holdsOnlyPicture())
    }

    /**
     * Another program reads the picture off the system's clipboard. It replaces what the clipboard
     * holds, so only when asked for: `ESTUARY_CLIPBOARD_CHECK=1` (Linux with xclip; best on an X
     * server of its own).
     */
    @Test
    fun anotherProgramCanPasteIt() = runBlocking {
        assumeTrue(System.getenv("ESTUARY_CLIPBOARD_CHECK") == "1")
        val platform = DesktopPlatform(CoroutineScope(Dispatchers.Default), folder.newFolder(), folder.newFolder())
        val photo = file(withOrientation(picture(EncodedImageFormat.JPEG), orientation = 6))
        assertTrue(platform.copyImage(photo.path, "image/jpeg"))

        val pasted = folder.newFile("pasted.png")
        val xclip = ProcessBuilder("xclip", "-selection", "clipboard", "-t", "image/png", "-o").redirectOutput(pasted).start()
        assertTrue("xclip timed out", xclip.waitFor(10, TimeUnit.SECONDS))
        assertEquals(0, xclip.exitValue())
        val image = ImageIO.read(pasted)
        assertEquals(40 to 80, image.width to image.height)
        assertRed(image.getRGB(20, 10))
        assertBlue(image.getRGB(20, 70))

        // Into Estuary's own composer (Ctrl+V).
        assertTrue(platform.clipboardHasFiles())
        assertEquals(1, platform.clipboardFiles().size)

        // A file that isn't a picture says so, and leaves the clipboard alone.
        assertFalse(platform.copyImage(file("not a picture".toByteArray()).path, "image/png"))
        assertTrue(platform.clipboardHasFiles())
    }
}
