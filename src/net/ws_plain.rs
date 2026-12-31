//! Pure-Rust `std::net::TcpStream` HTTP/1.1 + RFC 6455 `ws://` client backend.
//!
//! Used for `http://` and `ws://` URLs (local development `--server ws://127.0.0.1:8080`
//! and offline/CI multi-client integration tests). Zero external networking crates.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static MASK_SEED_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_random_bytes<const N: usize>() -> [u8; N] {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x4F52_4249_5441_4C57);
    let seq = MASK_SEED_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut rng = fastrand::Rng::with_seed(nanos ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let mut out = [0u8; N];
    for b in &mut out {
        *b = rng.u8(..);
    }
    out
}

use crate::net::protocol::{ERROR_MSG_LEN, encode_ascii_fixed};
use crate::net::transport::RawWsEvent;

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_HTTP_RESP_BYTES: usize = 64 * 1024;
const MAX_WS_PAYLOAD_BYTES: usize = 8192;
const WORKER_STACK_BYTES: usize = 256 * 1024;

const OP_CONTINUATION: u8 = 0x0;
const OP_TEXT: u8 = 0x1;
const OP_BINARY: u8 = 0x2;
const OP_CLOSE: u8 = 0x8;
const OP_PING: u8 = 0x9;
const OP_PONG: u8 = 0xA;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUrl<'a> {
    pub scheme: &'a str,
    pub host: &'a str,
    pub port: u16,
    pub path_and_query: &'a str,
}

#[inline(never)]
pub fn parse_url(url: &str) -> Result<ParsedUrl<'_>, &'static str> {
    let trimmed = url.trim();
    let (scheme, rest) = trimmed.split_once("://").ok_or("INVALID URL SCHEME")?;
    let default_port = match scheme {
        "http" | "ws" => 80u16,
        "https" | "wss" => 443u16,
        _ => return Err("UNSUPPORTED URL SCHEME"),
    };
    let (authority, path_and_query) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return Err("MISSING HOST");
    }
    let (host, port) = if let Some(stripped) = authority.strip_prefix('[') {
        // IPv6 literal [::1]:8080
        let end = stripped.find(']').ok_or("INVALID IPV6 HOST")?;
        let h = &stripped[..end];
        let after = &stripped[end + 1..];
        if let Some(p_str) = after.strip_prefix(':') {
            let p = p_str.parse::<u16>().map_err(|_| "INVALID PORT")?;
            (h, p)
        } else {
            (h, default_port)
        }
    } else if let Some((h, p_str)) = authority.rsplit_once(':') {
        let p = p_str.parse::<u16>().map_err(|_| "INVALID PORT")?;
        (h, p)
    } else {
        (authority, default_port)
    };
    if host.is_empty() {
        return Err("EMPTY HOST");
    }
    Ok(ParsedUrl {
        scheme,
        host,
        port,
        path_and_query,
    })
}

#[inline(never)]
fn connect_tcp(host: &str, port: u16, timeout: Duration) -> io::Result<TcpStream> {
    let addrs = (host, port).to_socket_addrs()?;
    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                let _ = stream.set_read_timeout(Some(timeout));
                let _ = stream.set_write_timeout(Some(timeout));
                return Ok(stream);
            }
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::new(io::ErrorKind::NotFound, "DNS RESOLVE FAILED")))
}

