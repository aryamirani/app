package chat.estuary.desktop

import java.io.File

/**
 * "Share with Estuary" in the right-click menu of files on Linux, in the file managers that are
 * there: a small file of each one's own kind in the user's folder. Only for the installed app, whose
 * launcher it names, and only once the user turns it on (Settings).
 */
internal class FileManagerMenu(
    private val launcher: String?,
    private val dataHome: File,
    /** Whether a program of this name is installed. */
    private val installed: (String) -> Boolean,
) {
    private class Entry(val program: String, val path: String, val runs: Boolean, val content: (launcher: String) -> String)

    val available: Boolean get() = launcher != null && ENTRIES.any { installed(it.program) }

    fun isOn(): Boolean = ENTRIES.any { dataHome.resolve(it.path).isFile }

    /** Adds the entries or takes them away; `false` if that failed. */
    fun set(on: Boolean): Boolean = runCatching {
        for (entry in ENTRIES) {
            val file = dataHome.resolve(entry.path)
            if (!on) {
                file.delete()
            } else if (installed(entry.program)) {
                file.parentFile.mkdirs()
                file.writeText(entry.content(launcher ?: return false))
                // File managers run only scripts and menus marked so.
                if (entry.runs) file.setExecutable(true)
            }
        }
        isOn() == on
    }.getOrDefault(false)

    /** Points entries whose launcher is gone (a newer AppImage is often a new file) at this one. */
    fun refresh() {
        if (launcher == null) return
        val gone = ENTRIES.map { dataHome.resolve(it.path) }.filter { it.isFile }.any { file ->
            val named = runCatching { LAUNCHER.find(file.readText())?.groupValues?.get(1) }.getOrNull()
            named != null && !File(named).isFile
        }
        if (gone) { val _ = set(true) }
    }

    companion object {
        private const val NAME = "Share with Estuary"

        /** The launcher in an entry. */
        private val LAUNCHER = Regex("""["']([^"']+)["'] ${ShareTarget.FLAG}""")

        private val ENTRIES = listOf(
            // Cinnamon.
            Entry("nemo", "nemo/actions/estuary-share.nemo_action", runs = false) { launcher ->
                """
                [Nemo Action]
                Name=$NAME
                Exec="$launcher" ${ShareTarget.FLAG} %F
                Icon-Name=chat.estuary
                Selection=notnone
                Extensions=nodirs;
                """
            },
            // KDE.
            Entry("dolphin", "kio/servicemenus/estuary-share.desktop", runs = true) { launcher ->
                """
                [Desktop Entry]
                Type=Service
                MimeType=all/allfiles;
                Actions=share;
                X-KDE-ServiceTypes=KonqPopupMenu/Plugin

                [Desktop Action share]
                Name=$NAME
                Icon=chat.estuary
                Exec="$launcher" ${ShareTarget.FLAG} %F
                """
            },
            // GNOME: under Scripts, with the file names after the script's.
            Entry("nautilus", "nautilus/scripts/$NAME", runs = true) { launcher ->
                """
                #!/bin/sh
                exec '$launcher' ${ShareTarget.FLAG} "${'$'}@"
                """
            },
            // Xfce: under Send To.
            Entry("thunar", "Thunar/sendto/estuary-share.desktop", runs = false) { launcher ->
                """
                [Desktop Entry]
                Type=Application
                Name=$NAME
                Icon=chat.estuary
                Exec="$launcher" ${ShareTarget.FLAG} %F
                """
            },
        ).map { entry -> Entry(entry.program, entry.path, entry.runs) { entry.content(it).trimIndent().trim() + "\n" } }

        /** This computer's; never available elsewhere than on Linux. */
        val system: FileManagerMenu by lazy {
            FileManagerMenu(
                launcher = DesktopPaths.launcher.takeIf { DesktopPaths.isLinux },
                dataHome = File(
                    System.getenv("XDG_DATA_HOME")?.takeIf { it.isNotBlank() }
                        ?: File(System.getProperty("user.home"), ".local/share").path,
                ),
                installed = { program ->
                    System.getenv("PATH").orEmpty().split(File.pathSeparator).any { File(it, program).canExecute() }
                },
            )
        }
    }
}
