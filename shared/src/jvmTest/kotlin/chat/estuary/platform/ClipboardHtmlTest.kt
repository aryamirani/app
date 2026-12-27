package chat.estuary.platform

import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Test
import java.awt.datatransfer.Clipboard
import java.awt.datatransfer.DataFlavor
import java.awt.datatransfer.StringSelection
import java.awt.datatransfer.Transferable

class ClipboardHtmlTest {
    // As browsers and Electron apps copy it, with Windows' line ends made Java's.
    private val copied = "Version:0.9\nStartHTML:0000000105\nEndHTML:0000000637\nStartFragment:0000000141\nEndFragment:0000000601\n" +
        "<html>\n<body>\n<!--StartFragment--><p>Grüße, <b>all</b></p><!--EndFragment-->\n</body>\n</html>"

    @Test
    fun onlyTheCopiedPartIsLeft() {
        assertEquals("<p>Grüße, <b>all</b></p>", withoutClipboardHeader(copied))
        // The same with the line ends as Windows has them.
        assertEquals("<p>Grüße, <b>all</b></p>", withoutClipboardHeader(copied.replace("\n", "\r\n")))
        // With the page it's from, and no marks around the part (some programs leave them out).
        assertEquals(
            "<html><body>hello</body></html>",
            withoutClipboardHeader(
                "Version:1.0\nStartHTML:00000097\nEndHTML:00000200\nStartFragment:00000111\nEndFragment:00000180\n" +
                    "SourceURL:https://example.org/?a=<b>\n<html><body>hello</body></html>",
            ),
        )
        // Text that looks like the header, in the copied part.
        assertEquals("SourceURL: is a line", withoutClipboardHeader("Version:0.9\nStartHTML:1\n<!--StartFragment-->SourceURL: is a line<!--EndFragment-->"))
    }

    @Test
    fun otherHtmlStaysAsItIs() {
        for (html in listOf("", "<p>hello</p>", "Version: 2 is out", "Version:2\nis out", "<p>Version:0.9\nStartHTML:1\n</p>")) {
            assertSame(html, withoutClipboardHeader(html))
        }
    }

    @Test
    fun theClipboardsHtmlHasNoHeader() {
        // A clipboard of our own: the computer's is the user's.
        val system = Clipboard("test")
        system.setContents(
            object : Transferable {
                override fun getTransferDataFlavors() = arrayOf(DataFlavor.fragmentHtmlFlavor, DataFlavor.stringFlavor)
                override fun isDataFlavorSupported(flavor: DataFlavor) = flavor in transferDataFlavors
                override fun getTransferData(flavor: DataFlavor): Any = copied
            },
            null,
        )
        val clipboard = HeaderlessClipboard(system)
        val contents = clipboard.getContents(null)!!
        assertEquals("<p>Grüße, <b>all</b></p>", contents.getTransferData(DataFlavor.fragmentHtmlFlavor))
        assertEquals("<p>Grüße, <b>all</b></p>", clipboard.getData(DataFlavor.fragmentHtmlFlavor))
        // Plain text is what was copied, whatever it says.
        assertEquals(copied, contents.getTransferData(DataFlavor.stringFlavor))
        // Copying goes to the system's.
        val text = StringSelection("copied here")
        clipboard.setContents(text, null)
        assertSame(text, system.getContents(null))
    }
}
