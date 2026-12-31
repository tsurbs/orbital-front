//! Browser `fetch()` + `WebSocket` transport backend for `wasm32-unknown-unknown`.
//!
//! Zero external crates: imports 6 raw C-ABI host functions from the WebAssembly `"env"`
//! module and exports 5 `of_net_*` callbacks invoked by `web/app.js` as browser network
//! promises and WebSocket events settle.

#![cfg(target_arch = "wasm32")]

use std::sync::{Arc, Mutex};

use crate::net::protocol::{ERROR_MSG_LEN, encode_ascii_fixed};
use crate::net::transport::{
    EventQueue, HttpKind, LobbyEvent, RawWsEvent, finish_http_response_with_rtt,
};

#[link(wasm_import_module = "env")]
unsafe extern "C" {
    /// Returns monotonic host time in milliseconds (`performance.now()`).
    fn js_now_ms() -> f64;
    /// Starts an asynchronous HTTP(S) GET request; host calls `of_net_http_done` when settled.
    fn js_http_get(req_id: u32, url_ptr: *const u8, url_len: usize);
    /// Starts an asynchronous HTTP(S) POST request with JSON body; host calls `of_net_http_done`.
    fn js_http_post(
        req_id: u32,
        url_ptr: *const u8,
        url_len: usize,
        body_ptr: *const u8,
        body_len: usize,
    );
    /// Opens a browser binary `WebSocket` (`binaryType = "arraybuffer"`).
    fn js_ws_connect(conn_id: u32, url_ptr: *const u8, url_len: usize);
    /// Sends a binary frame over an open browser `WebSocket`.
    fn js_ws_send(conn_id: u32, ptr: *const u8, len: usize);
    /// Closes a browser `WebSocket`.
    fn js_ws_close(conn_id: u32);
}

struct PendingHttp {
    req_id: u32,
    kind: HttpKind,
    lobby_q: Arc<EventQueue<LobbyEvent>>,
}

struct ActiveWs {
    conn_id: u32,
    ev_q: Arc<EventQueue<RawWsEvent>>,
    pending_join: Option<Vec<u8>>,
    open: bool,
}

struct WasmNetRegistry {
    next_id: u32,
    http_reqs: Vec<PendingHttp>,
    ws_conns: Vec<ActiveWs>,
}

impl WasmNetRegistry {
    const fn new() -> Self {
        Self {
            next_id: 1,
            http_reqs: Vec::new(),
            ws_conns: Vec::new(),
        }
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        if self.next_id == 0 {
            self.next_id = 1;
        }
        id
    }
}

static REGISTRY: Mutex<WasmNetRegistry> = Mutex::new(WasmNetRegistry::new());

#[inline]
fn lock_reg() -> std::sync::MutexGuard<'static, WasmNetRegistry> {
    REGISTRY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Returns monotonic browser time in milliseconds via imported `js_now_ms()`.
#[inline]
pub(crate) fn now_ms() -> f64 {
    let t = unsafe { js_now_ms() };
    if t.is_finite() && t >= 0.0 { t } else { 0.0 }
}

/// Dispatches an async `GET` or `POST` request to the browser `fetch()` bridge.
#[inline(never)]
pub(crate) fn http_request_wasm_async(
    method: &str,
    url: &str,
    body: Option<&[u8]>,
    kind: HttpKind,
    lobby_q: Arc<EventQueue<LobbyEvent>>,
) {
    let req_id = {
        let mut reg = lock_reg();
        let id = reg.alloc_id();
        reg.http_reqs.push(PendingHttp {
            req_id: id,
            kind,
            lobby_q,
        });
        id
    };
    if method == "POST" {
        let slice = body.unwrap_or(&[]);
        unsafe {
            js_http_post(req_id, url.as_ptr(), url.len(), slice.as_ptr(), slice.len());
        }
    } else {
        unsafe {
            js_http_get(req_id, url.as_ptr(), url.len());
        }
    }
}

/// Handle to a browser `WebSocket` session bridged via `conn_id`.
pub struct WasmWsHandle {
    conn_id: u32,
}

impl WasmWsHandle {
    #[inline(never)]
    pub(crate) fn connect(
        url: &str,
        join_bytes: Vec<u8>,
        ev_q: Arc<EventQueue<RawWsEvent>>,
    ) -> Self {
        let conn_id = {
            let mut reg = lock_reg();
            let id = reg.alloc_id();
            reg.ws_conns.push(ActiveWs {
                conn_id: id,
                ev_q,
                pending_join: if join_bytes.is_empty() {
                    None
                } else {
                    Some(join_bytes)
                },
                open: false,
            });
            id
        };
        unsafe {
            js_ws_connect(conn_id, url.as_ptr(), url.len());
        }
        Self { conn_id }
    }

    #[inline(never)]
    pub fn send_binary(&self, bytes: &[u8]) -> bool {
        let is_open = {
            let reg = lock_reg();
            reg.ws_conns
                .iter()
                .find(|c| c.conn_id == self.conn_id)
                .is_some_and(|c| c.open)
        };
        if !is_open {
            return false;
        }
        unsafe {
            js_ws_send(self.conn_id, bytes.as_ptr(), bytes.len());
        }
        true
    }

