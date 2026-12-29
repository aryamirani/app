package chat.estuary

import android.app.ActivityManager
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import chat.estuary.service.SyncService
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class SyncServiceTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val context = instrumentation.targetContext

    @Suppress("DEPRECATION") // Still lists the app's own services.
    private fun running() = context.getSystemService(ActivityManager::class.java)
        .getRunningServices(Int.MAX_VALUE).any { it.service.className == SyncService::class.java.name }

    private fun waitUntil(running: Boolean) {
        repeat(100) {
            if (running() == running) return
            Thread.sleep(100)
        }
        assertTrue("still ${if (running) "stopped" else "running"}", false)
    }

    /** As after an update with nothing to keep connected. Android ends the app if this goes wrong. */
    @Test
    fun canBeStoppedBeforeItHasStarted() {
        // On the main thread, so the service can't start in between.
        instrumentation.runOnMainSync {
            SyncService.start(context)
            SyncService.stop()
        }
        Thread.sleep(1_000)
        waitUntil(running = false)
    }

    @Test
    fun staysWhileHeldAndStopsAfter() {
        SyncService.keepAlive(context)
        waitUntil(running = true)
        SyncService.stop()
        Thread.sleep(2_000)
        assertTrue("stopped while held", running())
        SyncService.release(context)
        waitUntil(running = false)
    }
}
