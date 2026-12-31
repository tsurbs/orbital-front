//! Standalone pure-Rust authoritative multiplayer server entrypoint for Google Cloud Run.

mod http;
mod protocol;
mod room;
mod ws;

use std::env;

use crate::http::RunningServer;
use crate::room::BrokerConfig;

fn main() {
    let port: u16 = env::var("PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(8080);
    let bind_addr = format!("0.0.0.0:{port}");

    let server = match RunningServer::bind(&bind_addr, BrokerConfig::default()) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("orbital-front-server failed to bind {bind_addr}: {err}");
            std::process::exit(1);
        }
    };

    eprintln!(
        "orbital-front-server listening on {} (protocol v{}, {} Hz)",
        server.local_addr,
        protocol::PROTOCOL_VERSION,
        room::TICK_RATE_HZ
    );
    server.wait_forever();
}
