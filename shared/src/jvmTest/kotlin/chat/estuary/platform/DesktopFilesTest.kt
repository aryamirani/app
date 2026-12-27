package chat.estuary.platform

import java.io.File
import java.nio.file.Files
import org.junit.Test
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue

class DesktopFilesTest {
    @Test
    fun namesStayInTheirFolder() {
        assertEquals("evil.exe", safeFileName("../../evil.exe"))
        assertEquals("evil.exe", safeFileName("..\\..\\Windows\\evil.exe"))
        assertEquals("a_b_.txt", safeFileName("a:b?.txt"))
        assertEquals("report", safeFileName("report. . "))
        assertEquals("_con.txt", safeFileName("con.txt"))
        assertEquals("_nul", safeFileName("nul"))
        assertEquals("console.txt", safeFileName("console.txt"))
        assertNull(safeFileName(".."))
        assertNull(safeFileName("folder/"))
        assertNull(safeFileName(null))
    }

    @Test
    fun programsArentOpenedFromAChat() {
        listOf("setup.exe", "invoice.pdf.EXE", "run.bat", "macro.js", "tool.jar", "install.sh", "evil.exe. .", "a/evil.exe ").forEach { assertTrue(it, isProgram(it)) }
        listOf("report.pdf", "exe", "notes.txt", "photo.jpg", "table.xlsx", "page.html").forEach { assertFalse(it, isProgram(it)) }
    }

    @Test
    fun savingAgainReusesTheCopy() {
        val dir = Files.createTempDirectory("estuary-save").toFile()
        try {
            val first = File(dir, "first.bin").apply { writeBytes(ByteArray(200_000) { it.toByte() }) }
            val other = File(dir, "other.bin").apply { writeBytes(ByteArray(200_000) { (it + 1).toByte() }) }
            val into = File(dir, "Downloads")
            var copies = 0
            val saved = copyInto(into, first, "file.pdf") { copies++ }
            assertEquals("file.pdf", saved.name)
            assertEquals(saved, copyInto(into, first, "file.pdf") { copies++ })
            assertEquals(1, copies)
            assertEquals("file (2).pdf", copyInto(into, other, "file.pdf") { copies++ }.name)
            assertEquals(2, copies)
            assertEquals("first.bin", copyInto(into, first, "../") { copies++ }.name)
        } finally {
            dir.deleteRecursively()
        }
    }
}
