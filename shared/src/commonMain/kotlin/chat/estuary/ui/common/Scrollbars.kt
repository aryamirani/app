package chat.estuary.ui.common

import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

/** The desktop has scrollbars; on Android [EdgeScrollbar] is nothing. */
expect val hasScrollbars: Boolean

/**
 * The scrollbar of a list with [state], at the end edge of the box they're both in: it shows while
 * the pointer is near that edge. [padding]: the list's `contentPadding`, which it stays out of.
 */
@Composable
expect fun BoxScope.EdgeScrollbar(state: LazyListState, reverseLayout: Boolean = false, padding: PaddingValues = PaddingValues(0.dp))

/** The same for what scrolls with `verticalScroll`. */
@Composable
expect fun BoxScope.EdgeScrollbar(state: ScrollState)

/** A [LazyColumn] with an [EdgeScrollbar] on the desktop: what the app's lists are. */
@Composable
fun ListColumn(
    modifier: Modifier = Modifier,
    state: LazyListState = rememberLazyListState(),
    contentPadding: PaddingValues = PaddingValues(0.dp),
    verticalArrangement: Arrangement.Vertical = Arrangement.Top,
    horizontalAlignment: Alignment.Horizontal = Alignment.Start,
    content: LazyListScope.() -> Unit,
) {
    if (!hasScrollbars) {
        LazyColumn(modifier, state, contentPadding, verticalArrangement = verticalArrangement, horizontalAlignment = horizontalAlignment, content = content)
        return
    }
    Box(modifier, propagateMinConstraints = true) {
        LazyColumn(
            state = state,
            contentPadding = contentPadding,
            verticalArrangement = verticalArrangement,
            horizontalAlignment = horizontalAlignment,
            content = content,
        )
        EdgeScrollbar(state, padding = contentPadding)
    }
}

/**
 * A page that scrolls, with an [EdgeScrollbar] on the desktop: [content] in a column. [inside]
 * scrolls along with it (its padding), [modifier] doesn't.
 */
@Composable
fun ScrollColumn(
    modifier: Modifier = Modifier,
    inside: Modifier = Modifier,
    verticalArrangement: Arrangement.Vertical = Arrangement.Top,
    horizontalAlignment: Alignment.Horizontal = Alignment.Start,
    content: @Composable ColumnScope.() -> Unit,
) {
    val state = rememberScrollState()
    Box(modifier, propagateMinConstraints = true) {
        Column(Modifier.verticalScroll(state).then(inside), verticalArrangement, horizontalAlignment, content)
        EdgeScrollbar(state)
    }
}
