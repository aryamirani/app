package chat.estuary.ui.email

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.VerticalDivider
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import chat.estuary.app.AppServices
import chat.estuary.app.LocalApp
import chat.estuary.core.ChatRef
import chat.estuary.core.CoreException
import chat.estuary.core.EmailPerson
import chat.estuary.core.EmailPreview
import chat.estuary.core.EmailQuote
import chat.estuary.core.FormattedText
import chat.estuary.core.MediaUpload
import chat.estuary.core.userMessage
import chat.estuary.platform.localDateTimeText
import chat.estuary.platform.toast
import chat.estuary.resources.*
import chat.estuary.ui.common.SheetDialog
import chat.estuary.ui.timeline.MessageText
import kotlin.time.Duration.Companion.milliseconds
import kotlin.time.TimeSource
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.launch
import org.jetbrains.compose.resources.getString
import org.jetbrains.compose.resources.painterResource
import org.jetbrains.compose.resources.pluralStringResource
import org.jetbrains.compose.resources.stringResource

/** A mail the user wants to send. */
class MailToSend(
    val chat: ChatRef,
    val text: FormattedText,
    /** The mail it answers, if the user chose one. */
    val replyTo: String? = null,
    /** The files that go with it, by name. */
    val files: List<String> = emptyList(),
    /** Makes the files ready, once the user has said yes. */
    val uploads: suspend () -> List<MediaUpload> = { emptyList() },
)

/** [mail], and what it will look like. */
internal class PreviewedMail(val mail: MailToSend, val preview: EmailPreview)

/** Mails shown to the user, to be sent or not. */
@Stable
internal class MailQuestion(mails: List<PreviewedMail>) {
    /** Those not sent yet. */
    var left by mutableStateOf(mails)
    var isSending by mutableStateOf(false)
    var error by mutableStateOf<String?>(null)

    /** `true` once all are sent, `false` if the user decided against it. */
    val answer = CompletableDeferred<Boolean>()
}

/**
 * Sends mail, showing it to the user first: a mail can't be taken back or changed once it left,
 * and may go to people they didn't think of. A screen that sends mail has a [MailSenderHost],
 * where it's shown.
 */
@Stable
class MailSender internal constructor(private val app: AppServices) {
    internal var question by mutableStateOf<MailQuestion?>(null)
        private set

    /** Shows [mails] and sends them if the user agrees. `true` once they're on their way. */
    suspend fun send(mails: List<MailToSend>): Boolean {
        if (question != null) return false
        val shown = try {
            mails.map { PreviewedMail(it, app.core.get().previewEmail(it.chat, it.text, it.replyTo)) }
        } catch (e: CoreException) {
            app.platform.toast(e.userMessage(), long = true)
            return false
        }
        val asked = MailQuestion(shown)
        question = asked
        try {
            return asked.answer.await()
        } finally {
            if (question === asked) question = null
        }
    }

    /** The user agreed. It goes on if the screen is left meanwhile. */
    internal fun confirm(asked: MailQuestion) {
        if (asked.isSending) return
        asked.isSending = true
        asked.error = null
        app.appScope.launch {
            var error: String? = null
            for (shown in asked.left) {
                error = deliver(shown)
                if (error != null) break
                // The last one stays in sight until the preview closes.
                if (asked.left.size > 1) asked.left -= shown
            }
            if (error == null) {
                asked.answer.complete(true)
            } else {
                asked.error = error
                asked.isSending = false
                // Nobody sees it there any more.
                if (question !== asked) app.platform.toast(error, long = true)
            }
        }
    }

    /** The user decided against it, or closed the preview while it was being sent. */
    internal fun close(asked: MailQuestion) {
        if (question === asked) question = null
        if (!asked.isSending) asked.answer.complete(false)
    }

    /** Sends a mail the way it was shown. Returns what went wrong. */
    private suspend fun deliver(shown: PreviewedMail): String? {
        val mail = shown.mail
        val uploads = try {
            mail.uploads()
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            // Not without one of its files.
            return getString(Res.string.email_send_failed_file)
        }
        return try {
            app.core.get().sendEmail(mail.chat, mail.text, uploads, shown.preview.recipients, shown.preview.replyTo)
            null
        } catch (e: CoreException) {
            e.userMessage()
        }
    }
}

@Composable
fun rememberMailSender(): MailSender {
    val app = LocalApp.current
    return remember(app) { MailSender(app) }
}

/** Where [sender] shows what it's about to send. */
@Composable
fun MailSenderHost(sender: MailSender) {
    sender.question?.let { asked ->
        MailPreviewSheet(asked, onSend = { sender.confirm(asked) }, onClose = { sender.close(asked) })
    }
}

