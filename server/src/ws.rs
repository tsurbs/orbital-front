//! Zero-dependency RFC 6455 WebSocket implementation (pure Rust `std`).
//!
//! Features:
//! - Pure-Rust SHA-1 (FIPS 180-4) and Base64 (RFC 4648) for `Sec-WebSocket-Accept`.
//! - Strict RFC 6455 frame decoding & encoding (7/16/64-bit lengths, masking/unmasking).
//! - Fragmented message reassembly with interleaved control frame (`Ping`/`Pong`/`Close`) support.
//! - Bounded payload limits (`MAX_WS_PAYLOAD_BYTES`) to prevent unbounded allocation DoS.

use std::io::{self, Read, Write};

pub const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
pub const MAX_WS_PAYLOAD_BYTES: usize = 8192;

pub const OP_CONTINUATION: u8 = 0x0;
pub const OP_TEXT: u8 = 0x1;
pub const OP_BINARY: u8 = 0x2;
pub const OP_CLOSE: u8 = 0x8;
pub const OP_PING: u8 = 0x9;
pub const OP_PONG: u8 = 0xA;

#[allow(dead_code)]
#[derive(Debug)]
pub enum WsError {
    Io(io::Error),
    Protocol(&'static str),
    PayloadTooLarge,
    Closed,
}

impl From<io::Error> for WsError {
    fn from(err: io::Error) -> Self {
        if matches!(
            err.kind(),
            io::ErrorKind::UnexpectedEof
                | io::ErrorKind::ConnectionReset
                | io::ErrorKind::BrokenPipe
        ) {
            Self::Closed
        } else {
            Self::Io(err)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsFrame {
    pub fin: bool,
    pub opcode: u8,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsMessage {
    Binary(Vec<u8>),
    Text(String),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close(u16),
}

/// Pure-Rust FIPS 180-4 SHA-1 hash for RFC 6455 WebSocket handshake accept keys.
pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 80];
    for chunk in padded.as_chunks::<64>().0 {
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let o = i * 4;
            *word = u32::from_be_bytes([chunk[o], chunk[o + 1], chunk[o + 2], chunk[o + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let mut a = h0;
        let mut b = h1;
        let mut c = h2;
        let mut d = h3;
        let mut e = h4;

        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC_u32),
                _ => (b ^ c ^ d, 0xCA62_C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

/// Pure-Rust RFC 4648 Base64 encoder.
pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0usize;
    while i < input.len() {
        let b0 = input[i];
        let b1 = if i + 1 < input.len() { input[i + 1] } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] } else { 0 };

        out.push(TABLE[(b0 >> 2) as usize]);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize]);
        if i + 1 < input.len() {
            out.push(TABLE[(((b1 & 0x0F) << 2) | (b2 >> 6)) as usize]);
        } else {
            out.push(b'=');
        }
        if i + 2 < input.len() {
            out.push(TABLE[(b2 & 0x3F) as usize]);
        } else {
            out.push(b'=');
        }
        i += 3;
    }
    String::from_utf8(out).unwrap_or_default()
}

/// Computes `Sec-WebSocket-Accept` from the client's `Sec-WebSocket-Key`.
pub fn compute_accept_key(client_key: &str) -> String {
    let trimmed = client_key.trim();
    let mut combined = Vec::with_capacity(trimmed.len() + WS_GUID.len());
    combined.extend_from_slice(trimmed.as_bytes());
    combined.extend_from_slice(WS_GUID.as_bytes());
    let digest = sha1(&combined);
    base64_encode(&digest)
}

/// Reads a single RFC 6455 frame from `reader`.
pub fn read_frame<R: Read>(reader: &mut R, require_masked: bool) -> Result<WsFrame, WsError> {
    let mut hdr = [0u8; 2];
    reader.read_exact(&mut hdr)?;

    if (hdr[0] & 0x70) != 0 {
        return Err(WsError::Protocol("non-zero rsv bits"));
    }
    let fin = (hdr[0] & 0x80) != 0;
    let opcode = hdr[0] & 0x0F;
    let masked = (hdr[1] & 0x80) != 0;

    if require_masked && !masked {
        return Err(WsError::Protocol("client frame missing mask"));
    }
    if !require_masked && masked {
        return Err(WsError::Protocol("server frame must not be masked"));
    }

    let is_control = opcode >= 0x8;
    let len_code = hdr[1] & 0x7F;
    if is_control && (!fin || len_code > 125) {
        return Err(WsError::Protocol("invalid control frame"));
    }

    let payload_len: usize = match len_code {
        0..=125 => len_code as usize,
        126 => {
            let mut ext = [0u8; 2];
            reader.read_exact(&mut ext)?;
            u16::from_be_bytes(ext) as usize
        }
        127 => {
            let mut ext = [0u8; 8];
            reader.read_exact(&mut ext)?;
            let raw = u64::from_be_bytes(ext);
            if (raw & (1u64 << 63)) != 0 {
                return Err(WsError::Protocol("invalid 64-bit length high bit"));
            }
            if raw > MAX_WS_PAYLOAD_BYTES as u64 {
                return Err(WsError::PayloadTooLarge);
            }
            raw as usize
        }
        _ => unreachable!(),
    };

    if payload_len > MAX_WS_PAYLOAD_BYTES {
        return Err(WsError::PayloadTooLarge);
    }

    let mask = if masked {
        let mut m = [0u8; 4];
        reader.read_exact(&mut m)?;
        Some(m)
    } else {
        None
    };

    let mut payload = vec![0u8; payload_len];
    if payload_len > 0 {
        reader.read_exact(&mut payload)?;
    }

    if let Some(m) = mask {
        for (i, byte) in payload.iter_mut().enumerate() {
            *byte ^= m[i & 3];
        }
    }

    Ok(WsFrame {
        fin,
        opcode,
        payload,
    })
}

/// Writes an RFC 6455 frame. `mask = None` emits unmasked server-to-client frames;
/// `mask = Some(key)` emits masked client-to-server frames.
pub fn write_frame<W: Write>(
    writer: &mut W,
    fin: bool,
    opcode: u8,
    payload: &[u8],
    mask: Option<[u8; 4]>,
) -> io::Result<()> {
    let mut header = [0u8; 14];
    let mut hlen = 2usize;
    header[0] = (if fin { 0x80 } else { 0 }) | (opcode & 0x0F);
    let mask_bit = if mask.is_some() { 0x80 } else { 0 };

    if payload.len() < 126 {
        header[1] = mask_bit | (payload.len() as u8);
    } else if payload.len() <= u16::MAX as usize {
        header[1] = mask_bit | 126;
        header[2..4].copy_from_slice(&(payload.len() as u16).to_be_bytes());
        hlen = 4;
    } else {
        header[1] = mask_bit | 127;
        header[2..10].copy_from_slice(&(payload.len() as u64).to_be_bytes());
        hlen = 10;
    }

    if let Some(m) = mask {
        header[hlen..hlen + 4].copy_from_slice(&m);
        hlen += 4;
    }

    writer.write_all(&header[..hlen])?;
    if let Some(m) = mask {
        let mut masked_buf = Vec::with_capacity(payload.len());
        for (i, &b) in payload.iter().enumerate() {
            masked_buf.push(b ^ m[i & 3]);
        }
        writer.write_all(&masked_buf)?;
    } else if !payload.is_empty() {
        writer.write_all(payload)?;
    }
    writer.flush()
}

pub fn write_server_binary<W: Write>(writer: &mut W, payload: &[u8]) -> io::Result<()> {
    write_frame(writer, true, OP_BINARY, payload, None)
}

pub fn write_server_ping<W: Write>(writer: &mut W, payload: &[u8]) -> io::Result<()> {
    let capped = &payload[..payload.len().min(125)];
    write_frame(writer, true, OP_PING, capped, None)
}

pub fn write_server_pong<W: Write>(writer: &mut W, payload: &[u8]) -> io::Result<()> {
    let capped = &payload[..payload.len().min(125)];
    write_frame(writer, true, OP_PONG, capped, None)
}

pub fn write_server_close<W: Write>(writer: &mut W, code: u16) -> io::Result<()> {
    let body = code.to_be_bytes();
    write_frame(writer, true, OP_CLOSE, &body, None)
}

/// Stateful RFC 6455 message reader handling fragmented frames and interleaved control frames.
pub struct WsReader<R: Read> {
    inner: R,
    frag_opcode: Option<u8>,
    frag_buf: Vec<u8>,
}

impl<R: Read> WsReader<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            frag_opcode: None,
            frag_buf: Vec::new(),
        }
    }

