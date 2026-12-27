package chat.estuary.desktop

import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

class ShareTargetTest {
    @get:Rule
    val folder = TemporaryFolder()

    @Test
    fun filesComeFromTheCommandLine() {
        val photo = folder.newFile("a photo ü.jpg")
        val shared = ShareTarget.received(arrayOf(ShareTarget.FLAG, photo.path, photo.path, folder.root.path, "/gone.txt"))
        assertEquals(SharedIn(null, listOf(photo.path)), shared)
        assertEquals(listOf(photo.toURI().toString()), shared!!.payload().uris)
        assertNull(ShareTarget.received(arrayOf(ShareTarget.FLAG, "/gone.txt")))
        assertNull(ShareTarget.received(arrayOf("--background")))
    }

    @Test
    fun aLaterLaunchHandsItsShareToTheRunningOne() = runBlocking {
        val shared = SharedIn("two\n\"lines\" 😭", listOf(folder.newFile("it's one ü.txt").path))
        assertEquals(shared, SharedIn.fromJson(shared.toJson()))
        assertNull(SharedIn.fromJson("not json"))
        val data = folder.newFolder()
        assertTrue(SingleInstance.acquire(data))
        assertFalse(SingleInstance.acquire(data, shared))
        assertEquals(shared, withTimeout(5_000) { SingleInstance.shares.first() })
        // The first launch's own.
        assertTrue(SingleInstance.acquire(folder.newFolder(), shared))
        assertEquals(shared, withTimeout(5_000) { SingleInstance.shares.first() })
    }

    @Test
    fun theMenuIsAddedOnlyWhereItsFileManagerIs() {
        val launcher = folder.newFile("Estuary One.AppImage")
        val home = folder.newFolder()
        val menu = FileManagerMenu(launcher.path, home) { it == "nemo" || it == "nautilus" }
        assertTrue(menu.available)
        assertFalse(menu.isOn())
        assertTrue(menu.set(true))
        assertEquals(
            listOf("nautilus/scripts/Share with Estuary", "nemo/actions/estuary-share.nemo_action"),
            home.walk().filter(File::isFile).map { it.relativeTo(home).invariantSeparatorsPath }.sorted().toList(),
        )
        val action = home.resolve("nemo/actions/estuary-share.nemo_action")
        assertTrue(action.readText().contains("Exec=\"${launcher.path}\" --share %F\n"))
        assertTrue(home.resolve("nautilus/scripts/Share with Estuary").run { canExecute() && readText().startsWith("#!/bin/sh\n") })

        // Another copy that's still there keeps its entries; one that's gone doesn't.
        val newer = folder.newFile("Estuary Two.AppImage")
        FileManagerMenu(newer.path, home) { true }.refresh()
        assertTrue(action.readText().contains("One"))
        assertTrue(launcher.delete())
        FileManagerMenu(newer.path, home) { it == "nemo" || it == "nautilus" }.refresh()
        assertTrue(action.readText().contains("Two"))

        assertTrue(menu.set(false))
        assertFalse(menu.isOn())
        assertFalse(FileManagerMenu(null, home) { true }.available)
    }
}
