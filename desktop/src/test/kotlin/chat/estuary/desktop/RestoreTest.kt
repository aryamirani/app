package chat.estuary.desktop

import chat.estuary.backup.BackupFile
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.io.IOException

/** Putting a prepared restore in place: the data and its key together, or neither. */
class RestoreTest {
    @get:Rule
    val folder = TemporaryFolder()

    private val oldKey = ByteArray(32) { 1 }
    private val newKey = ByteArray(32) { 2 }

    /** The system's key store. */
    private var key = oldKey

    private val data get() = folder.root
    private val staging get() = data.resolve("restore-staging")
    private val before get() = data.resolve("core.before-restore")

    @Before
    fun prepare() {
        write("core/db", "old")
        write("app_prefs.properties", "a=old")
        write("restore-staging/core/db", "new")
        write("restore-staging/prefs/app_prefs.properties", "a=new")
        write("restore-staging/prefs/app_lock.properties", "a=theirs")
        write("restore-staging/files/wallpapers/one", "picture")
        staging.resolve(BackupFile.STORE_KEY).writeBytes(newKey)
        write("restore-pending", "")
    }

    private fun write(path: String, text: String) = data.resolve(path).run {
        parentFile.mkdirs()
        writeText(text)
    }

    private fun read(path: String) = data.resolve(path).readText()

    private fun apply(replace: (File, ByteArray) -> Unit = { _, new -> key = new }) =
        DesktopBackup.applyPendingRestore(data, { key }, replace)

    private fun assertRestored() {
        assertEquals("new", read("core/db"))
        assertArrayEquals(newKey, key)
        assertNothingLeft()
    }

    private fun assertAsBefore() {
        assertEquals("old", read("core/db"))
        assertArrayEquals(oldKey, key)
        assertEquals("a=old", read("app_prefs.properties"))
        assertNothingLeft()
    }

    private fun assertNothingLeft() {
        assertFalse(before.exists())
        assertFalse(staging.exists())
        assertFalse(data.resolve("restore-pending").exists())
    }

    @Test
    fun everythingIsPutInPlace() {
        apply()
        assertRestored()
        assertEquals("a=new", read("app_prefs.properties"))
        assertEquals("picture", read("wallpapers/one"))
        assertFalse("another computer's passcode", data.resolve("app_lock.properties").exists())
    }

    @Test
    fun aKeyThatCannotBeStoredLeavesTheOldDataWithItsKey() {
        apply { _, _ -> throw IOException("no keyring") }
        assertAsBefore()
    }

    @Test
    fun aKeyStoredBeforeTheFailureIsPutBack() {
        apply { _, new ->
            key = new
            if (new.contentEquals(newKey)) throw IOException("disk full")
        }
        assertAsBefore()
    }

    @Test
    fun aKeyStoreThatDoesNotLoadIsAFailureToo() {
        apply { _, _ -> throw UnsatisfiedLinkError("Security") }
        assertAsBefore()
    }

    @Test
    fun aDamagedBackupChangesNothing() {
        staging.resolve(BackupFile.STORE_KEY).writeBytes(ByteArray(5))
        apply { _, _ -> error("not to be stored") }
        assertAsBefore()
    }

    @Test
    fun aBackupWithoutDataChangesNothing() {
        staging.resolve("core").deleteRecursively()
        apply { _, _ -> error("not to be stored") }
        assertAsBefore()
    }

    @Test
    fun aNewComputerHasNothingToPutAside() {
        data.resolve("core").deleteRecursively()
        apply()
        assertRestored()
    }

    @Test
    fun aRestoreCutShortBeforeTheNewDataIsDoneAgain() {
        assertTrue(data.resolve("core").renameTo(before))
        apply()
        assertRestored()
    }

    @Test
    fun aRestoreCutShortBeforeTheKeyIsDoneAgain() {
        assertTrue(data.resolve("core").renameTo(before))
        assertTrue(staging.resolve("core").renameTo(data.resolve("core")))
        apply()
        assertRestored()
    }

    @Test
    fun aRestoreCutShortKeepsTheOldDataWhenItFailsTheNextTime() {
        assertTrue(data.resolve("core").renameTo(before))
        assertTrue(staging.resolve("core").renameTo(data.resolve("core")))
        apply { _, _ -> throw IOException("no keyring") }
        assertAsBefore()
    }

    @Test
    fun settingsThatCannotBeReadDoNotUndoTheRestore() {
        write("restore-staging/prefs/broken.xml", "<map")
        apply()
        assertRestored()
    }

    @Test
    fun oldDataThatCannotBePutBackIsKeptAndTheStartStops() {
        // The restored data can't be moved out of the way: a file is where its folder was.
        val failure = assertThrows(IOException::class.java) {
            apply { dir, _ ->
                assertTrue(dir.resolve("restore-staging").deleteRecursively())
                write("restore-staging", "")
                throw IOException("no keyring")
            }
        }
        assertTrue(failure.message, failure.message!!.contains("stopped halfway"))
        assertEquals("old", before.resolve("db").readText())
        assertTrue("tried again at the next start", data.resolve("restore-pending").exists())
    }
}
