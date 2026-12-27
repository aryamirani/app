package chat.estuary.platform

import com.sun.jna.Library
import com.sun.jna.Native
import com.sun.jna.Pointer
import java.awt.EventQueue
import java.awt.KeyboardFocusManager

/** Opens Windows' native Share sheet for the active Estuary window. */
internal object WindowsShare {
    interface NativeShare : Library {
        fun estuary_windows_share(window: Pointer, value: String, isFile: Int): Int
    }

    private val native by lazy {
        Native.load(
            "estuary_core", NativeShare::class.java,
            mapOf(Library.OPTION_STRING_ENCODING to "UTF-8"),
        )
    }

    fun show(value: String, isFile: Boolean, onUnavailable: () -> Unit) {
        EventQueue.invokeLater {
            val focus = KeyboardFocusManager.getCurrentKeyboardFocusManager()
            val window = generateSequence(focus.activeWindow ?: focus.focusedWindow) { it.owner }
                .lastOrNull { it.isShowing }
            val opened = try {
                window != null && window.isShowing &&
                    native.estuary_windows_share(Native.getWindowPointer(window), value, if (isFile) 1 else 0) != 0
            } catch (_: LinkageError) {
                false
            } catch (_: RuntimeException) {
                false
            }
            if (!opened) onUnavailable()
        }
    }
}
