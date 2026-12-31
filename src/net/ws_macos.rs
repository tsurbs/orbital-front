//! Native macOS `NSURLSessionWebSocketTask` + `NSURLSessionDataTask` backend
//! via typed `objc2-foundation` + `block2` (`RcBlock`).
//!
//! Handles TLS 1.3, HTTP/1.1 WebSocket upgrade, binary frames, and HTTPS REST lobby queries
//! natively through Apple's URL Loading System with zero third-party TLS/HTTP crate bloat.

#![cfg(target_os = "macos")]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use block2::RcBlock;
use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2_foundation::{
    NSData, NSError, NSHTTPURLResponse, NSMutableURLRequest, NSString, NSURL,
    NSURLRequestCachePolicy, NSURLResponse, NSURLSession, NSURLSessionConfiguration,
    NSURLSessionWebSocketCloseCode, NSURLSessionWebSocketMessage, NSURLSessionWebSocketMessageType,
    NSURLSessionWebSocketTask,
};

use crate::net::protocol::{ERROR_MSG_LEN, encode_ascii_fixed};
use crate::net::transport::RawWsEvent;

#[inline(never)]
fn make_ephemeral_session(timeout_sec: f64) -> Retained<NSURLSession> {
    let cfg = NSURLSessionConfiguration::ephemeralSessionConfiguration();
    cfg.setRequestCachePolicy(NSURLRequestCachePolicy::ReloadIgnoringLocalCacheData);
    cfg.setTimeoutIntervalForRequest(timeout_sec);
    NSURLSession::sessionWithConfiguration(&cfg)
}

