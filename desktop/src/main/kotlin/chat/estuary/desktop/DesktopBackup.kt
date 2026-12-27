package chat.estuary.desktop

import chat.estuary.backup.AppBackup
import chat.estuary.backup.BackupException
import chat.estuary.backup.BackupFile
import chat.estuary.prefs.PropertiesFileStore
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.w3c.dom.Element
import java.io.File
import java.io.IOException
import java.net.URI
import javax.xml.parsers.DocumentBuilderFactory
import kotlin.system.exitProcess

/**
 * The backup file on the desktop ([BackupFile]: the same as Android's, so a backup moves between
 * them both ways): the core's data and store key, the settings (properties files) and the app's
 * own folders. A restore is unpacked beside the current data, then put in place by
 * [applyPendingRestore] when the app starts again ([restart]). An Android backup's settings are
 * turned into the desktop's.
 */
internal class DesktopBackup(private val app: DesktopApp) : AppBackup {

    override suspend fun export(destination: String, passphrase: CharArray) = withContext(Dispatchers.IO) {
        translated {
            val snapshot = DesktopPaths.cacheDir.resolve("backup-${System.nanoTime()}")
            try {
                app.core.get().snapshotData(snapshot.resolve("core").absolutePath)
                val storeKey = DesktopStoreKey.getOrCreate(DATA)
                fileOf(destination).outputStream().use { raw ->
                    BackupFile.write(raw, passphrase) { zip ->
                        val manifest = BackupFile.manifest("desktop", desktopAppVersion(), System.currentTimeMillis())
                        BackupFile.addEntry(zip, BackupFile.MANIFEST, manifest.toByteArray())
                        BackupFile.addEntry(zip, BackupFile.STORE_KEY, storeKey)
                        BackupFile.addTree(zip, snapshot.resolve("core"), "core/")
                        // The files themselves are read: with the changes made just now.
                        app.flushStores()
                        DATA.listFiles().orEmpty()
                            .filter { it.isFile && it.name.endsWith(".properties") && it.nameWithoutExtension !in DEVICE_SETTINGS }
                            .forEach { BackupFile.addFile(zip, it, "prefs/${it.name}") }
                        DATA.listFiles().orEmpty()
                            .filter { it.isDirectory && it.name !in NOT_FILES }
                            .forEach { BackupFile.addTree(zip, it, "files/${it.name}/") }
                    }
                }
            } finally {
                snapshot.deleteRecursively()
            }
        }
    }

    override suspend fun prepareRestore(source: String, passphrase: CharArray) = withContext(Dispatchers.IO) {
        translated {
            val staging = DATA.resolve(STAGING)
            val pending = DATA.resolve(PENDING)
            pending.delete()
            try {
                fileOf(source).inputStream().use { BackupFile.read(it, passphrase, staging) }
                pending.createNewFile()
            } catch (e: Exception) {
                staging.deleteRecursively()
                throw e
            }
        }
    }

    /** Starts Estuary again (the packaged app; a run from Gradle just ends) and quits this one. */
    override fun restart() {
        val me = ProcessHandle.current()
        DesktopPaths.launcher?.let { command ->
            // The new one waits for this one to end, which holds the single-instance lock.
            val _ = runCatching { ProcessBuilder(command, AFTER_PID, me.pid().toString()).start() }
        }
        exitProcess(0)
    }

    private inline fun translated(block: () -> Unit) {
        try {
            block()
        } catch (e: IOException) {
            throw BackupException(e.message)
        }
    }

