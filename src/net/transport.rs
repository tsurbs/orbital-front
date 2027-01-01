//! Unified non-blocking multiplayer client transport (`NetClient`).
//!
//! Dispatches `ws://` / `http://` to `ws_plain.rs` (pure-Rust `TcpStream`) and
//! `wss://` / `https://` on macOS to `ws_macos.rs` (native `NSURLSessionWebSocketTask` /
//! `NSURLSessionDataTask`), keeping the 60 Hz simulation and 200+ FPS Metal render loop
//! completely non-blocking via `std::sync::mpsc`.

use std::sync::{Arc, Mutex};
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
use std::thread;
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;

use crate::net::protocol::{
    ClientMsg, ERROR_MSG_LEN, ROOM_CODE_LEN, ServerMsg, decode_ascii_str, encode_ascii_fixed,
};
#[cfg(target_os = "android")]
use crate::net::ws_android::{AndroidWsHandle, http_request_android_async};
#[cfg(target_os = "macos")]
use crate::net::ws_macos::{MacOsWsHandle, http_request_macos_async};
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
use crate::net::ws_plain::{PlainWsHandle, http_request_plain};
#[cfg(target_arch = "wasm32")]
use crate::net::ws_wasm::{WasmWsHandle, http_request_wasm_async};

const PING_INTERVAL_MS: u64 = 2_000;
const CONNECT_TIMEOUT_MS: u64 = 12_000;
const IDLE_DROP_TIMEOUT_MS: u64 = 16_000;

/// Monotonic timestamp wrapper backed by `std::time::Instant` on native targets
/// and imported `js_now_ms()` (`performance.now()`) on `wasm32-unknown-unknown`.
#[derive(Clone, Copy)]
pub(crate) struct ClockInstant {
    #[cfg(not(target_arch = "wasm32"))]
    inner: Instant,
    #[cfg(target_arch = "wasm32")]
    ms: f64,
}

impl ClockInstant {
    #[inline]
    pub fn now() -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        {
            Self {
                inner: Instant::now(),
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            Self {
                ms: crate::net::ws_wasm::now_ms(),
            }
        }
    }

    #[inline]
    pub fn elapsed_ms(self) -> u64 {
        Self::now().ms_since(self)
    }

    #[inline]
    pub fn ms_since(self, earlier: Self) -> u64 {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.inner
                .saturating_duration_since(earlier.inner)
                .as_millis() as u64
        }
        #[cfg(target_arch = "wasm32")]
        {
            let diff = self.ms - earlier.ms;
            if diff > 0.0 && diff.is_finite() {
                diff as u64
            } else {
                0
            }
        }
    }
}

