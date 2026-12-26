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

use std::process::ExitCode;
use std::time::Instant;

use crate::audio::AudioEngine;
use crate::observability::{Config, FrameMetrics, Telemetry};
use crate::platform::{PlatformWindow, probe_metal_device};
use crate::render::Renderer;
use crate::sim::Simulation;
use crate::types::{AltitudeRegime, InputState};

const FIXED_DT: f32 = 1.0 / 60.0;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let config = Config::from_env()?;
    if config.show_help {
        println!("{}", Config::usage());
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

    // Mode 1: Deterministic offscreen visual verification capture tour
    if let Some(capture_dir) = &config.capture_dir {
        let shots = sim.build_capture_tour(aspect);
        for shot in &shots {
            let out_path = capture_dir.join(format!("{}.png", shot.name));
            let stats = renderer.render_to_png(&shot.snapshot, &out_path)?;
            telemetry.record_event(
                shot.snapshot.time,
                "system",
                "capture_saved",
                &format!("{} ({} inst)", out_path.display(), stats.instances),
            );
            println!(
                "[capture] {} -> {} ({} instances)",
                shot.name,
                out_path.display(),
                stats.instances
            );
        }
        telemetry.flush_summary();
        audio.shutdown();
        return Ok(());
    }

    // Mode 2: Headless performance benchmark
    if let Some(bench_frames) = config.bench_frames {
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
        println!("Metal GPU: {gpu_name}");
        println!("{}", telemetry.summary_json());
        audio.shutdown();
        return Ok(());
    }

    // Mode 3: Interactive macOS Metal window loop
    let mut window = PlatformWindow::new("ORBITAL FRONT", config.width, config.height)?;
    renderer.attach_metal_layer(window.metal_layer());
    let mut input = InputState {
        window_width: config.width,
        window_height: config.height,
        ..InputState::default()
    };
    let mut last_tick = Instant::now();
    let mut accumulator = 0.0f32;

    while window.poll_events(&mut input) {
        let frame_start = Instant::now();
        let raw_dt = last_tick.elapsed().as_secs_f32().min(0.1);
        last_tick = frame_start;
        accumulator += raw_dt;

        let sim_start = Instant::now();
        while accumulator >= FIXED_DT {
            let (events, engine_state) = sim.step(FIXED_DT, &input);
            audio.push_events(&events);
            audio.update_engine(&engine_state);
            accumulator -= FIXED_DT;
        }
        let (w, h) = window.drawable_size();
        renderer.resize(w, h);
        let dyn_aspect = (w as f32) / (h as f32).max(1.0);
        let snap_telemetry = telemetry.snapshot();
        let snapshot = sim.build_snapshot(&snap_telemetry, dyn_aspect);
        window.set_cursor_locked(snapshot.hud.game_phase == crate::types::GamePhase::Playing);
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
        input.begin_frame();
    }

    telemetry.flush_summary();
    audio.shutdown();
    Ok(())
}

#[cfg(test)]
mod tests {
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
}
