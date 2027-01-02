//! Shared test fixture helpers for `crate::sim::tests` to eliminate repetitive
//! `Simulation`, `InputState`, `Projectile`, vehicle/AI setup, snapshot, and PNG capture boilerplate.

pub(super) use super::super::hud_sync::compute_infantry_target_info;
pub(super) use super::super::scene_emit::{
    emit_cruiser_engine_plumes, emit_cruiser_interior_instances, emit_cruiser_turret_instances,
};
pub(super) use super::super::tank::try_board_hover_tank;
pub(super) use super::super::*;
pub(super) use crate::math::{Mat4, Mat4Ext, TAU, deg_to_rad, world_to_screen};
pub(super) use crate::platform::gamepad::GamepadSnapshot;
pub(super) use crate::terrain_math::{BuildingDensity, IndoorLayoutKind};
pub(super) use crate::types::{
    AlertSeverity, AwardTier, MeshId, OffscreenMarkerKind, RadarBlipKind, RenderInstance,
    SceneSnapshot, SoundEvent, TelemetrySnapshot, menu_layout, respawn_layout,
};
pub(super) use crate::world::{
    BlastDoorState, BoardingKind, EXTERIOR_TURRET_COUNT, ExteriorTurretKind, MAX_SECONDARY_AMMO,
    Projectile, ProjectileKind, ProjectileSource, Trooper,
};

pub(super) const DT: f32 = 1.0 / 60.0;

/// Creates a `Simulation` already transitioned into `GamePhase::Playing`.
pub(super) fn make_sim(seed: u64) -> Simulation {
    let mut sim = Simulation::new(seed);
    sim.game_phase = GamePhase::Playing;
    sim
}

/// Creates a `Simulation` with map overrides already in `GamePhase::Playing`.
pub(super) fn make_sim_ovr(seed: u64, overrides: MapOverrides) -> Simulation {
    let mut sim = Simulation::new_with_overrides(seed, overrides);
    sim.game_phase = GamePhase::Playing;
    sim
}

/// Builds `MapOverrides` for an Indoor Base with the given layout.
pub(super) fn indoor_ovr(layout: IndoorLayoutKind) -> MapOverrides {
    MapOverrides {
        building_density: Some(BuildingDensity::Indoor),
        indoor_layout: Some(layout),
        ..MapOverrides::default()
    }
}

/// Disables all non-player AI troopers, AI starfighters, and AI hover tanks, and clears projectiles.
pub(super) fn quiet_ai(sim: &mut Simulation) {
    for t in sim.world.troopers.iter_mut().skip(1) {
        t.alive = false;
        t.respawn_timer = 999.0;
    }
    for s in &mut sim.world.starfighters {
        if s.pilot == PilotKind::Ai {
            s.alive = false;
            s.respawn_timer = 999.0;
        }
    }
    for k in &mut sim.world.hover_tanks {
        if k.pilot == PilotKind::Ai {
            k.alive = false;
            k.respawn_timer = 999.0;
        }
    }
    sim.world.projectiles.clear();
}

/// Creates a `Simulation` in `GamePhase::Playing` with all AI units silenced for deterministic tests.
pub(super) fn make_quiet_sim(seed: u64) -> Simulation {
    let mut sim = make_sim(seed);
    quiet_ai(&mut sim);
    sim
}

/// Creates a `Simulation` with overrides in `GamePhase::Playing` with all AI units silenced.
pub(super) fn make_quiet_sim_ovr(seed: u64, overrides: MapOverrides) -> Simulation {
    let mut sim = make_sim_ovr(seed, overrides);
    quiet_ai(&mut sim);
    sim
}

/// Creates a `Simulation` in `GamePhase::Playing` with all AI units silenced, all fighters
/// disabled, and all Capital Cruiser autonomous fire silenced for deterministic orbital tests.
pub(super) fn make_cruiser_sim(seed: u64) -> Simulation {
    let mut sim = make_quiet_sim(seed);
    for f in &mut sim.world.starfighters {
        f.alive = false;
        f.respawn_timer = 999.0;
    }
    for k in &mut sim.world.hover_tanks {
        k.alive = false;
        k.respawn_timer = 999.0;
    }
    silence_cruisers(&mut sim);
    sim
}

