package chat.estuary.desktop

import androidx.compose.ui.graphics.asSkiaBitmap
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.io.File

/**
 * Reads stills of real videos with the system's player, so only when asked for:
 * `ESTUARY_VIDEO_CHECK=<file>[:<file>…]` (Linux: with GStreamer and its codecs).
 */
class VideoStillCheck {
    @Test
    fun aVideoHasAStill() = runBlocking {
        val files = System.getenv("ESTUARY_VIDEO_CHECK")?.split(File.pathSeparator).orEmpty()
        assumeTrue(files.isNotEmpty())
        for (file in files) {
            val started = System.nanoTime()
            val still = VideoStills.of(File(file))
            assertNotNull(file, still)
            val p = still!!.picture.asSkiaBitmap()
            println(
                "STILL ${File(file).name} ${still.width}x${still.height} ${still.durationMs} ms, picture ${p.width}x${p.height} " +
                    "first ${Integer.toHexString(p.getColor(4, 4))} last ${Integer.toHexString(p.getColor(p.width - 5, p.height - 5))}, " +
                    "${(System.nanoTime() - started) / 1_000_000} ms",
            )
        }
        val broken = File.createTempFile("broken", ".mp4").apply { writeText("not a video") }
        try {
            assertNull(VideoStills.of(broken))
        } finally {
            broken.delete()
        }
    }
}
