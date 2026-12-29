package chat.estuary.ui.common

import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.ImageComposeScene
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.compose.LocalLifecycleOwner
import chat.estuary.app.AppServices
import chat.estuary.app.LocalApp
import chat.estuary.ui.chatinfo.SwitchRow
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.assertEquals
import org.junit.Test
import java.lang.reflect.Proxy

/** A switch whose change is being saved: it stays as the server has it, and can't be switched again. */
@OptIn(ExperimentalComposeUiApi::class)
class SavingTest {
    @Test
    fun aSwitchBeingSavedStaysAndWaits() {
        var saving by mutableStateOf(false)
        var checked by mutableStateOf(false)
        val asked = mutableListOf<Boolean>()
        val scene = ImageComposeScene(width = 600, height = 100) {
            WithApp { Column { SwitchRow("Only admins can send", null, checked, enabled = true, saving = saving) { asked += it } } }
        }
        try {
            var time = 0L
            fun frames() {
                Snapshot.sendApplyNotifications()
                repeat(20) {
                    val _ = scene.render(time)
                    time += 50_000_000L
                }
            }

            fun click(x: Float) {
                val at = Offset(x, 30f)
                scene.sendPointerEvent(PointerEventType.Move, at)
                scene.sendPointerEvent(PointerEventType.Press, at)
                scene.sendPointerEvent(PointerEventType.Release, at)
                frames()
            }
            frames()
            click(200f)
            assertEquals(listOf(true), asked)
            // On its way: neither the row nor the switch itself asks for anything.
            saving = true
            frames()
            click(200f)
            click(560f)
            assertEquals(listOf(true), asked)
            // There: it can be switched off again.
            saving = false
            checked = true
            frames()
            click(560f)
            assertEquals(listOf(true, false), asked)
        } finally {
            scene.close()
        }
    }
}

/** The little of the app that settings' rows need. */
@Composable
private fun WithApp(content: @Composable () -> Unit) {
    val setting = MutableStateFlow<String?>(null)
    val app = Proxy.newProxyInstance(AppServices::class.java.classLoader, arrayOf(AppServices::class.java)) { _, method, _ ->
        if (method.name == "getPendingSetting") setting else error("${method.name} isn't there in tests")
    } as AppServices
    // Over already, so that nothing is collected with it: that takes a main thread.
    val owner = object : LifecycleOwner {
        override val lifecycle = LifecycleRegistry.createUnsafe(this).apply {
            currentState = Lifecycle.State.CREATED
            currentState = Lifecycle.State.DESTROYED
        }
    }
    CompositionLocalProvider(LocalApp provides app, LocalLifecycleOwner provides owner, content = content)
}