/// Silences Capital Cruiser autonomous broadsides, flak, and hangar scrambles.
pub(super) fn silence_cruisers(sim: &mut Simulation) {
    for c in &mut sim.world.capital_ships {
        c.broadside_cooldown = 999.0;
        c.flak_cooldown = 999.0;
        c.scramble_cooldown = 999.0;
    }
}

/// Steps `sim` for `frames` ticks at 60 Hz with idle `InputState::default()`.
pub(super) fn step_idle(sim: &mut Simulation, frames: usize) {
    let idle = InputState::default();
    for _ in 0..frames {
        sim.step(DT, &idle);
    }
}

/// Steps `sim` for `frames` ticks at 60 Hz with the provided `InputState`.
pub(super) fn step_n(sim: &mut Simulation, frames: usize, input: &InputState) {
    for _ in 0..frames {
        sim.step(DT, input);
    }
}

/// Steps `sim` for `frames` ticks calling `input.begin_frame()` after each step.
pub(super) fn step_hold(sim: &mut Simulation, frames: usize, input: &mut InputState) {
    for _ in 0..frames {
        sim.step(DT, input);
        input.begin_frame();
    }
}

/// Builds a fresh `InputState` with a single key pressed.
pub(super) fn key_input(key: Key) -> InputState {
    let mut inp = InputState::default();
    inp.set_key(key, true);
    inp
}

/// Presses a single key for one 60 Hz tick and returns `(sounds, engine_audio)`.
pub(super) fn press_key(sim: &mut Simulation, key: Key) -> (Vec<AudioCue>, EngineAudioState) {
    let inp = key_input(key);
    sim.step(DT, &inp)
}

/// Presses `key` on `inp`, steps one 60 Hz tick, clears edge state, and releases `key`.
pub(super) fn tap_key(
    sim: &mut Simulation,
    inp: &mut InputState,
    key: Key,
) -> (Vec<AudioCue>, EngineAudioState) {
    inp.set_key(key, true);
    let out = sim.step(DT, inp);
    inp.begin_frame();
    inp.set_key(key, false);
    out
}

/// Applies a `GamepadSnapshot`, steps one 60 Hz tick, and clears edge state.
pub(super) fn step_gp(sim: &mut Simulation, inp: &mut InputState, snap: GamepadSnapshot) {
    inp.apply_gamepad_snapshot(&snap);
    sim.step(DT, inp);
    inp.begin_frame();
}

/// Returns a connected, idle `GamepadSnapshot`.
pub(super) fn gp_idle() -> GamepadSnapshot {
    GamepadSnapshot {
        connected: true,
        ..GamepadSnapshot::default()
    }
}

/// Releases gamepad state for one tick then applies `snap` for one tick (edge trigger).
pub(super) fn tap_gp(sim: &mut Simulation, inp: &mut InputState, snap: GamepadSnapshot) {
    step_gp(sim, inp, gp_idle());
    step_gp(sim, inp, snap);
}

/// Finds the first non-player trooper index of `faction`.
pub(super) fn ai_trooper_idx(sim: &Simulation, faction: Faction) -> usize {
    sim.world
        .troopers
        .iter()
        .position(|t| !t.is_player && t.faction == faction)
        .expect("AI trooper")
}

/// Places a non-player trooper at `pos` alive with no spawn invuln/shield and given `health`/`shield`.
pub(super) fn stage_ai_trooper(
    sim: &mut Simulation,
    idx: usize,
    pos: Vec3,
    health: f32,
    shield: f32,
) {
    let t = &mut sim.world.troopers[idx];
    t.alive = true;
    t.in_ship_id = None;
    t.in_tank_id = None;
    t.spawn_invuln_timer = 0.0;
    t.riot_shield_max_hp = 0.0;
    t.riot_shield_hp = 0.0;
    t.position = pos;
    t.velocity = Vec3::ZERO;
    t.health = health;
    t.shield = shield;
}