/// Synchronous HTTP/1.1 request over plain `TcpStream` (run on a background thread by `NetClient`).
#[inline(never)]
pub fn http_request_plain(
    method: &str,
    url: &str,
    body: Option<&[u8]>,
    timeout: Duration,
) -> Result<(u16, Vec<u8>), &'static str> {
    let parsed = parse_url(url)?;
    if parsed.scheme != "http" {
        return Err("PLAIN HTTP REQUIRES HTTP URL");
    }
    let mut stream =
        connect_tcp(parsed.host, parsed.port, timeout).map_err(|_| "CONNECT FAILED")?;

    let mut req = String::with_capacity(256);
    req.push_str(method);
    req.push(' ');
    req.push_str(parsed.path_and_query);
    req.push_str(" HTTP/1.1\r\nHost: ");
    req.push_str(parsed.host);
    if parsed.port != 80 {
        req.push(':');
        push_u32_str(&mut req, parsed.port as u32);
    }
    req.push_str("\r\nAccept: application/json\r\nConnection: close\r\n");
    if let Some(b) = body {
        req.push_str("Content-Type: application/json\r\nContent-Length: ");
        push_u32_str(&mut req, b.len() as u32);
        req.push_str("\r\n");
    } else if method == "POST" {
        req.push_str("Content-Length: 0\r\n");
    }
    req.push_str("\r\n");

    stream
        .write_all(req.as_bytes())
        .map_err(|_| "HTTP WRITE FAILED")?;
    if let Some(b) = body {
        stream.write_all(b).map_err(|_| "HTTP BODY WRITE FAILED")?;
    }
    stream.flush().map_err(|_| "HTTP FLUSH FAILED")?;

    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    reader
        .read_line(&mut status_line)
        .map_err(|_| "HTTP READ FAILED")?;
    let status = parse_http_status(&status_line).ok_or("BAD HTTP STATUS")?;

    let mut content_len: Option<usize> = None;
    let mut chunked = false;
    loop {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .map_err(|_| "HTTP HEADER READ FAILED")?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse::<usize>().ok();
            } else if k.trim().eq_ignore_ascii_case("transfer-encoding")
                && v.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            }
        }
    }

    let mut resp_body = Vec::new();
    if chunked {
        read_chunked_body(&mut reader, &mut resp_body)?;
    } else if let Some(len) = content_len {
        if len > MAX_HTTP_RESP_BYTES {
            return Err("HTTP RESPONSE TOO LARGE");
        }
        resp_body.resize(len, 0);
        if len > 0 {
            reader
                .read_exact(&mut resp_body)
                .map_err(|_| "HTTP BODY TRUNCATED")?;
        }
    } else {
        let mut limited = reader.take(MAX_HTTP_RESP_BYTES as u64);
        let _ = limited.read_to_end(&mut resp_body);
    }

    Ok((status, resp_body))
}

#[inline(never)]
fn read_chunked_body<R: BufRead>(reader: &mut R, out: &mut Vec<u8>) -> Result<(), &'static str> {
    loop {
        let mut size_line = String::new();
        let n = reader
            .read_line(&mut size_line)
            .map_err(|_| "CHUNK SIZE READ FAILED")?;
        if n == 0 {
            break;
        }
        let hex = size_line.split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(hex, 16).map_err(|_| "INVALID CHUNK SIZE")?;
        if chunk_len == 0 {
            break;
        }
        if out.len().saturating_add(chunk_len) > MAX_HTTP_RESP_BYTES {
            return Err("HTTP RESPONSE TOO LARGE");
        }
        let start = out.len();
        out.resize(start + chunk_len, 0);
        reader
            .read_exact(&mut out[start..])
            .map_err(|_| "CHUNK BODY TRUNCATED")?;
        let mut crlf = [0u8; 2];
        let _ = reader.read_exact(&mut crlf);
    }
    Ok(())
}

fn parse_http_status(line: &str) -> Option<u16> {
    let mut parts = line.split_whitespace();
    let proto = parts.next()?;
    if !proto.starts_with("HTTP/") {
        return None;
    }
    parts.next()?.parse::<u16>().ok()
}

pub enum PlainWsCmd {
    Binary(Vec<u8>),
    Pong(Vec<u8>),
    Close(u16),
}

/// Handle to a background pure-Rust `ws://` RFC 6455 client connection.
pub struct PlainWsHandle {
    out_tx: SyncSender<PlainWsCmd>,
    closed: Arc<AtomicBool>,
}

