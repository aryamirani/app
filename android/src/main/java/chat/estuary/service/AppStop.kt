package chat.estuary.service

import android.app.ActivityManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.os.Process
import android.util.Log
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.edit
import chat.estuary.EstuaryApplication
import chat.estuary.calls.ActiveCall
import chat.estuary.calls.CallService
import chat.estuary.media.PlaybackService
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/**
 * "Stop Estuary" (Settings › Background): what Android's "force stop" does, but leaving calls,
 * live locations and the servers properly first. Like after a force stop, nothing runs until the
 * user opens the app again ([stopped]): a push, a restart of the phone, an app update or a
 * scheduled message's alarm can still start the process, which then does nothing.
 */
class AppStop(private val app: EstuaryApplication) {
    private val store = app.getSharedPreferences("app_stop", Context.MODE_PRIVATE)

    /** The user stopped Estuary and hasn't opened it since. */
    val stopped: Boolean get() = store.getBoolean(KEY_STOPPED, false)

    private val _stopping = MutableStateFlow(false)

    /** Being stopped now: the app is gone in a moment. */
    val stopping: StateFlow<Boolean> = _stopping.asStateFlow()

    /** The user opened the app (a screen of it), unless that is one coming back while it stops. */
    fun opened() {
        if (stopped && !_stopping.value) store.edit { remove(KEY_STOPPED) }
    }

    /** Stops the app and ends its process. Not tied to a screen: it goes on if that closes. */
    fun stop() {
        if (!_stopping.compareAndSet(expect = false, update = true)) return
        app.appScope.launch(Dispatchers.Main) {
            // Written before anything ends, so that nothing brings the app back meanwhile.
            withContext(Dispatchers.IO) { store.edit(commit = true) { putBoolean(KEY_STOPPED, true) } }
            // Each only as long as it's worth waiting for: without a connection these can't finish.
            withTimeoutOrNull(GOODBYES_MS) { sayGoodbye() } ?: Log.w(TAG, "a call or live location did not end in time")
            // Services stopped like this aren't restarted by Android, unlike killed ones.
            listOf(SyncService::class, PlaybackService::class, CallService::class, LiveLocationService::class).forEach { end(it.java) }
            withTimeoutOrNull(DISCONNECT_MS) { attempt("disconnect") { app.core.get().stop() } }
                ?: Log.w(TAG, "the accounts did not disconnect in time")
            NotificationManagerCompat.from(app).cancelAll()
            app.getSystemService(ActivityManager::class.java)?.appTasks.orEmpty().forEach { it.finishAndRemoveTask() }
            Process.killProcess(Process.myPid())
        }
    }

    /** Leaves the call and stops sharing live locations, so others don't see them go on. */
    private suspend fun sayGoodbye() = coroutineScope {
        launch { attempt("leave the call") { ActiveCall.leaveForStop(app) } }
        LiveLocationService.active.value.keys.forEach { chat ->
            launch { attempt("stop a live location") { app.core.get().stopLiveLocation(chat) } }
        }
    }

    private suspend fun attempt(what: String, block: suspend () -> Unit) {
        runCatching { block() }.onFailure { Log.w(TAG, "cannot $what", it) }
    }

    private fun end(service: Class<out Service>) {
        val _ = runCatching { app.stopService(Intent(app, service)) }
    }

    private companion object {
        const val TAG = "AppStop"
        const val KEY_STOPPED = "stopped"
        const val GOODBYES_MS = 3_000L

        /** A little more than the core gives a WhatsApp connection to close. */
        const val DISCONNECT_MS = 6_000L
    }
}
