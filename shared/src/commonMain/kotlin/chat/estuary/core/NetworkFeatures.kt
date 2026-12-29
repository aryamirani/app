package chat.estuary.core

/**
 * What the chats of a network can do. Screens ask for the thing they're about to offer rather
 * than for the network: with three networks, "not Matrix" no longer means WhatsApp, nor the
 * reverse. What only one network has (a WhatsApp channel, a Matrix space's settings) still asks
 * for that network by name.
 */
class NetworkFeatures(
    /** Messages can be reacted to. */
    val reactions: Boolean,
    /** "@" suggests people, who are told they were named. */
    val mentions: Boolean,
    /** Polls, places and contacts can be sent. */
    val cards: Boolean,
    val voiceMessages: Boolean,
    /** Stickers, and pictures from the keyboard sent as such. */
    val stickers: Boolean,
    /** Messages can be pinned in the chat. */
    val pins: Boolean,
    /** Someone's message in a group can be answered in a chat with only them. */
    val privateReplies: Boolean,
    /** Messages can be sent later. */
    val scheduling: Boolean,
    /**
     * What's sent goes out as one mail with all its files, once the user has seen it
     * (`MailSender`); else at once, each file as a message of its own.
     */
    val previews: Boolean,
    /** People can be blocked. */
    val blocking: Boolean,
    /** Chats can be end-to-end encrypted. */
    val encryption: Boolean,
    /** The account has a picture and a status or About of its own, and privacy settings. */
    val profiles: Boolean,
)

private val chatFeatures = NetworkFeatures(
    reactions = true,
    mentions = true,
    cards = true,
    voiceMessages = true,
    stickers = true,
    pins = true,
    privateReplies = true,
    scheduling = true,
    previews = false,
    blocking = true,
    encryption = true,
    profiles = true,
)

private val emailFeatures = NetworkFeatures(
    // Asked before each (`MailReactionSheet`): it's a mail of its own.
    reactions = true,
    mentions = false,
    cards = false,
    voiceMessages = false,
    stickers = false,
    pins = false,
    privateReplies = false,
    scheduling = false,
    previews = true,
    blocking = false,
    encryption = false,
    profiles = false,
)

val NetworkKind.features: NetworkFeatures
    get() = when (this) {
        NetworkKind.MATRIX, NetworkKind.WHATS_APP -> chatFeatures
        NetworkKind.EMAIL -> emailFeatures
    }

/** A mailbox whose owner signs in on Microsoft's page: it has no password to change. */
val Account.isAtMicrosoft: Boolean
    get() = (details as? AccountDetails.Email)?.provider == EmailProvider.MICROSOFT
