package chat.estuary.desktop

import java.io.File
import java.io.RandomAccessFile
import kotlin.math.atan2
import kotlin.math.roundToInt

/**
 * How an MP4 or QuickTime video is to be turned to show upright: phones store upright videos lying
 * down, with a note (the video track's matrix, in `moov/trak/tkhd`) that players follow. GStreamer's
 * doesn't.
 */
internal class VideoRotation(
    /** Clockwise: 0, 90, 180 or 270. */
    val degrees: Int,
    /** The picture as stored, before turning it, is wider than high. */
    val storedWide: Boolean,
) {
    companion object {
        /** Null for other formats, or a file that can't be read. */
        fun of(file: File): VideoRotation? = runCatching {
            RandomAccessFile(file, "r").use { it.find(0, it.length(), 0) }
        }.getOrNull()

        /** The first track with a picture, among the boxes from [start] to [end]. */
        private fun RandomAccessFile.find(start: Long, end: Long, depth: Int): VideoRotation? {
            var at = start
            while (at + 8 <= end) {
                seek(at)
                var size = readInt().toLong() and 0xFFFFFFFFL
                val type = ByteArray(4).also(::readFully).decodeToString()
                var header = 8
                if (size == 1L) {
                    size = readLong()
                    header = 16
                } else if (size == 0L) {
                    size = end - at
                }
                if (size < header || size > end - at) return null
                when {
                    type == "tkhd" -> track()?.let { return it }
                    (type == "moov" || type == "trak") && depth < 2 -> find(at + header, at + size, depth + 1)?.let { return it }
                }
                at += size
            }
            return null
        }

        /** The track header here; null for one without a picture (sound). */
        private fun RandomAccessFile.track(): VideoRotation? {
            val version = readInt() ushr 24
            // Times, id and length (longer in version 1), then layer, volume and the like.
            skipBytes((if (version == 1) 32 else 20) + 16)
            val matrix = IntArray(9) { readInt() }
            val width = readInt() ushr 16
            val height = readInt() ushr 16
            if (width == 0 || height == 0) return null
            val angle = Math.toDegrees(atan2(matrix[1].toDouble(), matrix[0].toDouble()))
            return VideoRotation(((angle / 90).roundToInt() * 90).mod(360), width > height)
        }
    }
}