/// Disables all starfighters (or only parked ones if `parked_only`) with a 999s respawn timer.
pub(super) fn disable_ships(sim: &mut Simulation, parked_only: bool) {
    for s in &mut sim.world.starfighters {
        if !parked_only || s.pilot == PilotKind::Parked {
            s.alive = false;
            s.respawn_timer = 999.0;
        }
    }
}

/// Disables all hover tanks with a 999s respawn timer.
pub(super) fn disable_tanks(sim: &mut Simulation) {
    for k in &mut sim.world.hover_tanks {
        k.alive = false;
        k.respawn_timer = 999.0;
    }
}

/// Builds a 1280x720 left-click `InputState` at `pos` and steps one 60 Hz tick.
pub(super) fn click_px(sim: &mut Simulation, pos: Vec2) -> (Vec<AudioCue>, EngineAudioState) {
    click_px_at(sim, 1280, 720, pos)
}

/// Builds a left-click `InputState` at `(w, h, pos)` and steps one 60 Hz tick.
pub(super) fn click_px_at(
    sim: &mut Simulation,
    w: u32,
    h: u32,
    pos: Vec2,
) -> (Vec<AudioCue>, EngineAudioState) {
    let mut inp = InputState {
        window_width: w,
        window_height: h,
        mouse_pos: pos,
        ..InputState::default()
    };
    inp.set_mouse_left(true);
    sim.step(DT, &inp)
}

/// Moves the cursor to `(w, h, pos)` without clicking and steps one 60 Hz tick.
pub(super) fn hover_px_at(
    sim: &mut Simulation,
    w: u32,
    h: u32,
    pos: Vec2,
) -> (Vec<AudioCue>, EngineAudioState) {
    let inp = InputState {
        window_width: w,
        window_height: h,
        mouse_pos: pos,
        ..InputState::default()
    };
    sim.step(DT, &inp)
}

/// Places the local player directly into a parked starfighter for `faction`, returning its index.
pub(super) fn board_parked_ship(sim: &mut Simulation, faction: Faction, alt_boost: f32) -> usize {
    let idx = parked_ship_idx(sim, faction);
    let id = sim.world.starfighters[idx].id;
    let s = &mut sim.world.starfighters[idx];
    s.pilot = PilotKind::Player;
    s.alive = true;
    s.position.y += alt_boost;
    s.fire_cooldown = 0.0;
    s.missile_cooldown = 0.0;
    s.boost = 1.0;
    sim.world.player_mut().in_ship_id = Some(id);
    idx
}

/// Places the local player directly into a parked hover tank for `faction`, returning its index.
pub(super) fn board_parked_tank(sim: &mut Simulation, faction: Faction) -> usize {
    let idx = parked_tank_idx(sim, faction);
    let id = sim.world.hover_tanks[idx].id;
    let t = &mut sim.world.hover_tanks[idx];
    t.pilot = PilotKind::Player;
    t.alive = true;
    t.fire_cooldown = 0.0;
    t.coax_cooldown = 0.0;
    sim.world.player_mut().in_tank_id = Some(id);
    idx
}

/// Finds the first parked starfighter index for `faction`.
pub(super) fn parked_ship_idx(sim: &Simulation, faction: Faction) -> usize {
    sim.world
        .starfighters
        .iter()
        .position(|s| s.faction == faction && s.pilot == PilotKind::Parked)
        .expect("parked starfighter")
}

/// Finds the first parked hover tank index for `faction`.
pub(super) fn parked_tank_idx(sim: &Simulation, faction: Faction) -> usize {
    sim.world
        .hover_tanks
        .iter()
        .position(|t| t.faction == faction && t.pilot == PilotKind::Parked)
        .expect("parked hover tank")
}

/// Places the local player on foot at `(pos, yaw, pitch)` with zero velocity.
pub(super) fn place_player(sim: &mut Simulation, pos: Vec3, yaw: f32, pitch: f32) {
    let p = sim.world.player_mut();
    p.alive = true;
    p.in_ship_id = None;
    p.in_tank_id = None;
    p.position = pos;
    p.velocity = Vec3::ZERO;
    p.grounded = true;
    p.yaw = yaw;
    p.legs_yaw = yaw;
    p.pitch = pitch;
}