impl PlainWsHandle {
    #[inline(never)]
    pub(crate) fn connect(url: String, join_bytes: Vec<u8>, ev_tx: Sender<RawWsEvent>) -> Self {
        let (out_tx, out_rx) = mpsc::sync_channel::<PlainWsCmd>(128);
        let closed = Arc::new(AtomicBool::new(false));
        let closed_bg = Arc::clone(&closed);
        let out_tx_bg = out_tx.clone();

        let _ = thread::Builder::new()
            .name("mp-ws-plain".to_string())
            .stack_size(WORKER_STACK_BYTES)
            .spawn(move || {
                run_plain_ws_session(url, join_bytes, out_tx_bg, out_rx, ev_tx, closed_bg);
            });

        Self { out_tx, closed }
    }

    pub fn send_binary(&self, bytes: Vec<u8>) -> bool {
        if self.closed.load(Ordering::Relaxed) {
            return false;
        }
        self.out_tx.try_send(PlainWsCmd::Binary(bytes)).is_ok()
    }

    pub fn close(&self) {
        if !self.closed.swap(true, Ordering::SeqCst) {
            let _ = self.out_tx.try_send(PlainWsCmd::Close(1000));
        }
    }
}

impl Drop for PlainWsHandle {
    fn drop(&mut self) {
        self.close();
    }
}

