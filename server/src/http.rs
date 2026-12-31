//! HTTP/1.1 lobby router and RFC 6455 WebSocket upgrade acceptor (pure Rust `std`).
//!
//! Endpoints:
//! - `GET /health` -> JSON service health, protocol version, room/player counts, uptime.
//! - `GET /rooms`  -> JSON list of active rooms.
//! - `POST /rooms` -> Creates a room (query params or flat JSON body), returns 4-char code & `ws_path`.
//! - `GET /ws?...` -> Upgrades TCP stream (`TCP_NODELAY`) to RFC 6455 WebSocket.

use std::io::{self, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::room::{BrokerConfig, BrokerHandle, OutboundFrame, RoomCreateParams, RoomSummary};
use crate::ws::{
    WsError, WsMessage, WsReader, compute_accept_key, write_server_binary, write_server_close,
    write_server_ping, write_server_pong,
};

const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const MAX_HTTP_BODY_BYTES: usize = 4 * 1024;
const CONN_STACK_BYTES: usize = 256 * 1024;

pub struct RunningServer {
    pub local_addr: SocketAddr,
    stop: Arc<AtomicBool>,
    broker: BrokerHandle,
    accept_thread: Option<JoinHandle<()>>,
    broker_thread: Option<JoinHandle<()>>,
}

impl RunningServer {
    pub fn bind(addr: &str, config: BrokerConfig) -> io::Result<Self> {
        let listener = TcpListener::bind(addr)?;
        let local_addr = listener.local_addr()?;
        let (broker, broker_thread) = BrokerHandle::spawn(config);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop);
        let broker_clone = broker.clone();
        let next_conn_id = Arc::new(AtomicU64::new(1));

        let accept_thread =
            thread::Builder::new()
                .name("mp-accept".to_string())
                .spawn(move || {
                    for incoming in listener.incoming() {
                        if stop_clone.load(Ordering::Relaxed) {
                            break;
                        }
                        let Ok(stream) = incoming else {
                            continue;
                        };
                        if stop_clone.load(Ordering::Relaxed) {
                            break;
                        }
                        let conn_id = next_conn_id.fetch_add(1, Ordering::Relaxed);
                        let b = broker_clone.clone();
                        let _ = thread::Builder::new()
                            .name(format!("mp-conn-{conn_id}"))
                            .stack_size(CONN_STACK_BYTES)
                            .spawn(move || handle_tcp_connection(stream, conn_id, b));
                    }
                })?;

        Ok(Self {
            local_addr,
            stop,
            broker,
            accept_thread: Some(accept_thread),
            broker_thread: Some(broker_thread),
        })
    }

    pub fn wait_forever(mut self) {
        if let Some(h) = self.accept_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.broker_thread.take() {
            let _ = h.join();
        }
    }

    #[cfg(test)]
    pub fn shutdown(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.local_addr);
        self.broker.shutdown();
        if let Some(h) = self.accept_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = self.broker_thread.take() {
            let _ = h.join();
        }
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.broker.shutdown();
    }
}

struct HttpRequest {
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn read_http_request(reader: &mut BufReader<TcpStream>) -> io::Result<HttpRequest> {
    let mut header_bytes = Vec::with_capacity(512);
    let mut b = [0u8; 1];
    loop {
        reader.read_exact(&mut b)?;
        header_bytes.push(b[0]);
        if header_bytes.ends_with(b"\r\n\r\n") {
            break;
        }
        if header_bytes.len() > MAX_HTTP_HEADER_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "http headers too large",
            ));
        }
    }

    let text = std::str::from_utf8(&header_bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "non-utf8 http header"))?;
    let mut lines = text.split("\r\n");
    let req_line = lines
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "empty request line"))?;
    let mut parts = req_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing method"))?
        .to_string();
    let target = parts
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing target"))?;
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target.to_string(), String::new()),
    };

    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }

    let content_len: usize = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    if content_len > MAX_HTTP_BODY_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "http body too large",
        ));
    }

    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader.read_exact(&mut body)?;
    }

    Ok(HttpRequest {
        method,
        path,
        query,
        headers,
        body,
    })
}

fn write_http_json(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    json: &str,
) -> io::Result<()> {
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
         Access-Control-Allow-Headers: Content-Type\r\n\
         Connection: close\r\n\r\n\
         {json}",
        json.len()
    );
    stream.write_all(resp.as_bytes())?;
    stream.flush()
}

fn write_http_no_content(stream: &mut TcpStream) -> io::Result<()> {
    let resp = "HTTP/1.1 204 No Content\r\n\
                Access-Control-Allow-Origin: *\r\n\
                Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
                Access-Control-Allow-Headers: Content-Type\r\n\
                Content-Length: 0\r\n\
                Connection: close\r\n\r\n";
    stream.write_all(resp.as_bytes())?;
    stream.flush()
}

