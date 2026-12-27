#![cfg_attr(not(test), no_main)]

pub mod ai;
pub mod audio;
pub mod math;
pub mod observability;
pub mod platform;
pub mod procgen;
pub mod render;
pub mod sim;
pub mod terrain_math;
pub mod types;
pub mod world;

use core::ffi::c_void;
#[cfg(not(test))]
use core::ffi::{CStr, c_char, c_int};
use std::path::Path;
use std::time::Instant;

use crate::audio::AudioEngine;
use crate::observability::{Config, FrameMetrics, Telemetry};
use crate::platform::{PlatformWindow, probe_metal_device};
use crate::render::Renderer;
use crate::sim::Simulation;
use crate::types::{AltitudeRegime, GamePhase, InputState, Key};

const FIXED_DT: f32 = 1.0 / 60.0;

#[cfg(unix)]
unsafe extern "C" {
    fn write(fd: core::ffi::c_int, buf: *const c_void, count: usize) -> isize;
}

#[cfg_attr(test, allow(dead_code))]
#[inline(never)]
fn write_fd(fd: core::ffi::c_int, text: &str) {
    #[cfg(unix)]
    {
        let bytes = text.as_bytes();
        let mut written = 0;
        while written < bytes.len() {
            let n = unsafe {
                write(
                    fd,
                    bytes.as_ptr().add(written) as *const c_void,
                    bytes.len() - written,
                )
            };
            if n <= 0 {
                break;
            }
            written += n as usize;
        }
    }
    #[cfg(not(unix))]
    {
        use std::io::Write;
        if fd == 2 {
            let _ = std::io::stderr().write_all(text.as_bytes());
        } else {
            let _ = std::io::stdout().write_all(text.as_bytes());
        }
    }
}

#[cfg_attr(test, allow(dead_code))]
fn out_line(text: &str) {
    write_fd(1, text);
    write_fd(1, "\n");
}

#[cfg_attr(test, allow(dead_code))]
fn err_line(prefix: &str, text: &str) {
    write_fd(2, prefix);
    write_fd(2, text);
    write_fd(2, "\n");
}

/// Custom C entrypoint in non-test builds avoids linking `std::rt::lang_start` /
/// signal alt-stack runtime boilerplate while keeping `cargo test` completely standard.
#[cfg(not(test))]
#[unsafe(no_mangle)]
extern "C" fn main(argc: c_int, argv: *const *const c_char) -> c_int {
    let mut args = Vec::new();
    if argc > 1 && !argv.is_null() {
        for i in 1..(argc as isize) {
            let ptr = unsafe { *argv.offset(i) };
            if !ptr.is_null() {
                let s = unsafe { CStr::from_ptr(ptr) }
                    .to_string_lossy()
                    .into_owned();
                args.push(s);
            }
        }
    }
    match run_with_args(args) {
        Ok(()) => 0,
        Err(err) => {
            err_line("error: ", &err);
            1
        }
    }
}

#[cfg_attr(test, allow(dead_code))]
#[inline(never)]
fn run_capture_mode(
    capture_dir: &Path,
    aspect: f32,
    sim: &mut Simulation,
    renderer: &mut Renderer,
    telemetry: &mut Telemetry,
) -> Result<(), String> {
    let shots = sim.build_capture_tour(aspect);
    for shot in &shots {
        let mut filename = String::with_capacity(shot.name.len() + 4);
        filename.push_str(&shot.name);
        filename.push_str(".png");
        let out_path = capture_dir.join(filename);
        let stats = renderer.render_to_png(&shot.snapshot, &out_path)?;
        telemetry.record_event(shot.snapshot.time, "system", "capture_saved", &shot.name);
        write_fd(1, "[capture] ");
        write_fd(1, &shot.name);
        write_fd(1, " -> ");
        if let Some(p) = out_path.to_str() {
            write_fd(1, p);
        }
        write_fd(1, "\n");
        let _ = stats;
    }
    telemetry.flush_summary();
    Ok(())
}

