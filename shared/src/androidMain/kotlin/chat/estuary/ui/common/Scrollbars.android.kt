package chat.estuary.ui.common

import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable

actual val hasScrollbars = false

@Composable
actual fun BoxScope.EdgeScrollbar(state: LazyListState, reverseLayout: Boolean, padding: PaddingValues) = Unit

@Composable
actual fun BoxScope.EdgeScrollbar(state: ScrollState) = Unit