fn handle_tcp_connection(stream: TcpStream, conn_id: u64, broker: BrokerHandle) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let Ok(req) = read_http_request(&mut reader) else {
        let _ = write_http_json(
            &mut writer,
            400,
            "Bad Request",
            r#"{"error":"BAD REQUEST"}"#,
        );
        return;
    };

    if req.method.eq_ignore_ascii_case("OPTIONS") {
        let _ = write_http_no_content(&mut writer);
        return;
    }

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/health") => {
            if let Some(h) = broker.health() {
                let body = format!(
                    r#"{{"status":"ok","version":{},"rooms":{},"players":{},"uptime_sec":{}}}"#,
                    h.version, h.rooms, h.players, h.uptime_sec
                );
                let _ = write_http_json(&mut writer, 200, "OK", &body);
            } else {
                let _ = write_http_json(
                    &mut writer,
                    503,
                    "Service Unavailable",
                    r#"{"error":"UNAVAILABLE"}"#,
                );
            }
        }
        ("GET", "/rooms") => {
            if let Some(rooms) = broker.list_rooms() {
                let body = format_rooms_list_json(&rooms);
                let _ = write_http_json(&mut writer, 200, "OK", &body);
            } else {
                let _ = write_http_json(
                    &mut writer,
                    503,
                    "Service Unavailable",
                    r#"{"error":"UNAVAILABLE"}"#,
                );
            }
        }
        ("POST", "/rooms") => {
            let params = parse_room_create_params(&req.query, &req.body);
            match broker.create_room(params) {
                Ok(room) => {
                    let body = format_room_created_json(&room);
                    let _ = write_http_json(&mut writer, 201, "Created", &body);
                }
                Err((status, msg)) => {
                    let reason = match status {
                        400 => "Bad Request",
                        409 => "Conflict",
                        _ => "Service Unavailable",
                    };
                    let body = format!(r#"{{"error":"{msg}"}}"#);
                    let _ = write_http_json(&mut writer, status, reason, &body);
                }
            }
        }
        ("GET", "/ws") => {
            handle_ws_upgrade(reader, writer, req, conn_id, broker);
        }
        _ => {
            let _ = write_http_json(&mut writer, 404, "Not Found", r#"{"error":"NOT FOUND"}"#);
        }
    }
}

fn handle_ws_upgrade(
    reader: BufReader<TcpStream>,
    mut writer: TcpStream,
    req: HttpRequest,
    conn_id: u64,
    broker: BrokerHandle,
) {
    let upgrade_ok = req
        .header("upgrade")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("websocket"));
    let conn_ok = req.header("connection").is_some_and(|v| {
        v.split(',')
            .any(|tok| tok.trim().eq_ignore_ascii_case("upgrade"))
    });
    let Some(ws_key) = req.header("sec-websocket-key") else {
        let _ = write_http_json(
            &mut writer,
            400,
            "Bad Request",
            r#"{"error":"MISSING SEC-WEBSOCKET-KEY"}"#,
        );
        return;
    };
    if !upgrade_ok || !conn_ok || ws_key.trim().is_empty() {
        let _ = write_http_json(
            &mut writer,
            400,
            "Bad Request",
            r#"{"error":"INVALID WEBSOCKET UPGRADE"}"#,
        );
        return;
    }

    let _ = writer.set_nodelay(true);
    let _ = reader.get_ref().set_nodelay(true);
    // Allow 25s read timeout so dead half-open sockets clean up even if broker tick misses them
    let _ = reader
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(25)));
    let _ = writer.set_write_timeout(Some(Duration::from_secs(10)));

    let accept = compute_accept_key(ws_key);
    let handshake = format!(
        "HTTP/1.1 101 Switching Protocols\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    if writer.write_all(handshake.as_bytes()).is_err() || writer.flush().is_err() {
        return;
    }

    let url_room = query_param(&req.query, "room");
    let (out_tx, out_rx) = mpsc::sync_channel::<OutboundFrame>(128);
    broker.register_conn(conn_id, url_room, out_tx.clone());

    let writer_handle = thread::Builder::new()
        .name(format!("mp-wr-{conn_id}"))
        .stack_size(CONN_STACK_BYTES)
        .spawn(move || {
            for frame in out_rx {
                let res = match frame {
                    OutboundFrame::Binary(bytes) => write_server_binary(&mut writer, &bytes),
                    OutboundFrame::Ping(bytes) => write_server_ping(&mut writer, &bytes),
                    OutboundFrame::Pong(bytes) => write_server_pong(&mut writer, &bytes),
                    OutboundFrame::Close(code) => {
                        let _ = write_server_close(&mut writer, code);
                        let _ = writer.shutdown(std::net::Shutdown::Both);
                        break;
                    }
                };
                if res.is_err() {
                    break;
                }
            }
        });

    let mut ws_reader = WsReader::new(reader);
    loop {
        match ws_reader.read_message(true) {
            Ok(WsMessage::Binary(bytes)) => {
                broker.client_packet(conn_id, bytes);
            }
            Ok(WsMessage::Ping(payload)) => {
                broker.client_activity(conn_id, None);
                let _ = out_tx.try_send(OutboundFrame::Pong(payload));
            }
            Ok(WsMessage::Pong(payload)) => {
                broker.client_activity(conn_id, Some(payload));
            }
            Ok(WsMessage::Close(code)) => {
                let _ = out_tx.try_send(OutboundFrame::Close(code));
                break;
            }
            Ok(WsMessage::Text(_)) => {
                broker.client_activity(conn_id, None);
            }
            Err(
                WsError::Closed | WsError::Io(_) | WsError::Protocol(_) | WsError::PayloadTooLarge,
            ) => {
                break;
            }
        }
    }

    broker.disconnect(conn_id);
    drop(out_tx);
    if let Ok(h) = writer_handle {
        let _ = h.join();
    }
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        if let Some((k, v)) = pair.split_once('=')
            && k.eq_ignore_ascii_case(key)
        {
            return Some(percent_decode_ascii(v));
        }
    }
    None
}

