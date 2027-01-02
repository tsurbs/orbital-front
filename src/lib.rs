//! ORBITAL FRONT shared pure-Rust game engine library.
//!
//! Compiles both for native macOS Metal (`src/main.rs`) and `wasm32-unknown-unknown`
//! (`web/wasm/Cargo.toml`) with zero external browser/WASM binding crates.

pub mod ai;
#[cfg(target_os = "android")]
pub mod android;
pub mod audio;
pub mod campaign;
pub mod controls;
pub mod math;
pub mod net;
pub mod observability;
pub mod physics;
pub mod platform;
pub mod procgen;
pub mod render;
pub mod sim;
pub mod terrain_math;
pub mod types;
#[cfg(target_arch = "wasm32")]
pub mod web;
pub mod world;
