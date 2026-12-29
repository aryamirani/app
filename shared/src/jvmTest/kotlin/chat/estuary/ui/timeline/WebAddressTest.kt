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
    fun aLinkKeepsTheBracketsItOpened() {
        val rust = "https://en.wikipedia.org/wiki/Rust_(programming_language)"
        for ((text, link) in listOf(
            rust to rust,
            "Read $rust." to rust,
            "(see $rust)" to rust,
            "(see $rust), or not" to rust,
            "[Rust]($rust)" to rust,
            "really ($rust?!)" to rust,
            "https://example.com/a_(b_(c))" to "https://example.com/a_(b_(c))",
            "https://example.com/a_(b.)" to "https://example.com/a_(b.)",
            "https://example.com/a_(b)_c" to "https://example.com/a_(b)_c",
            "https://example.com/?ids[]" to "https://example.com/?ids[]",
            "https://example.com/{id}" to "https://example.com/{id}",
            // Someone else's brackets, and punctuation, stay out.
            "(https://example.com/a)" to "https://example.com/a",
            "((https://example.com/a))." to "https://example.com/a",
            "[https://example.com/a]" to "https://example.com/a",
            "https://example.com/a_(b" to "https://example.com/a_(b",
            "https://example.com/a!)" to "https://example.com/a",
        )) {
            assertEquals(text, listOf(link), findWebLinks(text).map { it.url })
            assertEquals(text, link, firstWebAddress(text))
            assertEquals(text, link, findWebLinks(text).single().let { text.substring(it.range) })
        }
        // Without a scheme too.
        val bare = "en.wikipedia.org/wiki/Rust_(programming_language)"
        assertEquals(listOf("https://$bare"), findWebLinks("(see $bare)").map { it.url })
        assertEquals(listOf("https://www.example.com/a_(b)"), findWebLinks("www.example.com/a_(b), yes").map { it.url })
        assertEquals(listOf("https://example.com"), findWebLinks("(example.com)").map { it.url })
        assertEquals(null, firstWebAddress("see www.example.com"))
    }

    @Test
    fun findsLinksToOtherAppsOnlyWhenAsked() {
        val text = "try spotify://track/1, or https://example.com and www.example.org."
        val web = listOf("https://example.com", "https://www.example.org")
        assertEquals(web, findWebLinks(text).map { it.url })
        assertEquals(listOf("spotify://track/1") + web, findWebLinks(text, all = true).map { it.url })
    }
}