/// Builds a default 16:9 `SceneSnapshot` with default telemetry.
pub(super) fn build_snap(sim: &Simulation) -> SceneSnapshot {
    sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0)
}

/// Builds a `CameraOverride` with default `Vec3::Y` up and zero FX intensities.
pub(super) fn cam_ov(eye: Vec3, target: Vec3, fov_deg: f32) -> CameraOverride {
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

/// Concise constructor for `ProjectileKind::WeaponShot` in tests.
pub(super) const fn weapon_shot(
    weapon_id: u8,
    tier: u8,
    bounces_left: u8,
    pierce_left: u8,
    flags: u8,
) -> ProjectileKind {
    ProjectileKind::WeaponShot {
        weapon_id,
        tier,
        bounces_left,
        pierce_left,
        flags,
        last_hit_id: u8::MAX,
    }
}

/// Constructs a test `Projectile` with sensible defaults for `origin`, `max_ttl`, `scale`, `color`,
/// `source`, and `homing_target`.
#[allow(clippy::too_many_arguments)]
pub(super) fn make_proj(
    position: Vec3,
    velocity: Vec3,
    faction: Faction,
    kind: ProjectileKind,
    owner_is_player: bool,
    damage: f32,
    splash_radius: f32,
    ttl: f32,
) -> Projectile {
    Projectile {
        position,
        origin: position,
        velocity,
        faction,
        kind,
        owner_is_player,
        source: if owner_is_player {
            ProjectileSource::SelfPlayer
        } else {
            ProjectileSource::Inferred
        },
        damage,
        splash_radius,
        ttl,
        max_ttl: ttl,
        scale: Vec3::ONE,
        color: [1.0, 0.5, 0.2, 1.0],
        homing_target: None,
    }
}

/// Spawns a test `Projectile` using `make_proj` defaults.
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_proj(
    world: &mut World,
    position: Vec3,
    velocity: Vec3,
    faction: Faction,
    kind: ProjectileKind,
    owner_is_player: bool,
    damage: f32,
    splash_radius: f32,
    ttl: f32,
) {
    world.spawn_projectile(make_proj(
        position,
        velocity,
        faction,
        kind,
        owner_is_player,
        damage,
        splash_radius,
        ttl,
    ));
}

/// Optionally renders `(filename, sim, snapshot)` PNGs (each with its own meshes) when `env_var` is set.
pub(super) fn render_shots_if_env(env_var: &str, shots: &[(&str, &Simulation, &SceneSnapshot)]) {
    let Ok(dir) = std::env::var(env_var) else {
        return;
    };
    let dir_path = std::path::Path::new(&dir);
    let _ = std::fs::create_dir_all(dir_path);
    for &(name, sim_ref, snapshot) in shots {
        let meshes = crate::procgen::build_all_meshes(&sim_ref.world.map);
        let mut renderer = crate::render::Renderer::new(1920, 1080, true).unwrap();
        renderer.upload_meshes(&meshes);
        renderer
            .render_to_png(snapshot, &dir_path.join(name))
            .unwrap();
    }
}

/// Optionally renders multiple snapshots sharing one `sim.world.map` mesh set when `env_var` is set.
pub(super) fn render_same_map_if_env(
    env_var: &str,
    sim: &Simulation,
    shots: &[(&str, &SceneSnapshot)],
) {
    let Ok(dir) = std::env::var(env_var) else {
        return;
    };
    let dir_path = std::path::Path::new(&dir);
    let _ = std::fs::create_dir_all(dir_path);
    let meshes = crate::procgen::build_all_meshes(&sim.world.map);
    let mut renderer = crate::render::Renderer::new(1920, 1080, true).unwrap();
    renderer.upload_meshes(&meshes);
    for &(name, snapshot) in shots {
        renderer
            .render_to_png(snapshot, &dir_path.join(name))
            .unwrap();
    }
}
