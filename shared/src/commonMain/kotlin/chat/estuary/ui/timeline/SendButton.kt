package chat.estuary.ui.timeline

import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.unit.dp
import chat.estuary.resources.*
import chat.estuary.ui.common.onSecondaryClick
import org.jetbrains.compose.resources.painterResource
import org.jetbrains.compose.resources.stringResource

/**
 * The composer's Send. Its other ways to send are behind the arrow beside it (or a right click) on
 * the [desktop], and behind holding it on a phone: a menu where the message can go as view once,
 * else straight to the times to send it at.
 */
@Composable
internal fun SendButton(
    onSend: () -> Unit,
    /** Asks when to send it; `null`: it can't wait. */
    onSchedule: (() -> Unit)?,
    /** WhatsApp: switches [viewOnce]; `null`: it can't go as view once. */
    onViewOnce: ((Boolean) -> Unit)?,
    /** The message goes as a photo that opens once: marked on the button. */
    viewOnce: Boolean,
    /** That photo is on its way. */
    sending: Boolean,
    desktop: Boolean,
    /** The arrow was clicked: the text field keeps the cursor (and the arrow no focus shade). */
    keepCursor: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val haptics = LocalHapticFeedback.current
    var menu by remember { mutableStateOf(false) }
    val more: (() -> Unit)? = when {
        sending -> null
        onViewOnce != null -> ({ menu = true })
        else -> onSchedule
    }
    val moreLabel = stringResource(if (onViewOnce != null) Res.string.composer_send_options else Res.string.schedule_title)
    if (desktop && (onViewOnce != null || onSchedule != null)) {
        IconButton(
            onClick = {
                keepCursor()
                more?.invoke()
            },
            enabled = more != null,
            modifier = Modifier.size(32.dp, 44.dp),
        ) {
            Icon(Icons.Default.KeyboardArrowDown, moreLabel)
        }
    }
    Box(Modifier.padding(start = 8.dp)) {
        Box(
            contentAlignment = Alignment.Center,
            modifier = Modifier
                .size(44.dp)
                .clip(CircleShape)
                .background(colors.primary)
                .onSecondaryClick(more)
                .combinedClickable(
                    onClickLabel = stringResource(Res.string.composer_send),
                    onLongClickLabel = moreLabel.takeIf { more != null && !desktop },
                    onLongClick = more?.takeIf { !desktop }?.let { open ->
                        {
                            haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                            open()
                        }
                    },
                    onClick = onSend,
                ),
        ) {
            if (sending) {
                CircularProgressIndicator(color = colors.onPrimary, strokeWidth = 2.dp, modifier = Modifier.size(20.dp))
            } else {
                Icon(
                    Icons.AutoMirrored.Filled.Send,
                    stringResource(Res.string.composer_send),
                    tint = colors.onPrimary,
                    modifier = Modifier.size(20.dp),
                )
            }
        }
        if (viewOnce) {
            Surface(
                shape = CircleShape,
                color = colors.background,
                modifier = Modifier.align(Alignment.TopEnd).offset(x = 4.dp, y = (-4).dp),
            ) {
                Icon(
                    painterResource(Res.drawable.ic_view_once),
                    stringResource(Res.string.media_send_view_once),
                    tint = colors.primary,
                    modifier = Modifier.padding(1.dp).size(18.dp),
                )
            }
        }
        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
            if (onViewOnce != null) {
                DropdownMenuItem(
                    text = {
                        Column(Modifier.padding(vertical = 6.dp)) {
                            Text(stringResource(Res.string.media_send_view_once))
                            Text(
                                stringResource(Res.string.composer_view_once_detail),
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.onSurfaceVariant,
                            )
                        }
                    },
                    leadingIcon = { Icon(painterResource(Res.drawable.ic_view_once), null) },
                    trailingIcon = if (viewOnce) ({ Icon(Icons.Default.Check, null) }) else null,
                    onClick = {
                        menu = false
                        onViewOnce(!viewOnce)
                    },
                )
            }
            if (onSchedule != null) {
                DropdownMenuItem(
                    text = { Text(stringResource(Res.string.schedule_title)) },
                    leadingIcon = { Icon(painterResource(Res.drawable.ic_schedule), null) },
                    onClick = {
                        menu = false
                        onSchedule()
                    },
                )
            }
        }
    }
}
