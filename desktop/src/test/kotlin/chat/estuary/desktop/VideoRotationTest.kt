package chat.estuary.desktop

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.io.File

class VideoRotationTest {
    private fun box(type: String, vararg parts: ByteArray): ByteArray = ByteArrayOutputStream().also { bytes ->
        DataOutputStream(bytes).run {
            writeInt(8 + parts.sumOf { it.size })
            write(type.toByteArray())
            parts.forEach(::write)
        }
    }.toByteArray()

    private fun track(version: Int, a: Int, b: Int, width: Int, height: Int): ByteArray {
        val header = ByteArrayOutputStream().also { bytes ->
            DataOutputStream(bytes).run {
                writeInt(version shl 24)
                write(ByteArray((if (version == 1) 32 else 20) + 16))
                for (value in listOf(a, b, 0, -b, a, 0, 0, 0, 0x4000)) writeInt(value * 0x10000)
                writeInt(width shl 16)
                writeInt(height shl 16)
            }
        }.toByteArray()
        return box("trak", box("tkhd", header))
    }

    private fun rotationOf(vararg boxes: ByteArray): Pair<Int, Boolean>? {
        val file = File.createTempFile("video", ".mp4")
        return try {
            file.writeBytes(boxes.fold(ByteArray(0), ByteArray::plus))
            VideoRotation.of(file)?.let { it.degrees to it.storedWide }
        } finally {
            file.delete()
        }
    }

    @Test
    fun readsTheVideoTracksMatrix() {
        val sound = track(0, 1, 0, 0, 0)
        val start = box("ftyp", ByteArray(8))
        assertEquals(0 to true, rotationOf(start, box("moov", sound, track(0, 1, 0, 1920, 1080))))
        assertEquals(90 to true, rotationOf(start, box("mdat", ByteArray(99)), box("moov", sound, track(0, 0, 1, 1920, 1080))))
        assertEquals(180 to true, rotationOf(box("moov", track(1, -1, 0, 1920, 1080))))
        assertEquals(270 to false, rotationOf(box("moov", track(1, 0, -1, 1080, 1920))))
    }

    @Test
    fun otherFilesHaveNone() {
        assertNull(rotationOf("not a video at all".toByteArray()))
        assertNull(rotationOf(ByteArray(0)))
        assertNull(rotationOf(box("moov", track(0, 1, 0, 0, 0))))
    }
}
