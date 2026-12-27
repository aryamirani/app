package chat.estuary.platform

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.time.LocalDateTime
import java.time.ZoneId

class SavedNamesTest {
    private val sent = LocalDateTime.of(2026, 12, 27, 14, 3, 22).atZone(ZoneId.systemDefault()).toInstant().toEpochMilli()

    @Test
    fun filesWithoutANameAreCalledAfterWhenTheyWereSent() {
        assertEquals("Estuary_2026-12-27_14-03-22.jpg", savedName("cache/3f9a", "image/jpeg", null, sent))
        assertEquals("Estuary_2026-12-27_14-03-22.mp4", savedName("cache/3f9a", "video/mp4", " ", sent))
        assertEquals("Estuary_2026-12-27_14-03-22.ogg", savedName("cache/3f9a", "audio/ogg; codecs=opus", null, sent))
    }

    @Test
    fun theSendersNameStays() {
        assertEquals("beach.png", savedName("cache/3f9a", "image/jpeg", "beach.png", sent))
        assertEquals("song.mp3", savedName("cache/3f9a", "audio/mpeg", "song.mp3", sent))
        assertEquals("Makefile", savedName("cache/3f9a", "text/plain", "Makefile", sent))
        assertEquals("data", savedName("cache/none", "application/octet-stream", "data", sent))
    }

    @Test
    fun aMissingExtensionIsAdded() {
        assertEquals("beach.jpg", savedName("cache/3f9a", "image/jpeg", "beach", sent))
        assertEquals("Report v1.2.pdf", savedName("cache/3f9a", "application/pdf", "Report v1.2", sent))
        assertEquals("St. Mary.jpg", savedName("cache/3f9a", "image/jpeg", "St. Mary", sent))
    }

    @Test
    fun theFileItselfSaysWhatItIs() {
        val file = File.createTempFile("estuary-name", null)
        try {
            file.writeBytes(byteArrayOf(0x89.toByte(), 'P'.code.toByte(), 'N'.code.toByte(), 'G'.code.toByte(), 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0))
            assertEquals("Estuary_2026-12-27_14-03-22.png", savedName(file.path, null, null, sent))
            assertEquals("beach.png", savedName(file.path, "application/octet-stream", "beach", sent))
            file.writeBytes("\u0000\u0000\u0000\u0020ftypisom\u0000\u0000".toByteArray(Charsets.ISO_8859_1))
            assertEquals("Estuary_2026-12-27_14-03-22.mp4", savedName(file.path, null, null, sent))
            file.writeBytes("\u0000\u0000\u0000\u0020ftypM4A \u0000\u0000".toByteArray(Charsets.ISO_8859_1))
            assertEquals("Estuary_2026-12-27_14-03-22.m4a", savedName(file.path, null, null, sent))
            // When it was sent isn't known: when it was downloaded, the same each time.
            assertTrue(file.setLastModified(sent))
            assertEquals("Estuary_2026-12-27_14-03-22.m4a", savedName(file.path, null, null))
        } finally {
            file.delete()
        }
    }
}
