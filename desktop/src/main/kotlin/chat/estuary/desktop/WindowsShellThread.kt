package chat.estuary.desktop

import com.sun.jna.Native
import com.sun.jna.platform.win32.Kernel32
import com.sun.jna.platform.win32.Ole32
import com.sun.jna.platform.win32.User32
import com.sun.jna.platform.win32.WinBase
import com.sun.jna.platform.win32.WinNT
import com.sun.jna.platform.win32.WinUser
import com.sun.jna.win32.StdCallLibrary
import com.sun.jna.win32.W32APIOptions
import java.util.concurrent.CountDownLatch
import java.util.concurrent.LinkedBlockingQueue

/**
 * A thread for calls into Windows' shell (its file dialogs, opening links and files): in COM's
 * single-threaded apartment for as long as the app runs, handling window messages between calls as
 * a UI thread does. The shell does work of its own after a call returns and calls back into this
 * thread; with the apartment gone, those calls fail and Windows ends the process. That's so with a
 * thread per dialog, and with a link opened from any other thread: the shell makes an apartment
 * there for the call and ends it.
 */
internal class WindowsShellThread(name: String) {
    private val tasks = LinkedBlockingQueue<() -> Unit>()
    private val wake: WinNT.HANDLE? = runCatching { Kernel32.INSTANCE.CreateEvent(null, false, false, null) }.getOrNull()

    @Volatile
    private var ready = false

    init {
        if (wake != null) {
            val started = CountDownLatch(1)
            Thread({
                ready = Ole32.INSTANCE.CoInitializeEx(null, COINIT_APARTMENTTHREADED or COINIT_DISABLE_OLE1DDE).toInt() >= 0
                started.countDown()
                if (ready) pump()
            }, name).apply { isDaemon = true }.start()
            started.await()
        }
    }

    /** Queues [task], which mustn't throw; false if there's no thread to run it. */
    fun run(task: () -> Unit): Boolean {
        if (!ready) return false
        tasks.add(task)
        Kernel32.INSTANCE.SetEvent(wake)
        return true
    }

    private fun pump() {
        val message = WinUser.MSG()
        val handles = arrayOf(wake)
        while (true) {
            while (true) tasks.poll()?.invoke() ?: break
            Waits.INSTANCE.MsgWaitForMultipleObjects(1, handles, false, WinBase.INFINITE, QS_ALLINPUT)
            while (User32.INSTANCE.PeekMessage(message, null, 0, 0, PM_REMOVE)) {
                User32.INSTANCE.TranslateMessage(message)
                User32.INSTANCE.DispatchMessage(message)
            }
        }
    }

    /** What JNA's User32 doesn't declare. */
    @Suppress("FunctionName")
    private interface Waits : StdCallLibrary {
        fun MsgWaitForMultipleObjects(count: Int, handles: Array<WinNT.HANDLE?>, waitAll: Boolean, milliseconds: Int, wakeMask: Int): Int

        companion object {
            val INSTANCE: Waits = Native.load("user32", Waits::class.java, W32APIOptions.DEFAULT_OPTIONS)
        }
    }

    companion object {
        private const val COINIT_APARTMENTTHREADED = 0x2
        private const val COINIT_DISABLE_OLE1DDE = 0x4
        private const val QS_ALLINPUT = 0x04FF
        private const val PM_REMOVE = 0x0001

        /** Opens links and files; made with the first. (Not the dialogs' thread: one may be open.) */
        val opener by lazy { WindowsShellThread("opening links") }
    }
}
