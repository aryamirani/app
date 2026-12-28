package chat.estuary.ui.common

import chat.estuary.app.AppServices
import chat.estuary.core.OwnProfile

/** The user's own profiles as last read, by account: shown while they're read again. Main thread. */
private val profiles = LruCache<String, OwnProfile>(16)

fun lastOwnProfile(accountId: String): OwnProfile? = profiles[accountId]

/** Asks the account's server, which can take a while: show [lastOwnProfile] meanwhile. */
suspend fun AppServices.ownProfile(accountId: String): OwnProfile =
    core.get().ownProfile(accountId).also { profiles.put(accountId, it) }
