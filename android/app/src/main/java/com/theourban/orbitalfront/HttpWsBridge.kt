package com.theourban.orbitalfront

import java.io.BufferedInputStream
import java.io.ByteArrayOutputStream
import java.io.EOFException
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.HttpURLConnection
import java.net.InetSocketAddress
import java.net.Socket
import java.net.URI
import java.net.URL
import java.nio.charset.StandardCharsets
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.Base64
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.ThreadFactory
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import javax.net.ssl.SSLParameters
import javax.net.ssl.SSLSocket
import javax.net.ssl.SSLSocketFactory

/**
 * Pure-JDK RFC 6455 binary WebSocket wire codec & URL parser.
 * Zero Android framework imports so it is directly unit-testable on the JVM.
 */
internal object WebSocketCodec {
    const val OP_CONTINUATION: Int = 0x0
    const val OP_TEXT: Int = 0x1
    const val OP_BINARY: Int = 0x2
    const val OP_CLOSE: Int = 0x8
    const val OP_PING: Int = 0x9
    const val OP_PONG: Int = 0xA

    private const val WS_GUID: String = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
    private const val MAX_HEADER_LINE_BYTES: Int = 16 * 1024

    data class WsEndpoint(
        val secure: Boolean,
        val host: String,
        val port: Int,
        val hostHeader: String,
        val pathAndQuery: String,
    )

    data class WsFrame(
        val fin: Boolean,
        val opcode: Int,
        val payload: ByteArray,
    )

    fun parseUrl(rawUrl: String): WsEndpoint {
        val uri = URI(rawUrl.trim())
        val scheme = (uri.scheme ?: "").lowercase(Locale.US)
        val secure = when (scheme) {
            "wss", "https" -> true
            "ws", "http" -> false
            else -> throw IllegalArgumentException("Unsupported WebSocket scheme: $scheme")
        }
        val rawHost = uri.host ?: throw IllegalArgumentException("Missing WebSocket host: $rawUrl")
        val cleanHost = if (rawHost.startsWith("[") && rawHost.endsWith("]")) {
            rawHost.substring(1, rawHost.length - 1)
        } else {
            rawHost
        }
        val defaultPort = if (secure) 443 else 80
        val port = if (uri.port > 0) uri.port else defaultPort
        val bracketedHost = if (cleanHost.contains(':') && !cleanHost.startsWith("[")) {
            "[$cleanHost]"
        } else {
            cleanHost
        }
        val hostHeader = if (port == defaultPort) bracketedHost else "$bracketedHost:$port"
        val rawPath = uri.rawPath
        val path = if (rawPath.isNullOrEmpty()) "/" else rawPath
        val query = uri.rawQuery
        val pathAndQuery = if (query.isNullOrEmpty()) path else "$path?$query"
        return WsEndpoint(
            secure = secure,
            host = cleanHost,
            port = port,
            hostHeader = hostHeader,
            pathAndQuery = pathAndQuery,
        )
    }

    fun computeAcceptKey(secWebSocketKey: String): String {
        val digest = MessageDigest.getInstance("SHA-1")
        val hash = digest.digest((secWebSocketKey + WS_GUID).toByteArray(StandardCharsets.US_ASCII))
        return Base64.getEncoder().encodeToString(hash)
    }

    fun encodeClientFrame(
        opcode: Int,
        payload: ByteArray,
        maskKey: ByteArray,
        fin: Boolean = true,
    ): ByteArray {
        require(maskKey.size == 4) { "RFC 6455 masking key must be 4 bytes" }
        val len = payload.size
        val headerSize = when {
            len <= 125 -> 2
            len <= 0xFFFF -> 4
            else -> 10
        }
        val out = ByteArray(headerSize + 4 + len)
        out[0] = ((if (fin) 0x80 else 0x00) or (opcode and 0x0F)).toByte()
        var pos = 2
        when {
            len <= 125 -> {
                out[1] = (0x80 or len).toByte()
            }
            len <= 0xFFFF -> {
                out[1] = (0x80 or 126).toByte()
                out[2] = ((len ushr 8) and 0xFF).toByte()
                out[3] = (len and 0xFF).toByte()
                pos = 4
            }
            else -> {
                out[1] = (0x80 or 127).toByte()
                val len64 = len.toLong()
                for (i in 0 until 8) {
                    out[2 + i] = ((len64 ushr (56 - i * 8)) and 0xFF).toByte()
                }
                pos = 10
            }
        }
        System.arraycopy(maskKey, 0, out, pos, 4)
        pos += 4
        for (i in 0 until len) {
            out[pos + i] = (payload[i].toInt() xor maskKey[i and 3].toInt()).toByte()
        }
        return out
    }

