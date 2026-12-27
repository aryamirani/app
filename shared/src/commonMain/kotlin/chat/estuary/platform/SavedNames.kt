package chat.estuary.platform

import java.io.File
import java.io.InputStream
import java.net.URLConnection
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

/**
 * What to call the user's copy of the file at [path] (a photo, a document, …) that came as
 * [filename], if it came with a name: photos sent on WhatsApp have none, and the app's own files
 * have names that say nothing. Those are called after when they were sent ([sentMs], Unix ms; else
 * when the file was downloaded), so saving one again finds the copy there is. A name without an
 * extension gets the one of [mimeType], or of what the file turns out to be.
 */
fun savedName(path: String, mimeType: String?, filename: String?, sentMs: Long? = null): String {
    val name = filename?.trim().orEmpty()
    if (hasExtension(name)) return name
    // Files such as "Makefile" are text too, and are meant to have none.
    if (name.isNotEmpty() && mimeType?.startsWith("text/") == true) return name
    val extension = extensionOf(mimeType) ?: extensionOf(contentType(path))
    val base = name.trimEnd('.').ifEmpty {
        val time = sentMs ?: File(path).lastModified().takeIf { it > 0 } ?: System.currentTimeMillis()
        "Estuary_" + nameTime.format(Instant.ofEpochMilli(time).atZone(ZoneId.systemDefault()))
    }
    return if (extension == null) base else "$base.$extension"
}

/** "photo.jpg" and "song.mp3" have one; "Report v1.2" and "St. Mary" don't. */
private fun hasExtension(name: String): Boolean {
    val extension = name.substringAfterLast('.', "")
    return name.length > extension.length + 1 && extension.length in 1..10 &&
        extension.all { it.isLetterOrDigit() } && extension.any { it.isLetter() }
}

/** "Any file" (application/octet-stream) says nothing of the type. */
private fun extensionOf(mimeType: String?): String? =
    mimeType?.takeUnless { it.startsWith("application/octet-stream") }?.let(::extensionForMimeType)

/** What the file's first bytes say it is, for the common types. */
private fun contentType(path: String): String? = runCatching {
    File(path).inputStream().buffered().use { URLConnection.guessContentTypeFromStream(it) ?: videoType(it) }
}.getOrNull()

/** MP4 and its kin have "ftyp" and their kind after four bytes; Matroska (WebM too) an EBML mark. */
private fun videoType(file: InputStream): String? {
    val bytes = ByteArray(12)
    val start = String(bytes, 0, file.read(bytes).coerceAtLeast(0), Charsets.ISO_8859_1)
    return when {
        start.startsWith("ftypM4A", 4) -> "audio/mp4"
        start.startsWith("ftypqt", 4) -> "video/quicktime"
        start.startsWith("ftyp", 4) -> "video/mp4"
        start.startsWith("\u001A\u0045\u00DF\u00A3") -> "video/x-matroska"
        else -> null
    }
}

/** Without the characters file names can't have, and sorted by time. */
private val nameTime = DateTimeFormatter.ofPattern("yyyy-MM-dd_HH-mm-ss", java.util.Locale.ROOT)
