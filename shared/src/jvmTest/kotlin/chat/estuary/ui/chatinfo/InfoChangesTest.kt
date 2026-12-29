package chat.estuary.ui.chatinfo

import chat.estuary.core.ChatAbilities
import chat.estuary.core.ChatChange
import chat.estuary.core.ChatDetails
import chat.estuary.core.ChatMember
import chat.estuary.core.ChatRef
import chat.estuary.core.ChatRole
import chat.estuary.core.JoinRule
import chat.estuary.core.MemberAction
import chat.estuary.core.MemberState
import chat.estuary.core.NetworkKind
import chat.estuary.core.NotificationLevel
import chat.estuary.core.PowerLevels
import chat.estuary.core.PowerRequirement
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** What a chat's info shows once its server took a change, until it's read again. */
class InfoChangesTest {
    private fun state(network: NetworkKind) = ChatInfoState(
        details = ChatDetails(
            chat = ChatRef("a", network, "chat"),
            name = "Team",
            topic = "Plans",
            avatarUrl = null,
            isDirect = false,
            isSpace = false,
            isEncrypted = false,
            memberCount = 2u,
            ownRole = ChatRole.ADMIN,
            ownLevel = 100,
            can = ChatAbilities(
                send = true, rename = true, changeTopic = true, changeAvatar = true, invite = true, kick = true, ban = true,
                changeRoles = true, changeJoinRule = true, changeHistory = true, changeGuestAccess = true, enableEncryption = true,
                changeAliases = true, changeServerAcl = true, upgrade = true, pin = true, deleteOthers = true,
                changeGroupSettings = true, manageRooms = true,
            ),
            notifications = NotificationLevel.ALL,
            peerId = null,
            peerBlocked = null,
            createdMs = null,
            roomVersion = null,
            canonicalAlias = null,
            altAliases = emptyList(),
            joinRule = JoinRule.Invite,
            historyVisibility = null,
            guestAccess = null,
            inDirectory = null,
            powerLevels = PowerLevels(0, 0, 50, 0, 50, 50, 50, 50, listOf(PowerRequirement("m.room.name", 50))),
            serverAcl = null,
            onlyAdminsSend = null,
            onlyAdminsEditInfo = null,
            onlyAdminsAdd = null,
            approvalRequired = null,
            disappearingSeconds = null,
        ),
        members = listOf(
            ChatMember("asha", "Asha", null, ChatRole.MEMBER, 0, MemberState.JOINED, label = null, isOwn = false),
            ChatMember("ravi", "Ravi", null, ChatRole.MEMBER, 0, MemberState.REQUESTED, label = null, isOwn = false),
        ),
    )

    private fun ChatInfoState.after(vararg changes: ChatChange) = with(changes.map { InfoChange.Setting(it) }).details!!

    private fun ChatInfoState.after(userId: String, action: MemberAction) = with(listOf(InfoChange.Member(userId, action))).members!!

    @Test
    fun settingsShowTheChangesInOrder() {
        val room = state(NetworkKind.MATRIX)
        assertEquals(JoinRule.Public, room.after(ChatChange.JoinRule(JoinRule.Public)).joinRule)
        val muted = room.after(ChatChange.Name("Crew"), ChatChange.Topic(""), ChatChange.MuteUntil(5), ChatChange.MuteUntil(9))
        assertEquals("Crew", muted.name)
        assertNull(muted.topic)
        assertEquals(NotificationLevel.MUTE to 9L, muted.notifications to muted.mutedUntilMs)
        assertNull(room.after(ChatChange.MuteUntil(5), ChatChange.Notifications(NotificationLevel.ALL)).mutedUntilMs)
    }

    @Test
    fun permissionsKeepTheOthers() {
        val levels = state(NetworkKind.MATRIX)
            .after(ChatChange.PowerRequirement("m.room.topic", 100), ChatChange.PowerRequirement("invite", 50)).powerLevels!!
        assertEquals(mapOf("m.room.name" to 50L, "m.room.topic" to 100L), levels.events.associate { it.key to it.level })
        assertEquals(50L, levels.invite)
        assertEquals(50L, levels.kick)
    }

    @Test
    fun membersChangeAsOnTheirNetwork() {
        val room = state(NetworkKind.MATRIX)
        val group = state(NetworkKind.WHATS_APP)
        assertEquals(100L, room.after("asha", MemberAction.SetRole(ChatRole.ADMIN))[0].level)
        assertEquals(50L, group.after("asha", MemberAction.SetRole(ChatRole.ADMIN))[0].level)
        assertEquals(ChatRole.MODERATOR, room.after("asha", MemberAction.SetLevel(60))[0].role)
        assertEquals(listOf("ravi"), room.after("asha", MemberAction.Kick(null)).map { it.userId })
        assertEquals(MemberState.BANNED, room.after("asha", MemberAction.Ban(null))[0].state)
        // A Matrix knock is answered with an invitation; WhatsApp puts them in.
        assertEquals(MemberState.INVITED, room.after("ravi", MemberAction.AnswerRequest(true))[1].state)
        assertEquals(MemberState.JOINED, group.after("ravi", MemberAction.AnswerRequest(true))[1].state)
        assertEquals(listOf("asha"), group.after("ravi", MemberAction.AnswerRequest(false)).map { it.userId })
    }
}