    fun readFrame(input: InputStream, maxPayloadBytes: Int = 8 * 1024 * 1024): WsFrame? {
        val b0 = input.read()
        if (b0 < 0) return null
        val b1 = input.read()
        if (b1 < 0) throw EOFException("Truncated WebSocket frame header")

        val fin = (b0 and 0x80) != 0
        val opcode = b0 and 0x0F
        val masked = (b1 and 0x80) != 0
        val lenCode = b1 and 0x7F

        val payloadLenLong: Long = when (lenCode) {
            in 0..125 -> lenCode.toLong()
            126 -> {
                val hi = readByteExact(input)
                val lo = readByteExact(input)
                ((hi shl 8) or lo).toLong()
            }
            127 -> {
                var acc = 0L
                for (i in 0 until 8) {
                    acc = (acc shl 8) or readByteExact(input).toLong()
                }
                acc
            }
            else -> throw IOException("Invalid WebSocket length code: $lenCode")
        }

        if (payloadLenLong < 0L || payloadLenLong > maxPayloadBytes.toLong()) {
            throw IOException("WebSocket payload exceeds limit: $payloadLenLong")
        }
        val payloadLen = payloadLenLong.toInt()

        val maskKey = if (masked) {
            ByteArray(4).also { readFully(input, it) }
        } else {
            null
        }

        val payload = ByteArray(payloadLen)
        if (payloadLen > 0) {
            readFully(input, payload)
            if (maskKey != null) {
                for (i in 0 until payloadLen) {
                    payload[i] = (payload[i].toInt() xor maskKey[i and 3].toInt()).toByte()
                }
            }
        }
        return WsFrame(fin = fin, opcode = opcode, payload = payload)
    }

    fun readAsciiLine(input: InputStream): String? {
        val buf = ByteArrayOutputStream(128)
        while (true) {
            val ch = input.read()
            if (ch < 0) {
                return if (buf.size() == 0) null else buf.toString(StandardCharsets.US_ASCII.name())
            }
            if (ch == '\n'.code) {
                val bytes = buf.toByteArray()
                val end = if (bytes.isNotEmpty() && bytes[bytes.size - 1] == '\r'.code.toByte()) {
                    bytes.size - 1
                } else {
                    bytes.size
                }
                return String(bytes, 0, end, StandardCharsets.US_ASCII)
            }
            if (buf.size() >= MAX_HEADER_LINE_BYTES) {
                throw IOException("HTTP upgrade header line too long")
            }
            buf.write(ch)
        }
    }

    fun parseCloseCode(payload: ByteArray): Int {
        if (payload.size < 2) return 1005
        return ((payload[0].toInt() and 0xFF) shl 8) or (payload[1].toInt() and 0xFF)
    }

    fun encodeClosePayload(code: Int): ByteArray = byteArrayOf(
        ((code ushr 8) and 0xFF).toByte(),
        (code and 0xFF).toByte(),
    )

    private fun readByteExact(input: InputStream): Int {
        val b = input.read()
        if (b < 0) throw EOFException("Unexpected EOF inside WebSocket frame")
        return b
    }

    private fun readFully(input: InputStream, dst: ByteArray) {
        var offset = 0
        while (offset < dst.size) {
            val read = input.read(dst, offset, dst.size - offset)
            if (read < 0) throw EOFException("Unexpected EOF reading WebSocket payload")
            offset += read
        }
    }
}

