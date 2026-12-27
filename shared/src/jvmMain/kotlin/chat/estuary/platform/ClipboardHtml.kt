package chat.estuary.platform

import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.NativeClipboard
import androidx.compose.ui.platform.awtClipboard
import java.awt.datatransfer.Clipboard
import java.awt.datatransfer.ClipboardOwner
import java.awt.datatransfer.DataFlavor
import java.awt.datatransfer.FlavorListener
import java.awt.datatransfer.Transferable
import androidx.compose.ui.platform.Clipboard as ComposeClipboard

@Composable
actual fun PlainHtmlClipboard(content: @Composable () -> Unit) {
    val clipboard = LocalClipboard.current
    val clean = remember(clipboard) { HeaderlessComposeClipboard(clipboard) }
    CompositionLocalProvider(LocalClipboard provides clean, content = content)
}

/** [clipboard], for those that read the system's clipboard under it (the rich-text editor). */
@OptIn(ExperimentalComposeUiApi::class)
private class HeaderlessComposeClipboard(private val clipboard: ComposeClipboard) : ComposeClipboard {
    // What Compose's own extension ([awtClipboard]) reads too.
    @Suppress("DEPRECATION", "OVERRIDE_DEPRECATION")
    override val nativeClipboard: NativeClipboard =
        clipboard.awtClipboard?.let(::HeaderlessClipboard) ?: clipboard.nativeClipboard

    override suspend fun getClipEntry(): ClipEntry? = clipboard.getClipEntry()
    override suspend fun setClipEntry(clipEntry: ClipEntry?) = clipboard.setClipEntry(clipEntry)
}

/** The [system]'s clipboard, its HTML read as text without Windows' header ([withoutClipboardHeader]). */
internal class HeaderlessClipboard(private val system: Clipboard) : Clipboard(system.name) {
    override fun getContents(requestor: Any?): Transferable? = system.getContents(requestor)?.let(::Headerless)
    override fun setContents(contents: Transferable?, owner: ClipboardOwner?) = system.setContents(contents, owner)
    override fun getData(flavor: DataFlavor): Any = withoutHeader(flavor, system.getData(flavor))
    override fun getAvailableDataFlavors(): Array<DataFlavor> = system.availableDataFlavors
    override fun isDataFlavorAvailable(flavor: DataFlavor): Boolean = system.isDataFlavorAvailable(flavor)
    override fun addFlavorListener(listener: FlavorListener?) = system.addFlavorListener(listener)
    override fun removeFlavorListener(listener: FlavorListener?) = system.removeFlavorListener(listener)
    override fun getFlavorListeners(): Array<FlavorListener> = system.flavorListeners

    private class Headerless(private val contents: Transferable) : Transferable by contents {
        override fun getTransferData(flavor: DataFlavor): Any = withoutHeader(flavor, contents.getTransferData(flavor))
    }
}

private fun withoutHeader(flavor: DataFlavor, data: Any): Any =
    if (data is String && flavor.isMimeTypeEqual("text/html")) withoutClipboardHeader(data) else data

/**
 * The copied part of [html] from Windows' clipboard, which puts a header before it ("Version:0.9
 * StartHTML:0000000105 …") and marks the part in its page with comments. Java takes the header off
 * only when the HTML is read as a stream, not as a `String`. The header's positions are of no use
 * here: Java has turned the line ends into shorter ones by then. HTML without a header stays as it is.
 */
internal fun withoutClipboardHeader(html: String): String {
    val header = clipboardHeader.find(html)?.value?.takeIf { "StartHTML:" in it } ?: return html
    val page = html.substring(header.length)
    val start = page.indexOf(FRAGMENT_START)
    if (start < 0) return page
    val copied = page.substring(start + FRAGMENT_START.length)
    val end = copied.lastIndexOf(FRAGMENT_END)
    return if (end < 0) copied else copied.substring(0, end)
}

/** The header's lines, the version first. */
private val clipboardHeader =
    Regex("""\AVersion:[^\n]*\n(?:(?:StartHTML|EndHTML|StartFragment|EndFragment|StartSelection|EndSelection|SourceURL):[^\n]*\n)*""")

private const val FRAGMENT_START = "<!--StartFragment-->"
private const val FRAGMENT_END = "<!--EndFragment-->"