    #[inline(never)]
    pub fn close(&self) {
        let existed = {
            let mut reg = lock_reg();
            if let Some(pos) = reg.ws_conns.iter().position(|c| c.conn_id == self.conn_id) {
                reg.ws_conns.swap_remove(pos);
                true
            } else {
                false
            }
        };
        if existed {
            unsafe {
                js_ws_close(self.conn_id);
            }
        }
    }
}

impl Drop for WasmWsHandle {
    fn drop(&mut self) {
        self.close();
    }
}

// ============================================================================
// Exported C-ABI Callbacks Invoked by JS Host (`web/app.js`)
// ============================================================================

/// Called by JS when a `js_http_get` / `js_http_post` request completes (or fails with `status == 0`).
///
/// # Safety
/// If `body_len > 0`, `body_ptr` must point to `body_len` valid initialized bytes in WASM linear memory.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn of_net_http_done(
    req_id: u32,
    status: u32,
    body_ptr: *const u8,
    body_len: usize,
    rtt_ms: u32,
) {
    let body = if !body_ptr.is_null() && body_len > 0 {
        unsafe { core::slice::from_raw_parts(body_ptr, body_len) }.to_vec()
    } else {
        Vec::new()
    };

    let pending = {
        let mut reg = lock_reg();
        reg.http_reqs
            .iter()
            .position(|r| r.req_id == req_id)
            .map(|pos| reg.http_reqs.swap_remove(pos))
    };

    let Some(req) = pending else {
        return;
    };

    let res = if status == 0 {
        let msg = core::str::from_utf8(&body)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("NETWORK REQUEST FAILED");
        Err(encode_ascii_fixed::<ERROR_MSG_LEN>(msg))
    } else {
        Ok((status.min(999) as u16, body))
    };

    req.lobby_q.push(finish_http_response_with_rtt(
        req.kind,
        res,
        (rtt_ms > 0).then_some(rtt_ms),
    ));
}

/// Called by JS when `WebSocket.onopen` fires for `conn_id`.
#[unsafe(no_mangle)]
pub extern "C" fn of_net_ws_open(conn_id: u32) {
    let found = {
        let mut reg = lock_reg();
        reg.ws_conns
            .iter_mut()
            .find(|c| c.conn_id == conn_id)
            .map(|c| {
                c.open = true;
                (c.pending_join.take(), Arc::clone(&c.ev_q))
            })
    };
    let Some((pending_join, ev_q)) = found else {
        return;
    };
    if let Some(join_bytes) = pending_join
        && !join_bytes.is_empty()
    {
        unsafe {
            js_ws_send(conn_id, join_bytes.as_ptr(), join_bytes.len());
        }
    }
    ev_q.push(RawWsEvent::Connected);
}

/// Called by JS when a binary `WebSocket.onmessage` frame arrives for `conn_id`.
///
/// # Safety
/// If `len > 0`, `ptr` must point to `len` valid initialized bytes in WASM linear memory.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn of_net_ws_message(conn_id: u32, ptr: *const u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    let bytes = unsafe { core::slice::from_raw_parts(ptr, len) }.to_vec();
    let ev_q = {
        let mut reg = lock_reg();
        reg.ws_conns
            .iter_mut()
            .find(|c| c.conn_id == conn_id)
            .map(|c| {
                c.open = true;
                Arc::clone(&c.ev_q)
            })
    };
    if let Some(q) = ev_q {
        q.push(RawWsEvent::Binary(bytes));
    }
}

/// Called by JS when `WebSocket.onclose` fires for `conn_id`.
#[unsafe(no_mangle)]
pub extern "C" fn of_net_ws_close(conn_id: u32, code: u32) {
    let removed = {
        let mut reg = lock_reg();
        reg.ws_conns
            .iter()
            .position(|c| c.conn_id == conn_id)
            .map(|pos| reg.ws_conns.swap_remove(pos))
    };
    if let Some(ws) = removed {
        let reason = if code == 1000 || code == 1001 {
            "SERVER CLOSED"
        } else {
            "SERVER DISCONNECTED"
        };
        ws.ev_q
            .push(RawWsEvent::Closed(encode_ascii_fixed::<ERROR_MSG_LEN>(
                reason,
            )));
    }
}

/// Called by JS when `WebSocket.onerror` (or connection setup failure) fires for `conn_id`.
///
/// # Safety
/// If `msg_len > 0`, `msg_ptr` must point to `msg_len` valid initialized bytes in WASM linear memory.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn of_net_ws_error(conn_id: u32, msg_ptr: *const u8, msg_len: usize) {
    let msg_owned = if !msg_ptr.is_null() && msg_len > 0 {
        let raw = unsafe { core::slice::from_raw_parts(msg_ptr, msg_len) };
        core::str::from_utf8(raw).ok().map(str::to_string)
    } else {
        None
    };
    let removed = {
        let mut reg = lock_reg();
        reg.ws_conns
            .iter()
            .position(|c| c.conn_id == conn_id)
            .map(|pos| reg.ws_conns.swap_remove(pos))
    };
    if let Some(ws) = removed {
        let msg = msg_owned
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("WEBSOCKET ERROR");
        ws.ev_q
            .push(RawWsEvent::Closed(encode_ascii_fixed::<ERROR_MSG_LEN>(msg)));
    }
}
