package chat.estuary.ui.theme

import chat.estuary.platform.interfaceScales
import chat.estuary.prefs.PropertiesFileStore
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Test
import java.nio.file.Files

class AppearanceStoreTest {

    /** Only what the user chose is kept: the default may differ by system, and change. */
    @Test
    fun coloursAreStoredOnceChosen() {
        val dir = Files.createTempDirectory("estuary-appearance-test").toFile()
        try {
            val stored = PropertiesFileStore(dir.resolve("appearance.properties"))
            AppearanceStore(stored).update { it.copy(textScale = 1.1f) }
            assertFalse("color_source" in stored)
            assertNull(AppearanceStore(stored).state.value.chosenSource)

            AppearanceStore(stored).setSource(ColorSource.Estuary)
            val again = AppearanceStore(stored)
            assertEquals(ColorSource.Estuary, again.state.value.source)
            assertEquals(1.1f, again.state.value.textScale)

            again.reset()
            assertNull(AppearanceStore(stored).state.value.chosenSource)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun theInterfaceSizeIsKeptWithinWhatThisSystemOffers() {
        val dir = Files.createTempDirectory("estuary-appearance-test").toFile()
        try {
            val stored = PropertiesFileStore(dir.resolve("appearance.properties"))
            assertEquals(1f, AppearanceStore(stored).state.value.interfaceScale)
            AppearanceStore(stored).update { it.copy(interfaceScale = 1.25f) }
            assertEquals(1.25f, AppearanceStore(stored).state.value.interfaceScale)

            stored.edit { putFloat("interface_scale", 9f) }
            assertEquals(interfaceScales.endInclusive, AppearanceStore(stored).state.value.interfaceScale)
            stored.edit { putFloat("interface_scale", 0f) }
            assertEquals(interfaceScales.start, AppearanceStore(stored).state.value.interfaceScale)
        } finally {
            dir.deleteRecursively()
        }
    }

    /** Ctrl+plus and Ctrl+minus: by full 10 %, up to the largest and smallest size. */
    @Test
    fun theInterfaceSizeGoesInSteps() {
        fun sizes(from: Float, up: Boolean) = generateSequence(from) { size ->
            AppearanceStore.nextScale(size, up).takeIf { it != size }
        }.toList()
        assertEquals(listOf(0.75f, 0.8f, 0.9f, 1f, 1.1f, 1.2f, 1.3f, 1.4f, 1.5f), sizes(0.75f, up = true))
        assertEquals(listOf(1.5f, 1.4f, 1.3f, 1.2f, 1.1f, 1f, 0.9f, 0.8f, 0.75f), sizes(1.5f, up = false))
        assertEquals(1.1f, AppearanceStore.nextScale(1.05f, up = true))
        assertEquals(1f, AppearanceStore.nextScale(1.05f, up = false))
    }

    /** Colours stored before 0.10.0, along with any other change. */
    @Test
    fun anOldOrangeIsNoChoiceWhereItWasTheDefault() {
        fun old(source: ColorSource?, startedOrange: Boolean) = AppearanceStore.chosenSource(source, chosen = false, startedOrange)
        // Android.
        assertNull(old(ColorSource.Estuary, startedOrange = true))
        assertEquals(ColorSource.Custom, old(ColorSource.Custom, startedOrange = true))
        assertEquals(ColorSource.Wallpaper, old(ColorSource.Wallpaper, startedOrange = true))
        // The desktop started with the system's.
        assertEquals(ColorSource.Estuary, old(ColorSource.Estuary, startedOrange = false))
        assertNull(old(null, startedOrange = false))
        // Chosen since.
        assertEquals(ColorSource.Estuary, AppearanceStore.chosenSource(ColorSource.Estuary, chosen = true, startedOrange = true))
    }
}
