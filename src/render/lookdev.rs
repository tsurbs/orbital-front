//! Opt-in look-development capture harness (PRD 044).
//!
//! Renders deterministic eye-height, close ground, low-flight (~60 m) and indoor views for the
//! main biomes so texture / ground-cover changes can be compared before vs after:
//!
//! ```text
//! LOOKDEV_DIR=/abs/out cargo test --release lookdev_capture -- --ignored --nocapture
//! ```
//!
//! Optional `LOOKDEV_W` / `LOOKDEV_H` override the default `1920x1080` resolution.

use std::path::PathBuf;

use crate::math::{Vec2, Vec3};
use crate::render::Renderer;
use crate::sim::{CameraOverride, Simulation};
use crate::terrain_math::{BiomeId, BuildingDensity, MapOverrides, MapSize, WeatherKind};
use crate::types::{GamePhase, InputState, TelemetrySnapshot};

fn env_u32(key: &str, default: u32) -> u32 {
    std::env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn cam(eye: Vec3, target: Vec3, fov_deg: f32) -> CameraOverride {
    CameraOverride {
        eye,
        target,
        up: Vec3::Y,
        fov_deg,
        reentry_intensity: 0.0,
        speed_factor: 0.0,
        damage_flash: 0.0,
    }
}

/// Picks a deterministic open, walkable, gently sloped outdoor spot `50..140 m` from the
/// central Command Post that is clear of buildings, corridors and liquids.
fn pick_open_ground(sim: &Simulation) -> (Vec3, Vec2) {
    let w = &sim.world;
    let center = w.command_posts[w.map.center_cp_idx()].position;
    let mut best = (
        Vec3::new(center.x + 60.0, center.y, center.z),
        Vec2::X,
        f32::MIN,
    );
    for ri in 0..6 {
        let r = 50.0 + ri as f32 * 18.0;
        for k in 0..24 {
            let a = k as f32 * (core::f32::consts::TAU / 24.0) + w.map.axis_yaw;
            let (sa, ca) = a.sin_cos();
            let x = center.x + ca * r;
            let z = center.z + sa * r;
            let (y, n) = w.terrain.sample(&w.map, x, z);
            if n.y < 0.93 || w.arch.overlaps_footprint(x, z, 10.0) {
                continue;
            }
            if w.map.liquid_level.is_some_and(|l| y < l + 1.5) {
                continue;
            }
            let corr = w.map.min_corridor_dist(x, z);
            // Look tangentially so the view sweeps across open terrain toward the CP flank.
            let dir = Vec2::new(-sa, ca)
                .lerp(Vec2::new(-ca, -sa), 0.35)
                .normalize_or_zero();
            let ahead = w.terrain.height(&w.map, x + dir.x * 30.0, z + dir.y * 30.0);
            let score = n.y * 40.0 + corr.min(40.0) * 0.5 - (ahead - y).abs() * 0.8 - r * 0.05;
            if score > best.2 {
                best = (Vec3::new(x, y, z), dir, score);
            }
        }
    }
    (best.0, best.1)
}

fn render_outdoor_biome(out: &std::path::Path, w: u32, h: u32, key: &str, biome: BiomeId) {
    let overrides = MapOverrides {
        biome: Some(biome),
        building_density: Some(BuildingDensity::Mixed),
        map_size: Some(MapSize::Medium),
        weather: Some(WeatherKind::Clear),
        ..MapOverrides::default()
    };
    let mut sim = Simulation::new_with_overrides(42, overrides);
    let mut renderer = Renderer::new(w, h, true).expect("renderer");
    renderer.upload_meshes(&crate::procgen::build_all_meshes(&sim.world.map));
    sim.game_phase = GamePhase::Playing;
    let idle = InputState::default();
    for _ in 0..30 {
        sim.step(1.0 / 60.0, &idle);
    }
    let aspect = w as f32 / h as f32;
    let tel = TelemetrySnapshot::default();
    let (g, dir) = pick_open_ground(&sim);
    let d3 = Vec3::new(dir.x, 0.0, dir.y);
    let right = Vec3::new(-dir.y, 0.0, dir.x);
    let th = |p: Vec3| sim.world.terrain.height(&sim.world.map, p.x, p.z);

    let eye = g + Vec3::Y * 1.7;
    let tgt = g + d3 * 40.0;
    let shots = [
        (
            "eye",
            cam(eye, Vec3::new(tgt.x, th(tgt) + 1.0, tgt.z), 70.0),
        ),
        ("down", cam(eye, g + d3 * 1.9 + right * 0.3, 70.0)),
        ("flight60", {
            let e = g - d3 * 90.0;
            let e = Vec3::new(e.x, th(e) + 60.0, e.z);
            let t = g + d3 * 40.0;
            cam(e, Vec3::new(t.x, th(t), t.z), 68.0)
        }),
    ];
    for (name, c) in shots {
        let snap = sim.build_snapshot_with_override(&tel, aspect, Some(&c));
        let p = out.join(format!("{key}_{name}.png"));
        renderer.update_grass(&sim.world, snap.camera_eye, snap.camera_altitude);
        renderer.render_to_png(&snap, &p).expect("png");
        eprintln!("[lookdev] {}", p.display());
    }
}

fn render_indoor(out: &std::path::Path, w: u32, h: u32) {
    let overrides = MapOverrides {
        building_density: Some(BuildingDensity::Indoor),
        map_size: Some(MapSize::Medium),
        ..MapOverrides::default()
    };
    let mut sim = Simulation::new_with_overrides(42, overrides);
    let mut renderer = Renderer::new(w, h, true).expect("renderer");
    renderer.upload_meshes(&crate::procgen::build_all_meshes(&sim.world.map));
    let shots = sim.build_capture_tour(w as f32 / h as f32);
    if let Some(shot) = shots.get(1) {
        let p = out.join("indoor.png");
        renderer.update_grass(
            &sim.world,
            shot.snapshot.camera_eye,
            shot.snapshot.camera_altitude,
        );
        renderer.render_to_png(&shot.snapshot, &p).expect("png");
        eprintln!("[lookdev] {}", p.display());
    }
}

#[test]
#[ignore = "opt-in look-dev capture; set LOOKDEV_DIR"]
fn lookdev_capture() {
    let Some(dir) = std::env::var_os("LOOKDEV_DIR").map(PathBuf::from) else {
        eprintln!("LOOKDEV_DIR not set; skipping");
        return;
    };
    std::fs::create_dir_all(&dir).expect("mkdir");
    let w = env_u32("LOOKDEV_W", 1920);
    let h = env_u32("LOOKDEV_H", 1080);
    let only = std::env::var("LOOKDEV_ONLY").unwrap_or_default();
    for (key, biome) in [
        ("highland", BiomeId::VerdantHigh),
        ("canyon", BiomeId::RedCanyon),
        ("cryo", BiomeId::CryoTundra),
        ("volcanic", BiomeId::VolcanicAsh),
        ("dusk", BiomeId::DuskSaltFlat),
    ] {
        if only.is_empty() || only.split(',').any(|o| o == key) {
            render_outdoor_biome(&dir, w, h, key, biome);
        }
    }
    if only.is_empty() || only.contains("indoor") {
        render_indoor(&dir, w, h);
    }
}

#[test]
#[ignore = "opt-in eye-height grass FPS benchmark"]
fn grass_eye_height_bench() {
    let overrides = MapOverrides {
        biome: Some(BiomeId::VerdantHigh),
        building_density: Some(BuildingDensity::Mixed),
        map_size: Some(MapSize::Medium),
        weather: Some(WeatherKind::Clear),
        ..MapOverrides::default()
    };
    let mut sim = Simulation::new_with_overrides(42, overrides);
    let mut renderer = Renderer::new(1280, 720, true).expect("renderer");
    renderer.upload_meshes(&crate::procgen::build_all_meshes(&sim.world.map));
    sim.game_phase = GamePhase::Playing;
    let idle = InputState::default();
    let (g, dir) = pick_open_ground(&sim);
    let d3 = Vec3::new(dir.x, 0.0, dir.y);
    let eye = g + Vec3::Y * 1.7;
    let tgt = g + d3 * 40.0;
    let c = cam(
        eye,
        Vec3::new(
            tgt.x,
            sim.world.terrain.height(&sim.world.map, tgt.x, tgt.z) + 1.0,
            tgt.z,
        ),
        70.0,
    );
    let tel = TelemetrySnapshot::default();
    // Warmup 10 frames
    for _ in 0..10 {
        let snap = sim.build_snapshot_with_override(&tel, 1280.0 / 720.0, Some(&c));
        renderer.update_grass(&sim.world, snap.camera_eye, snap.camera_altitude);
        let _ = renderer.render_frame(&snap);
    }
    let t0 = std::time::Instant::now();
    let mut max_inst = 0u32;
    let mut sum_dc = 0u32;
    for _ in 0..120 {
        let _ = sim.step(1.0 / 60.0, &idle);
        let snap = sim.build_snapshot_with_override(&tel, 1280.0 / 720.0, Some(&c));
        renderer.update_grass(&sim.world, snap.camera_eye, snap.camera_altitude);
        let st = renderer.render_frame(&snap);
        max_inst = max_inst.max(st.instances);
        sum_dc += st.draw_calls;
    }
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let avg_ms = elapsed_ms / 120.0;
    let fps = 1000.0 / avg_ms;
    eprintln!(
        "[eye-bench] 1280x720 highland dense meadow: avg_ms={avg_ms:.3} avg_fps={fps:.1} max_instances={max_inst} avg_draw_calls={:.1}",
        sum_dc as f64 / 120.0
    );
}

#[test]
#[ignore = "opt-in 1080p Pause menu screenshot capture; set PAUSE_SHOT_PATH"]
fn capture_pause_menu_haptics() {
    let Some(path) = std::env::var_os("PAUSE_SHOT_PATH").map(PathBuf::from) else {
        eprintln!("PAUSE_SHOT_PATH not set; skipping");
        return;
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir");
    }
    let w = env_u32("LOOKDEV_W", 1920);
    let h = env_u32("LOOKDEV_H", 1080);
    let overrides = MapOverrides {
        biome: Some(BiomeId::VerdantHigh),
        building_density: Some(BuildingDensity::Mixed),
        map_size: Some(MapSize::Medium),
        weather: Some(WeatherKind::Clear),
        ..MapOverrides::default()
    };
    let mut sim = Simulation::new_with_overrides(42, overrides);
    let mut renderer = Renderer::new(w, h, true).expect("renderer");
    renderer.upload_meshes(&crate::procgen::build_all_meshes(&sim.world.map));
    sim.game_phase = GamePhase::Playing;
    let idle = InputState::default();
    for _ in 0..45 {
        sim.step(1.0 / 60.0, &idle);
    }
    sim.game_phase = GamePhase::Paused;
    sim.haptics_enabled = true;
    let snap = sim.build_snapshot(&TelemetrySnapshot::default(), w as f32 / h as f32);
    renderer.update_grass(&sim.world, snap.camera_eye, snap.camera_altitude);
    renderer.render_to_png(&snap, &path).expect("render png");
    eprintln!("[pause-shot] {}", path.display());
}

#[test]
#[ignore = "opt-in 1080p Redeployment killer attribution visual QA captures; set KILL_CARD_DIR"]
fn capture_death_attribution_cards() {
    let Some(dir) = std::env::var_os("KILL_CARD_DIR").map(PathBuf::from) else {
        eprintln!("KILL_CARD_DIR not set; skipping");
        return;
    };
    std::fs::create_dir_all(&dir).expect("mkdir");
    let w = env_u32("LOOKDEV_W", 1920);
    let h = env_u32("LOOKDEV_H", 1080);
    let aspect = w as f32 / h as f32;
    let overrides = MapOverrides {
        biome: Some(BiomeId::RedCanyon),
        building_density: Some(BuildingDensity::Mixed),
        map_size: Some(MapSize::Medium),
        weather: Some(WeatherKind::Clear),
        ..MapOverrides::default()
    };
    let mut sim = Simulation::new_with_overrides(42, overrides);
    let mut renderer = Renderer::new(w, h, true).expect("renderer");
    renderer.upload_meshes(&crate::procgen::build_all_meshes(&sim.world.map));
    sim.game_phase = GamePhase::Playing;
    let idle = InputState::default();
    for _ in 0..90 {
        sim.step(1.0 / 60.0, &idle);
    }
    sim.vanguard_tickets = 132;
    sim.dominion_tickets = 118;
    sim.player_score = 480;
    sim.unlocked_jet = true;
    sim.class_mastery[0] = 310;

    // 1. Multiplayer Headshot Kill Card: ELIMINATED BY RED_BARON [PLAYER] [HEADSHOT] + DOMINION STARFIGHTER
    sim.game_phase = GamePhase::Respawn;
    sim.world.player_mut().alive = false;
    sim.world.player_mut().respawn_timer = 1.9;
    sim.selected_spawn_cp = 0;
    sim.death_info = crate::types::DeathAttribution::new(
        "RED_BARON",
        "DOMINION STARFIGHTER",
        crate::types::Faction::Dominion,
        true,
        true,
    );
    let s1 = sim.build_snapshot(&TelemetrySnapshot::default(), aspect);
    renderer.update_grass(&sim.world, s1.camera_eye, s1.camera_altitude);
    let p1 = dir.join("01_respawn_mp_headshot_kill_card.png");
    renderer.render_to_png(&s1, &p1).expect("render 01");
    eprintln!("[kill-card] {}", p1.display());

    // 2. Single-Player AI Kill Card: ELIMINATED BY DOMINION MARKSMAN // LONGSHOT RIFLE
    sim.world.player_mut().respawn_timer = 0.0;
    sim.selected_class = crate::types::InfantryClass::Marksman;
    sim.death_info = crate::types::DeathAttribution::new(
        "DOMINION MARKSMAN",
        "LONGSHOT RIFLE",
        crate::types::Faction::Dominion,
        false,
        false,
    );
    let s2 = sim.build_snapshot(&TelemetrySnapshot::default(), aspect);
    renderer.update_grass(&sim.world, s2.camera_eye, s2.camera_altitude);
    let p2 = dir.join("02_respawn_sp_ai_kill_card.png");
    renderer.render_to_png(&s2, &p2).expect("render 02");
    eprintln!("[kill-card] {}", p2.display());
}

#[test]
#[ignore = "opt-in 1080p Marksman sniper scope visual QA captures; set SCOPE_QA_DIR"]
fn capture_marksman_sniper_scope() {
    let Some(dir) = std::env::var_os("SCOPE_QA_DIR").map(PathBuf::from) else {
        eprintln!("SCOPE_QA_DIR not set; skipping");
        return;
    };
    std::fs::create_dir_all(&dir).expect("mkdir");
    let w = env_u32("LOOKDEV_W", 1920);
    let h = env_u32("LOOKDEV_H", 1080);
    let aspect = w as f32 / h as f32;
    let overrides = MapOverrides {
        biome: Some(BiomeId::VerdantHigh),
        building_density: Some(BuildingDensity::Mixed),
        map_size: Some(MapSize::Medium),
        weather: Some(WeatherKind::Clear),
        ..MapOverrides::default()
    };
    let mut sim = Simulation::new_with_overrides(42, overrides);
    let mut renderer = Renderer::new(w, h, true).expect("renderer");
    renderer.upload_meshes(&crate::procgen::build_all_meshes(&sim.world.map));
    sim.game_phase = GamePhase::Playing;
    sim.first_person = false;
    let idle = InputState::default();
    for _ in 0..30 {
        sim.step(1.0 / 60.0, &idle);
    }

    // Select Marksman with Charge Rail Rifle
    sim.selected_class = crate::types::InfantryClass::Marksman;
    sim.world
        .player_mut()
        .apply_class(crate::types::InfantryClass::Marksman);
    sim.set_class_weapon(
        crate::types::InfantryClass::Marksman,
        crate::types::WeaponVariant::PrimaryA,
    );

    // Find a scenic open ridge vantage overlooking the central Command Post with 100% clear LOS
    // to both the outpost AND an enemy Dominion trooper in the open courtyard
    let center_cp = sim.world.command_posts[sim.world.map.center_cp_idx()].position;
    let mut best_setup = (
        Vec3::new(center_cp.x + 115.0, center_cp.y, center_cp.z),
        center_cp + Vec3::new(10.0, 0.0, 0.0),
        f32::MIN,
    );
    for k in 0..72 {
        let ang = (k as f32) * (core::f32::consts::TAU / 72.0);
        let (sa, ca) = ang.sin_cos();
        for &dist in &[95.0f32, 115.0, 135.0, 155.0] {
            let x = center_cp.x + ca * dist;
            let z = center_cp.z + sa * dist;
            let (y, n) = sim.world.terrain.sample(&sim.world.map, x, z);
            if n.y < 0.90 || sim.world.arch.overlaps_footprint(x, z, 8.0) {
                continue;
            }
            if sim.world.map.liquid_level.is_some_and(|l| y < l + 2.0) {
                continue;
            }
            let eye = Vec3::new(x, y + 1.62, z);
            // Place target on open ground slightly beside the CP beacon so it isn't blocked by trees
            let side = Vec3::new(-sa, 0.0, ca);
            for &side_off in &[-8.0f32, 8.0, 14.0, -14.0] {
                let ex = center_cp.x + ca * 14.0 + side.x * side_off;
                let ez = center_cp.z + sa * 14.0 + side.z * side_off;
                if sim.world.arch.overlaps_footprint(ex, ez, 2.5) {
                    continue;
                }
                let ey = sim.world.ground_support_y(ex, ez);
                let e_cand = Vec3::new(ex, ey, ez);
                let aim_pt = e_cand + Vec3::Y * 1.15;
                let ray = aim_pt - eye;
                let rdist = ray.length();
                let rdir = ray / rdist.max(1e-4);
                if !sim.world.has_line_of_sight(eye, aim_pt) {
                    continue;
                }
                if sim.world.raycast_solid_hit(eye, aim_pt).is_some() {
                    continue;
                }
                // Require clean clearance above terrain lip/grass so the enemy stands fully visible
                if sim
                    .world
                    .terrain
                    .raycast(&sim.world.map, eye, rdir, (rdist - 1.0).max(1.0), 0.85)
                    .is_some()
                {
                    continue;
                }
                let score = (y - ey) * 2.2 + n.y * 15.0 - (dist - 115.0).abs() * 0.1;
                if score > best_setup.2 {
                    best_setup = (Vec3::new(x, y, z), e_cand, score);
                }
            }
        }
    }
    let (ppos, epos, _) = best_setup;
    let aim_vec = (epos + Vec3::Y * 1.15) - (ppos + Vec3::Y * 1.62);
    let aim_dir = aim_vec.normalize();
    let yaw = (-aim_dir.x).atan2(-aim_dir.z);
    let pitch = aim_dir.y.asin();

    let foe_idx = sim
        .world
        .troopers
        .iter()
        .position(|t| !t.is_player && t.faction == crate::types::Faction::Dominion)
        .expect("Dominion trooper");
    let stage_units = |sim: &mut Simulation| {
        {
            let p = sim.world.player_mut();
            p.alive = true;
            p.in_ship_id = None;
            p.in_tank_id = None;
            p.position = ppos;
            p.velocity = Vec3::ZERO;
            p.grounded = true;
            p.yaw = yaw;
            p.legs_yaw = yaw;
            p.pitch = pitch;
            p.health = p.max_health;
            p.shield = p.max_shield;
            p.weapon_heat = 0.0;
            p.overheated = false;
            p.spawn_invuln_timer = 10.0;
        }
        {
            let e = &mut sim.world.troopers[foe_idx];
            e.alive = true;
            e.in_ship_id = None;
            e.in_tank_id = None;
            e.apply_class(crate::types::InfantryClass::Heavy);
            e.position = epos;
            e.velocity = Vec3::ZERO;
            e.grounded = true;
            e.health = e.max_health * 0.78;
            e.shield = e.max_shield * 0.65;
        }
    };

    // 1. Capture Marksman fully zoomed (ads_factor = 1.0) via live Zoom input
    stage_units(&mut sim);
    let mut zoom_in = InputState {
        cursor_locked: true,
        ..InputState::default()
    };
    zoom_in.set_key(crate::types::Key::Z, true);
    for _ in 0..64 {
        stage_units(&mut sim);
        sim.step(1.0 / 60.0, &zoom_in);
    }
    stage_units(&mut sim);
    sim.world.player_mut().charge_frac = 0.0;
    let tel = TelemetrySnapshot::default();
    let s1 = sim.build_snapshot(&tel, aspect);
    renderer.update_grass(&sim.world, s1.camera_eye, s1.camera_altitude);
    let p1 = dir.join("01_marksman_scope_active.png");
    renderer.render_to_png(&s1, &p1).expect("render scope");
    eprintln!(
        "[scope-qa] {} (fov={:.1} deg, ads={:.2}, rng={:.1}m, target={:?})",
        p1.display(),
        s1.camera_fov_deg,
        s1.hud.ads_factor,
        s1.hud.scope_range_m,
        s1.hud.target_info.map(|t| t.name),
    );

    // 2. Capture exact same position & aim at hipfire (ads_factor = 0.0)
    let locked_idle = InputState {
        cursor_locked: true,
        ..InputState::default()
    };
    for _ in 0..64 {
        stage_units(&mut sim);
        sim.step(1.0 / 60.0, &locked_idle);
    }
    stage_units(&mut sim);
    let s2 = sim.build_snapshot(&tel, aspect);
    renderer.update_grass(&sim.world, s2.camera_eye, s2.camera_altitude);
    let p2 = dir.join("02_marksman_hipfire_compare.png");
    renderer.render_to_png(&s2, &p2).expect("render hipfire");
    eprintln!(
        "[scope-qa] {} (fov={:.1} deg, ads={:.2}, rng={:.1}m)",
        p2.display(),
        s2.camera_fov_deg,
        s2.hud.ads_factor,
        s2.hud.scope_range_m,
    );
}

#[test]
#[ignore = "opt-in 1080p Controls Remapping Overlay visual QA captures; set CONTROLS_QA_DIR"]
fn capture_controls_overlay() {
    let Some(dir) = std::env::var_os("CONTROLS_QA_DIR").map(PathBuf::from) else {
        eprintln!("CONTROLS_QA_DIR not set; skipping");
        return;
    };
    std::fs::create_dir_all(&dir).expect("mkdir");
    let w = env_u32("LOOKDEV_W", 1920);
    let h = env_u32("LOOKDEV_H", 1080);
    let aspect = w as f32 / h as f32;
    let overrides = MapOverrides {
        biome: Some(BiomeId::VerdantHigh),
        building_density: Some(BuildingDensity::Mixed),
        map_size: Some(MapSize::Medium),
        weather: Some(WeatherKind::Clear),
        ..MapOverrides::default()
    };
    let mut sim = Simulation::new_with_overrides(42, overrides);
    let mut renderer = Renderer::new(w, h, true).expect("renderer");
    renderer.upload_meshes(&crate::procgen::build_all_meshes(&sim.world.map));
    sim.game_phase = GamePhase::Playing;
    let idle = InputState::default();
    for _ in 0..45 {
        sim.step(1.0 / 60.0, &idle);
    }

    // 1. Controls overlay — Controller tab with live listen-to-rebind hint on Primary Fire
    sim.game_phase = GamePhase::Paused;
    sim.gamepad_connected = true;
    sim.using_gamepad = true;
    sim.controls_open = true;
    sim.controls_tab = 0;
    sim.controls_selected_row = 0;
    sim.controls_listening = Some(crate::controls::GameAction::Fire);
    let s1 = sim.build_snapshot(&TelemetrySnapshot::default(), aspect);
    renderer.update_grass(&sim.world, s1.camera_eye, s1.camera_altitude);
    let p1 = dir.join("01_controls_controller_tab.png");
    renderer
        .render_to_png(&s1, &p1)
        .expect("render controller tab");
    eprintln!("[controls-qa] {}", p1.display());

    // 2. Controls overlay — Keyboard & Mouse tab with fallback hints and hover highlight
    sim.gamepad_connected = false;
    sim.using_gamepad = false;
    sim.controls_open = true;
    sim.controls_tab = 1;
    sim.controls_selected_row = 1;
    sim.controls_listening = None;
    sim.controls_hovered = Some(crate::types::menu_layout::ControlsHit::Row(1).as_u8());
    let s2 = sim.build_snapshot(&TelemetrySnapshot::default(), aspect);
    renderer.update_grass(&sim.world, s2.camera_eye, s2.camera_altitude);
    let p2 = dir.join("02_controls_kbm_tab.png");
    renderer.render_to_png(&s2, &p2).expect("render kbm tab");
    eprintln!("[controls-qa] {}", p2.display());

    // 3. Controls overlay — Tuning tab showing AIM ASSIST (CTRL/TOUCH) row cleanly
    sim.gamepad_connected = true;
    sim.using_gamepad = true;
    sim.controls_open = true;
    sim.controls_tab = 2;
    sim.controls_selected_row = 3;
    sim.controls_listening = None;
    sim.controls_hovered = Some(crate::types::menu_layout::ControlsHit::AimAssistCycle.as_u8());
    let s3 = sim.build_snapshot(&TelemetrySnapshot::default(), aspect);
    renderer.update_grass(&sim.world, s3.camera_eye, s3.camera_altitude);
    let p3 = dir.join("03_controls_tuning_tab.png");
    renderer.render_to_png(&s3, &p3).expect("render tuning tab");
    eprintln!("[controls-qa] {}", p3.display());
}
