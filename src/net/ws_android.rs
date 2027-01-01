//! Zero-bloat Android Kotlin/OkHttp `HttpWsBridge` multiplayer transport backend.
//!
//! Mirrors `src/net/ws_wasm.rs` cleanly under `#[cfg(target_os = "android")]`:
//! uses the `JavaVM*` + global `jclass` ref to `com/theourban/orbitalfront/HttpWsBridge`
//! cached during `JNI_OnLoad` to invoke 5 `@JvmStatic` Kotlin methods (`httpGet`,
//! `httpPost`, `wsConnect`, `wsSend`, `wsClose`), and receives async responses via 5
//! `NativeBridge` JNI callbacks feeding directly into [`crate::net::transport::NetClient`].

#![cfg(target_os = "android")]

use std::sync::{Arc, Mutex};

use crate::android::jni_bridge;
use crate::net::protocol::{ERROR_MSG_LEN, encode_ascii_fixed};
use crate::net::transport::{
    EventQueue, HttpKind, LobbyEvent, RawWsEvent, finish_http_response_with_rtt,
};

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

struct AndroidNetRegistry {
    next_id: u32,
    http_reqs: Vec<PendingHttp>,
    ws_conns: Vec<ActiveWs>,
}

impl AndroidNetRegistry {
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

static REGISTRY: Mutex<AndroidNetRegistry> = Mutex::new(AndroidNetRegistry::new());

#[inline]
fn lock_reg() -> std::sync::MutexGuard<'static, AndroidNetRegistry> {
    REGISTRY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Dispatches an async HTTP(S) `GET` or `POST` request to Kotlin `HttpWsBridge`.
#[inline(never)]
pub(crate) fn http_request_android_async(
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
            lobby_q: Arc::clone(&lobby_q),
        });
        id
    };

    let dispatched = if method == "POST" {
        let body_str = body
            .and_then(|b| core::str::from_utf8(b).ok())
            .unwrap_or("");
        jni_bridge::call_http_post(req_id as i32, url, body_str)
    } else {
        jni_bridge::call_http_get(req_id as i32, url)
    };

    if !dispatched {
        let removed = {
            let mut reg = lock_reg();
            reg.http_reqs
                .iter()
                .position(|r| r.req_id == req_id)
                .map(|pos| reg.http_reqs.swap_remove(pos))
        };
        if let Some(req) = removed {
            req.lobby_q.push(finish_http_response_with_rtt(
                req.kind,
                Err(encode_ascii_fixed::<ERROR_MSG_LEN>(
                    "ANDROID NET BRIDGE UNAVAILABLE",
                )),
                None,
            ));
        }
    }
}

/// Handle to an Android Kotlin/OkHttp binary WebSocket session bridged via `conn_id`.
pub struct AndroidWsHandle {
    conn_id: u32,
}

impl AndroidWsHandle {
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
                ev_q: Arc::clone(&ev_q),
                pending_join: if join_bytes.is_empty() {
                    None
                } else {
                    Some(join_bytes)
                },
                open: false,
            });
            id
        };

        if !jni_bridge::call_ws_connect(conn_id as i32, url) {
            let removed = {
                let mut reg = lock_reg();
                reg.ws_conns
                    .iter()
                    .position(|c| c.conn_id == conn_id)
                    .map(|pos| reg.ws_conns.swap_remove(pos))
            };
            if let Some(ws) = removed {
                ws.ev_q
                    .push(RawWsEvent::Closed(encode_ascii_fixed::<ERROR_MSG_LEN>(
                        "ANDROID WS BRIDGE UNAVAILABLE",
                    )));
            }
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
        jni_bridge::call_ws_send(self.conn_id as i32, bytes)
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
            let _ = jni_bridge::call_ws_close(self.conn_id as i32);
        }
    }
}

impl Drop for AndroidWsHandle {
    fn drop(&mut self) {
        self.close();
    }
}

// ============================================================================
// Inbound Callbacks Invoked by `NativeBridge.nativeNet*` JNI Exports
// ============================================================================

/// Delivers completion of an async `httpGet` / `httpPost` request (`status == 0` on network failure).
pub(crate) fn on_http_done(req_id: u32, status: u32, body: Vec<u8>, rtt_ms: u32) {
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

/// Signals WebSocket open; flushes any queued `ClientMsg::Join` immediately via `HttpWsBridge.wsSend`.
pub(crate) fn on_ws_open(conn_id: u32) {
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
        let _ = jni_bridge::call_ws_send(conn_id as i32, &join_bytes);
    }
    ev_q.push(RawWsEvent::Connected);
}

/// Delivers an incoming binary WebSocket frame to `NetClient`.
pub(crate) fn on_ws_message(conn_id: u32, bytes: Vec<u8>) {
    if bytes.is_empty() {
        return;
    }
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

/// Signals WebSocket closure with RFC 6455 status `code`.
pub(crate) fn on_ws_close(conn_id: u32, code: u32) {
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

/// Signals WebSocket error (or connection failure) with optional UTF-8 message.
pub(crate) fn on_ws_error(conn_id: u32, msg: Option<&str>) {
    let removed = {
        let mut reg = lock_reg();
        reg.ws_conns
            .iter()
            .position(|c| c.conn_id == conn_id)
            .map(|pos| reg.ws_conns.swap_remove(pos))
    };
    if let Some(ws) = removed {
        let reason = msg
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("WEBSOCKET ERROR");
        ws.ev_q
            .push(RawWsEvent::Closed(encode_ascii_fixed::<ERROR_MSG_LEN>(
                reason,
            )));
    }
}