/**
 * Pure-JDK multiplayer HTTP(S) & RFC 6455 binary WebSocket bridge called by Rust via JNI.
 *
 * Every `@JvmStatic` entrypoint matches `android/JNI_ABI.md` Section 2 and returns immediately
 * without blocking the GL / simulation thread.
 */
object HttpWsBridge {
    private const val CONNECT_TIMEOUT_MS: Int = 8_000
    private const val READ_TIMEOUT_MS: Int = 8_000
    private const val MAX_HTTP_BODY_BYTES: Int = 4 * 1024 * 1024
    private const val MAX_WS_MESSAGE_BYTES: Int = 8 * 1024 * 1024

    private val threadSeq = AtomicInteger(1)
    private val ioExecutor: ExecutorService = Executors.newCachedThreadPool(
        ThreadFactory { runnable ->
            Thread(runnable, "of-net-${threadSeq.getAndIncrement()}").apply {
                isDaemon = true
            }
        },
    )

    private val random = SecureRandom()
    private val activeSockets = ConcurrentHashMap<Int, RawWebSocketSession>()

    @JvmStatic
    fun httpGet(reqId: Int, url: String) {
        ioExecutor.execute {
            executeHttp(reqId = reqId, method = "GET", url = url, body = null)
        }
    }

    @JvmStatic
    fun httpPost(reqId: Int, url: String, body: String) {
        ioExecutor.execute {
            executeHttp(reqId = reqId, method = "POST", url = url, body = body)
        }
    }

    @JvmStatic
    fun wsConnect(connId: Int, url: String) {
        val session = RawWebSocketSession(connId = connId, url = url)
        activeSockets.put(connId, session)?.closeAsync(1000)
        ioExecutor.execute {
            session.connectAndReadLoop()
        }
    }

    @JvmStatic
    fun wsSend(connId: Int, data: ByteArray) {
        val session = activeSockets[connId] ?: return
        val copy = data.copyOf()
        session.sendBinaryAsync(copy)
    }

    @JvmStatic
    fun wsClose(connId: Int) {
        val session = activeSockets.remove(connId) ?: return
        session.closeAsync(1000)
    }

    private fun executeHttp(reqId: Int, method: String, url: String, body: String?) {
        val startNs = System.nanoTime()
        var conn: HttpURLConnection? = null
        try {
            conn = (URL(url).openConnection() as HttpURLConnection).apply {
                requestMethod = method
                connectTimeout = CONNECT_TIMEOUT_MS
                readTimeout = READ_TIMEOUT_MS
                instanceFollowRedirects = true
                useCaches = false
                setRequestProperty("Accept", "application/json")
                setRequestProperty("User-Agent", "OrbitalFront-Android/0.1")
                if (method == "POST") {
                    doOutput = true
                    setRequestProperty("Content-Type", "application/json; charset=utf-8")
                }
            }
            if (method == "POST") {
                val payload = (body ?: "").toByteArray(StandardCharsets.UTF_8)
                conn.setFixedLengthStreamingMode(payload.size)
                conn.outputStream.use { os ->
                    os.write(payload)
                    os.flush()
                }
            }
            val status = conn.responseCode
            val stream = if (status in 200..399) conn.inputStream else conn.errorStream
            val bytes = if (stream != null) readBounded(stream, MAX_HTTP_BODY_BYTES) else ByteArray(0)
            val rttMs = ((System.nanoTime() - startNs) / 1_000_000L).toInt().coerceAtLeast(1)
            NativeBridge.nativeNetHttpDone(reqId, status, bytes, rttMs)
        } catch (t: Throwable) {
            val msg = (t.message ?: t.javaClass.simpleName).toByteArray(StandardCharsets.UTF_8)
            NativeBridge.nativeNetHttpDone(reqId, 0, msg, 0)
        } finally {
            conn?.disconnect()
        }
    }

    private fun readBounded(stream: InputStream, maxBytes: Int): ByteArray {
        stream.use { input ->
            val out = ByteArrayOutputStream(1024)
            val buf = ByteArray(4096)
            var total = 0
            while (true) {
                val n = input.read(buf)
                if (n <= 0) break
                val take = minOf(n, maxBytes - total)
                if (take > 0) {
                    out.write(buf, 0, take)
                    total += take
                }
                if (total >= maxBytes) break
            }
            return out.toByteArray()
        }
    }

