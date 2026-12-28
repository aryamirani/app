package chat.estuary.ui.common

import chat.estuary.core.EstuaryCore
import chat.estuary.app.AppServices
import chat.estuary.core.ChatChange
import chat.estuary.core.ChatDetails
import chat.estuary.core.CoreException
import chat.estuary.core.NotificationLevel
import chat.estuary.core.userMessage
import chat.estuary.resources.Res
import chat.estuary.resources.instant_settings_failed
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.util.concurrent.ConcurrentHashMap

/** Whose settings are being saved: outlives the screens, so one opened again waits its turn. */
private val turns = ConcurrentHashMap<String, Mutex>()

/**
 * Saves the settings of [owner] (an account, a chat) that live on a server, while the screen
 * already shows them changed ([chat.estuary.prefs.AppPrefs.instantSettings]). Used from the main thread.
 */
class InstantSettings(private val app: AppServices, owner: String) {
    private val turn = turns.getOrPut(owner) { Mutex() }
    private var changes = 0

    val on: Boolean get() = app.prefs.current.instantSettings

    /** What the server has, once earlier changes are saved; `null` if the user changed something meanwhile. */
    suspend fun <T : Any> read(read: suspend () -> T): T? {
        val before = changes
        val value = turn.withLock { read() }
        return value.takeIf { changes == before }
    }

    /**
     * Saves one change after those before it, even if the screen closes. A failure is told in a
     * notification. [reload] then shows what the server really has.
     */
    fun save(reload: () -> Unit, change: suspend () -> Unit) {
        changes++
        app.appScope.launch(Dispatchers.Main) {
            try {
                turn.withLock { change() }
            } catch (e: CoreException) {
                app.tellFailed(e)
            }
            reload()
        }
    }
}

/** A change that couldn't be saved: a notification if it already showed ([InstantSettings]), else a toast. */
fun AppServices.tellFailed(e: Throwable) =
    if (prefs.current.instantSettings) {
        platform.notify(Res.string.instant_settings_failed.with(), e.userMessage().asUiText())
    } else {
        platform.toast(e.userMessage().asUiText(), long = true)
    }

/** Makes [change] through the core, which shows it at once and undoes it if it fails; goes on when the screen closes. */
fun AppServices.changeNow(change: suspend EstuaryCore.() -> Unit) {
    appScope.launch {
        try {
            core.get().change()
        } catch (e: CoreException) {
            tellFailed(e)
        }
    }
}

/** These details with [change] made, or `null` when only the server can tell what it does. */
fun ChatDetails.with(change: ChatChange): ChatDetails? = when (change) {
    is ChatChange.Notifications -> copy(notifications = change.level, mutedUntilMs = null)
    is ChatChange.MuteUntil -> copy(notifications = NotificationLevel.MUTE, mutedUntilMs = change.untilMs)
    is ChatChange.JoinRule -> copy(joinRule = change.rule)
    is ChatChange.HistoryVisibility -> copy(historyVisibility = change.visibility)
    is ChatChange.GuestAccess -> copy(guestAccess = change.allowed)
    is ChatChange.Directory -> copy(inDirectory = change.listed)
    is ChatChange.OnlyAdminsSend -> copy(onlyAdminsSend = change.on)
    is ChatChange.OnlyAdminsEditInfo -> copy(onlyAdminsEditInfo = change.on)
    is ChatChange.OnlyAdminsAdd -> copy(onlyAdminsAdd = change.on)
    is ChatChange.OnlyAdminsShareLink -> copy(onlyAdminsShareLink = change.on)
    is ChatChange.ApprovalRequired -> copy(approvalRequired = change.on)
    is ChatChange.Disappearing -> copy(disappearingSeconds = change.seconds)
    is ChatChange.AdminReports -> copy(adminReports = change.on)
    is ChatChange.RestrictForwarded -> copy(restrictForwarded = change.on)
    is ChatChange.HistoryForNewMembers -> copy(historyForNewMembers = change.on)
    else -> null
}