#[inline(never)]
fn run_plain_ws_session(
    url: String,
    join_bytes: Vec<u8>,
    out_tx: SyncSender<PlainWsCmd>,
    out_rx: Receiver<PlainWsCmd>,
    ev_tx: Sender<RawWsEvent>,
    closed: Arc<AtomicBool>,
) {
    let fail = |msg: &str| {
        if !closed.swap(true, Ordering::SeqCst) {
            let _ = ev_tx.send(RawWsEvent::Closed(encode_ascii_fixed::<ERROR_MSG_LEN>(msg)));
        }
    };

    let parsed = match parse_url(&url) {
        Ok(p) if p.scheme == "ws" => p,
        Ok(_) => {
            fail("PLAIN WS REQUIRES WS URL");
            return;
        }
        Err(e) => {
            fail(e);
            return;
        }
    };

    let mut stream = match connect_tcp(parsed.host, parsed.port, Duration::from_secs(8)) {
        Ok(s) => s,
        Err(_) => {
            fail("SERVER UNREACHABLE");
            return;
        }
    };

    let nonce = next_random_bytes::<16>();
    let client_key = base64_encode(&nonce);
    let expected_accept = compute_accept_key(&client_key);

    let mut hs = String::with_capacity(256);
    hs.push_str("GET ");
    hs.push_str(parsed.path_and_query);
    hs.push_str(" HTTP/1.1\r\nHost: ");
    hs.push_str(parsed.host);
    if parsed.port != 80 {
        hs.push(':');
        push_u32_str(&mut hs, parsed.port as u32);
    }
    hs.push_str("\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: ");
    hs.push_str(&client_key);
    hs.push_str("\r\nSec-WebSocket-Version: 13\r\n\r\n");

    if stream.write_all(hs.as_bytes()).is_err() || stream.flush().is_err() {
        fail("WS HANDSHAKE WRITE FAILED");
        return;
    }

    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    if reader.read_line(&mut status_line).is_err() || parse_http_status(&status_line) != Some(101) {
        fail("WS UPGRADE REJECTED");
        return;
    }
    let mut got_accept = false;
    loop {
        let mut line = String::new();
        let Ok(n) = reader.read_line(&mut line) else {
            fail("WS HANDSHAKE READ FAILED");
            return;
        };
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("sec-websocket-accept")
            && v.trim() == expected_accept
        {
            got_accept = true;
        }
    }
    if !got_accept {
        fail("INVALID WS ACCEPT KEY");
        return;
    }

    let Ok(mut writer_stream) = reader.get_ref().try_clone() else {
        fail("SOCKET CLONE FAILED");
        return;
    };
    let _ = reader
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(20)));
    let _ = writer_stream.set_write_timeout(Some(Duration::from_secs(8)));

    // Send initial Join packet immediately as masked client binary frame
    if !join_bytes.is_empty()
        && write_client_frame(&mut writer_stream, OP_BINARY, &join_bytes).is_err()
    {
        fail("JOIN SEND FAILED");
        return;
    }

    let _ = ev_tx.send(RawWsEvent::Connected);

    let closed_wr = Arc::clone(&closed);
    let writer_thread = thread::Builder::new()
        .name("mp-ws-wr".to_string())
        .stack_size(WORKER_STACK_BYTES)
        .spawn(move || {
            for cmd in out_rx {
                let res = match cmd {
                    PlainWsCmd::Binary(bytes) => {
                        write_client_frame(&mut writer_stream, OP_BINARY, &bytes)
                    }
                    PlainWsCmd::Pong(bytes) => {
                        let capped = &bytes[..bytes.len().min(125)];
                        write_client_frame(&mut writer_stream, OP_PONG, capped)
                    }
                    PlainWsCmd::Close(code) => {
                        let _ =
                            write_client_frame(&mut writer_stream, OP_CLOSE, &code.to_be_bytes());
                        let _ = writer_stream.shutdown(Shutdown::Both);
                        break;
                    }
                };
                if res.is_err() {
                    break;
                }
            }
            closed_wr.store(true, Ordering::SeqCst);
            let _ = writer_stream.shutdown(Shutdown::Both);
        });

    let mut frag_opcode: Option<u8> = None;
    let mut frag_buf: Vec<u8> = Vec::new();
    let mut close_reason = "CONNECTION CLOSED";

    while !closed.load(Ordering::Relaxed) {
        match read_server_frame(&mut reader) {
            Ok((fin, opcode, payload)) => match opcode {
                OP_PING => {
                    let _ = out_tx.try_send(PlainWsCmd::Pong(payload));
                }
                OP_PONG => {}
                OP_CLOSE => {
                    let _ = out_tx.try_send(PlainWsCmd::Close(1000));
                    break;
                }
                OP_BINARY | OP_TEXT => {
                    if frag_opcode.is_some() {
                        close_reason = "WS FRAGMENT PROTOCOL ERROR";
                        break;
                    }
                    if fin {
                        if opcode == OP_BINARY && ev_tx.send(RawWsEvent::Binary(payload)).is_err() {
                            break;
                        }
                    } else {
                        frag_opcode = Some(opcode);
                        frag_buf = payload;
                    }
                }
                OP_CONTINUATION => {
                    let Some(op) = frag_opcode else {
                        close_reason = "WS UNEXPECTED CONTINUATION";
                        break;
                    };
                    if frag_buf.len() + payload.len() > MAX_WS_PAYLOAD_BYTES {
                        close_reason = "WS MESSAGE TOO LARGE";
                        break;
                    }
                    frag_buf.extend_from_slice(&payload);
                    if fin {
                        frag_opcode = None;
                        let assembled = core::mem::take(&mut frag_buf);
                        if op == OP_BINARY && ev_tx.send(RawWsEvent::Binary(assembled)).is_err() {
                            break;
                        }
                    }
                }
                _ => {
                    close_reason = "WS UNSUPPORTED OPCODE";
                    break;
                }
            },
            Err(e) => {
                close_reason = e;
                break;
            }
        }
    }

    if !closed.swap(true, Ordering::SeqCst) {
        let _ = ev_tx.send(RawWsEvent::Closed(encode_ascii_fixed::<ERROR_MSG_LEN>(
            close_reason,
        )));
    }
    let _ = out_tx.try_send(PlainWsCmd::Close(1000));
    if let Ok(h) = writer_thread {
        let _ = h.join();
    }
}

