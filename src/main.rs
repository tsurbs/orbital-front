#![cfg_attr(not(test), no_main)]

use core::ffi::c_void;
#[cfg(not(test))]
use core::ffi::{CStr, c_char, c_int};
use std::path::Path;
use std::time::Instant;

use orbital_front::audio::AudioEngine;
use orbital_front::observability::{Config, FrameMetrics, Telemetry};
use orbital_front::platform::{HapticsEngine, PlatformWindow, probe_metal_device};
use orbital_front::procgen;
use orbital_front::render::Renderer;
use orbital_front::sim::Simulation;
use orbital_front::types::{AltitudeRegime, GamePhase, InputState};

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
        if shot.snapshot.hud.game_phase != GamePhase::Campaign {
            renderer.update_grass(
                &sim.world,
                shot.snapshot.camera_eye,
                shot.snapshot.camera_altitude,
            );
        }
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
        let (cues, engine_state) = sim.step(FIXED_DT, &input);
        audio.push_cues(&cues);
        audio.update_engine(&engine_state);
        let snap_telemetry = telemetry.snapshot();
        let snapshot = sim.build_snapshot(&snap_telemetry, aspect);
        let sim_ms = sim_start.elapsed().as_secs_f32() * 1000.0;

        if snapshot.hud.game_phase != GamePhase::Campaign {
            renderer.update_grass(&sim.world, snapshot.camera_eye, snapshot.camera_altitude);
        }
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
    sim.enable_native_controls_persistence();
    sim.enable_native_campaign_persistence();
    let mut haptics = HapticsEngine::new(!config.no_haptics, config.is_headless());
    let mut input = InputState {
        window_width: config.width,
        window_height: config.height,
        ..InputState::default()
    };
    let mut last_tick = Instant::now();
    let mut accumulator = 0.0f32;
    let mut uploaded_map_rev = sim.map_generation_rev;

    while window.poll_events(&mut input) {
        let frame_start = Instant::now();
        let raw_dt = last_tick.elapsed().as_secs_f32().min(0.1);
        last_tick = frame_start;
        accumulator += raw_dt;

        let sim_start = Instant::now();
        // Consume one-frame key edges & mouse deltas strictly inside the fixed-step loop so
        // high-refresh displays (>=120 Hz) never drop clicks/keys between 60 Hz simulation ticks.
        while accumulator >= FIXED_DT {
            let (cues, engine_state) = sim.step(FIXED_DT, &input);
            audio.push_cues(&cues);
            audio.update_engine(&engine_state);
            haptics.set_enabled(sim.haptics_enabled);
            haptics.queue_pending(sim.take_haptics());
            input.begin_frame();
            accumulator -= FIXED_DT;
        }
        let _ = haptics.flush(raw_dt);
        sim.flush_native_campaign_if_dirty();

        // Live < 5 ms GPU hot-swap of Terrain & PlanetSphere on Title reroll (N/B/M) or Rematch (R)
        if sim.map_generation_rev != uploaded_map_rev {
            let map_meshes = procgen::build_map_meshes(&sim.world.map);
            renderer.upload_meshes(&map_meshes);
            uploaded_map_rev = sim.map_generation_rev;
            telemetry.record_event(sim.time, "map", "generated", sim.world.map.biome.cli_key());
        }

        let (w, h) = window.drawable_size();
        renderer.resize(w, h);
        let dyn_aspect = (w as f32) / (h as f32).max(1.0);
        let snap_telemetry = telemetry.snapshot();
        let snapshot = sim.build_snapshot(&snap_telemetry, dyn_aspect);
        window.set_cursor_locked(snapshot.hud.game_phase == GamePhase::Playing);
        let sim_ms = sim_start.elapsed().as_secs_f32() * 1000.0;

        if snapshot.hud.game_phase != GamePhase::Campaign {
            renderer.update_grass(&sim.world, snapshot.camera_eye, snapshot.camera_altitude);
        }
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

    let mut sim = Simulation::new_with_overrides(config.seed, config.map_overrides);
    sim.set_haptics_enabled(!config.no_haptics);
    sim.mp.configure(
        &config.server_url,
        config.player_name.as_deref(),
        config.mp_no_bots,
    );
    if config.multiplayer || config.room_code.is_some() {
        let target_room = config.room_code.as_deref().unwrap_or("QUICK");
        sim.start_multiplayer_room(target_room);
    }
    telemetry.record_event(0.0, "map", "generated", sim.world.map.biome.cli_key());

    let meshes = procgen::build_all_meshes(&sim.world.map);
    let mut renderer = Renderer::new(config.width, config.height, config.is_headless())?;
    renderer.upload_meshes(&meshes);

    let mut audio = AudioEngine::new(config.is_headless());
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
    #[cfg(target_os = "macos")]
    #[test]
    fn metal_device_smoke_test() {
        let device_name = orbital_front::platform::probe_metal_device()
            .expect("MTLCreateSystemDefaultDevice must succeed on macOS with Metal GPU");
        assert!(
            !device_name.is_empty(),
            "Metal device name must be non-empty"
        );
        eprintln!("Detected Metal GPU: {device_name}");
    }
}