#[inline(never)]
pub(crate) fn parse_u32_ascii(s: &str) -> Option<u32> {
    let b = s.trim().as_bytes();
    if b.is_empty() {
        return None;
    }
    let mut acc = 0u32;
    for &c in b {
        if !c.is_ascii_digit() {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add((c - b'0') as u32)?;
    }
    Some(acc)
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

/// Minimal lock-based non-blocking event queue (avoids bulky `std::sync::mpsc` monomorphizations).
pub(crate) struct EventQueue<T> {
    inner: Mutex<Vec<T>>,
}

impl<T> EventQueue<T> {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Vec::new()),
        }
    }

    pub fn push(&self, item: T) {
        if let Ok(mut q) = self.inner.lock() {
            q.push(item);
        }
    }

    pub fn drain_into(&self, out: &mut Vec<T>) {
        if let Ok(mut q) = self.inner.lock() {
            out.append(&mut q);
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum HttpKind {
    Health(ClockInstant),
    Rooms,
    CreateRoom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConnectionState {
    #[default]
    Disconnected,
    Connecting,
    Connected,
    Error([u8; ERROR_MSG_LEN]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ServerHealth {
    pub ok: bool,
    pub version: u8,
    pub rooms: u16,
    pub players: u16,
    pub rtt_ms: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RoomSummary {
    pub code: [u8; ROOM_CODE_LEN],
    pub seed: u32,
    pub biome: u8,
    pub archetype: u8,
    pub density: u8,
    pub map_size: u8,
    pub weather: u8,
    pub players: u8,
    pub max_players: u8,
    pub vanguard_tickets: u16,
    pub dominion_tickets: u16,
    pub phase: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RoomCreateParams {
    pub seed: u32,
    pub biome: u8,
    pub archetype: u8,
    pub density: u8,
    pub map_size: u8,
    pub weather: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomCreated {
    pub code: [u8; ROOM_CODE_LEN],
    pub seed: u32,
    pub ws_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LobbyEvent {
    Health(Result<ServerHealth, [u8; ERROR_MSG_LEN]>),
    Rooms(Result<Vec<RoomSummary>, [u8; ERROR_MSG_LEN]>),
    RoomCreated(Result<RoomCreated, [u8; ERROR_MSG_LEN]>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum NetEvent {
    Connected,
    Message(ServerMsg),
    Disconnected([u8; ERROR_MSG_LEN]),
}

pub(crate) enum RawWsEvent {
    Connected,
    Binary(Vec<u8>),
    Closed([u8; ERROR_MSG_LEN]),
}

enum WsBackend {
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    Plain(PlainWsHandle),
    #[cfg(target_os = "macos")]
    MacOs(MacOsWsHandle),
    #[cfg(target_os = "android")]
    Android(AndroidWsHandle),
    #[cfg(target_arch = "wasm32")]
    Wasm(WasmWsHandle),
}

impl WsBackend {
    fn send_binary(&self, bytes: &[u8]) -> bool {
        match self {
            #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
            Self::Plain(h) => h.send_binary(bytes),
            #[cfg(target_os = "macos")]
            Self::MacOs(h) => h.send_binary(bytes),
            #[cfg(target_os = "android")]
            Self::Android(h) => h.send_binary(bytes),
            #[cfg(target_arch = "wasm32")]
            Self::Wasm(h) => h.send_binary(bytes),
        }
    }

    fn close(&self) {
        match self {
            #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
            Self::Plain(h) => h.close(),
            #[cfg(target_os = "macos")]
            Self::MacOs(h) => h.close(),
            #[cfg(target_os = "android")]
            Self::Android(h) => h.close(),
            #[cfg(target_arch = "wasm32")]
            Self::Wasm(h) => h.close(),
        }
    }
}

/// Non-blocking multiplayer network client owning REST lobby queries and a live WebSocket link.
pub struct NetClient {
    backend: Option<WsBackend>,
    ws_q: Option<Arc<EventQueue<RawWsEvent>>>,
    lobby_q: Arc<EventQueue<LobbyEvent>>,
    state: ConnectionState,
    ping_ms: u16,
    epoch: ClockInstant,
    connect_started: Option<ClockInstant>,
    last_ping_sent: Option<ClockInstant>,
    last_rx_at: Option<ClockInstant>,
    tx_scratch: Vec<u8>,
    raw_scratch: Vec<RawWsEvent>,
}

impl Default for NetClient {
    fn default() -> Self {
        Self::new()
    }
}

impl NetClient {
    #[inline(never)]
    pub fn new() -> Self {
        Self {
            backend: None,
            ws_q: None,
            lobby_q: Arc::new(EventQueue::new()),
            state: ConnectionState::Disconnected,
            ping_ms: 0,
            epoch: ClockInstant::now(),
            connect_started: None,
            last_ping_sent: None,
            last_rx_at: None,
            tx_scratch: Vec::with_capacity(128),
            raw_scratch: Vec::with_capacity(32),
        }
    }

    #[inline]
    pub const fn state(&self) -> ConnectionState {
        self.state
    }

    #[inline]
    pub const fn ping_ms(&self) -> u16 {
        self.ping_ms
    }

    #[inline]
    pub fn is_connected(&self) -> bool {
        matches!(self.state, ConnectionState::Connected)
    }

    #[inline]
    fn now_ms(&self) -> u32 {
        self.epoch.elapsed_ms() as u32
    }

    /// Asynchronously queries `GET <http_url>/health` without blocking the caller.
    #[inline(never)]
    pub fn fetch_health(&self, http_url: &str) {
        let full_url = join_http_path(http_url, "/health");
        dispatch_http_async(
            "GET",
            full_url,
            None,
            HttpKind::Health(ClockInstant::now()),
            Arc::clone(&self.lobby_q),
        );
    }

    /// Asynchronously queries `GET <http_url>/rooms` without blocking the caller.
    #[inline(never)]
    pub fn fetch_rooms(&self, http_url: &str) {
        let full_url = join_http_path(http_url, "/rooms");
        dispatch_http_async(
            "GET",
            full_url,
            None,
            HttpKind::Rooms,
            Arc::clone(&self.lobby_q),
        );
    }

    /// Asynchronously creates a room via `POST <http_url>/rooms` without blocking the caller.
    #[inline(never)]
    pub fn create_room(&self, http_url: &str, params: RoomCreateParams) {
        let full_url = join_http_path(http_url, "/rooms");
        let body = format_room_create_json(&params).into_bytes();
        dispatch_http_async(
            "POST",
            full_url,
            Some(body),
            HttpKind::CreateRoom,
            Arc::clone(&self.lobby_q),
        );
    }

    /// Initiates a non-blocking WebSocket connection and queues `join_msg` immediately on open.
    #[inline(never)]
    pub fn connect(&mut self, ws_url: &str, join_msg: ClientMsg) {
        self.disconnect();
        let ev_q = Arc::new(EventQueue::new());
        let join_bytes = join_msg.encode();
        let now = ClockInstant::now();
        self.state = ConnectionState::Connecting;
        self.ping_ms = 0;
        self.connect_started = Some(now);
        self.last_ping_sent = None;
        self.last_rx_at = None;
        self.ws_q = Some(Arc::clone(&ev_q));

        let url_trimmed = ws_url.trim();
        #[cfg(target_arch = "wasm32")]
        {
            if url_trimmed.starts_with("wss://") || url_trimmed.starts_with("ws://") {
                let h = WasmWsHandle::connect(url_trimmed, join_bytes, ev_q);
                self.backend = Some(WsBackend::Wasm(h));
            } else {
                self.state = ConnectionState::Error(encode_ascii_fixed("INVALID WS URL"));
            }
        }
        #[cfg(target_os = "android")]
        {
            if url_trimmed.starts_with("wss://") || url_trimmed.starts_with("ws://") {
                let h = AndroidWsHandle::connect(url_trimmed, join_bytes, ev_q);
                self.backend = Some(WsBackend::Android(h));
            } else {
                self.state = ConnectionState::Error(encode_ascii_fixed("INVALID WS URL"));
            }
        }
        #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
        if url_trimmed.starts_with("wss://") {
            #[cfg(target_os = "macos")]
            {
                if let Some(h) = MacOsWsHandle::connect(url_trimmed, join_bytes, ev_q) {
                    self.backend = Some(WsBackend::MacOs(h));
                } else {
                    self.state = ConnectionState::Error(encode_ascii_fixed("INVALID WSS URL"));
                }
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (join_bytes, ev_q);
                self.state = ConnectionState::Error(encode_ascii_fixed("WSS REQUIRES MACOS"));
            }
        } else {
            let h = PlainWsHandle::connect(url_trimmed.to_string(), join_bytes, ev_q);
            self.backend = Some(WsBackend::Plain(h));
        }
    }

    /// Non-blockingly encodes and queues a `ClientMsg` binary frame.
    #[inline(never)]
    pub fn send(&mut self, msg: &ClientMsg) -> bool {
        let Some(ref backend) = self.backend else {
            return false;
        };
        self.tx_scratch.clear();
        msg.encode_into(&mut self.tx_scratch);
        backend.send_binary(&self.tx_scratch)
    }

    /// Cleanly disconnects any active WebSocket session.
    #[inline(never)]
    pub fn disconnect(&mut self) {
        if let Some(backend) = self.backend.take() {
            backend.close();
        }
        self.ws_q = None;
        self.state = ConnectionState::Disconnected;
        self.connect_started = None;
        self.last_ping_sent = None;
        self.last_rx_at = None;
    }

    /// Drains all completed async REST lobby responses into `out` without blocking.
    pub fn poll_lobby_events(&mut self, out: &mut Vec<LobbyEvent>) {
        self.lobby_q.drain_into(out);
    }

    /// Drains all incoming WebSocket packets/state changes, sends periodic 2s `Ping` heartbeats,
    /// and detects stalled/dropped connections without ever blocking the caller.
    #[inline(never)]
    pub fn poll_events(&mut self, out: &mut Vec<NetEvent>) {
        let now = ClockInstant::now();
        let now_ms = self.now_ms();
        let mut send_initial_ping = false;
        let mut drop_reason: Option<[u8; ERROR_MSG_LEN]> = None;

        self.raw_scratch.clear();
        if let Some(ref q) = self.ws_q {
            q.drain_into(&mut self.raw_scratch);
        }
        for raw in self.raw_scratch.drain(..) {
            match raw {
                RawWsEvent::Connected => {
                    if self.state != ConnectionState::Connected {
                        self.state = ConnectionState::Connected;
                        self.last_rx_at = Some(now);
                        send_initial_ping = true;
                        out.push(NetEvent::Connected);
                    }
                }
                RawWsEvent::Binary(bytes) => {
                    self.last_rx_at = Some(now);
                    if self.state != ConnectionState::Connected {
                        self.state = ConnectionState::Connected;
                        send_initial_ping = true;
                        out.push(NetEvent::Connected);
                    }
                    if let Ok(msg) = decode_server_msg_noinline(&bytes) {
                        if let ServerMsg::Pong { client_time_ms, .. } = msg {
                            let rtt = now_ms.wrapping_sub(client_time_ms);
                            if rtt < 10_000 {
                                self.ping_ms = rtt as u16;
                            }
                        }
                        out.push(NetEvent::Message(msg));
                    }
                }
                RawWsEvent::Closed(reason) => {
                    drop_reason = Some(reason);
                    break;
                }
            }
        }

        if let Some(reason) = drop_reason {
            if let Some(b) = self.backend.take() {
                b.close();
            }
            self.ws_q = None;
            self.state = ConnectionState::Error(reason);
            self.connect_started = None;
            self.last_ping_sent = None;
            self.last_rx_at = None;
            out.push(NetEvent::Disconnected(reason));
            return;
        }

        match self.state {
            ConnectionState::Connecting => {
                if let Some(started) = self.connect_started
                    && now.ms_since(started) >= CONNECT_TIMEOUT_MS
                {
                    let reason = encode_ascii_fixed("CONNECTION TIMED OUT");
                    self.disconnect();
                    self.state = ConnectionState::Error(reason);
                    out.push(NetEvent::Disconnected(reason));
                }
            }
            ConnectionState::Connected => {
                if let Some(last_rx) = self.last_rx_at
                    && now.ms_since(last_rx) >= IDLE_DROP_TIMEOUT_MS
                {
                    let reason = encode_ascii_fixed("SERVER CONNECTION LOST");
                    self.disconnect();
                    self.state = ConnectionState::Error(reason);
                    out.push(NetEvent::Disconnected(reason));
                    return;
                }
                let ping_due = send_initial_ping
                    || self
                        .last_ping_sent
                        .is_none_or(|t| now.ms_since(t) >= PING_INTERVAL_MS);
                if ping_due {
                    self.last_ping_sent = Some(now);
                    let ts = self.now_ms();
                    let _ = self.send(&ClientMsg::Ping { client_time_ms: ts });
                }
            }
            ConnectionState::Disconnected | ConnectionState::Error(_) => {}
        }
    }
}

impl Drop for NetClient {
    fn drop(&mut self) {
        self.disconnect();
    }
}

#[inline(never)]
fn decode_server_msg_noinline(
    bytes: &[u8],
) -> Result<ServerMsg, crate::net::protocol::ProtocolError> {
    ServerMsg::decode(bytes)
}

#[inline(never)]
pub(crate) fn finish_http_response(
    kind: HttpKind,
    res: Result<(u16, Vec<u8>), [u8; ERROR_MSG_LEN]>,
) -> LobbyEvent {
    finish_http_response_with_rtt(kind, res, None)
}

#[inline(never)]
pub(crate) fn finish_http_response_with_rtt(
    kind: HttpKind,
    res: Result<(u16, Vec<u8>), [u8; ERROR_MSG_LEN]>,
    explicit_rtt_ms: Option<u32>,
) -> LobbyEvent {
    match kind {
        HttpKind::Health(started) => {
            let rtt = explicit_rtt_ms
                .map(|r| r as u64)
                .unwrap_or_else(|| started.elapsed_ms())
                .min(9999) as u16;
            match res {
                Ok((status, body)) if (200..300).contains(&status) => {
                    match core::str::from_utf8(&body)
                        .ok()
                        .and_then(|s| parse_health_json(s, rtt))
                    {
                        Some(h) => LobbyEvent::Health(Ok(h)),
                        None => LobbyEvent::Health(Err(encode_ascii_fixed("INVALID HEALTH JSON"))),
                    }
                }
                Ok(_) => LobbyEvent::Health(Err(encode_ascii_fixed("SERVER ERROR"))),
                Err(e) => LobbyEvent::Health(Err(e)),
            }
        }
        HttpKind::Rooms => match res {
            Ok((status, body)) if (200..300).contains(&status) => {
                match core::str::from_utf8(&body).ok().and_then(parse_rooms_json) {
                    Some(rooms) => LobbyEvent::Rooms(Ok(rooms)),
                    None => LobbyEvent::Rooms(Err(encode_ascii_fixed("INVALID ROOMS JSON"))),
                }
            }
            Ok(_) => LobbyEvent::Rooms(Err(encode_ascii_fixed("ROOMS FETCH FAILED"))),
            Err(e) => LobbyEvent::Rooms(Err(e)),
        },
        HttpKind::CreateRoom => match res {
            Ok((status, resp_body)) if (200..300).contains(&status) => {
                match core::str::from_utf8(&resp_body)
                    .ok()
                    .and_then(parse_room_created_json)
                {
                    Some(created) => LobbyEvent::RoomCreated(Ok(created)),
                    None => LobbyEvent::RoomCreated(Err(encode_ascii_fixed("INVALID ROOM JSON"))),
                }
            }
            Ok((_, resp_body)) => {
                let msg = core::str::from_utf8(&resp_body)
                    .ok()
                    .and_then(parse_error_json)
                    .unwrap_or("CREATE ROOM FAILED");
                LobbyEvent::RoomCreated(Err(encode_ascii_fixed(msg)))
            }
            Err(e) => LobbyEvent::RoomCreated(Err(e)),
        },
    }
}

#[inline(never)]
fn dispatch_http_async(
    method: &'static str,
    url: String,
    body: Option<Vec<u8>>,
    kind: HttpKind,
    lobby_q: Arc<EventQueue<LobbyEvent>>,
) {
    #[cfg(target_arch = "wasm32")]
    {
        http_request_wasm_async(method, &url, body.as_deref(), kind, lobby_q);
    }
    #[cfg(target_os = "android")]
    {
        http_request_android_async(method, &url, body.as_deref(), kind, lobby_q);
    }
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    if url.starts_with("https://") {
        #[cfg(target_os = "macos")]
        {
            http_request_macos_async(method, &url, body.as_deref(), kind, lobby_q);
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (method, body);
            lobby_q.push(finish_http_response(
                kind,
                Err(encode_ascii_fixed("HTTPS REQUIRES MACOS")),
            ));
        }
    } else {
        thread::spawn(move || {
            let res = http_request_plain(method, &url, body.as_deref(), Duration::from_secs(8))
                .map_err(encode_ascii_fixed);
            lobby_q.push(finish_http_response(kind, res));
        });
    }
}

#[inline(never)]
pub fn join_http_path(base: &str, path: &str) -> String {
    let trimmed = base.trim().trim_end_matches('/');
    let mut out = String::with_capacity(trimmed.len() + path.len());
    out.push_str(trimmed);
    out.push_str(path);
    out
}

/// Converts a `ws://` or `wss://` server URL into its corresponding `http://` or `https://` base URL.
#[inline(never)]
pub fn ws_to_http_url(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    let stripped = trimmed
        .strip_suffix("/ws")
        .unwrap_or_else(|| trimmed.split("/ws?").next().unwrap_or(trimmed));
    if let Some(rest) = stripped.strip_prefix("wss://") {
        let mut s = String::with_capacity(8 + rest.len());
        s.push_str("https://");
        s.push_str(rest);
        s
    } else if let Some(rest) = stripped.strip_prefix("ws://") {
        let mut s = String::with_capacity(7 + rest.len());
        s.push_str("http://");
        s.push_str(rest);
        s
    } else {
        stripped.to_string()
    }
}

/// Converts an `http://`, `https://`, `ws://`, or `wss://` base URL into a WebSocket room URL
/// (`/ws?room=<CODE>`).
#[inline(never)]
pub fn build_ws_room_url(server_url: &str, room_code: &str) -> String {
    let trimmed = server_url.trim().trim_end_matches('/');
    let base = trimmed
        .strip_suffix("/ws")
        .unwrap_or_else(|| trimmed.split("/ws?").next().unwrap_or(trimmed));
    let mut out = String::with_capacity(base.len() + 20);
    if let Some(rest) = base.strip_prefix("https://") {
        out.push_str("wss://");
        out.push_str(rest);
    } else if let Some(rest) = base.strip_prefix("http://") {
        out.push_str("ws://");
        out.push_str(rest);
    } else {
        out.push_str(base);
    }
    out.push_str("/ws?room=");
    let clean = decode_ascii_str(&encode_ascii_fixed::<ROOM_CODE_LEN>(room_code));
    if clean.is_empty() {
        out.push_str("QUICK");
    } else {
        out.push_str(&clean);
    }
    out
}

/// Formats `RoomCreateParams` into a compact flat JSON body without `serde_json` or float formatting.
#[inline(never)]
pub fn format_room_create_json(p: &RoomCreateParams) -> String {
    let mut out = String::with_capacity(112);
    out.push_str("{\"seed\":");
    push_u32_str(&mut out, p.seed);
    out.push_str(",\"biome\":");
    push_u32_str(&mut out, p.biome as u32);
    out.push_str(",\"archetype\":");
    push_u32_str(&mut out, p.archetype as u32);
    out.push_str(",\"density\":");
    push_u32_str(&mut out, p.density as u32);
    out.push_str(",\"map_size\":");
    push_u32_str(&mut out, p.map_size as u32);
    out.push_str(",\"weather\":");
    push_u32_str(&mut out, p.weather as u32);
    out.push('}');
    out
}

// ============================================================================
// Zero-Dependency Flat JSON Parser (~60 lines, panic-free, no serde_json)
// ============================================================================

/// Scans key/value pairs inside a single flat JSON object slice `{ ... }`.
#[inline(never)]
fn scan_flat_json<'a>(obj: &'a str, on_field: &mut dyn FnMut(&'a str, &'a str, bool)) {
    let b = obj.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        while i < b.len() && b[i] != b'"' {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        i += 1;
        let ks = i;
        while i < b.len() && b[i] != b'"' {
            i += if b[i] == b'\\' && i + 1 < b.len() {
                2
            } else {
                1
            };
        }
        if i >= b.len() {
            break;
        }
        let key = &obj[ks..i];
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() || b[i] != b':' {
            continue;
        }
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        if b[i] == b'"' {
            i += 1;
            let vs = i;
            while i < b.len() && b[i] != b'"' {
                i += if b[i] == b'\\' && i + 1 < b.len() {
                    2
                } else {
                    1
                };
            }
            if i >= b.len() {
                break;
            }
            on_field(key, &obj[vs..i], true);
            i += 1;
        } else {
            let vs = i;
            while i < b.len() && !matches!(b[i], b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n')
            {
                i += 1;
            }
            on_field(key, &obj[vs..i], false);
        }
    }
}

#[inline(never)]
pub fn parse_health_json(text: &str, rtt_ms: u16) -> Option<ServerHealth> {
    let mut h = ServerHealth {
        rtt_ms,
        ..ServerHealth::default()
    };
    let mut saw_status = false;
    scan_flat_json(text, &mut |k, v, is_str| match k {
        "status" if is_str => {
            saw_status = true;
            h.ok = v.eq_ignore_ascii_case("ok");
        }
        "version" => h.version = parse_u32_ascii(v).unwrap_or(0) as u8,
        "rooms" => h.rooms = parse_u32_ascii(v).unwrap_or(0) as u16,
        "players" => h.players = parse_u32_ascii(v).unwrap_or(0) as u16,
        _ => {}
    });
    saw_status.then_some(h)
}

#[inline(never)]
pub fn parse_room_created_json(text: &str) -> Option<RoomCreated> {
    let mut code = [0u8; ROOM_CODE_LEN];
    let mut seed = 0u32;
    let mut ws_path = String::new();
    scan_flat_json(text, &mut |k, v, is_str| match k {
        "code" if is_str => code = encode_ascii_fixed(v),
        "seed" => seed = parse_u32_ascii(v).unwrap_or(0),
        "ws_path" if is_str => ws_path = v.to_string(),
        _ => {}
    });
    if code[0] == 0 {
        return None;
    }
    if ws_path.is_empty() {
        ws_path.push_str("/ws?room=");
        ws_path.push_str(&decode_ascii_str(&code));
    }
    Some(RoomCreated {
        code,
        seed,
        ws_path,
    })
}

#[inline(never)]
pub fn parse_rooms_json(text: &str) -> Option<Vec<RoomSummary>> {
    let arr_start = text.find('[')?;
    let arr_end = text.rfind(']')?;
    if arr_end < arr_start {
        return None;
    }
    let slice = &text[arr_start + 1..arr_end];
    let bytes = slice.as_bytes();
    let mut rooms = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i] != b'{' {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let obj_start = i;
        while i < bytes.len() && bytes[i] != b'}' {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let obj = &slice[obj_start..=i];
        i += 1;
        let mut r = RoomSummary {
            max_players: 16,
            ..RoomSummary::default()
        };
        scan_flat_json(obj, &mut |k, v, is_str| match k {
            "code" if is_str => r.code = encode_ascii_fixed(v),
            "players" => r.players = parse_u32_ascii(v).unwrap_or(0) as u8,
            "max_players" => r.max_players = parse_u32_ascii(v).unwrap_or(16) as u8,
            "seed" => r.seed = parse_u32_ascii(v).unwrap_or(0),
            "biome" => r.biome = parse_u32_ascii(v).unwrap_or(0) as u8,
            "archetype" => r.archetype = parse_u32_ascii(v).unwrap_or(0) as u8,
            "density" => r.density = parse_u32_ascii(v).unwrap_or(0) as u8,
            "map_size" | "size" => r.map_size = parse_u32_ascii(v).unwrap_or(1) as u8,
            "weather" => r.weather = parse_u32_ascii(v).unwrap_or(0) as u8,
            "vanguard_tickets" => r.vanguard_tickets = parse_u32_ascii(v).unwrap_or(0) as u16,
            "dominion_tickets" => r.dominion_tickets = parse_u32_ascii(v).unwrap_or(0) as u16,
            "match_phase" | "phase" => r.phase = parse_u32_ascii(v).unwrap_or(0) as u8,
            _ => {}
        });
        if r.code[0] != 0 {
            rooms.push(r);
        }
    }
    Some(rooms)
}

#[inline(never)]
fn parse_error_json(text: &str) -> Option<&str> {
    let mut err: Option<&str> = None;
    scan_flat_json(text, &mut |k, v, is_str| {
        if k == "error" && is_str && !v.is_empty() {
            err = Some(v);
        }
    });
    err
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_dep_json_parsers_decode_health_rooms_and_created_cleanly() {
        let h = parse_health_json(
            r#"{"status":"ok","version":1,"rooms":3,"players":7,"uptime_sec":1037}"#,
            42,
        )
        .expect("health json");
        assert!(h.ok);
        assert_eq!(h.version, 1);
        assert_eq!(h.rooms, 3);
        assert_eq!(h.players, 7);
        assert_eq!(h.rtt_ms, 42);
        assert!(parse_health_json("not json", 10).is_none());

        let created = parse_room_created_json(
            r#"{"code":"xk42","ws_path":"/ws?room=XK42","seed":999,"biome":2,"archetype":1,"density":1,"map_size":0,"weather":3,"max_players":16}"#,
        )
        .expect("created json");
        assert_eq!(decode_ascii_str(&created.code), "XK42");
        assert_eq!(created.seed, 999);
        assert_eq!(created.ws_path, "/ws?room=XK42");

        let list = parse_rooms_json(
            r#"{"rooms":[{"code":"AB12","players":4,"max_players":16,"seed":42,"biome":1,"archetype":2,"density":0,"map_size":2,"weather":3,"vanguard_tickets":188,"dominion_tickets":175,"match_phase":0},{"code":"CD34","players":1,"max_players":16,"seed":77,"biome":4,"archetype":0,"density":2,"map_size":0,"weather":1,"vanguard_tickets":150,"dominion_tickets":150,"match_phase":0}]}"#,
        )
        .expect("rooms list");
        assert_eq!(list.len(), 2);
        assert_eq!(decode_ascii_str(&list[0].code), "AB12");
        assert_eq!(list[0].players, 4);
        assert_eq!(list[0].biome, 1);
        assert_eq!(list[0].map_size, 2);
        assert_eq!(list[0].vanguard_tickets, 188);
        assert_eq!(list[0].dominion_tickets, 175);
        assert_eq!(decode_ascii_str(&list[1].code), "CD34");
        assert_eq!(list[1].density, 2);

        let empty = parse_rooms_json(r#"{"rooms":[]}"#).expect("empty rooms");
        assert!(empty.is_empty());

        let req_json = format_room_create_json(&RoomCreateParams {
            seed: 12345,
            biome: 2,
            archetype: 3,
            density: 1,
            map_size: 0,
            weather: 4,
        });
        assert_eq!(
            req_json,
            r#"{"seed":12345,"biome":2,"archetype":3,"density":1,"map_size":0,"weather":4}"#
        );
    }

    #[test]
    fn url_helpers_convert_ws_and_http_cleanly() {
        assert_eq!(
            ws_to_http_url("wss://orbital-front-mp.run.app"),
            "https://orbital-front-mp.run.app"
        );
        assert_eq!(
            ws_to_http_url("ws://127.0.0.1:8080/ws?room=AB12"),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            build_ws_room_url("https://orbital-front-mp.run.app/", "ab12"),
            "wss://orbital-front-mp.run.app/ws?room=AB12"
        );
        assert_eq!(
            build_ws_room_url("ws://127.0.0.1:8080", ""),
            "ws://127.0.0.1:8080/ws?room=QUICK"
        );
    }

    #[test]
    fn local_two_client_ws_e2e() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::mpsc::{self, Sender};
        use std::sync::{Arc, Mutex};

        use crate::net::protocol::{
            CpSnap, FACTION_AUTO, FACTION_DOMINION, FACTION_VANGUARD, MATCH_PHASE_PLAYING, MAX_CPS,
            RemotePlayerSnap, STATE_ALIVE, VEHICLE_FOOT,
        };
        use crate::net::ws_plain::compute_accept_key;

        // Lightweight in-process RFC 6455 + HTTP/1.1 test server on ephemeral 127.0.0.1:0
        struct TestPlayer {
            id: u16,
            callsign: [u8; 16],
            faction: u8,
            pos: [f32; 3],
            hp: u16,
            tx: Sender<Vec<u8>>,
        }

        struct TestRoom {
            next_pid: u16,
            vanguard_tickets: u16,
            dominion_tickets: u16,
            cp1_progress: f32,
            players: Vec<TestPlayer>,
        }

        let state = Arc::new(Mutex::new(TestRoom {
            next_pid: 1,
            vanguard_tickets: 150,
            dominion_tickets: 150,
            cp1_progress: 0.0,
            players: Vec::new(),
        }));
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral test listener");
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let state_srv = Arc::clone(&state);

        fn write_unmasked_binary(w: &mut impl Write, payload: &[u8]) -> std::io::Result<()> {
            let mut hdr = [0u8; 4];
            let hlen = if payload.len() < 126 {
                hdr[0] = 0x82;
                hdr[1] = payload.len() as u8;
                2
            } else {
                hdr[0] = 0x82;
                hdr[1] = 126;
                hdr[2..4].copy_from_slice(&(payload.len() as u16).to_be_bytes());
                4
            };
            w.write_all(&hdr[..hlen])?;
            w.write_all(payload)?;
            w.flush()
        }

        fn read_masked_frame(r: &mut impl Read) -> std::io::Result<(u8, Vec<u8>)> {
            let mut h = [0u8; 2];
            r.read_exact(&mut h)?;
            let op = h[0] & 0x0F;
            let lc = h[1] & 0x7F;
            let len = if lc < 126 {
                lc as usize
            } else {
                let mut e = [0u8; 2];
                r.read_exact(&mut e)?;
                u16::from_be_bytes(e) as usize
            };
            let mut mask = [0u8; 4];
            r.read_exact(&mut mask)?;
            let mut buf = vec![0u8; len];
            if len > 0 {
                r.read_exact(&mut buf)?;
            }
            for (i, b) in buf.iter_mut().enumerate() {
                *b ^= mask[i & 3];
            }
            Ok((op, buf))
        }

        let srv_handle = thread::spawn(move || {
            let _ = listener.set_nonblocking(true);
            while !stop_srv.load(Ordering::Relaxed) {
                let Ok((stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                };
                let st = Arc::clone(&state_srv);
                thread::spawn(move || {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let Ok(mut wr) = stream.try_clone() else {
                        return;
                    };
                    let mut rd = BufReader::new(stream);
                    let mut req_line = String::new();
                    if rd.read_line(&mut req_line).is_err() {
                        return;
                    }
                    let mut ws_key = String::new();
                    let mut content_len = 0usize;
                    loop {
                        let mut line = String::new();
                        let Ok(n) = rd.read_line(&mut line) else {
                            return;
                        };
                        if n == 0 || line == "\r\n" || line == "\n" {
                            break;
                        }
                        if let Some((k, v)) = line.split_once(':') {
                            if k.trim().eq_ignore_ascii_case("sec-websocket-key") {
                                ws_key = v.trim().to_string();
                            } else if k.trim().eq_ignore_ascii_case("content-length") {
                                content_len = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                    if content_len > 0 {
                        let mut skip = vec![0u8; content_len];
                        let _ = rd.read_exact(&mut skip);
                    }

                    if req_line.starts_with("GET /health") {
                        let body =
                            r#"{"status":"ok","version":1,"rooms":1,"players":0,"uptime_sec":5}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = wr.write_all(resp.as_bytes());
                        return;
                    }
                    if req_line.starts_with("POST /rooms") {
                        let body = r#"{"code":"T123","ws_path":"/ws?room=T123","seed":777,"biome":1,"archetype":0,"density":1,"map_size":0,"weather":0,"max_players":16}"#;
                        let resp = format!(
                            "HTTP/1.1 201 Created\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = wr.write_all(resp.as_bytes());
                        return;
                    }
                    if req_line.starts_with("GET /rooms") {
                        let body = r#"{"rooms":[{"code":"T123","players":0,"max_players":16,"seed":777,"biome":1,"archetype":0,"density":1,"map_size":0,"weather":0,"vanguard_tickets":150,"dominion_tickets":150,"match_phase":0}]}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = wr.write_all(resp.as_bytes());
                        return;
                    }

                    let accept = compute_accept_key(&ws_key);
                    let hs = format!(
                        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
                    );
                    if wr.write_all(hs.as_bytes()).is_err() || wr.flush().is_err() {
                        return;
                    }

                    let (out_tx, out_rx) = mpsc::channel::<Vec<u8>>();
                    let wr_thread = thread::spawn(move || {
                        for payload in out_rx {
                            if write_unmasked_binary(&mut wr, &payload).is_err() {
                                break;
                            }
                        }
                    });

                    let mut my_pid: Option<u16> = None;
                    while let Ok((op, payload)) = read_masked_frame(&mut rd) {
                        if op == 0x8 {
                            break;
                        }
                        if op != 0x2 {
                            continue;
                        }
                        let Ok(cmsg) = ClientMsg::decode(&payload) else {
                            continue;
                        };
                        let mut guard = st.lock().unwrap();
                        match cmsg {
                            ClientMsg::Join { callsign, .. } => {
                                let pid = guard.next_pid;
                                guard.next_pid += 1;
                                my_pid = Some(pid);
                                let fac = if pid % 2 == 1 {
                                    FACTION_VANGUARD
                                } else {
                                    FACTION_DOMINION
                                };
                                guard.players.push(TestPlayer {
                                    id: pid,
                                    callsign,
                                    faction: fac,
                                    pos: [0.0; 3],
                                    hp: 100,
                                    tx: out_tx.clone(),
                                });
                                let welcome = ServerMsg::Welcome {
                                    player_id: pid,
                                    room_code: encode_ascii_fixed("T123"),
                                    seed: 777,
                                    biome: 1,
                                    archetype: 0,
                                    density: 1,
                                    map_size: 0,
                                    weather: 0,
                                    assigned_faction: fac,
                                    tick_rate_hz: 20,
                                    server_time_ms: 100,
                                }
                                .encode();
                                let _ = out_tx.send(welcome);
                                let joined = ServerMsg::PlayerJoined {
                                    player_id: pid,
                                    callsign,
                                    faction: fac,
                                }
                                .encode();
                                for p in &guard.players {
                                    if p.id != pid {
                                        let _ = p.tx.send(joined.clone());
                                    }
                                }
                            }
                            ClientMsg::Ping { client_time_ms } => {
                                let pong = ServerMsg::Pong {
                                    client_time_ms,
                                    server_time_ms: 120,
                                }
                                .encode();
                                let _ = out_tx.send(pong);
                            }
                            ClientMsg::PlayerState { pos, .. } => {
                                if let Some(pid) = my_pid {
                                    if let Some(p) = guard.players.iter_mut().find(|p| p.id == pid)
                                    {
                                        p.pos = pos;
                                    }
                                    let mut cps = [CpSnap::default(); MAX_CPS];
                                    cps[1] = CpSnap {
                                        owner: 2,
                                        progress: CpSnap::progress_from_f32(guard.cp1_progress),
                                        contested: 0,
                                    };
                                    let snaps: Vec<RemotePlayerSnap> = guard
                                        .players
                                        .iter()
                                        .map(|p| RemotePlayerSnap {
                                            player_id: p.id,
                                            callsign: p.callsign,
                                            faction: p.faction,
                                            pos: p.pos,
                                            state_flags: STATE_ALIVE,
                                            hp: p.hp,
                                            max_hp: 100,
                                            vehicle_kind: VEHICLE_FOOT,
                                            ..RemotePlayerSnap::default()
                                        })
                                        .collect();
                                    let ws = ServerMsg::WorldSnapshot {
                                        tick: 1,
                                        vanguard_tickets: guard.vanguard_tickets,
                                        dominion_tickets: guard.dominion_tickets,
                                        match_phase: MATCH_PHASE_PLAYING,
                                        cp_count: 4,
                                        cps,
                                        players: snaps,
                                    }
                                    .encode();
                                    for p in &guard.players {
                                        let _ = p.tx.send(ws.clone());
                                    }
                                }
                            }
                            ClientMsg::FireEvent {
                                origin,
                                dir,
                                weapon_kind,
                                faction,
                                speed,
                                damage,
                                ..
                            } => {
                                if let Some(pid) = my_pid {
                                    let rf = ServerMsg::RemoteFire {
                                        shooter_id: pid,
                                        origin,
                                        dir,
                                        weapon_kind,
                                        faction,
                                        speed,
                                        damage,
                                    }
                                    .encode();
                                    for p in &guard.players {
                                        if p.id != pid {
                                            let _ = p.tx.send(rf.clone());
                                        }
                                    }
                                }
                            }
                            ClientMsg::DamageClaim {
                                target_player_id,
                                damage,
                                headshot,
                                ..
                            } => {
                                if let Some(pid) = my_pid {
                                    let (kname, kfac) = guard
                                        .players
                                        .iter()
                                        .find(|p| p.id == pid)
                                        .map(|p| (p.callsign, p.faction))
                                        .unwrap();
                                    let mut vinfo = None;
                                    if let Some(v) =
                                        guard.players.iter_mut().find(|p| p.id == target_player_id)
                                    {
                                        v.hp = v.hp.saturating_sub(damage);
                                        vinfo = Some((v.callsign, v.faction, v.hp));
                                    }
                                    if let Some((vname, vfac, new_hp)) = vinfo {
                                        let killed = new_hp == 0;
                                        if killed {
                                            guard.dominion_tickets =
                                                guard.dominion_tickets.saturating_sub(1);
                                        }
                                        let hc = ServerMsg::HitConfirm {
                                            attacker_id: pid,
                                            victim_id: target_player_id,
                                            new_hp,
                                            new_shield: 0,
                                            killed,
                                            headshot,
                                        }
                                        .encode();
                                        for p in &guard.players {
                                            let _ = p.tx.send(hc.clone());
                                        }
                                        if killed {
                                            let ke = ServerMsg::KillEvent {
                                                killer_id: pid,
                                                killer_name: kname,
                                                victim_id: target_player_id,
                                                victim_name: vname,
                                                killer_faction: kfac,
                                                victim_faction: vfac,
                                                headshot,
                                            }
                                            .encode();
                                            for p in &guard.players {
                                                let _ = p.tx.send(ke.clone());
                                            }
                                        }
                                    }
                                }
                            }
                            ClientMsg::CpAction { delta, .. } => {
                                guard.cp1_progress = (guard.cp1_progress + delta).clamp(-1.0, 1.0);
                            }
                            _ => {}
                        }
                    }

                    if let Some(pid) = my_pid {
                        let mut guard = st.lock().unwrap();
                        if let Some(idx) = guard.players.iter().position(|p| p.id == pid) {
                            let removed = guard.players.remove(idx);
                            let left = ServerMsg::PlayerLeft {
                                player_id: removed.id,
                                callsign: removed.callsign,
                                faction: removed.faction,
                            }
                            .encode();
                            for p in &guard.players {
                                let _ = p.tx.send(left.clone());
                            }
                        }
                    }
                    drop(out_tx);
                    let _ = wr_thread.join();
                });
            }
        });

        let http_url = format!("http://{addr}");
        let ws_url = format!("ws://{addr}/ws?room=T123");

        let mut c1 = NetClient::new();
        let mut c2 = NetClient::new();

        // 1. REST lobby queries (/health, POST /rooms, GET /rooms)
        c1.fetch_health(&http_url);
        c1.create_room(&http_url, RoomCreateParams::default());
        c1.fetch_rooms(&http_url);
        let mut got_health = false;
        let mut got_created = false;
        let mut got_rooms = false;
        let mut lobby_evs = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !(got_health && got_created && got_rooms) {
            c1.poll_lobby_events(&mut lobby_evs);
            for ev in lobby_evs.drain(..) {
                match ev {
                    LobbyEvent::Health(Ok(h)) => {
                        assert!(h.ok && h.version == 1);
                        got_health = true;
                    }
                    LobbyEvent::RoomCreated(Ok(rc)) => {
                        assert_eq!(decode_ascii_str(&rc.code), "T123");
                        got_created = true;
                    }
                    LobbyEvent::Rooms(Ok(list)) => {
                        assert_eq!(list.len(), 1);
                        got_rooms = true;
                    }
                    other => panic!("unexpected lobby error: {other:?}"),
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(got_health && got_created && got_rooms);

        // 2. Dual ws:// NetClient connect + Join -> Welcome
        c1.connect(
            &ws_url,
            ClientMsg::Join {
                callsign: encode_ascii_fixed("PILOT_A"),
                room_code: encode_ascii_fixed("T123"),
                faction_pref: FACTION_AUTO,
                class_id: 0,
            },
        );
        c2.connect(
            &ws_url,
            ClientMsg::Join {
                callsign: encode_ascii_fixed("PILOT_B"),
                room_code: encode_ascii_fixed("T123"),
                faction_pref: FACTION_AUTO,
                class_id: 1,
            },
        );

        let mut p1_id = 0u16;
        let mut p2_id = 0u16;
        let mut e1 = Vec::new();
        let mut e2 = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && (p1_id == 0 || p2_id == 0) {
            c1.poll_events(&mut e1);
            c2.poll_events(&mut e2);
            for ev in e1.drain(..) {
                if let NetEvent::Message(ServerMsg::Welcome {
                    player_id, seed, ..
                }) = ev
                {
                    assert_eq!(seed, 777);
                    p1_id = player_id;
                }
            }
            for ev in e2.drain(..) {
                if let NetEvent::Message(ServerMsg::Welcome {
                    player_id, seed, ..
                }) = ev
                {
                    assert_eq!(seed, 777);
                    p2_id = player_id;
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(p1_id != 0 && p2_id != 0 && p1_id != p2_id);

        // 3. PlayerState, FireEvent, CpAction, DamageClaim -> KillEvent, and Disconnect
        assert!(c1.send(&ClientMsg::CpAction {
            cp_index: 1,
            faction: FACTION_VANGUARD,
            delta: 0.25,
        }));
        assert!(c1.send(&ClientMsg::PlayerState {
            seq: 1,
            pos: [12.0, 5.0, -30.0],
            vel: [1.0, 0.0, -4.0],
            yaw: 0.5,
            pitch: 0.0,
            state_flags: STATE_ALIVE,
            class_id: 0,
            hp: 100,
            shield: 40,
            vehicle_kind: VEHICLE_FOOT,
            anim_phase: 4,
        }));
        assert!(c1.send(&ClientMsg::FireEvent {
            seq: 1,
            origin: [12.0, 6.5, -30.0],
            dir: [0.0, 0.0, -1.0],
            weapon_kind: 0,
            faction: FACTION_VANGUARD,
            speed: 220.0,
            damage: 25.0,
        }));
        assert!(c1.send(&ClientMsg::DamageClaim {
            target_player_id: p2_id,
            damage: 100,
            headshot: true,
            weapon_kind: 0,
        }));

        let mut c2_saw_snap = false;
        let mut c2_saw_fire = false;
        let mut c1_saw_kill = false;
        let mut c2_saw_cp = false;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !(c2_saw_snap && c2_saw_fire && c1_saw_kill && c2_saw_cp)
        {
            c1.poll_events(&mut e1);
            c2.poll_events(&mut e2);
            for ev in e1.drain(..) {
                if let NetEvent::Message(ServerMsg::KillEvent {
                    killer_id,
                    victim_id,
                    headshot,
                    ..
                }) = ev
                {
                    assert_eq!(killer_id, p1_id);
                    assert_eq!(victim_id, p2_id);
                    assert!(headshot);
                    c1_saw_kill = true;
                }
            }
            for ev in e2.drain(..) {
                match ev {
                    NetEvent::Message(ServerMsg::WorldSnapshot { players, cps, .. }) => {
                        if players
                            .iter()
                            .any(|p| p.player_id == p1_id && p.pos[0] > 10.0)
                        {
                            c2_saw_snap = true;
                        }
                        if cps[1].progress_f32() > 0.1 {
                            c2_saw_cp = true;
                        }
                    }
                    NetEvent::Message(ServerMsg::RemoteFire { shooter_id, .. }) => {
                        assert_eq!(shooter_id, p1_id);
                        c2_saw_fire = true;
                    }
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(c2_saw_snap && c2_saw_fire && c1_saw_kill && c2_saw_cp);

        // 4. Clean disconnect propagates PlayerLeft to remaining client
        c2.disconnect();
        let mut saw_left = false;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && !saw_left {
            c1.poll_events(&mut e1);
            for ev in e1.drain(..) {
                if let NetEvent::Message(ServerMsg::PlayerLeft { player_id, .. }) = ev
                    && player_id == p2_id
                {
                    saw_left = true;
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            saw_left,
            "client 1 must receive PlayerLeft on client 2 disconnect"
        );
        c1.disconnect();
        stop.store(true, Ordering::Relaxed);
        let _ = srv_handle.join();
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "live Google Cloud Run wss:// two-client verification; run with --ignored --nocapture"]
    fn live_gcp_cloud_run_two_client_wss_e2e() {
        use crate::net::protocol::{FACTION_DOMINION, FACTION_VANGUARD, STATE_ALIVE, VEHICLE_FOOT};
        use crate::net::{DEFAULT_HTTP_URL, DEFAULT_SERVER_URL};

        let mut c1 = NetClient::new();
        let mut c2 = NetClient::new();

        // 1. Live HTTPS /health via native NSURLSessionDataTask
        c1.fetch_health(DEFAULT_HTTP_URL);
        let mut lobby_evs = Vec::new();
        let mut health: Option<ServerHealth> = None;
        let deadline = Instant::now() + Duration::from_secs(12);
        while Instant::now() < deadline && health.is_none() {
            c1.poll_lobby_events(&mut lobby_evs);
            for ev in lobby_evs.drain(..) {
                if let LobbyEvent::Health(res) = ev {
                    health = Some(res.expect("live Cloud Run /health must succeed"));
                }
            }
            thread::sleep(Duration::from_millis(15));
        }
        let h = health.expect("timed out waiting for live /health");
        assert!(h.ok && h.version == 1);
        eprintln!(
            "[LIVE GCP] /health ok={} version={} rooms={} players={} rtt={}ms",
            h.ok, h.version, h.rooms, h.players, h.rtt_ms
        );

        // 2. Live POST /rooms via native NSURLSessionDataTask
        c1.create_room(
            DEFAULT_HTTP_URL,
            RoomCreateParams {
                seed: 4848,
                biome: 1,
                archetype: 0,
                density: 1,
                map_size: 0,
                weather: 0,
            },
        );
        let mut created: Option<RoomCreated> = None;
        let deadline = Instant::now() + Duration::from_secs(12);
        while Instant::now() < deadline && created.is_none() {
            c1.poll_lobby_events(&mut lobby_evs);
            for ev in lobby_evs.drain(..) {
                if let LobbyEvent::RoomCreated(res) = ev {
                    created = Some(res.expect("live POST /rooms must succeed"));
                }
            }
            thread::sleep(Duration::from_millis(15));
        }
        let room = created.expect("timed out waiting for POST /rooms");
        let room_code = decode_ascii_str(&room.code);
        assert_eq!(room.seed, 4848);
        eprintln!("[LIVE GCP] POST /rooms code={room_code} seed={}", room.seed);

        // 3. Live GET /rooms confirms our new room is listed
        c1.fetch_rooms(DEFAULT_HTTP_URL);
        let mut saw_room_in_list = false;
        let deadline = Instant::now() + Duration::from_secs(12);
        while Instant::now() < deadline && !saw_room_in_list {
            c1.poll_lobby_events(&mut lobby_evs);
            for ev in lobby_evs.drain(..) {
                if let LobbyEvent::Rooms(Ok(rooms)) = ev {
                    saw_room_in_list = rooms.iter().any(|r| decode_ascii_str(&r.code) == room_code);
                    eprintln!("[LIVE GCP] GET /rooms count={}", rooms.len());
                }
            }
            thread::sleep(Duration::from_millis(15));
        }
        assert!(saw_room_in_list, "created room must appear in GET /rooms");

        // 4. Dual native macOS NSURLSessionWebSocketTask wss:// connections to the same room!
        let ws_url = build_ws_room_url(DEFAULT_SERVER_URL, &room_code);
        c1.connect(
            &ws_url,
            ClientMsg::Join {
                callsign: encode_ascii_fixed("MAC_ALPHA"),
                room_code: room.code,
                faction_pref: FACTION_VANGUARD,
                class_id: 0,
            },
        );
        c2.connect(
            &ws_url,
            ClientMsg::Join {
                callsign: encode_ascii_fixed("MAC_BRAVO"),
                room_code: room.code,
                faction_pref: FACTION_DOMINION,
                class_id: 0,
            },
        );

        let mut e1 = Vec::new();
        let mut e2 = Vec::new();
        let mut p1: Option<(u16, u8)> = None;
        let mut p2: Option<(u16, u8)> = None;
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline && (p1.is_none() || p2.is_none()) {
            c1.poll_events(&mut e1);
            c2.poll_events(&mut e2);
            for ev in e1.drain(..) {
                if let NetEvent::Message(ServerMsg::Welcome {
                    player_id,
                    assigned_faction,
                    seed,
                    ..
                }) = ev
                {
                    assert_eq!(seed, 4848);
                    p1 = Some((player_id, assigned_faction));
                }
            }
            for ev in e2.drain(..) {
                if let NetEvent::Message(ServerMsg::Welcome {
                    player_id,
                    assigned_faction,
                    seed,
                    ..
                }) = ev
                {
                    assert_eq!(seed, 4848);
                    p2 = Some((player_id, assigned_faction));
                }
            }
            thread::sleep(Duration::from_millis(15));
        }
        let (p1_id, f1) = p1.expect("client 1 Welcome");
        let (p2_id, f2) = p2.expect("client 2 Welcome");
        assert_eq!(f1, FACTION_VANGUARD);
        assert_eq!(f2, FACTION_DOMINION);
        eprintln!("[LIVE GCP] wss:// both joined room={room_code} p1={p1_id}(VAN) p2={p2_id}(DOM)");

        // 5. Replicate PlayerState, RemoteFire, CpAction, TacticalPing, and authoritative KillEvent
        assert!(c1.send(&ClientMsg::PlayerState {
            seq: 1,
            pos: [42.0, 12.0, -18.0],
            vel: [3.0, 0.0, -2.0],
            yaw: 1.25,
            pitch: -0.1,
            state_flags: STATE_ALIVE,
            class_id: 0,
            hp: 100,
            shield: 50,
            vehicle_kind: VEHICLE_FOOT,
            anim_phase: 7,
        }));
        assert!(c1.send(&ClientMsg::FireEvent {
            seq: 1,
            origin: [42.0, 13.5, -18.0],
            dir: [0.0, 0.0, -1.0],
            weapon_kind: 0,
            faction: FACTION_VANGUARD,
            speed: 220.0,
            damage: 25.0,
        }));
        assert!(c1.send(&ClientMsg::CpAction {
            cp_index: 1,
            faction: FACTION_VANGUARD,
            delta: 0.30,
        }));
        assert!(c2.send(&ClientMsg::ChatPing { preset_id: 2 }));
        // Send 3 clamped DamageClaims (80+80+80) to authoritatively kill p2 (Dominion Trooper: 115 HP + 30 SHD)
        for _ in 0..3 {
            assert!(c1.send(&ClientMsg::DamageClaim {
                target_player_id: p2_id,
                damage: 80,
                headshot: false,
                weapon_kind: 0,
            }));
        }

        let mut saw_snap = false;
        let mut saw_fire = false;
        let mut saw_cp = false;
        let mut saw_ping = false;
        let mut saw_kill = false;
        let mut saw_pong = false;
        let deadline = Instant::now() + Duration::from_secs(12);
        while Instant::now() < deadline
            && !(saw_snap && saw_fire && saw_cp && saw_ping && saw_kill && saw_pong)
        {
            c1.poll_events(&mut e1);
            c2.poll_events(&mut e2);
            for ev in e1.drain(..) {
                match ev {
                    NetEvent::Message(ServerMsg::TacticalPing {
                        sender_id,
                        preset_id,
                        ..
                    }) if sender_id == p2_id && preset_id == 2 => {
                        saw_ping = true;
                    }
                    NetEvent::Message(ServerMsg::KillEvent {
                        killer_id,
                        victim_id,
                        killer_name,
                        victim_name,
                        ..
                    }) => {
                        assert_eq!(killer_id, p1_id);
                        assert_eq!(victim_id, p2_id);
                        eprintln!(
                            "[LIVE GCP] KillEvent {} -> {}",
                            decode_ascii_str(&killer_name),
                            decode_ascii_str(&victim_name)
                        );
                        saw_kill = true;
                    }
                    NetEvent::Message(ServerMsg::Pong { .. }) => {
                        saw_pong = true;
                    }
                    _ => {}
                }
            }
            for ev in e2.drain(..) {
                match ev {
                    NetEvent::Message(ServerMsg::WorldSnapshot { players, cps, .. }) => {
                        if players
                            .iter()
                            .any(|p| p.player_id == p1_id && (p.pos[0] - 42.0).abs() < 0.5)
                        {
                            saw_snap = true;
                        }
                        if cps[1].progress_f32() > 0.1 {
                            saw_cp = true;
                        }
                    }
                    NetEvent::Message(ServerMsg::RemoteFire { shooter_id, .. })
                        if shooter_id == p1_id =>
                    {
                        saw_fire = true;
                    }
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(15));
        }

        eprintln!(
            "[LIVE GCP] verified snap={saw_snap} fire={saw_fire} cp={saw_cp} ping={saw_ping} kill={saw_kill} pong={saw_pong} c1_rtt={}ms c2_rtt={}ms",
            c1.ping_ms(),
            c2.ping_ms()
        );
        assert!(
            saw_snap && saw_fire && saw_cp && saw_ping && saw_kill && saw_pong,
            "all live Cloud Run multiplayer events must verify"
        );

        c1.disconnect();
        c2.disconnect();
    }
}
