package chat.estuary.ui.timeline

import chat.estuary.app.AppServices
import chat.estuary.core.EventContent
import chat.estuary.core.MediaInfo
import chat.estuary.core.MessageBody
import chat.estuary.core.TimelineEvent
import chat.estuary.platform.FileToSave
import chat.estuary.platform.savedName
import kotlinx.coroutines.launch

/** The file of [event] (a picture, video, audio or file message), if it has one. */
fun TimelineEvent.attachedMedia(): MediaInfo? = ((content as? EventContent.Message)?.body as? MessageBody.Media)?.media

/**
 * Saves the files of [events] (an album, a selection) for the user, as "Save to device" does one:
 * each downloaded first if need be, then one message for all.
 */
fun saveMediaForUser(app: AppServices, accountId: String, events: List<TimelineEvent>) {
    val media = events.mapNotNull { event -> event.attachedMedia()?.let { event to it } }
    if (media.isEmpty() || accountId.isEmpty()) return
    app.appScope.launch {
        val files = media.mapNotNull { (event, info) ->
            runCatching { app.core.get().loadMedia(accountId, info.source) }.getOrNull()
                ?.let { path -> FileToSave(path, info.mimetype, savedName(path, info.mimetype, info.filename, event.timestampMs.toLong())) }
        }
        app.platform.saveAllForUser(files, total = media.size)
    }
}