/** The mails as they'll go out. Long ones scroll; the buttons stay where they are. */
@Composable
private fun MailPreviewSheet(asked: MailQuestion, onSend: () -> Unit, onClose: () -> Unit) {
    val mails = asked.left
    val keyboard = LocalApp.current.platform.hardwareKeyboard
    val shown = remember { TimeSource.Monotonic.markNow() }
    SheetDialog(
        onDismissRequest = onClose,
        title = {
            Text(
                if (mails.size > 1) {
                    pluralStringResource(Res.plurals.email_preview_title_n, mails.size, mails.size)
                } else {
                    stringResource(Res.string.email_preview_title)
                },
            )
        },
        text = {
            val scroll = rememberScrollState()
            Column {
                // Lines where there's more above or below.
                Edge(scroll.canScrollBackward)
                Column(
                    verticalArrangement = Arrangement.spacedBy(16.dp),
                    modifier = Modifier.weight(1f, fill = false).fillMaxWidth().verticalScroll(scroll).padding(vertical = 4.dp),
                ) {
                    mails.forEachIndexed { i, shown ->
                        if (i > 0) HorizontalDivider(thickness = 2.dp)
                        MailAsItGoes(shown.preview, shown.mail.files)
                    }
                }
                Edge(scroll.canScrollForward)
                asked.error?.let {
                    Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(top = 12.dp))
                }
            }
        },
        dismissButton = {
            TextButton(onClick = onClose, enabled = !asked.isSending) { Text(stringResource(Res.string.email_preview_back)) }
        },
        confirmButton = {
            val focus = remember { FocusRequester() }
            // From the keyboard: Enter sends, Escape goes back to writing.
            if (keyboard) LaunchedEffect(Unit) { val _ = runCatching { focus.requestFocus() } }
            Button(
                // Pressing Enter twice in the message box isn't an answer to this yet.
                onClick = { if (shown.elapsedNow() > TOO_SOON) onSend() },
                enabled = !asked.isSending,
                modifier = Modifier.focusRequester(focus),
            ) {
                if (asked.isSending) {
                    CircularProgressIndicator(Modifier.padding(end = 8.dp).size(16.dp), strokeWidth = 2.dp)
                }
                Text(stringResource(if (asked.isSending) Res.string.email_preview_sending else Res.string.composer_send))
            }
        },
    )
}

@Composable
private fun Edge(shown: Boolean) {
    // Always there, so nothing moves as it comes and goes.
    HorizontalDivider(
        color = if (shown) MaterialTheme.colorScheme.outlineVariant else Color.Transparent,
    )
}

@Composable
private fun MailAsItGoes(mail: EmailPreview, files: List<String>) {
    val colors = MaterialTheme.colorScheme
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            People(stringResource(Res.string.email_from), listOf(mail.from))
            People(stringResource(Res.string.email_to), mail.recipients.to)
            People(stringResource(Res.string.email_cc), mail.recipients.cc)
            People(stringResource(Res.string.email_bcc), mail.recipients.bcc, stringResource(Res.string.email_bcc_hint))
            HeadLine(
                stringResource(Res.string.email_new_subject),
                mail.subject.ifBlank { stringResource(Res.string.email_no_subject) },
            )
        }
        HorizontalDivider()
        if (mail.text.isNotBlank()) {
            MessageText(mail.text, mail.html, MaterialTheme.typography.bodyLarge, color = colors.onSurface)
        }
        files.forEach { name ->
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(painterResource(Res.drawable.ic_file), contentDescription = null, modifier = Modifier.size(20.dp))
                Text(name, modifier = Modifier.padding(start = 8.dp), color = colors.onSurface)
            }
        }
        mail.quote?.let { Quote(it) }
        Text(stringResource(Res.string.email_not_encrypted), style = MaterialTheme.typography.labelSmall)
    }
}

/** Everyone in [people] with their address: this is where a wrong one is noticed. */
@Composable
private fun People(label: String, people: List<EmailPerson>, hint: String? = null) {
    if (people.isEmpty()) return
    HeadLine(label, people.joinToString(", ") { it.nameAndAddress }, hint)
}

@Composable
private fun HeadLine(label: String, value: String, hint: String? = null) {
    Row {
        Text(label, style = MaterialTheme.typography.labelLarge, modifier = Modifier.width(72.dp).padding(top = 1.dp))
        Column(Modifier.weight(1f)) {
            Text(value, color = MaterialTheme.colorScheme.onSurface)
            if (hint != null) Text(hint, style = MaterialTheme.typography.bodySmall)
        }
    }
}

/** The mail that's quoted below the text, cut short until the user wants to see it. */
@Composable
private fun Quote(quote: EmailQuote) {
    var open by remember(quote) { mutableStateOf(false) }
    var isCut by remember(quote) { mutableStateOf(false) }
    Row(Modifier.height(IntrinsicSize.Min)) {
        Box(Modifier.fillMaxHeight()) { VerticalDivider(thickness = 2.dp) }
        Column(Modifier.padding(start = 12.dp)) {
            Text(
                stringResource(Res.string.email_quote_wrote, localDateTimeText(quote.timestampMs.toLong()), quote.from.shownName),
                style = MaterialTheme.typography.labelMedium,
            )
            Text(
                quote.text,
                style = MaterialTheme.typography.bodyMedium,
                maxLines = if (open) Int.MAX_VALUE else QUOTE_LINES,
                overflow = TextOverflow.Ellipsis,
                onTextLayout = { if (it.hasVisualOverflow) isCut = true },
            )
            if (isCut && !open) {
                TextButton(onClick = { open = true }) { Text(stringResource(Res.string.timeline_read_more)) }
            }
        }
    }
}

private const val QUOTE_LINES = 4
private val TOO_SOON = 400.milliseconds
