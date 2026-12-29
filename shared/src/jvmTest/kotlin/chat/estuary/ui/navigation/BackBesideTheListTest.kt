package chat.estuary.ui.navigation

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.adaptive.ExperimentalMaterial3AdaptiveApi
import androidx.compose.material3.adaptive.layout.PaneScaffoldDirective
import androidx.compose.material3.adaptive.navigation3.ListDetailSceneStrategy
import androidx.compose.material3.adaptive.navigation3.rememberListDetailSceneStrategy
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.ImageComposeScene
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.navigation3.runtime.entryProvider
import androidx.navigation3.ui.NavDisplay
import androidx.navigationevent.NavigationEventDispatcher
import androidx.navigationevent.NavigationEventDispatcherOwner
import androidx.navigationevent.NavigationEventInput
import androidx.navigationevent.compose.LocalNavigationEventDispatcherOwner
import org.junit.Assert.assertEquals
import org.junit.Test

/** Back (Esc on the desktop) with the chat list and another screen side by side. */
@OptIn(ExperimentalComposeUiApi::class, ExperimentalMaterial3AdaptiveApi::class)
class BackBesideTheListTest {

    /** What a window does with an Esc nothing else took. */
    private class Escape : NavigationEventInput() {
        fun press() = dispatchOnBackCompleted()
    }

    /** What's open after each of [presses] presses of Esc, starting from [open]. */
    private fun backStacks(mouseAndKeyboard: Boolean, panes: Int, open: List<String>, presses: Int): List<List<String>> {
        val stack = mutableStateListOf(*open.toTypedArray())
        val escape = Escape()
        val owner = object : NavigationEventDispatcherOwner {
            override val navigationEventDispatcher = NavigationEventDispatcher().apply { addInput(escape) }
        }
        val scene = ImageComposeScene(width = 1100, height = 760) {
            CompositionLocalProvider(LocalNavigationEventDispatcherOwner provides owner) {
                val listDetail = rememberListDetailSceneStrategy<String>(
                    backNavigationBehavior = backBehavior(mouseAndKeyboard),
                    directive = PaneScaffoldDirective.Default.copy(maxHorizontalPartitions = panes, horizontalPartitionSpacerSize = 0.dp),
                )
                NavDisplay(
                    backStack = stack,
                    onBack = { stack.removeAt(stack.lastIndex) },
                    sceneStrategies = listOf(listDetail),
                    entryProvider = entryProvider {
                        entry("list", metadata = ListDetailSceneStrategy.listPane()) { Box(Modifier.fillMaxSize()) }
                        entry("chat", metadata = ListDetailSceneStrategy.detailPane()) { Box(Modifier.fillMaxSize()) }
                        entry("info", metadata = ListDetailSceneStrategy.detailPane()) { Box(Modifier.fillMaxSize()) }
                    },
                )
            }
        }
        var time = 0L
        fun settle() = repeat(60) {
            scene.render(time)
            time += 16_000_000L
        }
        return try {
            settle()
            List(presses) {
                escape.press()
                settle()
                stack.toList()
            }
        } finally {
            scene.close()
        }
    }

    @Test
    fun escClosesTheChatBesideTheList() {
        assertEquals(listOf(listOf("list")), backStacks(mouseAndKeyboard = true, panes = 2, open = listOf("list", "chat"), presses = 1))
    }

    @Test
    fun escGoesBackOneScreenAtATimeAndStopsAtTheList() {
        assertEquals(
            listOf(listOf("list", "chat"), listOf("list"), listOf("list")),
            backStacks(mouseAndKeyboard = true, panes = 2, open = listOf("list", "chat", "info"), presses = 3),
        )
    }

    @Test
    fun escClosesTheChatInANarrowWindow() {
        assertEquals(listOf(listOf("list")), backStacks(mouseAndKeyboard = true, panes = 1, open = listOf("list", "chat"), presses = 1))
    }

    /** A tablet without a keyboard, as before: back there leaves the app rather than the chat. */
    @Test
    fun touchTabletsKeepTheirBack() {
        assertEquals(listOf(listOf("list", "chat")), backStacks(mouseAndKeyboard = false, panes = 2, open = listOf("list", "chat"), presses = 1))
    }
}