/// Executes an async non-blocking HTTPS/HTTP request via `NSURLSessionDataTask` and invokes
/// `on_done` on Foundation's background delegate queue.
#[inline(never)]
pub fn http_request_macos_async<F>(method: &'static str, url: &str, body: Option<&[u8]>, on_done: F)
where
    F: FnOnce(Result<(u16, Vec<u8>), [u8; ERROR_MSG_LEN]>) + Send + 'static,
{
    let cb = Arc::new(Mutex::new(Some(on_done)));
    autoreleasepool(|_| {
        let ns_url_str = NSString::from_str(url);
        let Some(ns_url) = NSURL::URLWithString(&ns_url_str) else {
            if let Ok(mut guard) = cb.lock()
                && let Some(f) = guard.take()
            {
                f(Err(encode_ascii_fixed("INVALID URL")));
            }
            return;
        };

        let req = NSMutableURLRequest::requestWithURL_cachePolicy_timeoutInterval(
            &ns_url,
            NSURLRequestCachePolicy::ReloadIgnoringLocalCacheData,
            10.0,
        );
        req.setHTTPMethod(&NSString::from_str(method));
        let accept_val = NSString::from_str("application/json");
        let accept_hdr = NSString::from_str("Accept");
        req.setValue_forHTTPHeaderField(Some(&accept_val), &accept_hdr);
        if let Some(bytes) = body {
            let ct_val = NSString::from_str("application/json");
            let ct_hdr = NSString::from_str("Content-Type");
            req.setValue_forHTTPHeaderField(Some(&ct_val), &ct_hdr);
            let ns_body = NSData::with_bytes(bytes);
            req.setHTTPBody(Some(&ns_body));
        }

        let session = make_ephemeral_session(10.0);
        let session_done = session.clone();
        let cb_done = Arc::clone(&cb);
        let block = RcBlock::new(
            move |data_ptr: *mut NSData, resp_ptr: *mut NSURLResponse, err_ptr: *mut NSError| {
                autoreleasepool(|_| {
                    let result = if !err_ptr.is_null() {
                        let desc = unsafe { &*err_ptr }.localizedDescription().to_string();
                        Err(encode_ascii_fixed(if desc.is_empty() {
                            "NETWORK REQUEST FAILED"
                        } else {
                            &desc
                        }))
                    } else {
                        let status = if !resp_ptr.is_null() {
                            let resp = unsafe { &*resp_ptr };
                            resp.downcast_ref::<NSHTTPURLResponse>()
                                .map_or(200u16, |http| http.statusCode().clamp(0, 999) as u16)
                        } else {
                            200u16
                        };
                        let bytes = if !data_ptr.is_null() {
                            unsafe { &*data_ptr }.to_vec()
                        } else {
                            Vec::new()
                        };
                        Ok((status, bytes))
                    };
                    if let Ok(mut guard) = cb_done.lock()
                        && let Some(f) = guard.take()
                    {
                        f(result);
                    }
                    session_done.finishTasksAndInvalidate();
                });
            },
        );

        let task = unsafe { session.dataTaskWithRequest_completionHandler(&req, &block) };
        task.resume();
    });
}

struct MacOsWsInner {
    session: Retained<NSURLSession>,
    task: Retained<NSURLSessionWebSocketTask>,
    ev_tx: Sender<RawWsEvent>,
    connected_emitted: AtomicBool,
    closed: AtomicBool,
}

impl MacOsWsInner {
    fn emit_connected_once(&self) {
        if !self.connected_emitted.swap(true, Ordering::SeqCst) {
            let _ = self.ev_tx.send(RawWsEvent::Connected);
        }
    }

    fn emit_closed_once(&self, msg: &str) {
        if !self.closed.swap(true, Ordering::SeqCst) {
            let _ = self
                .ev_tx
                .send(RawWsEvent::Closed(encode_ascii_fixed::<ERROR_MSG_LEN>(msg)));
        }
    }
}

/// Handle to a native Apple `NSURLSessionWebSocketTask` binary WebSocket connection (`wss://`).
pub struct MacOsWsHandle {
    inner: Arc<MacOsWsInner>,
}

impl MacOsWsHandle {
    #[inline(never)]
    pub(crate) fn connect(
        url: &str,
        join_bytes: Vec<u8>,
        ev_tx: Sender<RawWsEvent>,
    ) -> Option<Self> {
        autoreleasepool(|_| {
            let ns_url_str = NSString::from_str(url);
            let Some(ns_url) = NSURL::URLWithString(&ns_url_str) else {
                let _ = ev_tx.send(RawWsEvent::Closed(encode_ascii_fixed("INVALID WS URL")));
                return None;
            };
            let session = make_ephemeral_session(30.0);
            let task = session.webSocketTaskWithURL(&ns_url);
            task.setMaximumMessageSize(65536);

            let inner = Arc::new(MacOsWsInner {
                session,
                task,
                ev_tx,
                connected_emitted: AtomicBool::new(false),
                closed: AtomicBool::new(false),
            });

            inner.task.resume();
            schedule_receive(Arc::clone(&inner));
            let handle = Self { inner };
            if !join_bytes.is_empty() {
                handle.send_binary_inner(&join_bytes, true);
            } else {
                handle.inner.emit_connected_once();
            }
            Some(handle)
        })
    }

    #[inline(never)]
    fn send_binary_inner(&self, bytes: &[u8], mark_connected: bool) -> bool {
        if self.inner.closed.load(Ordering::Relaxed) {
            return false;
        }
        autoreleasepool(|_| {
            let ns_data = NSData::with_bytes(bytes);
            let msg = NSURLSessionWebSocketMessage::initWithData(
                NSURLSessionWebSocketMessage::alloc(),
                &ns_data,
            );
            let inner = Arc::clone(&self.inner);
            let block = RcBlock::new(move |err_ptr: *mut NSError| {
                autoreleasepool(|_| {
                    if !err_ptr.is_null() {
                        let desc = unsafe { &*err_ptr }.localizedDescription().to_string();
                        inner.emit_closed_once(if desc.is_empty() {
                            "WS SEND FAILED"
                        } else {
                            &desc
                        });
                    } else if mark_connected {
                        inner.emit_connected_once();
                    }
                });
            });
            unsafe {
                self.inner.task.sendMessage_completionHandler(&msg, &block);
            }
        });
        true
    }

    pub fn send_binary(&self, bytes: &[u8]) -> bool {
        self.send_binary_inner(bytes, false)
    }

    #[inline(never)]
    pub fn close(&self) {
        if !self.inner.closed.swap(true, Ordering::SeqCst) {
            autoreleasepool(|_| {
                self.inner.task.cancelWithCloseCode_reason(
                    NSURLSessionWebSocketCloseCode::NormalClosure,
                    None,
                );
                self.inner.session.invalidateAndCancel();
            });
        }
    }
}

impl Drop for MacOsWsHandle {
    fn drop(&mut self) {
        self.close();
    }
}

#[inline(never)]
fn schedule_receive(inner: Arc<MacOsWsInner>) {
    if inner.closed.load(Ordering::Relaxed) {
        return;
    }
    let inner_cb = Arc::clone(&inner);
    let block = RcBlock::new(
        move |msg_ptr: *mut NSURLSessionWebSocketMessage, err_ptr: *mut NSError| {
            autoreleasepool(|_| {
                if !err_ptr.is_null() {
                    let desc = unsafe { &*err_ptr }.localizedDescription().to_string();
                    inner_cb.emit_closed_once(if desc.is_empty() {
                        "SERVER DISCONNECTED"
                    } else {
                        &desc
                    });
                    return;
                }
                if inner_cb.closed.load(Ordering::Relaxed) {
                    return;
                }
                inner_cb.emit_connected_once();
                if !msg_ptr.is_null() {
                    let msg = unsafe { &*msg_ptr };
                    if msg.r#type() == NSURLSessionWebSocketMessageType::Data
                        && let Some(data) = msg.data()
                        && inner_cb
                            .ev_tx
                            .send(RawWsEvent::Binary(data.to_vec()))
                            .is_err()
                    {
                        inner_cb.closed.store(true, Ordering::SeqCst);
                        return;
                    }
                }
                schedule_receive(Arc::clone(&inner_cb));
            });
        },
    );
    unsafe {
        inner.task.receiveMessageWithCompletionHandler(&block);
    }
}
