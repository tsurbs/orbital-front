#![allow(dead_code)]

pub mod protocol;
pub mod transport;
#[cfg(target_os = "android")]
pub mod ws_android;
#[cfg(target_os = "macos")]
pub mod ws_macos;
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
pub mod ws_plain;
#[cfg(target_arch = "wasm32")]
pub mod ws_wasm;

/// Default live Google Cloud Run WebSocket endpoint (`wss://`, project `orbital-front-mp`, `us-east1`).
pub const DEFAULT_SERVER_URL: &str = "wss://orbital-front-mp-124864086606.us-east1.run.app";

/// Default live Google Cloud Run HTTPS lobby endpoint (`https://`, project `orbital-front-mp`, `us-east1`).
pub const DEFAULT_HTTP_URL: &str = "https://orbital-front-mp-124864086606.us-east1.run.app";

pub use transport::{
    ConnectionState, LobbyEvent, NetClient, NetEvent, RoomCreateParams, RoomCreated, RoomSummary,
    ServerHealth, build_ws_room_url, ws_to_http_url,
};