/// Encodes and writes a client-to-server masked RFC 6455 frame.
#[inline(never)]
pub fn write_client_frame<W: Write>(writer: &mut W, opcode: u8, payload: &[u8]) -> io::Result<()> {
    let mask = next_random_bytes::<4>();
    write_masked_frame(writer, true, opcode, payload, mask)
}

#[inline(never)]
pub fn write_masked_frame<W: Write>(
    writer: &mut W,
    fin: bool,
    opcode: u8,
    payload: &[u8],
    mask: [u8; 4],
) -> io::Result<()> {
    let mut header = [0u8; 14];
    let mut hlen = 2usize;
    header[0] = (if fin { 0x80 } else { 0 }) | (opcode & 0x0F);
    if payload.len() < 126 {
        header[1] = 0x80 | (payload.len() as u8);
    } else if payload.len() <= u16::MAX as usize {
        header[1] = 0x80 | 126;
        header[2..4].copy_from_slice(&(payload.len() as u16).to_be_bytes());
        hlen = 4;
    } else {
        header[1] = 0x80 | 127;
        header[2..10].copy_from_slice(&(payload.len() as u64).to_be_bytes());
        hlen = 10;
    }
    header[hlen..hlen + 4].copy_from_slice(&mask);
    hlen += 4;
    writer.write_all(&header[..hlen])?;

    if !payload.is_empty() {
        let mut masked = Vec::with_capacity(payload.len());
        for (i, &b) in payload.iter().enumerate() {
            masked.push(b ^ mask[i & 3]);
        }
        writer.write_all(&masked)?;
    }
    writer.flush()
}

/// Reads a single unmasked server-to-client RFC 6455 frame.
#[inline(never)]
pub fn read_server_frame<R: Read>(reader: &mut R) -> Result<(bool, u8, Vec<u8>), &'static str> {
    let mut hdr = [0u8; 2];
    reader
        .read_exact(&mut hdr)
        .map_err(|_| "SERVER DISCONNECTED")?;
    if (hdr[0] & 0x70) != 0 {
        return Err("WS INVALID RSV BITS");
    }
    let fin = (hdr[0] & 0x80) != 0;
    let opcode = hdr[0] & 0x0F;
    let masked = (hdr[1] & 0x80) != 0;
    if masked {
        return Err("WS SERVER FRAME MASKED");
    }
    let len_code = hdr[1] & 0x7F;
    if opcode >= 0x8 && (!fin || len_code > 125) {
        return Err("WS INVALID CONTROL FRAME");
    }
    let payload_len = match len_code {
        0..=125 => len_code as usize,
        126 => {
            let mut ext = [0u8; 2];
            reader
                .read_exact(&mut ext)
                .map_err(|_| "SERVER DISCONNECTED")?;
            u16::from_be_bytes(ext) as usize
        }
        127 => {
            let mut ext = [0u8; 8];
            reader
                .read_exact(&mut ext)
                .map_err(|_| "SERVER DISCONNECTED")?;
            let raw = u64::from_be_bytes(ext);
            if raw > MAX_WS_PAYLOAD_BYTES as u64 {
                return Err("WS PAYLOAD TOO LARGE");
            }
            raw as usize
        }
        _ => unreachable!(),
    };
    if payload_len > MAX_WS_PAYLOAD_BYTES {
        return Err("WS PAYLOAD TOO LARGE");
    }
    let mut payload = vec![0u8; payload_len];
    if payload_len > 0 {
        reader
            .read_exact(&mut payload)
            .map_err(|_| "SERVER DISCONNECTED")?;
    }
    Ok((fin, opcode, payload))
}

#[inline(never)]
pub fn compute_accept_key(client_key: &str) -> String {
    let trimmed = client_key.trim();
    let mut combined = Vec::with_capacity(trimmed.len() + WS_GUID.len());
    combined.extend_from_slice(trimmed.as_bytes());
    combined.extend_from_slice(WS_GUID.as_bytes());
    let digest = sha1(&combined);
    base64_encode(&digest)
}

