package chat.estuary.desktop

import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.receiveAsFlow
import java.io.File
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.nio.channels.FileChannel
import java.nio.channels.FileLock
import java.nio.file.StandardOpenOption
import java.security.SecureRandom
import java.util.Base64

/**
 * One Estuary per data directory: two cores on the same stores would corrupt them. The first
 * process holds a lock on `instance.lock` (the OS drops it when the process ends) and listens on
 * a loopback port; a later one asks it to show its window and quits.
 *
 * The port file sits in the user's private data directory with a random token, so other users
 * of the computer can't poke the running app.
 */
internal object SingleInstance {
    private var lock: FileLock? = null

    private val given = Channel<SharedIn>(Channel.UNLIMITED)

    /** What other programs share with Estuary, by later launches or this one: each once. */
    val shares: Flow<SharedIn> = given.receiveAsFlow()

    fun share(shared: SharedIn) {
        given.trySend(shared)
    }

    private val asked = Channel<Unit>(Channel.CONFLATED)

    /**
     * A later launch asked for this one's window. One that comes before anything collects this
     * (while Estuary is still starting) waits for it.
     */
    val activations: Flow<Unit> = asked.receiveAsFlow()

    /**
     * Takes the data directory for this process and returns true; later launches then come
     * through [activations]. False if another Estuary has it: that one was asked to show its
     * window, and given what this launch was to [share], and this process should quit.
     */
    fun acquire(dataDir: File, share: SharedIn? = null): Boolean {
        dataDir.mkdirs()
        val channel = FileChannel.open(
            dataDir.resolve("instance.lock").toPath(),
            StandardOpenOption.CREATE,
            StandardOpenOption.WRITE,
        )
        val held = runCatching { channel.tryLock() }.getOrNull()
        val portFile = dataDir.resolve("instance.port")
        if (held == null) {
            channel.close()
            activateRunning(portFile, share)
            return false
        }
        lock = held
        share?.let(::share)
        listen(portFile)
        return true
    }

    private fun listen(portFile: File) {
        val server = ServerSocket()
        server.bind(InetSocketAddress(InetAddress.getByName(HOST), 0), 4)
        val token = ByteArray(16).also { SecureRandom().nextBytes(it) }.joinToString("") { "%02x".format(it) }
        val partial = File(portFile.path + ".partial")
        partial.writeText("${server.localPort} $token")
        if (!partial.renameTo(portFile)) {
            portFile.delete()
            partial.renameTo(portFile)
        }
        Thread({
            while (!server.isClosed) {
                val socket = runCatching { server.accept() }.getOrNull() ?: continue
                socket.use {
                    it.soTimeout = 2_000
                    val line = runCatching { it.getInputStream().bufferedReader().readLine() }.getOrNull()
                    if (line == "$token $SHOW") asked.trySend(Unit)
                    line?.takeIf { it.startsWith("$token $SHARE ") }?.substringAfterLast(' ')?.let { encoded ->
                        runCatching { Base64.getDecoder().decode(encoded).decodeToString() }.getOrNull()
                            ?.let(SharedIn::fromJson)?.let(::share)
                    }
                }
            }
        }, "single instance").apply { isDaemon = true }.start()
    }

    /** Asks the running Estuary to show its window (it may still be starting: a few tries). */
    private fun activateRunning(portFile: File, share: SharedIn?) {
        val request = share?.let { "$SHARE ${Base64.getEncoder().encodeToString(it.toJson().toByteArray())}" } ?: SHOW
        repeat(20) {
            val sent = runCatching {
                val (port, token) = portFile.readText().trim().split(' ', limit = 2)
                Socket().use { socket ->
                    socket.connect(InetSocketAddress(InetAddress.getByName(HOST), port.toInt()), 1_000)
                    socket.getOutputStream().write("$token $request\n".toByteArray())
                }
            }.isSuccess
            if (sent) return
            Thread.sleep(250)
        }
    }

    private const val HOST = "127.0.0.1"
    private const val SHOW = "show"
    private const val SHARE = "share"
}