    pub fn read_message(&mut self, require_masked: bool) -> Result<WsMessage, WsError> {
        loop {
            let frame = read_frame(&mut self.inner, require_masked)?;
            match frame.opcode {
                OP_PING => return Ok(WsMessage::Ping(frame.payload)),
                OP_PONG => return Ok(WsMessage::Pong(frame.payload)),
                OP_CLOSE => {
                    let code = if frame.payload.len() >= 2 {
                        u16::from_be_bytes([frame.payload[0], frame.payload[1]])
                    } else {
                        1000
                    };
                    return Ok(WsMessage::Close(code));
                }
                OP_BINARY | OP_TEXT => {
                    if self.frag_opcode.is_some() {
                        return Err(WsError::Protocol("new data frame during fragmentation"));
                    }
                    if frame.fin {
                        return finalize_data_message(frame.opcode, frame.payload);
                    }
                    self.frag_opcode = Some(frame.opcode);
                    self.frag_buf = frame.payload;
                }
                OP_CONTINUATION => {
                    let Some(op) = self.frag_opcode else {
                        return Err(WsError::Protocol("unexpected continuation frame"));
                    };
                    if self.frag_buf.len() + frame.payload.len() > MAX_WS_PAYLOAD_BYTES {
                        self.frag_opcode = None;
                        self.frag_buf.clear();
                        return Err(WsError::PayloadTooLarge);
                    }
                    self.frag_buf.extend_from_slice(&frame.payload);
                    if frame.fin {
                        self.frag_opcode = None;
                        let buf = std::mem::take(&mut self.frag_buf);
                        return finalize_data_message(op, buf);
                    }
                }
                _ => return Err(WsError::Protocol("unsupported opcode")),
            }
        }
    }
}