    companion object {
        /** `--after-pid <pid>`: wait for that process to end before starting (a restart). */
        const val AFTER_PID = "--after-pid"

        private val DATA = DesktopPaths.dataDir
        private const val PENDING = "restore-pending"
        private const val STAGING = "restore-staging"
        private const val BEFORE_RESTORE = "core.before-restore"

        /** Settings that belong to this computer: the tray hint, the passcode, the MCP server. */
        private val DEVICE_SETTINGS = setOf("desktop", "app_lock", DesktopMcpHost.STORE)

        /** Folders in the data folder that aren't the app's own files. */
        private val NOT_FILES = setOf("core", "cache", STAGING, BEFORE_RESTORE)

        private fun fileOf(location: String) = if (location.startsWith("file:")) File(URI(location)) else File(location)

        /**
         * Puts a prepared restore in place: first thing in `main`, before the core or any
         * settings are opened. The data and the store key that opens it change together: if either
         * can't, both stay (or go back to) what they were, and Estuary starts as before.
         */
        fun applyPendingRestore(
            data: File = DATA,
            readKey: (File) -> ByteArray = DesktopStoreKey::getOrCreate,
            replaceKey: (File, ByteArray) -> Unit = DesktopStoreKey::replace,
        ) {
            val pending = data.resolve(PENDING)
            if (!pending.exists()) return
            val staging = data.resolve(STAGING)
            val staged = staging.resolve("core")
            val core = data.resolve("core")
            val old = data.resolve(BEFORE_RESTORE)
            try {
                if (old.exists()) {
                    // An earlier try ended halfway (the computer went off): first back to its start.
                    // With both there, [old] is only what a finished restore couldn't delete.
                    if (core.exists() && staged.exists()) old.deleteRecursively() else putBack(core, staged, old)
                }
                // Checked before anything is touched.
                val key = staging.resolve(BackupFile.STORE_KEY).readBytes()
                if (key.size != DesktopStoreKey.KEY_BYTES) throw IOException("the backup's store key is damaged")
                if (!staged.isDirectory) throw IOException("the backup has no data")
                swapIn(data, core, staged, old, key, readKey, replaceKey)
            } catch (e: HalfRestored) {
                // Starting now would open the wrong data, or none. The next start tries again.
                throw e
            } catch (e: Throwable) { // Also a system library that doesn't load.
                System.err.println("Cannot restore the backup: $e")
                pending.delete()
                staging.deleteRecursively()
                return
            }
            // The accounts and chats are in: settings that can't be read don't undo that.
            try {
                restoreSettings(data, staging)
            } catch (e: Exception) {
                System.err.println("Cannot restore all of the backup's settings: $e")
            }
            // In this order: with the mark still there, the next start would undo a restore.
            pending.delete()
            old.deleteRecursively()
            staging.deleteRecursively()
            System.err.println("Restored a backup")
        }

        private fun swapIn(
            data: File, core: File, staged: File, old: File, key: ByteArray,
            readKey: (File) -> ByteArray, replaceKey: (File, ByteArray) -> Unit,
        ) {
            // Unreadable (a keyring that lost it): the current data can't be opened anyway.
            val oldKey = if (core.exists()) runCatching { readKey(data) }.getOrNull() else null
            if (core.exists()) move(core, old)
            try {
                move(staged, core)
                replaceKey(data, key)
            } catch (e: Throwable) {
                putBack(core, staged, old)
                // The new key may have been stored before the failure.
                if (oldKey != null && runCatching { readKey(data) }.getOrNull()?.contentEquals(oldKey) != true) {
                    runCatching { replaceKey(data, oldKey) }.onFailure(e::addSuppressed)
                }
                throw e
            }
        }

        /** The data as it was before [swapIn]: the backup's back in [staged], the current in [core]. */
        private fun putBack(core: File, staged: File, old: File) {
            try {
                if (core.exists()) {
                    staged.parentFile.mkdirs()
                    move(core, staged)
                }
                if (old.exists()) move(old, core)
            } catch (e: IOException) {
                throw HalfRestored(e)
            }
        }

        private class HalfRestored(cause: IOException) :
            IOException("A restore stopped halfway and the data couldn't be put back; it's kept in $BEFORE_RESTORE", cause)

        private fun move(from: File, to: File) {
            if (!from.renameTo(to)) throw IOException("cannot move ${from.name} to ${to.name}")
        }

        private fun restoreSettings(data: File, staging: File) {
            staging.resolve("prefs").listFiles().orEmpty().forEach { prefs ->
                when {
                    prefs.nameWithoutExtension in DEVICE_SETTINGS -> Unit
                    prefs.name.endsWith(".properties") -> prefs.copyTo(data.resolve(prefs.name), overwrite = true)
                    // An Android backup: SharedPreferences, the same stores by name.
                    prefs.name.endsWith(".xml") -> importAndroidPrefs(prefs, data.resolve(prefs.nameWithoutExtension + ".properties"))
                }
            }
            staging.resolve("files").listFiles().orEmpty().forEach { file ->
                file.copyRecursively(data.resolve(file.name), overwrite = true)
            }
        }

        /** An Android SharedPreferences file's values, into the desktop's properties store [into]. */
        internal fun importAndroidPrefs(xml: File, into: File) {
            val factory = DocumentBuilderFactory.newInstance().apply {
                // A settings file has no business with DTDs or outside entities.
                setFeature("http://apache.org/xml/features/disallow-doctype-decl", true)
                isExpandEntityReferences = false
            }
            val root = factory.newDocumentBuilder().parse(xml).documentElement
            val store = PropertiesFileStore(into)
            store.edit {
                val nodes = root.childNodes
                for (i in 0 until nodes.length) {
                    val element = nodes.item(i) as? Element ?: continue
                    val key = element.getAttribute("name").takeIf { it.isNotEmpty() } ?: continue
                    when (element.tagName) {
                        "string" -> putString(key, element.textContent)
                        "boolean" -> putBoolean(key, element.getAttribute("value").toBoolean())
                        "int" -> element.getAttribute("value").toIntOrNull()?.let { putInt(key, it) }
                        "float" -> element.getAttribute("value").toFloatOrNull()?.let { putFloat(key, it) }
                        // Kept as text: the desktop's store reads numbers from text.
                        "long" -> putString(key, element.getAttribute("value"))
                        "set" -> {
                            val members = element.getElementsByTagName("string")
                            putStringSet(key, (0 until members.length).map { members.item(it).textContent }.toSet())
                        }
                    }
                }
            }
            store.flush()
        }
    }
}
