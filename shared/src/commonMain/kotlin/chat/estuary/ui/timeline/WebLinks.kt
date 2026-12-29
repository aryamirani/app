package chat.estuary.ui.timeline

/**
 * A web link found in text: where it is, as written, and the address to open (`https://` added
 * when it was written without one).
 */
data class WebLink(val range: IntRange, val raw: String, val url: String)

/** Whether [url] leads to a website, and not to a file or an app on this device. */
internal fun isWebAddress(url: String): Boolean =
    url.startsWith("http://", ignoreCase = true) || url.startsWith("https://", ignoreCase = true)

/**
 * The web links in [text]: ones with `http://`, `https://` or `www.`, and bare domains such as
 * `example.com` or `estuary.chat/privacy` (like WhatsApp and Telegram show them).
 *
 * A bare domain needs a real top-level domain, so `e.g.` or `1.5` aren't links. Endings that are
 * also common file types (`main.rs`, `notes.md`, `setup.py`) count only with a path after them,
 * and word-like new endings (`.world`, `.live`) only in lower case, so a missing space after a
 * full stop ("the end.Today") isn't a link. Addresses in emails and Matrix IDs
 * (`alice@example.com`, `@alice:example.org`) aren't taken apart. [all]: also links with any
 * other scheme, for other apps and files (`spotify://…`).
 */
fun findWebLinks(text: String, all: Boolean = false): List<WebLink> {
    val links = ArrayList<WebLink>()
    for (match in (if (all) ANY_URL else URL).findAll(text)) {
        val range = withClosingBrackets(text, match.range)
        val raw = text.substring(range)
        val url = if (raw.startsWith("www.", ignoreCase = true)) "https://$raw" else raw
        links += WebLink(range, raw, url)
    }
    if (!text.contains('.')) return links
    for (match in BARE_DOMAIN.findAll(text)) {
        if (links.any { it.range.first <= match.range.last && match.range.first <= it.range.last }) continue
        val tld = match.groupValues[1]
        val hasPath = match.groupValues[2].isNotEmpty()
        if (!isLinkableTld(tld, hasPath)) continue
        val range = withClosingBrackets(text, match.range)
        val raw = text.substring(range)
        links += WebLink(range, raw, "https://$raw")
    }
    links.sortBy { it.range.first }
    return links
}

/** The first `http://` or `https://` link in [text], for its preview. */
internal fun firstWebAddress(text: String): String? =
    FIRST_URL.find(text)?.let { text.substring(withClosingBrackets(text, it.range)) }

/**
 * [link], found in [text] without the punctuation after it, with the closing brackets there that
 * close one opened in it: `https://en.wikipedia.org/wiki/Rust_(programming_language)`. One that
 * closes a bracket before the link ("(see https://example.com)") isn't part of it.
 */
private fun withClosingBrackets(text: String, link: IntRange): IntRange {
    var last = link.last
    for (at in link.last + 1..text.lastIndex) {
        val closing = text[at]
        val opening = when (closing) {
            ')' -> '('
            ']' -> '['
            '}' -> '{'
            in LINK_PUNCTUATION -> continue
            else -> break
        }
        val before = text.substring(link.first, at)
        if (before.count { it == opening } <= before.count { it == closing }) break
        last = at
    }
    return link.first..last
}

/** With the brackets, what the patterns below leave off the end of a link. */
private const val LINK_PUNCTUATION = "'.,;:!?"

private fun isLinkableTld(tld: String, hasPath: Boolean): Boolean {
    val lower = tld.lowercase()
    return when {
        lower in FILE_LIKE_TLDS -> hasPath
        lower.length == 2 -> lower in COUNTRY_TLDS
        lower in CLASSIC_TLDS -> true
        // Word-like endings: written in lower case, as addresses are.
        lower in NEW_TLDS -> tld == lower
        else -> false
    }
}

/** Web links with a scheme or `www.`, without trailing punctuation. */
private val URL = Regex("""\b(?:https?://|www\.)[^\s<>"]+[^\s<>"'.,;:!?)\]}]""", RegexOption.IGNORE_CASE)

private val FIRST_URL = Regex("""https?://[^\s<>"]+[^\s<>"'.,;:!?)\]}]""", RegexOption.IGNORE_CASE)

/** As [URL], with any scheme. */
private val ANY_URL = Regex("""\b(?:[a-z][a-z0-9+.-]*://|www\.)[^\s<>"]+[^\s<>"'.,;:!?)\]}]""", RegexOption.IGNORE_CASE)

/**
 * `label.label.tld[:port][/path]`, not inside a longer word, email address, path or Matrix ID.
 * Group 1: the top-level domain; group 2: the port and path, if any.
 */
private val BARE_DOMAIN = Regex(
    """(?<![\w@.\-/:#%+=~&])(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+([a-z]{2,24})(?![\w@-])""" +
        """((?::\d{1,5})?(?:[/?#](?:[^\s<>"]*[^\s<>"'.,;:!?)\]}])?)?)""",
    RegexOption.IGNORE_CASE,
)

/** Endings that are also everyday file types: links only with a path (`docs.rs/serde`). */
private val FILE_LIKE_TLDS = setOf("py", "rs", "md", "sh", "pl", "ps", "so", "cc", "zip", "mov")

private val CLASSIC_TLDS = setOf(
    "com", "org", "net", "edu", "gov", "mil", "int", "info", "biz", "name", "pro", "aero", "coop",
    "mobi", "asia", "tel", "travel", "jobs", "xxx", "xyz", "app", "dev", "ai",
)

private val NEW_TLDS = setOf(
    "academy", "agency", "art", "blog", "cafe", "center", "chat", "city", "cloud", "club",
    "community", "company", "design", "digital", "email", "events", "fun", "game", "games",
    "global", "group", "guru", "help", "host", "icu", "inc", "ink", "land", "link", "live", "ltd",
    "media", "money", "network", "news", "one", "online", "page", "photo", "photos", "pics", "place",
    "plus", "press", "pub", "run", "school", "science", "services", "shop", "site", "social",
    "software", "solutions", "space", "store", "stream", "studio", "support", "surf", "systems",
    "team", "tech", "tips", "today", "tools", "top", "tube", "video", "vip", "watch", "website",
    "wiki", "win", "work", "works", "world", "zone",
)

/** Two-letter country endings (ISO 3166 plus `eu`, `uk`, `ac`, `su`). */
private val COUNTRY_TLDS = """
    ac ad ae af ag ai al am ao aq ar as at au aw ax az ba bb bd be bf bg bh bi bj bm bn bo br bs bt
    bw by bz ca cc cd cf cg ch ci ck cl cm cn co cr cu cv cw cx cy cz de dj dk dm do dz ec ee eg er
    es et eu fi fj fk fm fo fr ga gd ge gf gg gh gi gl gm gn gp gq gr gs gt gu gw gy hk hm hn hr ht
    hu id ie il im in io iq ir is it je jm jo jp ke kg kh ki km kn kp kr kw ky kz la lb lc li lk lr
    ls lt lu lv ly ma mc md me mg mh mk ml mm mn mo mp mq mr ms mt mu mv mw mx my mz na nc ne nf ng
    ni nl no np nr nu nz om pa pe pf pg ph pk pl pm pn pr ps pt pw py qa re ro rs ru rw sa sb sc sd
    se sg sh si sk sl sm sn so sr ss st su sv sx sy sz tc td tf tg th tj tk tl tm tn to tr tt tv tw
    tz ua ug uk us uy uz va vc ve vg vi vn vu wf ws ye yt za zm zw
""".trim().split(Regex("""\s+""")).toSet()
