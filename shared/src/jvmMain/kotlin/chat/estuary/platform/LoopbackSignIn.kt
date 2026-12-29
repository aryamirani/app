package chat.estuary.platform

import chat.estuary.core.SignInWith
import com.sun.net.httpserver.HttpExchange
import com.sun.net.httpserver.HttpServer
import java.net.InetAddress
import java.net.InetSocketAddress
import java.util.concurrent.atomic.AtomicBoolean

/**
 * The browser's way back from a sign-in page on the desktop: a one-shot HTTP listener on a free
 * loopback port (RFC 8252 §7.3; Matrix Authentication Service accepts `http://127.0.0.1` redirects
 * for native apps, Microsoft only `http://localhost` without a path). Only this computer can reach it, and the core checks the redirect's `state`.
 */
internal class LoopbackSignIn {
    private var servers: List<HttpServer> = emptyList()

    /**
     * Listens on a new port (replacing an earlier listener) and returns the redirect URI for [with].
     * The first return to it goes to [deliver], the browser tab shows [donePage], and [onReturn]
     * runs (to bring the window forward).
     */
    @Synchronized
    fun start(with: SignInWith, donePage: String, deliver: (String) -> Unit, onReturn: () -> Unit): String {
        stop()
        val first = HttpServer.create(InetSocketAddress(InetAddress.getByName(HOST), 0), 0)
        val port = first.address.port
        val (redirect, path) = when (with) {
            SignInWith.Matrix -> "http://$HOST:$port$PATH" to PATH
            SignInWith.Microsoft -> "http://localhost:$port" to "/"
        }
        val started = when (with) {
            SignInWith.Matrix -> listOf(first)
            // "localhost" can also mean IPv6's own address, where there is one.
            SignInWith.Microsoft -> listOfNotNull(
                first,
                runCatching { HttpServer.create(InetSocketAddress(InetAddress.getByName(HOST_6), port), 0) }.getOrNull(),
            )
        }
        val returned = AtomicBoolean()
        for (server in started) {
            server.createContext(path) { exchange ->
                exchange.use {
                    val query = it.requestURI.rawQuery
                    val expected = it.requestMethod == "GET" && it.requestURI.path == path && !query.isNullOrEmpty()
                    if (!expected || !returned.compareAndSet(false, true)) {
                        it.respond(404, "")
                        return@use
                    }
                    it.respond(200, donePage)
                    deliver("$redirect?$query")
                    onReturn()
                    // One return per sign-in; stop() waits for this exchange, so not on its thread.
                    Thread({ stop(started) }, "sign-in listener stop").start()
                }
            }
            server.start()
        }
        servers = started
        return redirect
    }

    @Synchronized
    fun stop() = stop(servers)

    @Synchronized
    private fun stop(which: List<HttpServer>) {
        which.forEach { it.stop(0) }
        if (servers === which) servers = emptyList()
    }

    private fun HttpExchange.respond(status: Int, html: String) {
        val body = html.toByteArray()
        responseHeaders.add("Content-Type", "text/html; charset=utf-8")
        responseHeaders.add("Cache-Control", "no-store")
        sendResponseHeaders(status, if (body.isEmpty()) -1 else body.size.toLong())
        if (body.isNotEmpty()) responseBody.use { out -> out.write(body) }
    }

    companion object {
        private const val HOST = "127.0.0.1"
        private const val HOST_6 = "::1"
        private const val PATH = "/oauth/callback"

        /** A plain page saying the sign-in went back to the app. */
        fun page(title: String, text: String): String =
            """<!DOCTYPE html><html><head><meta charset="utf-8"><title>${title.escapeHtml()}</title>""" +
                """<style>body{font-family:system-ui,sans-serif;display:flex;align-items:center;""" +
                """justify-content:center;height:90vh;margin:0}p{font-size:1.2em}</style></head>""" +
                """<body><p>${text.escapeHtml()}</p></body></html>"""

        private fun String.escapeHtml(): String =
            replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;").replace("\"", "&quot;")
    }
}
