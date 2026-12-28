package chat.estuary.ui.timeline

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class WebAddressTest {
    @Test
    fun onlyWebsitesCount() {
        for (url in listOf("https://call.whatsapp.com/video/abc", "HTTP://example.com")) assertTrue(url, isWebAddress(url))
        for (url in listOf("file:///etc/passwd", "intent://x#Intent;end", "smb://host/share", " https://example.com", "")) {
            assertFalse(url, isWebAddress(url))
        }
    }

    @Test
    fun findsLinksToOtherAppsOnlyWhenAsked() {
        val text = "try spotify://track/1, or https://example.com and www.example.org."
        val web = listOf("https://example.com", "https://www.example.org")
        assertEquals(web, findWebLinks(text).map { it.url })
        assertEquals(listOf("spotify://track/1") + web, findWebLinks(text, all = true).map { it.url })
    }
}