#[cfg_attr(test, allow(dead_code))]
#[inline(never)]
fn run_bench_mode(
    bench_frames: u32,
    config: &Config,
    gpu_name: &str,
    sim: &mut Simulation,
    renderer: &mut Renderer,
    audio: &mut AudioEngine,
    telemetry: &mut Telemetry,
) {
    let aspect = (config.width as f32) / (config.height as f32).max(1.0);
    let input = InputState {
        window_width: config.width,
        window_height: config.height,
        ..InputState::default()
    };
    for _ in 0..bench_frames {
        let frame_start = Instant::now();
        let sim_start = Instant::now();
        let (events, engine_state) = sim.step(FIXED_DT, &input);
        audio.push_events(&events);
        audio.update_engine(&engine_state);
        let snap_telemetry = telemetry.snapshot();
        let snapshot = sim.build_snapshot(&snap_telemetry, aspect);
        let sim_ms = sim_start.elapsed().as_secs_f32() * 1000.0;

        let render_stats = renderer.render_frame(&snapshot);
        let frame_ms = frame_start.elapsed().as_secs_f32() * 1000.0;
        telemetry.record_frame(
            sim.time,
            FrameMetrics {
                frame_ms,
                sim_ms,
                render_ms: render_stats.render_ms,
                draw_calls: render_stats.draw_calls,
                instances: render_stats.instances,
                altitude_m: snapshot.camera_altitude,
                regime: AltitudeRegime::from_altitude(snapshot.camera_altitude),
                player_pos: snapshot.camera_eye,
            },
        );
    }
    telemetry.flush_summary();
    write_fd(1, "Metal GPU: ");
    out_line(gpu_name);
    out_line(&telemetry.summary_json());
}

#[inline]
fn handle_playing_cursor_toggle(
    is_playing: bool,
    cursor_released_by_esc: &mut bool,
    input: &mut InputState,
) {
    if !is_playing {
        return;
    }
    if input.just_pressed(Key::Escape) {
        *cursor_released_by_esc = !*cursor_released_by_esc;
    } else if *cursor_released_by_esc && input.mouse_left_pressed {
        *cursor_released_by_esc = false;
        // Swallow the re-lock click so refocusing never fires an accidental shot.
        input.mouse_left_pressed = false;
        input.mouse_left_down = false;
        input.mouse_delta = crate::math::Vec2::ZERO;
    }
}

#[cfg_attr(test, allow(dead_code))]
#[inline(never)]
fn run_interactive_mode(
    config: &Config,
    sim: &mut Simulation,
    renderer: &mut Renderer,
    audio: &mut AudioEngine,
    telemetry: &mut Telemetry,
) -> Result<(), String> {
    let mut window = PlatformWindow::new("ORBITAL FRONT", config.width, config.height)?;
    renderer.attach_metal_layer(window.metal_layer());
    let mut input = InputState {
        window_width: config.width,
        window_height: config.height,
        ..InputState::default()
    };
    let mut last_tick = Instant::now();
    let mut accumulator = 0.0f32;
    let mut cursor_released_by_esc = false;
    let mut was_playing = false;

    while window.poll_events(&mut input) {
        let frame_start = Instant::now();
        let raw_dt = last_tick.elapsed().as_secs_f32().min(0.1);
        last_tick = frame_start;
        accumulator += raw_dt;

        let sim_start = Instant::now();
        // Consume one-frame key edges & mouse deltas strictly inside the fixed-step loop so
        // high-refresh displays (>=120 Hz) never drop clicks/keys between 60 Hz simulation ticks.
        while accumulator >= FIXED_DT {
            handle_playing_cursor_toggle(was_playing, &mut cursor_released_by_esc, &mut input);
            let (events, engine_state) = sim.step(FIXED_DT, &input);
            audio.push_events(&events);
            audio.update_engine(&engine_state);
            input.begin_frame();
            accumulator -= FIXED_DT;
        }

        let (w, h) = window.drawable_size();
        renderer.resize(w, h);
        let dyn_aspect = (w as f32) / (h as f32).max(1.0);
        let snap_telemetry = telemetry.snapshot();
        let snapshot = sim.build_snapshot(&snap_telemetry, dyn_aspect);
        let is_playing = snapshot.hud.game_phase == GamePhase::Playing;
        if !is_playing || !was_playing {
            cursor_released_by_esc = false;
        }
        was_playing = is_playing;
        window.set_cursor_locked(is_playing && !cursor_released_by_esc);
        let sim_ms = sim_start.elapsed().as_secs_f32() * 1000.0;

        let render_stats = renderer.render_frame(&snapshot);
        let frame_ms = frame_start.elapsed().as_secs_f32() * 1000.0;

        telemetry.record_frame(
            sim.time,
            FrameMetrics {
                frame_ms,
                sim_ms,
                render_ms: render_stats.render_ms,
                draw_calls: render_stats.draw_calls,
                instances: render_stats.instances,
                altitude_m: snapshot.camera_altitude,
                regime: AltitudeRegime::from_altitude(snapshot.camera_altitude),
                player_pos: snapshot.camera_eye,
            },
        );
    }

    telemetry.flush_summary();
    Ok(())
}

