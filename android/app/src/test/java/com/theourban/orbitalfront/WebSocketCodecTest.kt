package com.theourban.orbitalfront

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.nio.charset.StandardCharsets

class WebSocketCodecTest {

    @Test
    fun parseUrl_wssDefaultPortAndQuery() {
        val ep = WebSocketCodec.parseUrl(
            "wss://orbital-front-mp-124864086606.us-east1.run.app/ws?room=ALPHA&name=PILOT",
        )
        assertTrue(ep.secure)
        assertEquals("orbital-front-mp-124864086606.us-east1.run.app", ep.host)
        assertEquals(443, ep.port)
        assertEquals("orbital-front-mp-124864086606.us-east1.run.app", ep.hostHeader)
        assertEquals("/ws?room=ALPHA&name=PILOT", ep.pathAndQuery)
    }

    @Test
    fun parseUrl_wsCustomPortAndMissingPath() {
        val ep = WebSocketCodec.parseUrl("ws://10.0.2.2:8080")
        assertFalse(ep.secure)
        assertEquals("10.0.2.2", ep.host)
        assertEquals(8080, ep.port)
        assertEquals("10.0.2.2:8080", ep.hostHeader)
        assertEquals("/", ep.pathAndQuery)
    }

    @Test
    fun computeAcceptKey_matchesRfc6455TestVector() {
        // RFC 6455 Section 1.3 canonical test vector
        val accept = WebSocketCodec.computeAcceptKey("dGhlIHNhbXBsZSBub25jZQ==")
        assertEquals("s3pPLMBiTxaQ9kYGzzhZRbK+xOo=", accept)
    }

    @Test
    fun encodeAndDecode_smallPayloadWithMasking() {
        val payload = byteArrayOf(0x01, 0x02, 0x7F, 0x80.toByte(), 0xFF.toByte())
        val mask = byteArrayOf(0x37, 0xFA.toByte(), 0x21, 0x3D)
        val wire = WebSocketCodec.encodeClientFrame(WebSocketCodec.OP_BINARY, payload, mask, fin = true)

        // Header = 2 bytes + 4 mask bytes + 5 payload bytes
        assertEquals(11, wire.size)
        assertEquals(0x82.toByte(), wire[0])
        assertEquals((0x80 or 5).toByte(), wire[1])

        val decoded = WebSocketCodec.readFrame(ByteArrayInputStream(wire))
        assertNotNull(decoded)
        assertTrue(decoded!!.fin)
        assertEquals(WebSocketCodec.OP_BINARY, decoded.opcode)
        assertArrayEquals(payload, decoded.payload)
    }

    @Test
    fun encodeAndDecode_extended126Payload() {
        val payload = ByteArray(1024) { (it * 31 + 7).toByte() }
        val mask = byteArrayOf(0x11, 0x22, 0x33, 0x44)
        val wire = WebSocketCodec.encodeClientFrame(WebSocketCodec.OP_BINARY, payload, mask)

        assertEquals(4 + 4 + 1024, wire.size)
        assertEquals((0x80 or 126).toByte(), wire[1])

        val decoded = WebSocketCodec.readFrame(ByteArrayInputStream(wire))
        assertNotNull(decoded)
        assertArrayEquals(payload, decoded!!.payload)
    }

    @Test
    fun encodeAndDecode_extended127Payload() {
        val payload = ByteArray(70_000) { (it xor (it ushr 8)).toByte() }
        val mask = byteArrayOf(0x9A.toByte(), 0xBC.toByte(), 0xDE.toByte(), 0x01)
        val wire = WebSocketCodec.encodeClientFrame(WebSocketCodec.OP_BINARY, payload, mask)

        assertEquals(10 + 4 + 70_000, wire.size)
        assertEquals((0x80 or 127).toByte(), wire[1])

        val decoded = WebSocketCodec.readFrame(ByteArrayInputStream(wire))
        assertNotNull(decoded)
        assertArrayEquals(payload, decoded!!.payload)
    }

    @Test
    fun decodeUnmaskedServerFrames_fragmentationAndControlFrames() {
        val streamBytes = ByteArrayOutputStream()
        // Frame 1: Binary fragment (FIN=0), 3 bytes
        streamBytes.write(byteArrayOf(0x02, 0x03, 10, 20, 30))
        // Interleaved Ping (FIN=1, opcode=0x9), 2 bytes
        streamBytes.write(byteArrayOf(0x89.toByte(), 0x02, 0xCA.toByte(), 0xFE.toByte()))
        // Frame 2: Continuation final (FIN=1, opcode=0x0), 2 bytes
        streamBytes.write(byteArrayOf(0x80.toByte(), 0x02, 40, 50))
        // Close frame (FIN=1, opcode=0x8), code=1000
        streamBytes.write(byteArrayOf(0x88.toByte(), 0x02, 0x03, 0xE8.toByte()))

        val input = ByteArrayInputStream(streamBytes.toByteArray())
        val f1 = WebSocketCodec.readFrame(input)!!
        assertFalse(f1.fin)
        assertEquals(WebSocketCodec.OP_BINARY, f1.opcode)
        assertArrayEquals(byteArrayOf(10, 20, 30), f1.payload)

        val ping = WebSocketCodec.readFrame(input)!!
        assertTrue(ping.fin)
        assertEquals(WebSocketCodec.OP_PING, ping.opcode)
        assertArrayEquals(byteArrayOf(0xCA.toByte(), 0xFE.toByte()), ping.payload)

        val f2 = WebSocketCodec.readFrame(input)!!
        assertTrue(f2.fin)
        assertEquals(WebSocketCodec.OP_CONTINUATION, f2.opcode)
        assertArrayEquals(byteArrayOf(40, 50), f2.payload)

        val close = WebSocketCodec.readFrame(input)!!
        assertEquals(WebSocketCodec.OP_CLOSE, close.opcode)
        assertEquals(1000, WebSocketCodec.parseCloseCode(close.payload))

        // Clean EOF returns null
        assertNull(WebSocketCodec.readFrame(input))
    }

    @Test
    fun readAsciiLine_parsesCrLfAndEmptyLine() {
        val raw = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n"
            .toByteArray(StandardCharsets.US_ASCII)
        val input = ByteArrayInputStream(raw)
        assertEquals("HTTP/1.1 101 Switching Protocols", WebSocketCodec.readAsciiLine(input))
        assertEquals("Upgrade: websocket", WebSocketCodec.readAsciiLine(input))
        assertEquals("", WebSocketCodec.readAsciiLine(input))
        assertNull(WebSocketCodec.readAsciiLine(input))
    }

    @Test
    fun hapticsUnpack_matchesJniAbiBitLayout() {
        assertNull(HapticsBridge.unpack(0))
        // duration=90ms, strong=180, weak=64, cueTag=5
        val packed = (5 shl 24) or (64 shl 16) or (180 shl 8) or 90
        val cue = HapticsBridge.unpack(packed)
        assertNotNull(cue)
        assertEquals(90L, cue!!.durationMs)
        assertEquals(180, cue.strong)
        assertEquals(64, cue.weak)
        assertEquals(5, cue.cueTag)
        assertEquals(180, cue.peakAmplitude)
    }
}
