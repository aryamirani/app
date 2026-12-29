package chat.estuary.ui.email

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TooltipAnchorPosition
import androidx.compose.material3.TooltipBox
import androidx.compose.material3.TooltipDefaults
import androidx.compose.material3.PlainTooltip
import androidx.compose.material3.rememberTooltipState
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import chat.estuary.core.EmailPerson
import chat.estuary.core.NetworkKind
import chat.estuary.app.NewMailRequest
import chat.estuary.app.LocalApp
import chat.estuary.core.ChatRef
import chat.estuary.core.CoreException
import chat.estuary.core.EmailColors
import chat.estuary.core.EmailOriginal
import chat.estuary.core.userMessage
import chat.estuary.links.DeepLinks
import chat.estuary.resources.*
import chat.estuary.ui.timeline.pillLinkOf
import chat.estuary.ui.timeline.percentDecode
import org.jetbrains.compose.resources.painterResource
import org.jetbrains.compose.resources.stringResource

/** A mail's page, and how it was asked for: the web view allows what its text was made for. */
private class ShownOriginal(val page: EmailOriginal, val pictures: Boolean, val background: Color)

/**
 * A mail as it was sent. Pictures on the internet stay out until the user asks for them, since
 * loading them can tell the sender that the mail was opened. An address in it opens a new mail.
 *
 * With a dark theme its colours are changed to fit (rust/crates/email/src/dark.rs): mails are
 * designed for white. A button shows it in its own.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun EmailOriginalScreen(
    chat: ChatRef,
    eventId: String,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val app = LocalApp.current
    var pictures by rememberSaveable { mutableStateOf(false) }
    val scheme = MaterialTheme.colorScheme
    val isDark = scheme.background.luminance() < 0.5f
    // For this mail; the next one fits the theme again.
    var ownColors by rememberSaveable { mutableStateOf(false) }
    val dark = if (isDark && !ownColors) EmailColors(scheme.background.rgb(), scheme.onBackground.rgb(), scheme.primary.rgb()) else null
    var shown by remember { mutableStateOf<ShownOriginal?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(chat, eventId, pictures, dark) {
        try {
            val page = app.core.get().emailOriginal(chat, eventId, pictures, dark)
            shown = ShownOriginal(page, pictures, if (dark != null) scheme.background else Color.White)
            error = null
        } catch (e: CoreException) {
            error = e.userMessage()
        }
    }
    Scaffold(
        modifier = modifier,
        topBar = {
            TopAppBar(
                title = { Text(stringResource(Res.string.email_original_title)) },
                navigationIcon = {
                    IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(Res.string.action_back)) }
                },
                actions = { if (isDark) ColorsButton(ownColors, onChange = { ownColors = it }) },
            )
        },
    ) { padding ->
        Column(Modifier.fillMaxSize().padding(padding)) {
            val page = shown
            if (page != null && page.page.hasRemotePictures && !page.pictures) {
                PicturesBar(loading = pictures && error == null, onLoad = { pictures = true })
            }
            error?.let {
                Text(
                    it,
                    color = MaterialTheme.colorScheme.error,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.fillMaxWidth().padding(24.dp),
                )
            }
            if (page != null) {
                MailPage(
                    html = page.page.html,
                    pictures = page.pictures,
                    background = page.background,
                    onOpenLink = { link ->
                        val mail = mailLink(link)
                        if (mail != null) {
                            app.requestNewMail(NewMailRequest(chat.accountId, EmailPerson(mail.address), mail.subject))
                        } else {
                            app.platform.openInBrowser(link)
                        }
                    },
                    modifier = Modifier.weight(1f).fillMaxWidth(),
                )
            } else if (error == null) {
                Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
            }
        }
    }
}

/** 0xRRGGBB. */
private fun Color.rgb(): UInt = toArgb().toUInt() and 0xFFFFFFu

/** Between the theme's colours and the mail's own ([own]). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ColorsButton(own: Boolean, onChange: (Boolean) -> Unit) {
    val label = stringResource(if (own) Res.string.email_original_dark else Res.string.email_original_own_colors)
    TooltipBox(
        positionProvider = TooltipDefaults.rememberTooltipPositionProvider(TooltipAnchorPosition.Below),
        tooltip = { PlainTooltip { Text(label) } },
        state = rememberTooltipState(),
    ) {
        IconButton(onClick = { onChange(!own) }) {
            Icon(painterResource(if (own) Res.drawable.ic_dark_mode else Res.drawable.ic_light_mode), label)
        }
    }
}

@Composable
private fun PicturesBar(loading: Boolean, onLoad: () -> Unit) {
    Surface(color = MaterialTheme.colorScheme.surfaceContainerHigh, modifier = Modifier.fillMaxWidth()) {
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(start = 16.dp, end = 8.dp, top = 4.dp, bottom = 4.dp)) {
            Text(
                stringResource(Res.string.email_original_pictures),
                style = MaterialTheme.typography.bodySmall,
                modifier = Modifier.weight(1f).padding(vertical = 8.dp),
            )
            if (loading) {
                CircularProgressIndicator(Modifier.padding(horizontal = 16.dp).size(20.dp), strokeWidth = 2.dp)
            } else {
                TextButton(onClick = onLoad) { Text(stringResource(Res.string.email_original_load)) }
            }
        }
    }
}

/**
 * How links in [chat] open: `mailto:` links of a mail start a new one from the same mailbox (in
 * other chats they're for the system's mail app); links to other chats note which account they were
 * sent to ([DeepLinks.cameFrom]), which may decide who opens them.
 */
@Composable
fun chatLinksOf(chat: ChatRef): UriHandler {
    val app = LocalApp.current
    val outer = LocalUriHandler.current
    return remember(chat, outer) {
        object : UriHandler {
            override fun openUri(uri: String) {
                val mail = if (chat.network == NetworkKind.EMAIL) mailLink(uri) else null
                if (mail != null) {
                    app.requestNewMail(NewMailRequest(chat.accountId, EmailPerson(mail.address), mail.subject))
                    return
                }
                if (pillLinkOf(uri) != null) DeepLinks.cameFrom(uri, chat.accountId)
                outer.openUri(uri)
            }
        }
    }
}

/** Who a `mailto:` link is for (the first, if it's for several), and what the mail is about. */
data class MailLink(val address: String, val subject: String = "")

/** What a `mailto:` link asks for; `null` for other links, and without an address. */
fun mailLink(link: String): MailLink? {
    if (!link.startsWith("mailto:", ignoreCase = true)) return null
    val asked = link.substring("mailto:".length)
    val address = percentDecode(asked.substringBefore('?').substringBefore(',')).trim()
    val subject = asked.substringAfter('?', "").split('&').firstOrNull { it.startsWith("subject=", ignoreCase = true) }
    // One line, whatever the link says.
    val oneLine = subject?.let { percentDecode(it.substringAfter('=')) }.orEmpty().replace(Regex("\\s+"), " ").trim()
    return if (looksLikeAddress(address)) MailLink(address, oneLine) else null
}
