package chat.estuary.platform

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.ImageComposeScene
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.Popup
import org.junit.Assert.assertEquals
import org.junit.Test

/** The interface size reaches the screen and everything that opens over it. Rendered off screen. */
@OptIn(ExperimentalComposeUiApi::class)
class InterfaceScaleTest {

    @Test
    fun popUpsAndDialogsAreScaledToo() {
        var scale by mutableStateOf(1f)
        val sizes = mutableMapOf<String, IntSize>()
        val scene = ImageComposeScene(width = 800, height = 800, density = Density(2f)) {
            InterfaceScale(scale) {
                Box(Modifier.size(100.dp).onSizeChanged { sizes["screen"] = it })
                Popup { Box(Modifier.size(100.dp).onSizeChanged { sizes["pop-up"] = it }) }
                Dialog(onDismissRequest = {}) { Box(Modifier.size(100.dp).onSizeChanged { sizes["dialog"] = it }) }
            }
        }
        try {
            fun shown(at: Long): Map<String, IntSize> {
                repeat(3) { scene.render(at + it * 16_000_000L) }
                return sizes.toMap()
            }
            fun all(size: Int) = listOf("screen", "pop-up", "dialog").associateWith { IntSize(size, size) }
            assertEquals(all(200), shown(0))
            scale = 1.5f
            assertEquals(all(300), shown(1_000_000_000))
            scale = 0.75f
            assertEquals(all(150), shown(2_000_000_000))
        } finally {
            scene.close()
        }
    }
}