#[inline(never)]
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 80];
    for chunk in padded.chunks_exact(64) {
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let o = i * 4;
            *word = u32::from_be_bytes([chunk[o], chunk[o + 1], chunk[o + 2], chunk[o + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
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
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, &word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[inline(never)]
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
        out.push(if i + 1 < input.len() {
            TABLE[(((b1 & 0x0F) << 2) | (b2 >> 6)) as usize]
        } else {
            b'='
        });
        out.push(if i + 2 < input.len() {
            TABLE[(b2 & 0x3F) as usize]
        } else {
            b'='
        });
        i += 3;
    }
    String::from_utf8(out).unwrap_or_default()
}

pub(crate) fn push_u32_str(out: &mut String, mut v: u32) {
    if v == 0 {
        out.push('0');
        return;
    }
    let mut digits = [0u8; 10];
    let mut n = 0usize;
    while v > 0 {
        digits[n] = b'0' + (v % 10) as u8;
        v /= 10;
        n += 1;
    }
    while n > 0 {
        n -= 1;
        out.push(digits[n] as char);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn url_parser_handles_ws_wss_http_https_and_ports() {
        let u1 = parse_url("wss://orbital-front-mp.run.app/ws?room=QUICK").unwrap();
        assert_eq!(u1.scheme, "wss");
        assert_eq!(u1.host, "orbital-front-mp.run.app");
        assert_eq!(u1.port, 443);
        assert_eq!(u1.path_and_query, "/ws?room=QUICK");

        let u2 = parse_url("ws://127.0.0.1:8080/ws?room=AB12").unwrap();
        assert_eq!(u2.scheme, "ws");
        assert_eq!(u2.host, "127.0.0.1");
        assert_eq!(u2.port, 8080);
        assert_eq!(u2.path_and_query, "/ws?room=AB12");

        let u3 = parse_url("http://localhost:9000").unwrap();
        assert_eq!(u3.port, 9000);
        assert_eq!(u3.path_and_query, "/");

        assert!(parse_url("ftp://example.com").is_err());
        assert!(parse_url("no-scheme").is_err());
    }

    #[test]
    fn rfc6455_accept_key_matches_rfc_test_vector() {
        assert_eq!(
            compute_accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn client_masked_write_and_server_unmasked_read_roundtrip() {
        // Test masked client frame encoding (small + 16-bit extended length)
        for len in [0usize, 17, 126, 512] {
            let payload: Vec<u8> = (0..len).map(|i| (i * 37) as u8).collect();
            let mask = [0xA5, 0x5A, 0x3C, 0xC3];
            let mut wire = Vec::new();
            write_masked_frame(&mut wire, true, OP_BINARY, &payload, mask).unwrap();

            assert_eq!(wire[0], 0x80 | OP_BINARY);
            assert_ne!(wire[1] & 0x80, 0, "client frame must set mask bit");
            let hdr_len = if len < 126 { 6 } else { 8 };
            assert_eq!(wire.len(), hdr_len + len);
            let mut unmasked = wire[hdr_len..].to_vec();
            for (i, b) in unmasked.iter_mut().enumerate() {
                *b ^= mask[i & 3];
            }
            assert_eq!(unmasked, payload);
        }

        // Test unmasked server frame decoding (small + 16-bit extended length)
        for len in [0usize, 24, 200] {
            let payload: Vec<u8> = (0..len).map(|i| (i * 19 + 7) as u8).collect();
            let mut wire = Vec::new();
            wire.push(0x80 | OP_BINARY);
            if len < 126 {
                wire.push(len as u8);
            } else {
                wire.push(126);
                wire.extend_from_slice(&(len as u16).to_be_bytes());
            }
            wire.extend_from_slice(&payload);
            let mut cur = Cursor::new(wire);
            let (fin, op, got) = read_server_frame(&mut cur).unwrap();
            assert!(fin);
            assert_eq!(op, OP_BINARY);
            assert_eq!(got, payload);
        }
    }
}
