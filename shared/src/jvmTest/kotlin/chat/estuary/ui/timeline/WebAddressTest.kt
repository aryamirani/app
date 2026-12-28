package chat.estuary.ui.timeline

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
}
