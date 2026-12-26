package chat.estuary.app

import chat.estuary.share.SharePayload
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class ShareRequestsTest {
    @Test
    fun identicalSharesAreSeparateRequestsAndCannotConsumeEachOther() {
        val requests = AppRequestsState()
        val first = SharePayload("same text", emptyList(), null)
        val second = SharePayload("same text", emptyList(), null)

        requests.requestShare(first)
        requests.requestShare(second)

        assertSame(second, requests.shareRequests.value)
        assertFalse(requests.consumeShare(first))
        assertTrue(requests.consumeShare(second))
        assertNull(requests.shareRequests.value)
    }
}
