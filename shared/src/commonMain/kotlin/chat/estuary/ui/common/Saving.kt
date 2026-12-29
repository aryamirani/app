package chat.estuary.ui.common

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.layout.size
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import chat.estuary.resources.Res
import chat.estuary.resources.setting_saving
import org.jetbrains.compose.resources.stringResource

// How a setting kept on a server looks while a change to it is being saved ([ServerChanges]).

/** A switch that, while [saving], stays where it was: greyed out, a ring turning on its thumb. */
@Composable
fun SavingSwitch(
    checked: Boolean,
    onCheckedChange: ((Boolean) -> Unit)?,
    saving: Boolean,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
) = Switch(
    checked = checked,
    onCheckedChange = onCheckedChange,
    enabled = enabled && !saving,
    thumbContent = if (saving) {
        { SavingRing(size = SwitchDefaults.IconSize) }
    } else {
        null
    },
    modifier = modifier,
)

/** The turning ring of something being saved. */
@Composable
fun SavingRing(modifier: Modifier = Modifier, size: Dp = 20.dp) {
    val description = stringResource(Res.string.setting_saving)
    CircularProgressIndicator(
        strokeWidth = 2.dp,
        color = MaterialTheme.colorScheme.primary,
        trackColor = MaterialTheme.colorScheme.primary.copy(alpha = 0.2f),
        modifier = modifier.size(size).semantics { contentDescription = description },
    )
}

/** Greys out a setting's text while it's being saved. */
@Composable
fun Modifier.dimmedWhile(saving: Boolean): Modifier {
    val shown by animateFloatAsState(if (saving) 0.45f else 1f, label = "saving")
    return graphicsLayer { alpha = shown }
}