fn percent_decode_ascii(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

const fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn parse_room_create_params(query: &str, body: &[u8]) -> RoomCreateParams {
    let mut p = RoomCreateParams::default();

    // 1. Parse optional flat JSON body first
    if let Ok(text) = std::str::from_utf8(body) {
        parse_flat_json_into(text, &mut p);
    }

    // 2. Query string overrides (if provided)
    if let Some(v) = query_param(query, "seed").and_then(|s| s.parse::<u32>().ok()) {
        p.seed = Some(v);
    }
    if let Some(v) = query_param(query, "biome").and_then(|s| s.parse::<u8>().ok()) {
        p.biome = Some(v);
    }
    if let Some(v) = query_param(query, "archetype").and_then(|s| s.parse::<u8>().ok()) {
        p.archetype = Some(v);
    }
    if let Some(v) = query_param(query, "density").and_then(|s| s.parse::<u8>().ok()) {
        p.density = Some(v);
    }
    if let Some(v) = query_param(query, "size")
        .or_else(|| query_param(query, "map_size"))
        .and_then(|s| s.parse::<u8>().ok())
    {
        p.map_size = Some(v);
    }
    if let Some(v) = query_param(query, "weather").and_then(|s| s.parse::<u8>().ok()) {
        p.weather = Some(v);
    }
    if let Some(v) = query_param(query, "code")
        && !v.is_empty()
    {
        p.code = Some(v);
    }

    p
}

/// Minimal, panic-free flat JSON object parser for `POST /rooms` fields.
fn parse_flat_json_into(text: &str, out: &mut RoomCreateParams) {
    let bytes = text.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        // Find next quoted key
        while i < bytes.len() && bytes[i] != b'"' {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        i += 1;
        let key_start = i;
        while i < bytes.len() && bytes[i] != b'"' {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 2;
            } else {
                i += 1;
            }
        }
        if i >= bytes.len() {
            break;
        }
        let key = &text[key_start..i];
        i += 1;

        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b':' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }

        if bytes[i] == b'"' {
            i += 1;
            let val_start = i;
            while i < bytes.len() && bytes[i] != b'"' {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if i >= bytes.len() {
                break;
            }
            let val = &text[val_start..i];
            i += 1;
            if key.eq_ignore_ascii_case("code") && !val.is_empty() {
                out.code = Some(val.to_string());
            }
        } else {
            let val_start = i;
            while i < bytes.len() && !matches!(bytes[i], b',' | b'}' | b' ' | b'\t' | b'\r' | b'\n')
            {
                i += 1;
            }
            let raw = &text[val_start..i];
            match key {
                "seed" => {
                    if let Ok(v) = raw.parse::<u32>() {
                        out.seed = Some(v);
                    }
                }
                "biome" => {
                    if let Ok(v) = raw.parse::<u8>() {
                        out.biome = Some(v);
                    }
                }
                "archetype" => {
                    if let Ok(v) = raw.parse::<u8>() {
                        out.archetype = Some(v);
                    }
                }
                "density" => {
                    if let Ok(v) = raw.parse::<u8>() {
                        out.density = Some(v);
                    }
                }
                "size" | "map_size" => {
                    if let Ok(v) = raw.parse::<u8>() {
                        out.map_size = Some(v);
                    }
                }
                "weather" => {
                    if let Ok(v) = raw.parse::<u8>() {
                        out.weather = Some(v);
                    }
                }
                _ => {}
            }
        }
    }
}

