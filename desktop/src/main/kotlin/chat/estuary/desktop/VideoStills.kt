package chat.estuary.desktop

import androidx.compose.runtime.State
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asComposeImageBitmap
import androidx.compose.ui.graphics.asSkiaBitmap
import androidx.compose.ui.graphics.toComposeImageBitmap
import chat.estuary.media.VideoStill
import io.github.kdroidfilter.composemediaplayer.DefaultVideoPlayerState
import io.github.kdroidfilter.composemediaplayer.InitialPlayerState
import io.github.kdroidfilter.composemediaplayer.VideoPlayerState
import io.github.kdroidfilter.composemediaplayer.createVideoPlayerState
import kotlinx.coroutines.delay
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeoutOrNull
import org.jetbrains.skia.Bitmap
import org.jetbrains.skia.Image
import org.jetbrains.skia.Surface
import java.io.File

/**
 * A still of a video about to be sent, for its preview and its thumbnail: the first picture of the
 * system's player ([DesktopMediaViews]), opened muted for it. ComposeMediaPlayer 0.11.4 has no call
 * for one, so the picture it would draw is read by reflection (the desktop build isn't obfuscated).
 */
internal object VideoStills {
    private data class Key(val path: String, val size: Long, val changed: Long)

    /** One video at a time; the last few are kept: the preview asks, then sending does. */
    private val lock = Mutex()
    private val kept = object : LinkedHashMap<Key, VideoStill>() {
        override fun removeEldestEntry(eldest: Map.Entry<Key, VideoStill>) = size > KEPT
    }

    /** Null if the system's player can't open [file], or isn't there. */
    suspend fun of(file: File): VideoStill? = lock.withLock {
        val key = Key(file.absolutePath, file.length(), file.lastModified())
        kept[key] ?: read(file)?.also { kept[key] = it }
    }

    /**
     * GStreamer's player now and then never gets past loading, without an error: then again with a
     * new one. (It takes well under a second when it works.)
     */
    private suspend fun read(file: File): VideoStill? {
        for (wait in WAITS_MS) {
            // Its native part throws an Error, not an Exception, if missing.
            val player = runCatching { createVideoPlayerState() }.getOrNull() ?: return null
            try {
                still(player, file, wait)?.let { return it }
                if (player.error != null) return null
            } finally {
                DesktopMediaViews.release(player)
            }
        }
        return null
    }

    private suspend fun still(player: VideoPlayerState, file: File, waitMs: Long): VideoStill? {
        val shown = picture(player) ?: return null
        player.volume = 0f
        player.openUri(file.path, InitialPlayerState.PLAY)
        withTimeoutOrNull(waitMs) {
            while (shown.value == null && player.error == null) delay(POLL_MS)
        }
        if (shown.value == null) return null
        // It shows a picture it may still be drawing: read once it has stopped.
        player.pause()
        delay(SETTLE_MS)
        val first = shown.value ?: return null
        val picture = upright(copy(first.asSkiaBitmap()), VideoRotation.of(file))
        // The size in the file is before turning it; the picture is after.
        val sides = listOfNotNull(player.metadata.width, player.metadata.height).filter { it > 0 }
        val wide = picture.width >= picture.height
        val long = if (sides.size == 2) sides.max() else maxOf(picture.width, picture.height)
        val short = if (sides.size == 2) sides.min() else minOf(picture.width, picture.height)
        return VideoStill(
            picture = picture,
            width = if (wide) long else short,
            height = if (wide) short else long,
            durationMs = player.metadata.duration?.takeIf { it > 0 },
        )
    }

    /**
     * [frame] in memory of its own: the player draws its next pictures into the frame's, and frees it
     * when it's released (a clone, or a picture made of it, may share it).
     */
    private fun copy(frame: Bitmap): Bitmap = Bitmap().apply {
        val pixels = checkNotNull(frame.readPixels()) { "the video's picture can't be read" }
        check(installPixels(frame.imageInfo, pixels, frame.rowBytes))
        setImmutable()
    }

    /** [picture] turned as the file says, unless the player did that already. */
    internal fun upright(picture: Bitmap, rotation: VideoRotation?): ImageBitmap {
        val wide = picture.width > picture.height
        val turn = when (rotation?.degrees) {
            90, 270 -> wide == (rotation.width > rotation.height)
            // Nothing in the picture tells; Windows' and macOS' players turn it.
            180 -> DesktopPaths.isLinux
            else -> false
        }
        if (rotation == null || !turn) return picture.asComposeImageBitmap()
        val lying = rotation.degrees != 180
        val width = if (lying) picture.height else picture.width
        val height = if (lying) picture.width else picture.height
        val surface = Surface.makeRasterN32Premul(width, height)
        surface.canvas.apply {
            translate(width / 2f, height / 2f)
            rotate(rotation.degrees.toFloat())
            drawImage(Image.makeFromBitmap(picture), -picture.width / 2f, -picture.height / 2f)
        }
        return surface.makeImageSnapshot().toComposeImageBitmap()
    }

    @Suppress("UNCHECKED_CAST")
    private fun picture(player: VideoPlayerState): State<ImageBitmap?>? = runCatching {
        val delegate = (player as DefaultVideoPlayerState).delegate
        delegate.javaClass.methods.first { it.name.startsWith("getCurrentFrameState") }.invoke(delegate) as State<ImageBitmap?>
    }.getOrNull()

    private const val KEPT = 8
    private const val POLL_MS = 30L
    private const val SETTLE_MS = 120L
    private val WAITS_MS = listOf(2_000L, 3_000L, 6_000L)
}