fn finalize_data_message(opcode: u8, payload: Vec<u8>) -> Result<WsMessage, WsError> {
    if opcode == OP_BINARY {
        Ok(WsMessage::Binary(payload))
    } else {
        let s = String::from_utf8(payload).map_err(|_| WsError::Protocol("invalid utf-8 text"))?;
        Ok(WsMessage::Text(s))
    }
}

#[cfg(test)]
pub mod test_client {
    use super::*;
    use std::io::BufReader;
    use std::net::{SocketAddr, TcpStream};
    use std::time::{Duration, Instant};

    /// Lightweight RFC 6455 test client for localhost integration tests.
    pub struct TestWsClient {
        reader: WsReader<BufReader<TcpStream>>,
        writer: TcpStream,
        mask_seq: u32,
    }

    impl TestWsClient {
        pub fn connect(addr: SocketAddr, path: &str) -> io::Result<Self> {
            let mut stream = TcpStream::connect(addr)?;
            stream.set_nodelay(true)?;
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            stream.set_write_timeout(Some(Duration::from_secs(5)))?;

            let client_key = "dGhlIHNhbXBsZSBub25jZQ==";
            let expected_accept = compute_accept_key(client_key);
            let req = format!(
                "GET {path} HTTP/1.1\r\n\
                 Host: {addr}\r\n\
                 Upgrade: websocket\r\n\
                 Connection: Upgrade\r\n\
                 Sec-WebSocket-Key: {client_key}\r\n\
                 Sec-WebSocket-Version: 13\r\n\r\n"
            );
            stream.write_all(req.as_bytes())?;
            stream.flush()?;

            let mut buf_reader = BufReader::new(stream.try_clone()?);
            let mut resp = Vec::new();
            let mut byte = [0u8; 1];
            loop {
                buf_reader.read_exact(&mut byte)?;
                resp.push(byte[0]);
                if resp.ends_with(b"\r\n\r\n") {
                    break;
                }
                if resp.len() > 8192 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "ws handshake header too large",
                    ));
                }
            }
            let text = String::from_utf8_lossy(&resp);
            if !text.starts_with("HTTP/1.1 101") {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionRefused,
                    format!("unexpected status: {text}"),
                ));
            }
            let mut accept_ok = false;
            for line in text.lines().skip(1) {
                if let Some((k, v)) = line.split_once(':')
                    && k.trim().eq_ignore_ascii_case("sec-websocket-accept")
                    && v.trim() == expected_accept
                {
                    accept_ok = true;
                }
            }
            if !accept_ok {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "missing or mismatched Sec-WebSocket-Accept",
                ));
            }

            Ok(Self {
                reader: WsReader::new(buf_reader),
                writer: stream,
                mask_seq: 0x1357_9BDF,
            })
        }

        fn next_mask(&mut self) -> [u8; 4] {
            self.mask_seq = self.mask_seq.wrapping_mul(1664525).wrapping_add(1013904223);
            self.mask_seq.to_le_bytes()
        }

        pub fn send_binary(&mut self, data: &[u8]) -> io::Result<()> {
            let mask = self.next_mask();
            write_frame(&mut self.writer, true, OP_BINARY, data, Some(mask))
        }

        pub fn send_fragmented_binary(&mut self, chunks: &[&[u8]]) -> io::Result<()> {
            for (idx, chunk) in chunks.iter().enumerate() {
                let fin = idx + 1 == chunks.len();
                let op = if idx == 0 { OP_BINARY } else { OP_CONTINUATION };
                let mask = self.next_mask();
                write_frame(&mut self.writer, fin, op, chunk, Some(mask))?;
            }
            Ok(())
        }

        pub fn send_ping(&mut self, data: &[u8]) -> io::Result<()> {
            let mask = self.next_mask();
            write_frame(&mut self.writer, true, OP_PING, data, Some(mask))
        }

        pub fn send_close(&mut self) -> io::Result<()> {
            let mask = self.next_mask();
            write_frame(
                &mut self.writer,
                true,
                OP_CLOSE,
                &1000u16.to_be_bytes(),
                Some(mask),
            )
        }

        #[allow(dead_code)]
        pub fn recv_message(&mut self) -> Result<WsMessage, WsError> {
            self.reader.read_message(false)
        }

        /// Reads messages until `predicate` returns `Some(T)` or `timeout` elapses.
        /// Automatically responds to incoming server `Ping` frames with `Pong`.
        pub fn recv_until<T, F>(&mut self, timeout: Duration, mut predicate: F) -> Result<T, String>
        where
            F: FnMut(&WsMessage) -> Option<T>,
        {
            let deadline = Instant::now() + timeout;
            while Instant::now() < deadline {
                let rem = deadline.saturating_duration_since(Instant::now());
                let _ = self
                    .writer
                    .set_read_timeout(Some(rem.max(Duration::from_millis(50))));
                match self.reader.read_message(false) {
                    Ok(WsMessage::Ping(payload)) => {
                        let mask = self.next_mask();
                        let _ = write_frame(&mut self.writer, true, OP_PONG, &payload, Some(mask));
                    }
                    Ok(msg) => {
                        if let Some(found) = predicate(&msg) {
                            return Ok(found);
                        }
                    }
                    Err(e) => return Err(format!("ws recv error: {e:?}")),
                }
            }
            Err("timed out waiting for expected ws message".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn sha1_and_rfc6455_accept_key_match_spec() {
        // FIPS 180-4 test vector: SHA-1("abc") = a9993e364706816aba3e25717850c26c9cd0d89d
        let digest = sha1(b"abc");
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "a9993e364706816aba3e25717850c26c9cd0d89d");

        // RFC 6455 Section 1.3 handshake test vector
        assert_eq!(
            compute_accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn framing_supports_7_16_and_64_bit_lengths_and_fragmentation() {
        // 7-bit masked C2S
        let mut wire = Vec::new();
        let mask = [0x37, 0xFA, 0x21, 0x3D];
        write_frame(&mut wire, true, OP_BINARY, b"HELLO", Some(mask)).unwrap();
        let frame = read_frame(&mut Cursor::new(&wire), true).unwrap();
        assert!(frame.fin);
        assert_eq!(frame.opcode, OP_BINARY);
        assert_eq!(frame.payload, b"HELLO");

        // Reject unmasked C2S frame
        let mut unmasked = Vec::new();
        write_server_binary(&mut unmasked, b"BAD").unwrap();
        assert!(matches!(
            read_frame(&mut Cursor::new(&unmasked), true),
            Err(WsError::Protocol(_))
        ));

        // 16-bit payload length (>125 bytes)
        let medium = vec![0xABu8; 300];
        let mut wire16 = Vec::new();
        write_frame(&mut wire16, true, OP_BINARY, &medium, Some(mask)).unwrap();
        assert_eq!(wire16[1] & 0x7F, 126);
        let decoded16 = read_frame(&mut Cursor::new(&wire16), true).unwrap();
        assert_eq!(decoded16.payload, medium);

        // Explicit 64-bit length frame (127 header)
        let mut wire64 = Vec::new();
        wire64.push(0x80 | OP_BINARY);
        wire64.push(0x80 | 127);
        wire64.extend_from_slice(&(4u64).to_be_bytes());
        wire64.extend_from_slice(&mask);
        for (i, &b) in b"TEST".iter().enumerate() {
            wire64.push(b ^ mask[i & 3]);
        }
        let decoded64 = read_frame(&mut Cursor::new(&wire64), true).unwrap();
        assert_eq!(decoded64.payload, b"TEST");

        // Fragmented message with interleaved Ping control frame!
        let mut frag_stream = Vec::new();
        write_frame(&mut frag_stream, false, OP_BINARY, b"ORB", Some(mask)).unwrap();
        write_frame(&mut frag_stream, true, OP_PING, b"KA", Some(mask)).unwrap();
        write_frame(
            &mut frag_stream,
            false,
            OP_CONTINUATION,
            b"ITAL ",
            Some(mask),
        )
        .unwrap();
        write_frame(
            &mut frag_stream,
            true,
            OP_CONTINUATION,
            b"FRONT",
            Some(mask),
        )
        .unwrap();

        let mut reader = WsReader::new(Cursor::new(frag_stream));
        assert_eq!(
            reader.read_message(true).unwrap(),
            WsMessage::Ping(b"KA".to_vec())
        );
        assert_eq!(
            reader.read_message(true).unwrap(),
            WsMessage::Binary(b"ORBITAL FRONT".to_vec())
        );
    }
}