fn format_room_created_json(r: &RoomSummary) -> String {
    format!(
        r#"{{"code":"{}","ws_path":"/ws?room={}","seed":{},"biome":{},"archetype":{},"density":{},"map_size":{},"weather":{},"max_players":{}}}"#,
        r.code,
        r.code,
        r.seed,
        r.biome,
        r.archetype,
        r.density,
        r.map_size,
        r.weather,
        r.max_players
    )
}

fn format_rooms_list_json(rooms: &[RoomSummary]) -> String {
    let mut out = String::with_capacity(32 + rooms.len() * 160);
    out.push_str(r#"{"rooms":["#);
    for (idx, r) in rooms.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&format!(
            r#"{{"code":"{}","players":{},"max_players":{},"seed":{},"biome":{},"archetype":{},"density":{},"map_size":{},"weather":{},"vanguard_tickets":{},"dominion_tickets":{},"match_phase":{}}}"#,
            r.code,
            r.players,
            r.max_players,
            r.seed,
            r.biome,
            r.archetype,
            r.density,
            r.map_size,
            r.weather,
            r.vanguard_tickets,
            r.dominion_tickets,
            r.match_phase
        ));
    }
    out.push_str("]}");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{
        ClientMsg, FACTION_AUTO, FACTION_DOMINION, FACTION_VANGUARD, STATE_ALIVE, STATE_FIRING,
        ServerMsg, VEHICLE_FOOT, decode_ascii_str, encode_ascii_fixed,
    };
    use crate::ws::test_client::TestWsClient;

    fn http_exchange(addr: SocketAddr, req: &str) -> String {
        let mut s = TcpStream::connect(addr).expect("connect http");
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        s.flush().unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        resp
    }

    #[test]
    fn localhost_e2e_http_and_two_ws_clients_full_match_flow() {
        let server = RunningServer::bind("127.0.0.1:0", BrokerConfig::default())
            .expect("bind ephemeral server");
        let addr = server.local_addr;

        // 1. GET /health
        let health = http_exchange(
            addr,
            &format!("GET /health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
        );
        assert!(health.starts_with("HTTP/1.1 200 OK"), "{health}");
        assert!(health.contains(r#""status":"ok""#), "{health}");
        assert!(health.contains(r#""version":1"#), "{health}");

        // 2. POST /rooms with JSON config
        let create_body =
            r#"{"seed":424242,"biome":2,"archetype":1,"density":1,"size":1,"weather":3}"#;
        let created = http_exchange(
            addr,
            &format!(
                "POST /rooms HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{create_body}",
                create_body.len()
            ),
        );
        assert!(created.starts_with("HTTP/1.1 201 Created"), "{created}");
        assert!(created.contains(r#""seed":424242"#), "{created}");
        assert!(created.contains(r#""ws_path":"/ws?room="#), "{created}");

        // Extract generated 4-char code
        let code_marker = r#""code":""#;
        let start = created.find(code_marker).expect("code field") + code_marker.len();
        let end = start + created[start..].find('"').expect("closing quote");
        let room_code = &created[start..end];
        assert_eq!(room_code.len(), 4);

        // 3. GET /rooms lists the created room
        let rooms = http_exchange(
            addr,
            &format!("GET /rooms HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
        );
        assert!(rooms.starts_with("HTTP/1.1 200 OK"), "{rooms}");
        assert!(rooms.contains(room_code), "{rooms}");

        // 4. Connect 2 real RFC 6455 WebSocket clients to the created room
        let ws_path = format!("/ws?room={room_code}");
        let mut c1 = TestWsClient::connect(addr, &ws_path).expect("ws c1 connect");
        let mut c2 = TestWsClient::connect(addr, &ws_path).expect("ws c2 connect");

        // Send Join (c1 via fragmented binary frames to exercise RFC 6455 reassembly!)
        let join1 = ClientMsg::Join {
            callsign: encode_ascii_fixed("vanguard_ace"),
            room_code: encode_ascii_fixed(room_code),
            faction_pref: FACTION_AUTO,
            class_id: 0,
        }
        .encode();
        c1.send_fragmented_binary(&[&join1[..10], &join1[10..]])
            .expect("send fragmented join1");

        let (id1, fac1) = c1
            .recv_until(Duration::from_secs(3), |m| match m {
                WsMessage::Binary(b) => match ServerMsg::decode(b).ok()? {
                    ServerMsg::Welcome {
                        player_id,
                        room_code: rc,
                        seed,
                        biome,
                        archetype,
                        weather,
                        assigned_faction,
                        tick_rate_hz,
                        ..
                    } => {
                        assert_eq!(decode_ascii_str(&rc), room_code);
                        assert_eq!(seed, 424242);
                        assert_eq!(biome, 2);
                        assert_eq!(archetype, 1);
                        assert_eq!(weather, 3);
                        assert_eq!(tick_rate_hz, 20);
                        Some((player_id, assigned_faction))
                    }
                    _ => None,
                },
                _ => None,
            })
            .expect("c1 Welcome");
        assert_eq!(fac1, FACTION_VANGUARD);

        let join2 = ClientMsg::Join {
            callsign: encode_ascii_fixed("dominion_ace"),
            room_code: encode_ascii_fixed(room_code),
            faction_pref: FACTION_AUTO,
            class_id: 0,
        }
        .encode();
        c2.send_binary(&join2).expect("send join2");

        let (id2, fac2) = c2
            .recv_until(Duration::from_secs(3), |m| match m {
                WsMessage::Binary(b) => match ServerMsg::decode(b).ok()? {
                    ServerMsg::Welcome {
                        player_id,
                        assigned_faction,
                        seed,
                        ..
                    } => {
                        assert_eq!(seed, 424242);
                        Some((player_id, assigned_faction))
                    }
                    _ => None,
                },
                _ => None,
            })
            .expect("c2 Welcome");
        assert_eq!(fac2, FACTION_DOMINION);
        assert_ne!(id1, id2);

        // 5. Ping -> Pong RTT check + WS Ping/Pong control frame check
        c1.send_ping(b"ECHO").expect("ws ping");
        c1.recv_until(Duration::from_secs(2), |m| match m {
            WsMessage::Pong(p) if p == b"ECHO" => Some(()),
            _ => None,
        })
        .expect("ws pong");

        c1.send_binary(
            &ClientMsg::Ping {
                client_time_ms: 1337,
            }
            .encode(),
        )
        .expect("app ping");
        c1.recv_until(Duration::from_secs(2), |m| match m {
            WsMessage::Binary(b) => match ServerMsg::decode(b).ok()? {
                ServerMsg::Pong {
                    client_time_ms: 1337,
                    ..
                } => Some(()),
                _ => None,
            },
            _ => None,
        })
        .expect("app pong");

        // 6. PlayerState replication via 20 Hz WorldSnapshot
        c1.send_binary(
            &ClientMsg::PlayerState {
                seq: 1,
                pos: [12.0, 3.0, -45.0],
                vel: [2.0, 0.0, -5.0],
                yaw: 0.5,
                pitch: -0.1,
                state_flags: STATE_ALIVE | STATE_FIRING,
                class_id: 0,
                hp: 100,
                shield: 50,
                vehicle_kind: VEHICLE_FOOT,
                anim_phase: 7,
            }
            .encode(),
        )
        .expect("send state1");

        c2.recv_until(Duration::from_secs(2), |m| match m {
            WsMessage::Binary(b) => match ServerMsg::decode(b).ok()? {
                ServerMsg::WorldSnapshot { players, .. } => players
                    .iter()
                    .find(|p| p.player_id == id1 && (p.pos[0] - 12.0).abs() < 0.01)
                    .map(|_| ()),
                _ => None,
            },
            _ => None,
        })
        .expect("c2 sees c1 PlayerState in WorldSnapshot");

        // 7. FireEvent -> RemoteFire broadcast to c2
        c1.send_binary(
            &ClientMsg::FireEvent {
                seq: 1,
                origin: [12.0, 4.5, -45.0],
                dir: [0.0, 0.0, -1.0],
                weapon_kind: 1,
                faction: FACTION_VANGUARD,
                speed: 220.0,
                damage: 25.0,
            }
            .encode(),
        )
        .expect("send fire1");

        c2.recv_until(Duration::from_secs(2), |m| match m {
            WsMessage::Binary(b) => match ServerMsg::decode(b).ok()? {
                ServerMsg::RemoteFire {
                    shooter_id,
                    faction,
                    ..
                } if shooter_id == id1 && faction == FACTION_VANGUARD => Some(()),
                _ => None,
            },
            _ => None,
        })
        .expect("c2 receives RemoteFire");

        // 8. Authoritative DamageClaim -> HitConfirm + KillEvent + ticket deduction
        let claim = ClientMsg::DamageClaim {
            target_player_id: id2,
            damage: 80,
            headshot: true,
            weapon_kind: 2,
        }
        .encode();
        c1.send_binary(&claim).expect("hit 1");
        c1.send_binary(&claim).expect("hit 2 (kill)");

        let mut saw_hit = false;
        let mut saw_kill = false;
        c1.recv_until(Duration::from_secs(2), |m| {
            if let WsMessage::Binary(b) = m
                && let Ok(msg) = ServerMsg::decode(b)
            {
                match msg {
                    ServerMsg::HitConfirm {
                        attacker_id,
                        victim_id,
                        ..
                    } if attacker_id == id1 && victim_id == id2 => saw_hit = true,
                    ServerMsg::KillEvent {
                        killer_id,
                        victim_id,
                        headshot: true,
                        ..
                    } if killer_id == id1 && victim_id == id2 => saw_kill = true,
                    _ => {}
                }
            }
            if saw_hit && saw_kill { Some(()) } else { None }
        })
        .expect("c1 receives HitConfirm and KillEvent");

        // Confirm Dominion ticket dropped from 200 to 199 in snapshot
        c2.recv_until(Duration::from_secs(2), |m| match m {
            WsMessage::Binary(b) => match ServerMsg::decode(b).ok()? {
                ServerMsg::WorldSnapshot {
                    dominion_tickets: 199,
                    ..
                } => Some(()),
                _ => None,
            },
            _ => None,
        })
        .expect("dominion ticket deducted");

        // 9. CpAction -> CP 1 flips to Vanguard
        let cap = ClientMsg::CpAction {
            cp_index: 1,
            faction: FACTION_VANGUARD,
            delta: 0.35,
        }
        .encode();
        for _ in 0..4 {
            c1.send_binary(&cap).expect("send cp cap");
        }
        c1.recv_until(Duration::from_secs(2), |m| match m {
            WsMessage::Binary(b) => match ServerMsg::decode(b).ok()? {
                ServerMsg::WorldSnapshot { cps, .. } if cps[1].owner == FACTION_VANGUARD => {
                    Some(())
                }
                _ => None,
            },
            _ => None,
        })
        .expect("CP 1 flipped to Vanguard");

        // 10. Clean disconnect -> c1 receives PlayerLeft for c2
        c2.send_close().expect("c2 close");
        drop(c2);
        c1.recv_until(Duration::from_secs(2), |m| match m {
            WsMessage::Binary(b) => match ServerMsg::decode(b).ok()? {
                ServerMsg::PlayerLeft { player_id, .. } if player_id == id2 => Some(()),
                _ => None,
            },
            _ => None,
        })
        .expect("c1 receives PlayerLeft");

        let _ = c1.send_close();
        drop(c1);
        server.shutdown();
    }

    #[test]
    fn localhost_e2e_quick_match_chat_respawn_and_http_edge_cases() {
        let cfg = BrokerConfig {
            respawn_sec: 0.15,
            ..BrokerConfig::default()
        };
        let server = RunningServer::bind("127.0.0.1:0", cfg).expect("bind ephemeral server");
        let addr = server.local_addr;

        // Custom code via query string + duplicate 409 check
        let r1 = http_exchange(
            addr,
            &format!(
                "POST /rooms?code=ALPHA&size=0&biome=3 HTTP/1.1\r\nHost: {addr}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            ),
        );
        assert!(r1.starts_with("HTTP/1.1 201 Created"), "{r1}");
        assert!(r1.contains(r#""code":"ALPHA""#), "{r1}");

        let r_dup = http_exchange(
            addr,
            &format!(
                "POST /rooms?code=ALPHA HTTP/1.1\r\nHost: {addr}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            ),
        );
        assert!(r_dup.starts_with("HTTP/1.1 409 Conflict"), "{r_dup}");

        // Nonexistent room returns ServerMsg::Error(ERR_ROOM_NOT_FOUND)
        let mut bad_client = TestWsClient::connect(addr, "/ws?room=NOPE").expect("ws connect");
        bad_client
            .send_binary(
                &ClientMsg::Join {
                    callsign: encode_ascii_fixed("LOST"),
                    room_code: encode_ascii_fixed("NOPE"),
                    faction_pref: FACTION_AUTO,
                    class_id: 0,
                }
                .encode(),
            )
            .unwrap();
        bad_client
            .recv_until(Duration::from_secs(2), |m| match m {
                WsMessage::Binary(b) => match ServerMsg::decode(b).ok()? {
                    ServerMsg::Error { code, .. }
                        if code == crate::protocol::ERR_ROOM_NOT_FOUND =>
                    {
                        Some(())
                    }
                    _ => None,
                },
                _ => None,
            })
            .expect("ERR_ROOM_NOT_FOUND");
        drop(bad_client);

        // Two clients join via room=QUICK -> land in ALPHA (existing open room)
        let mut q1 = TestWsClient::connect(addr, "/ws?room=QUICK").expect("q1 connect");
        let mut q2 = TestWsClient::connect(addr, "/ws?room=QUICK").expect("q2 connect");

        q1.send_binary(
            &ClientMsg::Join {
                callsign: encode_ascii_fixed("ONE"),
                room_code: encode_ascii_fixed("QUICK"),
                faction_pref: FACTION_AUTO,
                class_id: 0,
            }
            .encode(),
        )
        .unwrap();
        let (q1_id, q1_code) = q1
            .recv_until(Duration::from_secs(2), |m| match m {
                WsMessage::Binary(b) => match ServerMsg::decode(b).ok()? {
                    ServerMsg::Welcome {
                        player_id,
                        room_code,
                        map_size: 0,
                        ..
                    } => Some((player_id, decode_ascii_str(&room_code))),
                    _ => None,
                },
                _ => None,
            })
            .expect("q1 welcome");
        assert_eq!(q1_code, "ALPHA");

        q2.send_binary(
            &ClientMsg::Join {
                callsign: encode_ascii_fixed("TWO"),
                room_code: encode_ascii_fixed("QUICK"),
                faction_pref: FACTION_AUTO,
                class_id: 0,
            }
            .encode(),
        )
        .unwrap();
        let (q2_id, q2_code) = q2
            .recv_until(Duration::from_secs(2), |m| match m {
                WsMessage::Binary(b) => match ServerMsg::decode(b).ok()? {
                    ServerMsg::Welcome {
                        player_id,
                        room_code,
                        ..
                    } => Some((player_id, decode_ascii_str(&room_code))),
                    _ => None,
                },
                _ => None,
            })
            .expect("q2 welcome");
        assert_eq!(q2_code, "ALPHA");

        // Tactical ChatPing broadcasts to room
        q1.send_binary(&ClientMsg::ChatPing { preset_id: 2 }.encode())
            .unwrap();
        q2.recv_until(Duration::from_secs(2), |m| match m {
            WsMessage::Binary(b) => match ServerMsg::decode(b).ok()? {
                ServerMsg::TacticalPing {
                    sender_id,
                    preset_id: 2,
                    ..
                } if sender_id == q1_id => Some(()),
                _ => None,
            },
            _ => None,
        })
        .expect("q2 receives TacticalPing");

        // Kill q2 and verify RespawnReq brings q2 back alive with new class
        let dmg = ClientMsg::DamageClaim {
            target_player_id: q2_id,
            damage: 100,
            headshot: true,
            weapon_kind: 2,
        }
        .encode();
        q1.send_binary(&dmg).unwrap();
        q1.send_binary(&dmg).unwrap();
        q2.recv_until(Duration::from_secs(2), |m| match m {
            WsMessage::Binary(b) => match ServerMsg::decode(b).ok()? {
                ServerMsg::KillEvent { victim_id, .. } if victim_id == q2_id => Some(()),
                _ => None,
            },
            _ => None,
        })
        .expect("q2 killed");

        q2.send_binary(
            &ClientMsg::RespawnReq {
                cp_index: 3,
                class_id: 1,
                faction: FACTION_DOMINION,
            }
            .encode(),
        )
        .unwrap();
        q2.recv_until(Duration::from_secs(2), |m| match m {
            WsMessage::Binary(b) => match ServerMsg::decode(b).ok()? {
                ServerMsg::WorldSnapshot { players, .. } => players
                    .iter()
                    .find(|p| {
                        p.player_id == q2_id
                            && (p.state_flags & STATE_ALIVE) != 0
                            && p.class_id == 1
                            && p.hp > 100
                    })
                    .map(|_| ()),
                _ => None,
            },
            _ => None,
        })
        .expect("q2 respawned as Heavy");

        drop(q1);
        drop(q2);
        server.shutdown();
    }

    #[test]
    fn localhost_e2e_ws_map_lock_and_mid_match_side_switch() {
        let cfg = BrokerConfig {
            respawn_sec: 0.05,
            rematch_sec: 15.0,
            ..BrokerConfig::default()
        };
        let server = RunningServer::bind("127.0.0.1:0", cfg).expect("bind test server");
        let addr = server.local_addr;

        // Create room via REST
        let create_body =
            r#"{"code":"SW99","seed":42,"biome":0,"archetype":0,"density":1,"size":1,"weather":0}"#;
        let created = http_exchange(
            addr,
            &format!(
                "POST /rooms HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{create_body}",
                create_body.len()
            ),
        );
        assert!(created.starts_with("HTTP/1.1 201 Created"), "{created}");

        let mut c1 = TestWsClient::connect(addr, "/ws?room=SW99").expect("c1 ws");
        let mut c2 = TestWsClient::connect(addr, "/ws?room=SW99").expect("c2 ws");

        c1.send_binary(
            &ClientMsg::Join {
                callsign: encode_ascii_fixed("HOST1"),
                room_code: encode_ascii_fixed("SW99"),
                faction_pref: FACTION_VANGUARD,
                class_id: 0,
            }
            .encode(),
        )
        .unwrap();
        let p1_id = c1
            .recv_until(Duration::from_secs(2), |m| match m {
                WsMessage::Binary(b) => match ServerMsg::decode(b).ok()? {
                    ServerMsg::Welcome { player_id, .. } => Some(player_id),
                    _ => None,
                },
                _ => None,
            })
            .expect("c1 welcome");

        c2.send_binary(
            &ClientMsg::Join {
                callsign: encode_ascii_fixed("ALLY2"),
                room_code: encode_ascii_fixed("SW99"),
                faction_pref: FACTION_DOMINION,
                class_id: 0,
            }
            .encode(),
        )
        .unwrap();
        let _p2_id = c2
            .recv_until(Duration::from_secs(2), |m| match m {
                WsMessage::Binary(b) => match ServerMsg::decode(b).ok()? {
                    ServerMsg::Welcome { player_id, .. } => Some(player_id),
                    _ => None,
                },
                _ => None,
            })
            .expect("c2 welcome");

        // Pre-spawn map config succeeds before players spawn in
        c1.send_binary(
            &ClientMsg::RoomConfigReq {
                seed: 55,
                biome: 3,
                archetype: 4,
                density: 1,
                map_size: 1,
                weather: 0,
            }
            .encode(),
        )
        .unwrap();
        c2.recv_until(Duration::from_secs(2), |m| match m {
            WsMessage::Binary(b) => match ServerMsg::decode(b).ok()? {
                ServerMsg::RoomConfigState {
                    seed: 55,
                    biome: 3,
                    archetype: 4,
                    map_locked: false,
                    ..
                } => Some(()),
                _ => None,
            },
            _ => None,
        })
        .expect("c2 receives unlocked pre-spawn RoomConfigState");

        // Player 1 spawns into combat -> map locks immediately
        c1.send_binary(
            &ClientMsg::PlayerState {
                seq: 1,
                pos: [12.0, 2.0, -8.0],
                vel: [0.0; 3],
                yaw: 0.0,
                pitch: 0.0,
                state_flags: STATE_ALIVE,
                class_id: 0,
                hp: 100,
                shield: 50,
                vehicle_kind: 0,
                anim_phase: 0,
            }
            .encode(),
        )
        .unwrap();
        c2.recv_until(Duration::from_secs(2), |m| match m {
            WsMessage::Binary(b) => match ServerMsg::decode(b).ok()? {
                ServerMsg::RoomConfigState {
                    map_locked: true, ..
                } => Some(()),
                _ => None,
            },
            _ => None,
        })
        .expect("c2 sees map_locked=true once c1 spawns");

        // Mid-match map edit rejected with ERR_MAP_LOCKED
        c2.send_binary(
            &ClientMsg::RoomConfigReq {
                seed: 888,
                biome: 1,
                archetype: 1,
                density: 2,
                map_size: 0,
                weather: 2,
            }
            .encode(),
        )
        .unwrap();
        c2.recv_until(Duration::from_secs(2), |m| match m {
            WsMessage::Binary(b) => match ServerMsg::decode(b).ok()? {
                ServerMsg::Error { code, .. } if code == crate::protocol::ERR_MAP_LOCKED => {
                    Some(())
                }
                _ => None,
            },
            _ => None,
        })
        .expect("c2 receives ERR_MAP_LOCKED");

        // Mid-match side switch succeeds even while map is locked!
        c1.send_binary(
            &ClientMsg::SwitchSideReq {
                target_faction: FACTION_DOMINION,
            }
            .encode(),
        )
        .unwrap();
        c2.recv_until(Duration::from_secs(2), |m| match m {
            WsMessage::Binary(b) => match ServerMsg::decode(b).ok()? {
                ServerMsg::SideChanged {
                    player_id,
                    new_faction: FACTION_DOMINION,
                } if player_id == p1_id => Some(()),
                _ => None,
            },
            _ => None,
        })
        .expect("c2 receives SideChanged for c1");

        drop(c1);
        drop(c2);
        server.shutdown();
    }
}
