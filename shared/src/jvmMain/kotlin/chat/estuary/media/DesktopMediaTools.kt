package chat.estuary.media

import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asSkiaBitmap
import androidx.compose.ui.graphics.toComposeImageBitmap
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.font.createFontFamilyResolver
import androidx.compose.ui.text.intl.LocaleList
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.LayoutDirection
import chat.estuary.core.MediaKind
import chat.estuary.core.MediaUpload
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.jetbrains.skia.Codec
import org.jetbrains.skia.Data
import org.jetbrains.skia.EncodedImageFormat
import org.jetbrains.skia.Image
import org.jetbrains.skia.Rect
import org.jetbrains.skia.Surface
import java.io.File
import java.net.URI
import java.net.URLConnection
import java.nio.file.Files
import java.util.Locale
import kotlin.math.roundToInt
import kotlin.math.min

/** [MediaTools] on the desktop: Skia (part of Compose) decodes, crops, scales and encodes. */
class DesktopMediaTools(
    private val outgoing: File,
    /** A video's first picture and what's known of it, from the system's player; null if it can't open it. */
    private val videoStill: suspend (File) -> VideoStill? = { null },
) : MediaTools {

    override val textMeasurer by lazy { TextMeasurer(createFontFamilyResolver(), LocaleList(Locale.getDefault().toLanguageTag()), Density(1f), LayoutDirection.Ltr) }

    override suspend fun squarePicture(uri: String): String = withContext(Dispatchers.IO) {
        val bytes = fileOf(uri).readBytes()
        val image = Image.makeFromEncoded(bytes)
        val side = min(image.width, image.height)
        val size = min(side, AVATAR_SIZE)
        val surface = Surface.makeRasterN32Premul(size, size)
        surface.canvas.drawImageRect(
            image,
            Rect.makeXYWH(((image.width - side) / 2).toFloat(), ((image.height - side) / 2).toFloat(), side.toFloat(), side.toFloat()),
            Rect.makeWH(size.toFloat(), size.toFloat()),
        )
        val jpeg = surface.makeImageSnapshot().encodeToData(EncodedImageFormat.JPEG, 88)
            ?: error("the picture couldn't be encoded")
        val file = File(outgoing.apply { mkdirs() }, "avatar_${System.nanoTime()}.jpg")
        file.writeBytes(jpeg.bytes)
        file.path
    }

    override suspend fun scaledPng(uri: String, maxSide: Int): Picture = withContext(Dispatchers.IO) {
        val image = Image.makeFromEncoded(fileOf(uri).readBytes())
        val side = maxOf(image.width, image.height)
        val scale = if (side > maxSide) maxSide.toFloat() / side else 1f
        val width = (image.width * scale).toInt().coerceAtLeast(1)
        val height = (image.height * scale).toInt().coerceAtLeast(1)
        val surface = Surface.makeRasterN32Premul(width, height)
        surface.canvas.drawImageRect(image, Rect.makeWH(width.toFloat(), height.toFloat()))
        val png = surface.makeImageSnapshot().encodeToData(EncodedImageFormat.PNG) ?: error("the picture couldn't be encoded")
        val file = File(outgoing.apply { mkdirs() }, "sticker_${System.nanoTime()}.png")
        file.writeBytes(png.bytes)
        Picture(file.path, width, height)
    }

    override suspend fun displayName(uri: String): String? = fileOf(uri).name

    override fun discard(path: String) {
        File(path).delete()
    }

    override fun mimeType(uri: String): String? {
        val file = fileOf(uri)
        return runCatching { Files.probeContentType(file.toPath()) }.getOrNull()
            ?: URLConnection.guessContentTypeFromName(file.name)
    }

    override suspend fun prepare(uri: String, caption: String?, hd: Boolean, edited: ImageBitmap?, replyTo: String?): MediaUpload =
        withContext(Dispatchers.IO) {
            val file = fileOf(uri)
            val mime = mimeType(uri) ?: "application/octet-stream"
            val picture = when {
                edited != null -> Image.makeFromBitmap(edited.asSkiaBitmap())
                mime.startsWith("image/") && mime != "image/gif" -> runCatching { Image.makeFromEncoded(file.readBytes()) }.getOrNull()
                else -> null
            }
            if (picture != null) {
                return@withContext picture(scaled(picture, if (hd) HD_LONG_EDGE else LONG_EDGE), file.name, caption, hd, replyTo)
            }
            // Videos and other files go as they are: the desktop has no video encoder.
            val still = if (mime.startsWith("video/")) videoStill(file) else null
            val thumb = still?.let { thumbnail(Image.makeFromBitmap(it.picture.asSkiaBitmap()), System.nanoTime()) }
            MediaUpload(
                path = copy(file).path,
                filename = file.name,
                mimetype = mime,
                kind = when {
                    mime.startsWith("video/") -> MediaKind.VIDEO
                    mime.startsWith("audio/") -> MediaKind.AUDIO
                    mime == "image/gif" -> MediaKind.IMAGE
                    else -> MediaKind.FILE
                },
                caption = caption,
                width = still?.width?.toUInt(),
                height = still?.height?.toUInt(),
                durationMs = still?.durationMs?.toULong(),
                waveform = emptyList(),
                thumbnailPath = thumb?.path,
                thumbnailWidth = thumb?.width?.toUInt(),
                thumbnailHeight = thumb?.height?.toUInt(),
                replyTo = replyTo,
            )
        }

    override suspend fun prepareOriginal(uri: String, mime: String, kind: MediaKind, replyTo: String?): MediaUpload =
        withContext(Dispatchers.IO) {
            val file = fileOf(uri)
            val copy = copy(file)
            val image = runCatching { Image.makeFromEncoded(copy.readBytes()) }.getOrNull()
            MediaUpload(
                path = copy.path,
                filename = file.name,
                mimetype = mime,
                kind = kind,
                width = image?.width?.toUInt(),
                height = image?.height?.toUInt(),
                waveform = emptyList(),
                replyTo = replyTo,
            )
        }

    override suspend fun prepareWhatsAppSticker(uri: String, replyTo: String?): MediaUpload = withContext(Dispatchers.IO) {
        val picture = scaled(Image.makeFromEncoded(fileOf(uri).readBytes()), STICKER_EDGE)
        val surface = Surface.makeRasterN32Premul(STICKER_EDGE, STICKER_EDGE)
        surface.canvas.drawImage(picture, (STICKER_EDGE - picture.width) / 2f, (STICKER_EDGE - picture.height) / 2f)
        val webp = surface.makeImageSnapshot().encodeToData(EncodedImageFormat.WEBP, 80) ?: error("the sticker couldn't be encoded")
        val file = File(outgoing.apply { mkdirs() }, "${System.nanoTime()}_sticker.webp")
        file.writeBytes(webp.bytes)
        MediaUpload(
            path = file.path,
            filename = "sticker.webp",
            mimetype = "image/webp",
            kind = MediaKind.STICKER,
            width = STICKER_EDGE.toUInt(),
            height = STICKER_EDGE.toUInt(),
            waveform = emptyList(),
            replyTo = replyTo,
        )
    }

    // No video encoder here: GIFs go as pictures.
    override suspend fun gifAsVideo(uri: String, caption: String?, replyTo: String?): MediaUpload? = null

    override suspend fun decodePicture(uri: String, longEdge: Int): ImageBitmap = withContext(Dispatchers.IO) {
        scaled(Image.makeFromEncoded(fileOf(uri).readBytes()), longEdge).toComposeImageBitmap()
    }

    override suspend fun videoFrame(uri: String): ImageBitmap? = withContext(Dispatchers.IO) { videoStill(fileOf(uri))?.picture }

    override suspend fun pictureSize(uri: String): Pair<Int, Int>? = withContext(Dispatchers.IO) {
        runCatching {
            Codec.makeFromData(Data.makeFromBytes(fileOf(uri).readBytes())).let { it.width to it.height }
        }.getOrNull()
    }

    /** [image] at most [longEdge] pixels on its long side. */
    private fun scaled(image: Image, longEdge: Int): Image {
        val side = maxOf(image.width, image.height)
        if (side <= longEdge) return image
        val scale = longEdge.toFloat() / side
        val width = (image.width * scale).roundToInt().coerceAtLeast(1)
        val height = (image.height * scale).roundToInt().coerceAtLeast(1)
        val surface = Surface.makeRasterN32Premul(width, height)
        surface.canvas.drawImageRect(image, Rect.makeWH(width.toFloat(), height.toFloat()))
        return surface.makeImageSnapshot()
    }

    /** A picture as a JPEG upload, with a small thumbnail. */
    private fun picture(image: Image, name: String, caption: String?, hd: Boolean, replyTo: String?): MediaUpload {
        val stamp = System.nanoTime()
        val dir = outgoing.apply { mkdirs() }
        val file = File(dir, "img_$stamp.jpg")
        file.writeBytes(image.encodeToData(EncodedImageFormat.JPEG, if (hd) HD_QUALITY else QUALITY)?.bytes ?: error("the picture couldn't be encoded"))
        val thumb = thumbnail(image, stamp)
        return MediaUpload(
            path = file.path,
            filename = name.substringBeforeLast('.') + ".jpg",
            mimetype = "image/jpeg",
            kind = MediaKind.IMAGE,
            caption = caption,
            width = image.width.toUInt(),
            height = image.height.toUInt(),
            waveform = emptyList(),
            thumbnailPath = thumb?.path,
            thumbnailWidth = thumb?.width?.toUInt(),
            thumbnailHeight = thumb?.height?.toUInt(),
            replyTo = replyTo,
        )
    }

    private class Thumbnail(val path: String, val width: Int, val height: Int)

    /** A small JPEG of [image] in the outgoing folder; null if it can't be encoded. */
    private fun thumbnail(image: Image, stamp: Long): Thumbnail? {
        val small = scaled(image, THUMBNAIL_EDGE)
        val bytes = small.encodeToData(EncodedImageFormat.JPEG, 60)?.bytes ?: return null
        val file = File(outgoing.apply { mkdirs() }, "thumb_$stamp.jpg")
        file.writeBytes(bytes)
        return Thumbnail(file.path, small.width, small.height)
    }

    /** A copy of [file] in the outgoing folder (the core moves or deletes what it sends). */
    private fun copy(file: File): File {
        val target = File(outgoing.apply { mkdirs() }, "${System.nanoTime()}_${file.name.replace(Regex("[^A-Za-z0-9._-]"), "_")}")
        file.copyTo(target)
        return target
    }

    private companion object {
        const val AVATAR_SIZE = 640
        const val LONG_EDGE = 1600
        const val HD_LONG_EDGE = 4096
        const val QUALITY = 80
        const val HD_QUALITY = 92
        const val THUMBNAIL_EDGE = 320
        const val STICKER_EDGE = 512

        fun fileOf(uri: String): File = if (uri.startsWith("file:")) File(URI(uri)) else File(uri)
    }
}

/** A video's first picture, its size as shown (turned the way its camera was held) and its length. */
class VideoStill(val picture: ImageBitmap, val width: Int, val height: Int, val durationMs: Long?)
