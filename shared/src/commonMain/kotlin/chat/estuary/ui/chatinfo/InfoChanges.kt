package chat.estuary.ui.chatinfo

import chat.estuary.app.AppServices
import chat.estuary.core.ChatChange
import chat.estuary.core.ChatDetails
import chat.estuary.core.ChatMember
import chat.estuary.core.ChatRef
import chat.estuary.core.ChatRole
import chat.estuary.core.MemberAction
import chat.estuary.core.MemberState
import chat.estuary.core.NetworkKind
import chat.estuary.core.NotificationLevel
import chat.estuary.core.PowerLevels
import chat.estuary.core.PowerRequirement
import chat.estuary.ui.common.ServerChanges
import chat.estuary.ui.common.save
import kotlinx.coroutines.Deferred

/** A change made in a chat's info. */
sealed interface InfoChange {
    data class Setting(val change: ChatChange) : InfoChange

    data class Member(val userId: String, val action: MemberAction) : InfoChange
}

val infoChanges = ServerChanges<ChatRef, InfoChange>()

data class BlockChange(val userId: String, val on: Boolean)

/** People being blocked or unblocked, by account. */
val blockChanges = ServerChanges<String, BlockChange>()

/** Blocks [userId] or not; the result says whether it worked. */
@IgnorableReturnValue
fun AppServices.setBlocked(accountId: String, userId: String, on: Boolean): Deferred<Boolean> =
    save(blockChanges, accountId, BlockChange(userId, on)) { block(accountId, userId, on) }

/** These details with [change] made, or `null` where only reading them again tells. */
fun ChatDetails.with(change: ChatChange): ChatDetails? = when (change) {
    is ChatChange.Name -> copy(name = change.name)
    is ChatChange.Topic -> copy(topic = change.topic.ifEmpty { null })
    is ChatChange.Notifications -> copy(notifications = change.level, mutedUntilMs = null)
    is ChatChange.MuteUntil -> copy(notifications = NotificationLevel.MUTE, mutedUntilMs = change.untilMs)
    is ChatChange.JoinRule -> copy(joinRule = change.rule)
    is ChatChange.HistoryVisibility -> copy(historyVisibility = change.visibility)
    is ChatChange.GuestAccess -> copy(guestAccess = change.allowed)
    is ChatChange.Directory -> copy(inDirectory = change.listed)
    is ChatChange.EnableEncryption -> copy(isEncrypted = true)
    is ChatChange.CanonicalAlias -> copy(canonicalAlias = change.alias)
    is ChatChange.PowerRequirement -> copy(powerLevels = powerLevels?.with(change.key, change.level))
    is ChatChange.ServerAcl -> copy(serverAcl = change.acl)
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

private fun PowerLevels.with(key: String, level: Long): PowerLevels = when (key) {
    "users_default" -> copy(usersDefault = level)
    "events_default" -> copy(eventsDefault = level)
    "state_default" -> copy(stateDefault = level)
    "invite" -> copy(invite = level)
    "kick" -> copy(kick = level)
    "ban" -> copy(ban = level)
    "redact" -> copy(redact = level)
    "notifications.room" -> copy(roomNotification = level)
    else -> copy(events = events.filter { it.key != key } + PowerRequirement(key, level))
}

/** This member after [action]; `null` once they aren't in the list any more. */
private fun ChatMember.after(action: MemberAction, network: NetworkKind): ChatMember? = when (action) {
    is MemberAction.Kick, is MemberAction.Unban -> null
    is MemberAction.Ban -> if (network == NetworkKind.WHATS_APP) null else copy(state = MemberState.BANNED)
    is MemberAction.SetRole -> copy(
        role = action.role,
        level = when (action.role) {
            ChatRole.OWNER, ChatRole.ADMIN -> if (network == NetworkKind.WHATS_APP) 50 else 100
            ChatRole.MODERATOR -> 50
            ChatRole.MEMBER -> 0
        },
    )
    is MemberAction.SetLevel -> copy(
        role = when {
            action.level >= 100 -> ChatRole.ADMIN
            action.level >= 50 -> ChatRole.MODERATOR
            else -> ChatRole.MEMBER
        },
        level = action.level,
    )
    is MemberAction.AnswerRequest -> when {
        !action.approve -> null
        network == NetworkKind.WHATS_APP -> copy(state = MemberState.JOINED)
        else -> copy(state = MemberState.INVITED)
    }
}

/** What was read of a chat, with [changes] its server took that the answer may lack. */
internal fun ChatInfoState.with(changes: List<InfoChange>): ChatInfoState = changes.fold(this) { state, change ->
    when (change) {
        is InfoChange.Setting -> state.copy(details = state.details?.let { it.with(change.change) ?: it })
        is InfoChange.Member -> state.copy(
            members = state.members?.mapNotNull { member ->
                if (member.userId != change.userId) member else member.after(change.action, state.details?.chat?.network ?: return@mapNotNull member)
            },
        )
    }
}
