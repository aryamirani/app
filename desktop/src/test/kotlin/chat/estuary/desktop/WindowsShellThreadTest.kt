package chat.estuary.desktop

import com.sun.jna.platform.win32.Ole32
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit

class WindowsShellThreadTest {
    @Test(timeout = 20_000)
    fun itsApartmentStaysAfterACall() {
        assumeTrue(DesktopPaths.isWindows)
        val shell = WindowsShellThread("test")
        fun <T> on(call: () -> T): T {
            val done = CompletableFuture<T>()
            assertTrue(shell.run { runCatching(call).fold(done::complete, done::completeExceptionally) })
            return done.get(10, TimeUnit.SECONDS)
        }
        // As the shell does around opening a link.
        val opener = on {
            Ole32.INSTANCE.CoInitializeEx(null, APARTMENT_THREADED)
            Ole32.INSTANCE.CoUninitialize()
            Thread.currentThread()
        }
        assertEquals(opener, on { Thread.currentThread() })
        // Still in a single-threaded one: it can't be entered the other way.
        assertEquals(CHANGED_MODE, on { Ole32.INSTANCE.CoInitializeEx(null, MULTITHREADED).toInt() })
    }

    private companion object {
        const val APARTMENT_THREADED = 0x2
        const val MULTITHREADED = 0x0

        /** RPC_E_CHANGED_MODE. */
        const val CHANGED_MODE = 0x80010106.toInt()
    }
}