#[cfg_attr(test, allow(dead_code))]
#[inline(never)]
fn run_with_args(args: Vec<String>) -> Result<(), String> {
    let config = Config::from_args(args)?;
    if config.show_help {
        out_line(Config::usage());
        return Ok(());
    }

    let log_stride = if config.bench_frames.is_some() { 1 } else { 15 };
    let mut telemetry = Telemetry::new(config.telemetry_log.as_ref(), log_stride)?;

    let gpu_name = probe_metal_device()?;
    telemetry.record_event(0.0, "system", "metal_device", &gpu_name);

    let meshes = procgen::build_all_meshes(config.seed);
    let mut renderer = Renderer::new(config.width, config.height, config.is_headless())?;
    renderer.upload_meshes(&meshes);

    let mut audio = AudioEngine::new(config.is_headless());
    let mut sim = Simulation::new(config.seed);
    let aspect = (config.width as f32) / (config.height as f32).max(1.0);

    let result = if let Some(capture_dir) = &config.capture_dir {
        run_capture_mode(capture_dir, aspect, &mut sim, &mut renderer, &mut telemetry)
    } else if let Some(bench_frames) = config.bench_frames {
        run_bench_mode(
            bench_frames,
            &config,
            &gpu_name,
            &mut sim,
            &mut renderer,
            &mut audio,
            &mut telemetry,
        );
        Ok(())
    } else {
        run_interactive_mode(&config, &mut sim, &mut renderer, &mut audio, &mut telemetry)
    };

    audio.shutdown();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn metal_device_smoke_test() {
        let device_name = crate::platform::probe_metal_device()
            .expect("MTLCreateSystemDefaultDevice must succeed on macOS with Metal GPU");
        assert!(
            !device_name.is_empty(),
            "Metal device name must be non-empty"
        );
        eprintln!("Detected Metal GPU: {device_name}");
    }

    #[test]
    fn relock_click_after_esc_is_swallowed_during_playing() {
        let mut released = false;
        let mut input = InputState::default();

        // Esc during Playing releases cursor lock
        input.set_key(Key::Escape, true);
        handle_playing_cursor_toggle(true, &mut released, &mut input);
        assert!(released);
        input.begin_frame();

        // Clicking LMB to re-lock clears released flag AND swallows the click + drag nudge
        input.set_mouse_left(true);
        input.mouse_delta = crate::math::Vec2::new(6.0, -4.0);
        handle_playing_cursor_toggle(true, &mut released, &mut input);
        assert!(!released);
        assert!(!input.mouse_left_pressed);
        assert!(!input.mouse_left_down);
        assert_eq!(input.mouse_delta, crate::math::Vec2::ZERO);
        input.begin_frame();

        // Subsequent normal click while locked is NOT swallowed
        input.set_mouse_left(true);
        handle_playing_cursor_toggle(true, &mut released, &mut input);
        assert!(!released);
        assert!(input.mouse_left_pressed);
        assert!(input.mouse_left_down);

        // Esc on Title screen does not toggle cursor release
        input.begin_frame();
        input.set_key(Key::Escape, false);
        input.set_key(Key::Escape, true);
        handle_playing_cursor_toggle(false, &mut released, &mut input);
        assert!(!released);
    }
}
