package chat.estuary.desktop

import chat.estuary.share.SharePayload
import com.sun.jna.Library
import com.sun.jna.Native
import com.sun.jna.Pointer
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import java.awt.Desktop
import java.io.File

/** Text and files (absolute paths) another program shares with Estuary, to pick chats for. */
internal data class SharedIn(val text: String?, val files: List<String>) {
    fun payload() = SharePayload(text, files.map { File(it).toURI().toString() }, null)

    fun toJson(): String = buildJsonObject {
        text?.let { put("text", it) }
        put("files", JsonArray(files.map(::JsonPrimitive)))
    }.toString()

    companion object {
        /** Without folders and files that are gone; null if nothing is left to share. */
        fun of(text: String?, files: List<File>): SharedIn? {
            val there = files.map { it.absoluteFile }.filter { it.isFile }.distinct().map { it.path }
            return SharedIn(text?.takeIf { it.isNotBlank() }, there).takeIf { it.text != null || it.files.isNotEmpty() }
        }

        fun fromJson(json: String): SharedIn? = runCatching {
            val shared = Json.parseToJsonElement(json).jsonObject
            of(
                shared["text"]?.jsonPrimitive?.contentOrNull,
                shared["files"]?.jsonArray.orEmpty().map { File(it.jsonPrimitive.content) },
            )
        }.getOrNull()
    }
}

/**
 * Estuary as a place other programs share to. Each share starts the app anew, and that one hands it
 * to the running Estuary ([SingleInstance]).
 *
 * - Windows' share dialog lists only apps with a package identity: the MSIX, whose manifest says
 *   what it takes (MsixTask in buildSrc). The MSI and the EXE have none.
 * - Linux has no share dialog: an entry in the file manager's menu ([FileManagerMenu]) starts
 *   Estuary with [FLAG] and the files.
 * - macOS: Finder's Open With, and files dropped on the Dock icon ([followFinder]). Its Share menu
 *   takes an extension of the system's own kind, which the JVM can't be.
 */
internal object ShareTarget {
    /** `--share <file>…`: share these files. */
    const val FLAG = "--share"

    @Suppress("FunctionName")
    private interface Core : Library {
        fun estuary_windows_shared(keepDir: String): Pointer?

        fun estuary_windows_shared_free(json: Pointer)
    }

    /** What this process was started to share, if anything. */
    fun received(args: Array<String>): SharedIn? {
        val flag = args.indexOf(FLAG)
        return when {
            flag >= 0 -> SharedIn.of(null, args.drop(flag + 1).map(::File))
            WindowsPackage.family != null -> fromWindows()
            else -> null
        }
    }

    private fun fromWindows(): SharedIn? = try {
        val core = Native.load("estuary_core", Core::class.java, mapOf(Library.OPTION_STRING_ENCODING to "UTF-8"))
        val keep = DesktopPaths.cacheDir.resolve("shared-in")
        keep.listFiles().orEmpty().filter { it.lastModified() < System.currentTimeMillis() - KEPT_MS }.forEach { it.deleteRecursively() }
        core.estuary_windows_shared(keep.resolve(System.currentTimeMillis().toString()).path)?.let { json ->
            try {
                SharedIn.fromJson(json.getString(0, "UTF-8"))
            } finally {
                core.estuary_windows_shared_free(json)
            }
        }
    } catch (_: LinkageError) {
        null
    }

    /** macOS: files opened with Estuary, now and while it runs. */
    fun followFinder() {
        if (!DesktopPaths.isMac || !Desktop.isDesktopSupported()) return
        val desktop = Desktop.getDesktop()
        if (!desktop.isSupported(Desktop.Action.APP_OPEN_FILE)) return
        desktop.setOpenFileHandler { event -> SharedIn.of(null, event.files)?.let(SingleInstance::share) }
    }

    /** How long copies of other apps' temporary files are kept, for a share still to be sent. */
    private const val KEPT_MS = 24 * 60 * 60 * 1000L
}
