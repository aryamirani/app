package chat.estuary

import android.content.ClipData
import android.content.ClipDescription
import android.content.Intent
import android.net.Uri
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import chat.estuary.share.sharePayloadFrom
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class ShareIntentTest {
    private val context = InstrumentationRegistry.getInstrumentation().targetContext
    private val photo = Uri.parse("content://test.gallery/photo")
    private val video = Uri.parse("content://test.gallery/video")

    @Test
    fun readsTextFromClipDataBeforeUsingTheSubject() {
        val intent = Intent(Intent.ACTION_SEND).apply {
            clipData = ClipData.newPlainText("", "  https://example.org  ")
            putExtra(Intent.EXTRA_SUBJECT, "Link")
        }
        assertEquals("https://example.org", sharePayloadFrom(context, intent)?.text)
    }

    @Test
    fun combinesStreamExtrasAndClipDataWithoutDuplicates() {
        val intent = Intent(Intent.ACTION_SEND_MULTIPLE).apply {
            putParcelableArrayListExtra(Intent.EXTRA_STREAM, arrayListOf(photo))
            clipData = ClipData("Files", arrayOf("image/jpeg", "video/mp4"), ClipData.Item(photo)).apply {
                addItem(ClipData.Item(video))
            }
            putExtra(Intent.EXTRA_TEXT, "Caption")
        }
        val payload = sharePayloadFrom(context, intent)
        assertEquals(listOf(photo.toString(), video.toString()), payload?.uris)
        assertEquals("Caption", payload?.text)
    }

    @Test
    fun rejectsLocalFilesAndEstuaryProviders() {
        val intent = Intent(Intent.ACTION_SEND_MULTIPLE).apply {
            putParcelableArrayListExtra(Intent.EXTRA_STREAM, arrayListOf(
                Uri.parse("file:///data/private.jpg"),
                Uri.parse("content://${context.packageName}.files/private.jpg"),
            ))
        }
        assertNull(sharePayloadFrom(context, intent))
    }

    @Test
    fun ignoresNonSharingIntents() {
        val intent = Intent(Intent.ACTION_VIEW).apply {
            clipData = ClipData(ClipDescription("File", arrayOf("image/jpeg")), ClipData.Item(photo))
        }
        assertNull(sharePayloadFrom(context, intent))
    }
}
