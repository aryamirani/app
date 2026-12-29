package chat.estuary.ui.common

import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.ScrollbarStyle
import androidx.compose.foundation.VerticalScrollbar
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.ScrollableDefaults
import androidx.compose.foundation.gestures.ScrollableState
import androidx.compose.foundation.gestures.scrollable
import androidx.compose.foundation.hoverable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.rememberScrollbarAdapter
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.v2.ScrollbarAdapter
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.unit.dp

actual val hasScrollbars = true

@Composable
actual fun BoxScope.EdgeScrollbar(state: LazyListState, reverseLayout: Boolean, padding: PaddingValues) =
    Edge(state, rememberScrollbarAdapter(state), reverseLayout, padding)

@Composable
actual fun BoxScope.EdgeScrollbar(state: ScrollState) = Edge(state, rememberScrollbarAdapter(state), reverseLayout = false, PaddingValues(0.dp))

/**
 * Compose's scrollbar, see-through until the pointer is on the strip along the edge it's in. The
 * strip lies over the list, so it scrolls too when the wheel is turned there.
 */
@Composable
private fun BoxScope.Edge(state: ScrollableState, adapter: ScrollbarAdapter, reverseLayout: Boolean, padding: PaddingValues) {
    val near = remember { MutableInteractionSource() }
    val color = MaterialTheme.colorScheme.onSurface
    val style = remember(color) {
        ScrollbarStyle(
            minimalHeight = 32.dp,
            thickness = 6.dp,
            shape = RoundedCornerShape(3.dp),
            hoverDurationMillis = 200,
            unhoverColor = color.copy(alpha = 0f),
            hoverColor = color.copy(alpha = 0.25f),
        )
    }
    Box(
        Modifier.matchParentSize().padding(top = padding.calculateTopPadding(), bottom = padding.calculateBottomPadding()),
        contentAlignment = Alignment.CenterEnd,
    ) {
        Box(
            Modifier
                .fillMaxHeight()
                .width(12.dp)
                .hoverable(near)
                .scrollable(
                    state,
                    Orientation.Vertical,
                    reverseDirection = ScrollableDefaults.reverseDirection(LocalLayoutDirection.current, Orientation.Vertical, reverseLayout),
                ),
            contentAlignment = Alignment.CenterEnd,
        ) {
            VerticalScrollbar(adapter, Modifier.fillMaxHeight().padding(end = 2.dp), reverseLayout, style, near)
        }
    }
}