    private class RawWebSocketSession(
        private val connId: Int,
        private val url: String,
    ) {
        private val writeLock = Any()
        private val closed = AtomicBoolean(false)
        private val notifiedTerminal = AtomicBoolean(false)
        private val sendExecutor: ExecutorService = Executors.newSingleThreadExecutor { runnable ->
            Thread(runnable, "of-ws-tx-$connId").apply { isDaemon = true }
        }

        @Volatile
        private var socket: Socket? = null

        @Volatile
        private var output: OutputStream? = null

        fun connectAndReadLoop() {
            var localSocket: Socket? = null
            try {
                val ep = WebSocketCodec.parseUrl(url)
                val tcp = Socket()
                tcp.tcpNoDelay = true
                tcp.connect(InetSocketAddress(ep.host, ep.port), CONNECT_TIMEOUT_MS)
                tcp.soTimeout = READ_TIMEOUT_MS

                localSocket = if (ep.secure) {
                    val factory = SSLSocketFactory.getDefault() as SSLSocketFactory
                    (factory.createSocket(tcp, ep.host, ep.port, true) as SSLSocket).apply {
                        val params: SSLParameters = sslParameters
                        params.endpointIdentificationAlgorithm = "HTTPS"
                        sslParameters = params
                        startHandshake()
                    }
                } else {
                    tcp
                }

                val keyBytes = ByteArray(16)
                random.nextBytes(keyBytes)
                val secKey = Base64.getEncoder().encodeToString(keyBytes)
                val expectedAccept = WebSocketCodec.computeAcceptKey(secKey)

                val outStream = localSocket.getOutputStream()
                val req = buildString {
                    append("GET ").append(ep.pathAndQuery).append(" HTTP/1.1\r\n")
                    append("Host: ").append(ep.hostHeader).append("\r\n")
                    append("Upgrade: websocket\r\n")
                    append("Connection: Upgrade\r\n")
                    append("Sec-WebSocket-Key: ").append(secKey).append("\r\n")
                    append("Sec-WebSocket-Version: 13\r\n")
                    append("User-Agent: OrbitalFront-Android/0.1\r\n")
                    append("\r\n")
                }
                outStream.write(req.toByteArray(StandardCharsets.US_ASCII))
                outStream.flush()

                val inStream = BufferedInputStream(localSocket.getInputStream(), 16 * 1024)
                val statusLine = WebSocketCodec.readAsciiLine(inStream)
                    ?: throw IOException("Empty WebSocket upgrade response")
                if (!statusLine.startsWith("HTTP/1.1 101") && !statusLine.startsWith("HTTP/1.0 101")) {
                    throw IOException("WebSocket upgrade failed: $statusLine")
                }
                var acceptHeader: String? = null
                while (true) {
                    val line = WebSocketCodec.readAsciiLine(inStream)
                        ?: throw EOFException("Truncated HTTP upgrade headers")
                    if (line.isEmpty()) break
                    val colon = line.indexOf(':')
                    if (colon > 0) {
                        val name = line.substring(0, colon).trim().lowercase(Locale.US)
                        if (name == "sec-websocket-accept") {
                            acceptHeader = line.substring(colon + 1).trim()
                        }
                    }
                }
                if (acceptHeader != expectedAccept) {
                    throw IOException("Invalid Sec-WebSocket-Accept header")
                }

                // Clear handshake read timeout so idle connections stay open cleanly.
                localSocket.soTimeout = 0
                synchronized(writeLock) {
                    if (closed.get()) {
                        runCatching { localSocket.close() }
                        return
                    }
                    socket = localSocket
                    output = outStream
                }

                NativeBridge.nativeNetWsOpen(connId)
                readLoop(inStream)
            } catch (t: Throwable) {
                if (!closed.get()) {
                    activeSockets.remove(connId, this)
                    notifyErrorOnce(t.message ?: t.javaClass.simpleName)
                }
            } finally {
                closed.set(true)
                activeSockets.remove(connId, this)
                runCatching { localSocket?.close() }
                runCatching { socket?.close() }
                sendExecutor.shutdownNow()
            }
        }

        private fun readLoop(inStream: InputStream) {
            var fragOpcode = -1
            val fragBuf = ByteArrayOutputStream()
            while (!closed.get()) {
                val frame = WebSocketCodec.readFrame(inStream) ?: break
                when (frame.opcode) {
                    WebSocketCodec.OP_PING -> {
                        writeFrameLocked(WebSocketCodec.OP_PONG, frame.payload)
                    }
                    WebSocketCodec.OP_PONG -> {
                        // Heartbeat acknowledged.
                    }
                    WebSocketCodec.OP_CLOSE -> {
                        val code = WebSocketCodec.parseCloseCode(frame.payload)
                        if (closed.compareAndSet(false, true)) {
                            runCatching {
                                writeFrameLocked(
                                    WebSocketCodec.OP_CLOSE,
                                    WebSocketCodec.encodeClosePayload(1000),
                                )
                            }
                        }
                        activeSockets.remove(connId, this)
                        notifyCloseOnce(code)
                        return
                    }
                    WebSocketCodec.OP_BINARY, WebSocketCodec.OP_TEXT -> {
                        if (frame.fin) {
                            fragOpcode = -1
                            fragBuf.reset()
                            if (frame.opcode == WebSocketCodec.OP_BINARY) {
                                NativeBridge.nativeNetWsMessage(connId, frame.payload)
                            }
                        } else {
                            fragOpcode = frame.opcode
                            fragBuf.reset()
                            fragBuf.write(frame.payload)
                        }
                    }
                    WebSocketCodec.OP_CONTINUATION -> {
                        if (fragOpcode >= 0) {
                            if (fragBuf.size() + frame.payload.size > MAX_WS_MESSAGE_BYTES) {
                                throw IOException("WebSocket fragmented message exceeds limit")
                            }
                            fragBuf.write(frame.payload)
                            if (frame.fin) {
                                val combined = fragBuf.toByteArray()
                                val completedOpcode = fragOpcode
                                fragOpcode = -1
                                fragBuf.reset()
                                if (completedOpcode == WebSocketCodec.OP_BINARY) {
                                    NativeBridge.nativeNetWsMessage(connId, combined)
                                }
                            }
                        }
                    }
                }
            }
            if (!closed.get()) {
                activeSockets.remove(connId, this)
                notifyCloseOnce(1006)
            }
        }

        fun sendBinaryAsync(data: ByteArray) {
            if (closed.get()) return
            runCatching {
                sendExecutor.execute {
                    if (closed.get()) return@execute
                    try {
                        writeFrameLocked(WebSocketCodec.OP_BINARY, data)
                    } catch (t: Throwable) {
                        if (!closed.get()) {
                            closed.set(true)
                            activeSockets.remove(connId, this)
                            runCatching { socket?.close() }
                            notifyErrorOnce(t.message ?: "WebSocket write failed")
                        }
                    }
                }
            }
        }

        fun closeAsync(code: Int) {
            if (!closed.compareAndSet(false, true)) return
            ioExecutor.execute {
                runCatching {
                    writeFrameLocked(
                        WebSocketCodec.OP_CLOSE,
                        WebSocketCodec.encodeClosePayload(code),
                    )
                }
                runCatching { socket?.close() }
                sendExecutor.shutdownNow()
            }
        }

        private fun writeFrameLocked(opcode: Int, payload: ByteArray) {
            val mask = ByteArray(4)
            random.nextBytes(mask)
            val encoded = WebSocketCodec.encodeClientFrame(opcode, payload, mask, fin = true)
            synchronized(writeLock) {
                val out = output ?: return
                out.write(encoded)
                out.flush()
            }
        }

        private fun notifyCloseOnce(code: Int) {
            if (notifiedTerminal.compareAndSet(false, true)) {
                NativeBridge.nativeNetWsClose(connId, code)
            }
        }

        private fun notifyErrorOnce(message: String) {
            if (notifiedTerminal.compareAndSet(false, true)) {
                NativeBridge.nativeNetWsError(connId, message)
            }
        }
    }
}
