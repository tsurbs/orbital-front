#![allow(dead_code)]

pub mod protocol;

/// Default live Google Cloud Run WebSocket endpoint (`wss://`, project `orbital-front-mp`, `us-east1`).
pub const DEFAULT_SERVER_URL: &str = "wss://orbital-front-mp-124864086606.us-east1.run.app";

/// Default live Google Cloud Run HTTPS lobby endpoint (`https://`, project `orbital-front-mp`, `us-east1`).
pub const DEFAULT_HTTP_URL: &str = "https://orbital-front-mp-124864086606.us-east1.run.app";
