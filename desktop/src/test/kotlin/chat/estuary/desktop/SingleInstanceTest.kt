package chat.estuary.desktop

import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.nio.file.Files

class SingleInstanceTest {
    @Test
    fun aSecondLaunchActivatesTheFirst() = runBlocking {
        val dir = Files.createTempDirectory("estuary-instance").toFile()
        assertTrue(SingleInstance.acquire(dir))
        // The lock is held (in this JVM it shows as an overlapping lock, like another process's).
        // Twice, before the window is there to follow the requests.
        assertFalse(SingleInstance.acquire(dir))
        assertFalse(SingleInstance.acquire(dir))
        delay(500)
        withTimeout(5_000) { SingleInstance.activations.first() }
        // Both were for the one window, shown once.
        assertNull(withTimeoutOrNull(300) { SingleInstance.activations.first() })
        // And one that comes later.
        assertFalse(SingleInstance.acquire(dir))
        withTimeout(5_000) { SingleInstance.activations.first() }
    }
}
