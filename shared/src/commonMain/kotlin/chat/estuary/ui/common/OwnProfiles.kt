package chat.estuary.ui.common

import chat.estuary.app.AppServices
import chat.estuary.core.OwnProfile
import chat.estuary.platform.epochMillis
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

private class ReadProfile(val profile: OwnProfile, val atMs: Long)

/** The user's own profiles as last read, by account: shown while they're read again. Main thread. */
private val profiles = LruCache<String, ReadProfile>(16)
private val reading = HashMap<String, Mutex>()

fun lastOwnProfile(accountId: String): OwnProfile? = profiles[accountId]?.profile

/**
 * The user's profile on an account, asked of its server only if the last one read is older than
 * [maxAgeMs]: WhatsApp limits how often it may be asked, and may restrict an account that asks too
 * much. It can take a while: show [lastOwnProfile] meanwhile.
 */
suspend fun AppServices.ownProfile(accountId: String, maxAgeMs: Long = OWN_PROFILE_MAX_AGE_MS): OwnProfile =
    recentProfile(accountId, maxAgeMs) { core.get().ownProfile(accountId) }

/** The user changed their profile: the last one read shows until it's asked for again, next time. */
fun ownProfileChanged(accountId: String) {
    lastOwnProfile(accountId)?.let { profiles.put(accountId, ReadProfile(it, atMs = 0)) }
}

internal suspend fun recentProfile(accountId: String, maxAgeMs: Long, read: suspend () -> OwnProfile): OwnProfile =
    // One at a time: several places want it as the app starts.
    reading.getOrPut(accountId) { Mutex() }.withLock {
        profiles[accountId]?.takeIf { epochMillis() - it.atMs < maxAgeMs }?.profile
            ?: read().also { profiles.put(accountId, ReadProfile(it, epochMillis())) }
    }

private const val OWN_PROFILE_MAX_AGE_MS = 60 * 60_000L
