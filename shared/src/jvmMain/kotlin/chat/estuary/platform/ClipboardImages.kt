package chat.estuary.platform

import androidx.compose.ui.graphics.toAwtImage
import androidx.compose.ui.graphics.toComposeImageBitmap
import org.jetbrains.skia.Image
import java.awt.datatransfer.Clipboard
import java.awt.datatransfer.DataFlavor
import java.awt.datatransfer.Transferable
import java.awt.datatransfer.UnsupportedFlavorException
import java.io.File
import javax.imageio.ImageIO

/** The picture in [file] for the clipboard, read now: the file may be gone when it's pasted. */
internal fun imageClipboardContents(file: File): Transferable {
    // Compose's plain ARGB copy. The one skiko makes of a Skia bitmap can't be written as a PNG by
    // ImageIO, which is how the system's clipboard hands it to other programs.
    val image = Image.makeFromEncoded(file.readBytes()).use { it.toComposeImageBitmap().toAwtImage() }
    return object : Transferable {
        override fun getTransferDataFlavors() = arrayOf(DataFlavor.imageFlavor)
        override fun isDataFlavorSupported(flavor: DataFlavor) = flavor == DataFlavor.imageFlavor
        override fun getTransferData(flavor: DataFlavor): Any {
            if (!isDataFlavorSupported(flavor)) throw UnsupportedFlavorException(flavor)
            return image
        }
    }
}

/** Text copied by Office and similar apps can include an image. Paste it as text. */
internal fun Clipboard.holdsOnlyPicture(): Boolean =
    isDataFlavorAvailable(DataFlavor.imageFlavor) && !isDataFlavorAvailable(DataFlavor.stringFlavor)

internal fun Clipboard.writeClipboardImage(file: File) {
    val image = getData(DataFlavor.imageFlavor) as java.awt.Image
    check(ImageIO.write(image.toBufferedImage(), "png", file))
}
