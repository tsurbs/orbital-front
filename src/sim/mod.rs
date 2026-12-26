pub mod capture;
pub mod combat;
pub mod flight;

use crate::ai::AiController;
use crate::math::{Mat4, PI, Quat, Vec3, clamp, deg_to_rad, lerp, world_to_screen};
use crate::terrain_math::terrain_height;
use crate::types::{
    AltitudeRegime, CapitalShipHud, CaptureShot, CommandPostHud, EngineAudioState, Faction,
    GamePhase, InfantryClass, InputState, Key, KillFeedEntry, MeshId, PointLight, RadarBlip,
    RadarBlipKind, RenderInstance, SceneSnapshot, SoundEvent, SubsystemHud, TelemetrySnapshot,
};
use crate::world::{
    PLANET_CENTER, PLANET_RADIUS, PilotKind, Projectile, ProjectileKind, Trooper, World,
};

use combat::{MatchState, step_conquest, step_projectiles_and_explosions};
use flight::{compute_target_screen_pips, step_player_starfighter, try_board_starfighter};

pub const INITIAL_TICKETS: i32 = 150;

#[derive(Debug, Clone, Copy)]
pub(crate) struct CameraOverride {
    pub eye: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    pub fov_deg: f32,
    pub reentry_intensity: f32,
    pub speed_factor: f32,
    pub damage_flash: f32,
}

/// Fixed-timestep Battlefront continuous space-to-ground simulation orchestrator.
pub struct Simulation {
    pub world: World,
    pub ai: AiController,
    pub time: f32,
    pub show_telemetry: bool,
    pub game_phase: GamePhase,
    pub vanguard_tickets: i32,
    pub dominion_tickets: i32,
    pub selected_class: InfantryClass,
    pub selected_spawn_cp: usize,
    pub first_person: bool,
    pub interact_prompt: Option<String>,
    pub hit_marker: f32,
    pub kill_marker: f32,
    pub damage_flash: f32,
    pub player_kills: u32,
    pub player_captures: u32,
    pub player_subsystems_destroyed: u32,
    pub kill_feed: Vec<KillFeedEntry>,
    ticket_bleed_accum: f32,
    reentry_sound_cooldown: f32,
    match_end_sound_played: bool,
}

impl Simulation {
    pub fn new(seed: u64) -> Self {
        Self {
            world: World::new(seed),
            ai: AiController::new(seed),
            time: 0.0,
            show_telemetry: false,
            game_phase: GamePhase::Title,
            vanguard_tickets: INITIAL_TICKETS,
            dominion_tickets: INITIAL_TICKETS,
            selected_class: InfantryClass::Trooper,
            selected_spawn_cp: 0,
            first_person: false,
            interact_prompt: None,
            hit_marker: 0.0,
            kill_marker: 0.0,
            damage_flash: 0.0,
            player_kills: 0,
            player_captures: 0,
            player_subsystems_destroyed: 0,
            kill_feed: Vec::new(),
            ticket_bleed_accum: 0.0,
            reentry_sound_cooldown: 0.0,
            match_end_sound_played: false,
        }
    }

    pub fn reset_match(&mut self) {
        let seed = self.world.seed.wrapping_add(1);
        let show_tel = self.show_telemetry;
        *self = Self::new(seed);
        self.show_telemetry = show_tel;
        self.game_phase = GamePhase::Playing;
    }

    pub fn step(&mut self, dt: f32, input: &InputState) -> (Vec<SoundEvent>, EngineAudioState) {
        let dt = clamp(dt, 0.0001, 0.05);
        self.time += dt;

        let mut sounds: Vec<SoundEvent> = Vec::with_capacity(8);

        if input.just_pressed(Key::F3) {
            self.show_telemetry = !self.show_telemetry;
        }
        if input.just_pressed(Key::V) {
            self.first_person = !self.first_person;
        }

        // Decay transient UI & feedback timers
        self.hit_marker = (self.hit_marker - dt).max(0.0);
        self.kill_marker = (self.kill_marker - dt).max(0.0);
        self.damage_flash = (self.damage_flash - dt).max(0.0);
        self.reentry_sound_cooldown = (self.reentry_sound_cooldown - dt).max(0.0);
        for entry in &mut self.kill_feed {
            entry.age_sec += dt;
        }
        self.kill_feed.retain(|e| e.age_sec < 12.0);

        // Drift clouds & gently spin orbital asteroids continuously
        for cloud in &mut self.world.clouds {
            cloud.position += cloud.drift_vel * dt;
            if cloud.position.x > 3400.0 {
                cloud.position.x -= 6800.0;
            }
        }
        for rock in &mut self.world.asteroids {
            let delta = Quat::from_axis_angle(rock.spin_axis, rock.spin_speed * dt);
            rock.rotation = (delta * rock.rotation).normalize();
        }

        // Handle class selection keys 1..4
        if let Some(new_class) = read_class_hotkey(input) {
            self.selected_class = new_class;
            if self.world.player().alive && self.world.player().in_ship_id.is_none() {
                self.world.player_mut().apply_class(new_class);
            }
        }

        // Phase state machine
        match self.game_phase {
            GamePhase::Title => {
                if input.just_pressed(Key::Enter)
                    || input.mouse_left_pressed
                    || input.just_pressed(Key::Space)
                {
                    self.game_phase = GamePhase::Playing;
                }
            }
            GamePhase::Victory | GamePhase::Defeat => {
                if input.just_pressed(Key::R)
                    || input.just_pressed(Key::Enter)
                    || input.mouse_left_pressed
                {
                    self.reset_match();
                    return (sounds, self.build_engine_audio_state());
                }
            }
            GamePhase::Respawn => {
                self.interact_prompt = None;
                let timer = {
                    let p = self.world.player_mut();
                    p.respawn_timer = (p.respawn_timer - dt).max(0.0);
                    p.respawn_timer
                };
                if input.just_pressed(Key::Tab)
                    || input.just_pressed(Key::Right)
                    || input.just_pressed(Key::D)
                {
                    self.cycle_spawn_cp(1);
                } else if input.just_pressed(Key::Left) || input.just_pressed(Key::A) {
                    self.cycle_spawn_cp(-1);
                }
                if timer <= 0.0
                    && (input.just_pressed(Key::Enter)
                        || input.just_pressed(Key::Space)
                        || input.mouse_left_pressed)
                {
                    self.respawn_player();
                }
            }
            GamePhase::Playing => {
                if let Some(ship_id) = self.world.player().in_ship_id {
                    self.interact_prompt = step_player_starfighter(
                        dt,
                        &mut self.world,
                        ship_id,
                        input,
                        &mut sounds,
                        &mut self.reentry_sound_cooldown,
                    );
                } else if self.world.player().alive {
                    self.step_player_infantry(dt, input, &mut sounds);
                }

                // Transition to Respawn if player died this tick
                if !self.world.player().alive {
                    self.vanguard_tickets = (self.vanguard_tickets - 1).max(0);
                    self.game_phase = GamePhase::Respawn;
                    self.interact_prompt = None;
                    self.ensure_valid_spawn_cp();
                }
            }
        }

        // Step autonomous combined-arms AI (runs even during Title for living background battle!)
        let ai_outcome = self.ai.tick(
            dt,
            &mut self.world,
            self.vanguard_tickets,
            self.dominion_tickets,
        );
        if self.game_phase == GamePhase::Playing || self.game_phase == GamePhase::Respawn {
            self.vanguard_tickets = (self.vanguard_tickets - ai_outcome.vanguard_spawns).max(0);
            self.dominion_tickets = (self.dominion_tickets - ai_outcome.dominion_spawns).max(0);
        }
        sounds.extend(ai_outcome.sounds);

        // Spawn periodic burning fireballs on destroyed Capital Cruiser subsystems
        let mut burn_spots: Vec<Vec3> = Vec::new();
        for ci in 0..self.world.capital_ships.len() {
            for si in 0..self.world.capital_ships[ci].subsystems.len() {
                if self.world.capital_ships[ci].subsystems[si].destroyed
                    && self.world.capital_ships[ci].subsystems[si].smoke_timer <= 0.0
                {
                    self.world.capital_ships[ci].subsystems[si].smoke_timer = 1.15;
                    burn_spots.push(self.world.capital_ships[ci].subsystem_world_pos(si));
                }
            }
        }
        for bpos in burn_spots {
            self.world
                .spawn_explosion(bpos, 16.0, [1.0, 0.45, 0.12, 1.0], 0.95);
        }

        // Respawn destroyed parked pad starfighters after cooldown
        self.tick_parked_ship_respawns(dt);

        // Step projectiles, collisions, explosions, subsystem destruction, and Conquest capture/bleed
        {
            let mut match_state = MatchState {
                vanguard_tickets: &mut self.vanguard_tickets,
                dominion_tickets: &mut self.dominion_tickets,
                player_kills: &mut self.player_kills,
                player_captures: &mut self.player_captures,
                player_subsystems_destroyed: &mut self.player_subsystems_destroyed,
                hit_marker: &mut self.hit_marker,
                kill_marker: &mut self.kill_marker,
                damage_flash: &mut self.damage_flash,
                kill_feed: &mut self.kill_feed,
                sounds: &mut sounds,
            };
            step_projectiles_and_explosions(dt, &mut self.world, &mut match_state);
            if self.game_phase == GamePhase::Playing || self.game_phase == GamePhase::Respawn {
                step_conquest(
                    dt,
                    &mut self.world,
                    &mut self.ticket_bleed_accum,
                    &mut match_state,
                );
            }
        }

        // Check Victory / Defeat transitions
        if matches!(self.game_phase, GamePhase::Playing | GamePhase::Respawn) {
            if self.dominion_tickets <= 0 {
                self.game_phase = GamePhase::Victory;
                if !self.match_end_sound_played {
                    self.match_end_sound_played = true;
                    sounds.push(SoundEvent::Victory);
                }
            } else if self.vanguard_tickets <= 0 {
                self.game_phase = GamePhase::Defeat;
                if !self.match_end_sound_played {
                    self.match_end_sound_played = true;
                    sounds.push(SoundEvent::Defeat);
                }
            }
        }

        (sounds, self.build_engine_audio_state())
    }

    fn step_player_infantry(&mut self, dt: f32, input: &InputState, sounds: &mut Vec<SoundEvent>) {
        // Check seamless starfighter boarding within 18m
        let boardable = self.world.find_nearest_boardable_ship(
            self.world.player().position,
            self.world.player().faction,
            18.0,
        );
        self.interact_prompt = boardable.map(|_| "[E] BOARD STARFIGHTER".to_string());
        if boardable.is_some()
            && input.just_pressed(Key::E)
            && try_board_starfighter(&mut self.world, sounds)
        {
            self.interact_prompt = None;
            return;
        }

        let mouse_sens = 0.0026;
        let yaw_delta = -input.mouse_delta.x * mouse_sens
            + (if input.is_down(Key::Left) {
                2.0 * dt
            } else {
                0.0
            })
            - (if input.is_down(Key::Right) {
                2.0 * dt
            } else {
                0.0
            });
        let pitch_delta = -input.mouse_delta.y * mouse_sens
            + (if input.is_down(Key::Up) {
                1.6 * dt
            } else {
                0.0
            })
            - (if input.is_down(Key::Down) {
                1.6 * dt
            } else {
                0.0
            });

        let fwd_in = (if input.is_down(Key::W) { 1.0 } else { 0.0 })
            - (if input.is_down(Key::S) { 1.0 } else { 0.0 });
        let right_in = (if input.is_down(Key::D) { 1.0 } else { 0.0 })
            - (if input.is_down(Key::A) { 1.0 } else { 0.0 });

        let mut fire_primary = false;
        let mut fire_secondary = false;

        let pos_before = self.world.player().position;
        let (support_y, hangar_idx) = self.world.support_surface_y(pos_before);

        {
            let p = self.world.player_mut();
            p.fire_cooldown = (p.fire_cooldown - dt).max(0.0);
            p.secondary_cooldown = (p.secondary_cooldown - dt).max(0.0);
            p.hit_flash = (p.hit_flash - dt).max(0.0);

            if p.shield_regen_delay > 0.0 {
                p.shield_regen_delay -= dt;
            } else if p.shield < p.max_shield {
                p.shield = (p.shield + 12.0 * dt).min(p.max_shield);
            }

            let cool_rate = if p.overheated { 0.34 } else { 0.45 };
            p.weapon_heat = (p.weapon_heat - cool_rate * dt).max(0.0);
            if p.overheated && p.weapon_heat <= 0.12 {
                p.overheated = false;
            }

            p.yaw += yaw_delta;
            p.pitch = clamp(p.pitch + pitch_delta, -1.28, 1.28);
            p.aiming = input.mouse_right_down;
            p.sprinting = input.is_down(Key::Shift) && fwd_in > 0.1 && !p.aiming;

            let fwd = p.forward_horizontal();
            let right = p.right_horizontal();
            let move_wish = (fwd * fwd_in + right * right_in).normalize_or_zero();

            // Dodge roll on C
            if input.just_pressed(Key::C) && p.dodge_timer <= 0.0 && p.grounded {
                p.dodge_timer = 0.42;
                p.dodge_dir = if move_wish.length_sq() > 1e-4 {
                    move_wish
                } else {
                    fwd
                };
            }

            let horiz_vel = if p.dodge_timer > 0.0 {
                p.dodge_timer = (p.dodge_timer - dt).max(0.0);
                p.dodge_dir * 20.5
            } else {
                move_wish * p.move_speed()
            };

            p.velocity.x = lerp(p.velocity.x, horiz_vel.x, clamp(dt * 12.0, 0.0, 1.0));
            p.velocity.z = lerp(p.velocity.z, horiz_vel.z, clamp(dt * 12.0, 0.0, 1.0));

            // Jump & short jet-hop (Space)
            if input.just_pressed(Key::Space) && p.grounded {
                p.velocity.y = 10.5;
                p.grounded = false;
            } else if input.is_down(Key::Space) && !p.grounded && p.jet_fuel > 0.05 {
                p.velocity.y = (p.velocity.y + 34.0 * dt).min(12.5);
                p.jet_fuel = (p.jet_fuel - 0.85 * dt).max(0.0);
            } else if p.grounded {
                p.jet_fuel = (p.jet_fuel + 0.55 * dt).min(1.0);
            }

            // Gravity
            p.velocity.y -= 24.0 * dt;
            p.position += p.velocity * dt;

            // Clamp horizontal battlefield bounds unless inside a cruiser hangar
            if let Some(ci) = hangar_idx {
                p.on_cruiser_hangar = Some(ci);
            } else {
                p.on_cruiser_hangar = None;
                p.position.x = clamp(p.position.x, -1150.0, 1150.0);
                p.position.z = clamp(p.position.z, -1150.0, 1150.0);
            }

            if p.position.y <= support_y {
                p.position.y = support_y;
                if p.velocity.y < 0.0 {
                    p.velocity.y = 0.0;
                }
                p.grounded = true;
            } else if p.position.y > support_y + 0.25 {
                p.grounded = false;
            }

            let horiz_speed = Vec3::new(p.velocity.x, 0.0, p.velocity.z).length();
            if p.grounded {
                p.walk_phase += horiz_speed * dt * 1.15;
            }

            // Primary weapon fire (LMB)
            if input.mouse_left_down && !p.overheated && p.fire_cooldown <= 0.0 {
                fire_primary = true;
                let (cd, heat) = match p.class {
                    InfantryClass::Trooper => (0.14, 0.075),
                    InfantryClass::Heavy => (0.09, 0.055),
                    InfantryClass::Marksman => (0.48, 0.24),
                    InfantryClass::Engineer => (0.24, 0.11),
                };
                p.fire_cooldown = cd;
                p.weapon_heat = (p.weapon_heat + heat).min(1.0);
                if p.weapon_heat >= 0.99 {
                    p.overheated = true;
                }
            }

            // Secondary ability (Q or G)
            if (input.just_pressed(Key::Q) || input.just_pressed(Key::G))
                && p.secondary_cooldown <= 0.0
                && p.ammo > 0
            {
                fire_secondary = true;
                p.secondary_cooldown = match p.class {
                    InfantryClass::Trooper => 4.5,
                    InfantryClass::Heavy => 5.5,
                    InfantryClass::Marksman => 5.0,
                    InfantryClass::Engineer => 3.5,
                };
                p.ammo = (p.ammo - 1).max(0);
            }
        }

        // Resolve fortification collisions outside mutable player borrow
        let clamped_pos =
            self.world
                .resolve_structure_collision(self.world.player().position, 0.65, 1.85);
        let (final_support, _) = self.world.support_surface_y(clamped_pos);
        {
            let p = self.world.player_mut();
            p.position.x = clamped_pos.x;
            p.position.z = clamped_pos.z;
            if p.position.y < final_support {
                p.position.y = final_support;
            }
        }

        if fire_primary {
            let (class, faction, aim, right_h, muzzle) = {
                let p = self.world.player();
                let aim = p.aim_dir();
                let right_h = p.right_horizontal();
                let muzzle = p.eye_pos() + right_h * 0.24 + aim * 0.7;
                (p.class, p.faction, aim, right_h, muzzle)
            };

            match class {
                InfantryClass::Engineer => {
                    // Scatter Carbine: 3 tight glowing bolts!
                    for &off in &[-0.025f32, 0.0, 0.025] {
                        let d = (aim + right_h * off).normalize_or_zero();
                        self.world.spawn_projectile(Projectile {
                            position: muzzle,
                            velocity: d * 210.0,
                            faction,
                            kind: ProjectileKind::InfantryBlaster,
                            owner_is_player: true,
                            damage: 20.0,
                            splash_radius: 0.0,
                            ttl: 1.5,
                            max_ttl: 1.5,
                            scale: Vec3::new(0.70, 0.70, 1.25),
                            color: [0.32, 0.94, 1.0, 1.0],
                            homing_target: None,
                        });
                    }
                    sounds.push(SoundEvent::BlasterFire);
                }
                InfantryClass::Heavy => {
                    self.world.spawn_projectile(Projectile {
                        position: muzzle,
                        velocity: aim * 235.0,
                        faction,
                        kind: ProjectileKind::HeavyBolt,
                        owner_is_player: true,
                        damage: 22.0,
                        splash_radius: 0.0,
                        ttl: 1.8,
                        max_ttl: 1.8,
                        scale: Vec3::new(0.82, 0.82, 1.55),
                        color: [0.22, 0.82, 1.0, 1.0],
                        homing_target: None,
                    });
                    sounds.push(SoundEvent::HeavyFire);
                }
                InfantryClass::Marksman => {
                    self.world.spawn_projectile(Projectile {
                        position: muzzle,
                        velocity: aim * 440.0,
                        faction,
                        kind: ProjectileKind::SniperBolt,
                        owner_is_player: true,
                        damage: 78.0,
                        splash_radius: 0.0,
                        ttl: 2.2,
                        max_ttl: 2.2,
                        scale: Vec3::new(0.65, 0.65, 2.8),
                        color: [0.55, 0.98, 1.0, 1.0],
                        homing_target: None,
                    });
                    sounds.push(SoundEvent::SniperFire);
                }
                InfantryClass::Trooper => {
                    self.world.spawn_projectile(Projectile {
                        position: muzzle,
                        velocity: aim * 260.0,
                        faction,
                        kind: ProjectileKind::InfantryBlaster,
                        owner_is_player: true,
                        damage: 28.0,
                        splash_radius: 0.0,
                        ttl: 1.8,
                        max_ttl: 1.8,
                        scale: Vec3::new(0.72, 0.72, 1.55),
                        color: [0.24, 0.90, 1.0, 1.0],
                        homing_target: None,
                    });
                    sounds.push(SoundEvent::BlasterFire);
                }
            }
        }

        if fire_secondary {
            let p = self.world.player();
            let class = p.class;
            let faction = p.faction;
            let aim = p.aim_dir();
            let pos = p.position;
            let muzzle = p.eye_pos() + aim * 0.8;

            match class {
                InfantryClass::Trooper => {
                    // Thermal Frag Grenade
                    self.world.spawn_projectile(Projectile {
                        position: muzzle,
                        velocity: aim * 36.0 + Vec3::UP * 9.5,
                        faction,
                        kind: ProjectileKind::Grenade,
                        owner_is_player: true,
                        damage: 115.0,
                        splash_radius: 10.5,
                        ttl: 1.8,
                        max_ttl: 1.8,
                        scale: Vec3::new(0.6, 0.6, 0.6),
                        color: [1.0, 0.62, 0.16, 1.0],
                        homing_target: None,
                    });
                    sounds.push(SoundEvent::MissileLaunch);
                }
                InfantryClass::Heavy => {
                    // Anti-Vehicle Rocket
                    self.world.spawn_projectile(Projectile {
                        position: muzzle,
                        velocity: aim * 165.0,
                        faction,
                        kind: ProjectileKind::Rocket,
                        owner_is_player: true,
                        damage: 165.0,
                        splash_radius: 11.0,
                        ttl: 3.2,
                        max_ttl: 3.2,
                        scale: Vec3::new(0.95, 0.95, 2.2),
                        color: [1.0, 0.56, 0.15, 1.0],
                        homing_target: None,
                    });
                    sounds.push(SoundEvent::MissileLaunch);
                }
                InfantryClass::Marksman => {
                    // Recon Overcharge: instant shield recharge + supercharged beam shot
                    {
                        let pm = self.world.player_mut();
                        pm.shield = pm.max_shield;
                        pm.weapon_heat = 0.0;
                    }
                    self.world.spawn_projectile(Projectile {
                        position: muzzle,
                        velocity: aim * 520.0,
                        faction,
                        kind: ProjectileKind::SniperBolt,
                        owner_is_player: true,
                        damage: 135.0,
                        splash_radius: 2.5,
                        ttl: 2.4,
                        max_ttl: 2.4,
                        scale: Vec3::new(0.9, 0.9, 3.6),
                        color: [0.45, 1.0, 0.92, 1.0],
                        homing_target: None,
                    });
                    sounds.push(SoundEvent::SniperFire);
                }
                InfantryClass::Engineer => {
                    // Field Repair Burst: heals player + nearby friendly ships/troopers!
                    for ship in &mut self.world.starfighters {
                        if ship.alive
                            && ship.faction == faction
                            && ship.position.distance(pos) < 32.0
                        {
                            ship.repair(100.0);
                        }
                    }
                    for t in &mut self.world.troopers {
                        if t.alive && t.faction == faction && t.position.distance(pos) < 20.0 {
                            t.health = (t.health + 45.0).min(t.max_health);
                            t.shield = t.max_shield;
                        }
                    }
                    self.world.spawn_explosion(
                        pos + Vec3::new(0.0, 1.2, 0.0),
                        6.0,
                        [0.25, 1.0, 0.72, 1.0],
                        0.45,
                    );
                    sounds.push(SoundEvent::CaptureTick);
                }
            }
        }
    }

    fn tick_parked_ship_respawns(&mut self, dt: f32) {
        for idx in 0..self.world.starfighters.len() {
            if self.world.starfighters[idx].pilot != PilotKind::Parked
                || self.world.starfighters[idx].alive
            {
                continue;
            }
            self.world.starfighters[idx].respawn_timer -= dt;
            if self.world.starfighters[idx].respawn_timer <= 0.0 {
                let home_pad = self.world.starfighters[idx].home_pad;
                let home_cruiser = self.world.starfighters[idx].home_cruiser;
                if let Some(pad_idx) = home_pad {
                    let pad = &self.world.landing_pads[pad_idx];
                    let owner = self.world.command_posts[pad.spec.owner_cp].owner;
                    let to_center =
                        Vec3::new(-pad.position.x, 0.0, -pad.position.z).normalize_or_zero();
                    let s = &mut self.world.starfighters[idx];
                    s.alive = true;
                    s.faction = owner;
                    s.health = s.max_health;
                    s.shield = s.max_shield;
                    s.position = pad.position + Vec3::new(0.0, 2.4, 0.0);
                    s.rotation = Quat::looking_to(to_center, Vec3::UP);
                } else if let Some(ci) = home_cruiser {
                    let pos = self.world.capital_ships[ci].hangar_center_world();
                    let rot = self.world.capital_ships[ci].rotation;
                    let s = &mut self.world.starfighters[idx];
                    s.alive = true;
                    s.health = s.max_health;
                    s.shield = s.max_shield;
                    s.position = pos;
                    s.rotation = rot;
                }
            }
        }
    }

    fn ensure_valid_spawn_cp(&mut self) {
        if self
            .world
            .command_posts
            .get(self.selected_spawn_cp)
            .is_some_and(|cp| cp.owner == Faction::Vanguard)
        {
            return;
        }
        self.selected_spawn_cp = self
            .world
            .command_posts
            .iter()
            .position(|cp| cp.owner == Faction::Vanguard)
            .unwrap_or(0);
    }

    fn cycle_spawn_cp(&mut self, dir: i32) {
        let owned: Vec<usize> = self
            .world
            .command_posts
            .iter()
            .enumerate()
            .filter(|(_, cp)| cp.owner == Faction::Vanguard)
            .map(|(i, _)| i)
            .collect();
        if owned.is_empty() {
            self.selected_spawn_cp = 0;
            return;
        }
        let pos = owned
            .iter()
            .position(|&i| i == self.selected_spawn_cp)
            .unwrap_or(0);
        let len = owned.len() as i32;
        let next = ((pos as i32 + dir).rem_euclid(len)) as usize;
        self.selected_spawn_cp = owned[next];
    }

    fn respawn_player(&mut self) {
        self.ensure_valid_spawn_cp();
        let spawn = self
            .world
            .spawn_point_for_cp(self.selected_spawn_cp, Vec3::new(-16.0, 0.0, -24.0));
        let class = self.selected_class;
        let p = self.world.player_mut();
        p.alive = true;
        p.in_ship_id = None;
        p.on_cruiser_hangar = None;
        p.position = spawn;
        p.velocity = Vec3::ZERO;
        p.yaw = PI;
        p.pitch = 0.0;
        p.weapon_heat = 0.0;
        p.overheated = false;
        p.apply_class(class);
        self.game_phase = GamePhase::Playing;
    }

    fn build_engine_audio_state(&self) -> EngineAudioState {
        if let Some(ship_id) = self.world.player().in_ship_id
            && let Some(ship) = self.world.fighter_by_id(ship_id)
        {
            return EngineAudioState {
                in_ship: true,
                throttle: ship.throttle,
                speed: ship.speed,
                boosting: ship.boosting,
                altitude: ship.position.y,
                reentry_intensity: ship.reentry_intensity,
                muted: self.game_phase == GamePhase::Title,
            };
        }
        EngineAudioState {
            in_ship: false,
            throttle: 0.0,
            speed: self.world.player().velocity.length(),
            boosting: false,
            altitude: self.world.player().position.y,
            reentry_intensity: 0.0,
            muted: self.game_phase == GamePhase::Title,
        }
    }

    pub fn build_snapshot(&self, telemetry: &TelemetrySnapshot, aspect: f32) -> SceneSnapshot {
        self.build_snapshot_with_override(telemetry, aspect, None)
    }

    pub(crate) fn build_snapshot_with_override(
        &self,
        telemetry: &TelemetrySnapshot,
        aspect: f32,
        cam_override: Option<CameraOverride>,
    ) -> SceneSnapshot {
        let aspect = aspect.max(0.1);
        let (eye, target, up, fov_deg, reentry, speed_factor, dmg_flash) =
            if let Some(ov) = cam_override {
                (
                    ov.eye,
                    ov.target,
                    ov.up,
                    ov.fov_deg,
                    ov.reentry_intensity,
                    ov.speed_factor,
                    ov.damage_flash,
                )
            } else {
                self.compute_active_camera()
            };

        let mut snap = SceneSnapshot {
            camera_eye: eye,
            camera_target: target,
            camera_up: up,
            camera_fov_deg: fov_deg,
            camera_altitude: eye.y,
            sun_dir: Vec3::new(0.55, 0.68, -0.48).normalize(),
            sun_color: [1.0, 0.94, 0.84],
            opaque: Vec::with_capacity(440),
            additive: Vec::with_capacity(240),
            lights: Vec::with_capacity(32),
            time: self.time,
            reentry_intensity: reentry,
            damage_flash: dmg_flash,
            speed_factor,
            ..SceneSnapshot::default()
        };

        // 1. Sculpted Ground Battlefield Terrain (`detail_id = 1.0`, neutral white tint)
        snap.opaque.push(RenderInstance::new(
            MeshId::Terrain,
            Mat4::IDENTITY,
            [1.0, 1.0, 1.0, 1.0],
            [0.04, 0.90, 0.0, 1.0],
            true,
        ));

        // 2. Giant Curved Planetary Sphere Backdrop (`detail_id = 6.0`)
        snap.opaque.push(RenderInstance::new(
            MeshId::PlanetSphere,
            Mat4::from_scale_rotation_translation(
                Vec3::splat(PLANET_RADIUS),
                Quat::IDENTITY,
                PLANET_CENTER,
            ),
            [1.0, 1.0, 1.0, 1.0],
            [0.05, 0.86, 0.0, 6.0],
            false,
        ));

        // 3. Command Posts + Tall Pulsing Skybeams
        let mut light_candidates: Vec<(f32, PointLight)> = Vec::with_capacity(64);
        for cp in &self.world.command_posts {
            let color = cp.owner.color();
            snap.opaque.push(RenderInstance::new(
                MeshId::CommandPostBase,
                Mat4::from_translation(cp.position),
                color,
                [0.48, 0.40, 0.0, 2.0],
                true,
            ));

            let pulse = if cp.contested {
                0.75 + 0.35 * (self.time * 8.0).sin()
            } else {
                0.92 + 0.08 * (self.time * 2.5 + cp.spec.id as f32).sin()
            };
            snap.additive.push(RenderInstance::new(
                MeshId::CommandPostBeacon,
                Mat4::from_scale_rotation_translation(
                    Vec3::new(0.58, 1.45, 0.58),
                    Quat::IDENTITY,
                    cp.position,
                ),
                [color[0], color[1], color[2], 0.64 * pulse],
                [0.0, 1.0, 2.15 * pulse, 3.0],
                false,
            ));

            let lpos = cp.position + Vec3::new(0.0, 14.0, 0.0);
            light_candidates.push((
                lpos.distance_sq(eye),
                PointLight::new(lpos, 65.0, [color[0], color[1], color[2]], 2.2 * pulse),
            ));
        }

        // 4. Starfighter Landing Pads
        for pad in &self.world.landing_pads {
            let owner = self.world.command_posts[pad.spec.owner_cp].owner;
            let tint = match owner {
                Faction::Vanguard => [0.76, 0.84, 0.94, 1.0],
                Faction::Dominion => [0.72, 0.64, 0.66, 1.0],
                Faction::Neutral => [0.80, 0.78, 0.74, 1.0],
            };
            snap.opaque.push(RenderInstance::new(
                MeshId::LandingPad,
                Mat4::from_scale_rotation_translation(
                    Vec3::ONE,
                    Quat::from_rotation_y(pad.yaw),
                    pad.position,
                ),
                tint,
                [0.42, 0.48, 0.0, 2.0],
                true,
            ));
        }

        // 5. Tactical Fortifications (Bunkers, Towers, Cover Barricades)
        for prop in &self.world.structures {
            snap.opaque.push(RenderInstance::new(
                prop.mesh,
                Mat4::from_scale_rotation_translation(prop.scale, prop.rotation, prop.position),
                prop.color,
                prop.material,
                true,
            ));
        }

        // 6. Volumetric Cloud Deck (`detail_id = 5.0` in `snapshot.additive` for alpha blending)
        for cloud in &self.world.clouds {
            snap.additive.push(RenderInstance::new(
                MeshId::CloudPuff,
                Mat4::from_scale_rotation_translation(cloud.scale, cloud.rotation, cloud.position),
                cloud.color,
                [0.0, 0.95, 0.12, 5.0],
                false,
            ));
        }

        // 7. Orbital Capital Cruisers, Destructible Subsystems, and Translucent Shield Domes
        for ship in &self.world.capital_ships {
            let hull_tint = match ship.faction {
                Faction::Vanguard => [0.88, 0.92, 0.98, 1.0],
                Faction::Dominion => [0.64, 0.58, 0.62, 1.0],
                Faction::Neutral => [0.80, 0.80, 0.82, 1.0],
            };
            snap.opaque.push(RenderInstance::new(
                MeshId::CapitalCruiserHull,
                Mat4::from_scale_rotation_translation(Vec3::ONE, ship.rotation, ship.position),
                hull_tint,
                [0.65, 0.36, 0.0, 4.0],
                false,
            ));

            // Glowing hangar guidance light inside open bay
            let hpos = ship.hangar_center_world();
            let fc = ship.faction.color();
            light_candidates.push((
                hpos.distance_sq(eye),
                PointLight::new(hpos, 160.0, [fc[0], fc[1], fc[2]], 5.5),
            ));

            for (si, sub) in ship.subsystems.iter().enumerate() {
                let spos = ship.subsystem_world_pos(si);
                let (color, emissive) = if sub.destroyed {
                    ([0.18, 0.16, 0.16, 1.0], 0.0)
                } else {
                    let pulse = 1.0 + 0.25 * (self.time * 4.0 + si as f32).sin();
                    let c = ship.faction.color();
                    (
                        [
                            lerp(c[0], 1.0, sub.hit_flash * 2.5),
                            lerp(c[1], 1.0, sub.hit_flash * 2.5),
                            lerp(c[2], 1.0, sub.hit_flash * 2.5),
                            1.0,
                        ],
                        1.4 * pulse + sub.hit_flash * 4.0,
                    )
                };
                snap.opaque.push(RenderInstance::new(
                    MeshId::CapitalSubsystem,
                    Mat4::from_scale_rotation_translation(sub.scale, ship.rotation, spos),
                    color,
                    [0.55, 0.34, emissive, 2.0],
                    false,
                ));
                if !sub.destroyed {
                    light_candidates.push((
                        spos.distance_sq(eye),
                        PointLight::new(spos, 120.0, [fc[0], fc[1], fc[2]], 4.0),
                    ));
                }
            }

            if ship.shield_generator_alive() && ship.shield > 0.0 {
                let alpha = 0.10 + ship.shield_flash * 0.24;
                let emissive = 1.15 + ship.shield_flash * 2.4;
                snap.additive.push(RenderInstance::new(
                    MeshId::ShieldDome,
                    Mat4::from_scale_rotation_translation(
                        Vec3::new(115.0, 70.0, 235.0),
                        ship.rotation,
                        ship.position,
                    ),
                    [fc[0], fc[1], fc[2], alpha],
                    [0.0, 0.2, emissive, 3.0],
                    false,
                ));
            }
        }

        // 8. Orbiting Asteroids
        for rock in &self.world.asteroids {
            snap.opaque.push(RenderInstance::new(
                MeshId::Asteroid,
                Mat4::from_scale_rotation_translation(rock.scale, rock.rotation, rock.position),
                rock.color,
                [0.08, 0.88, 0.0, 0.0],
                false,
            ));
        }

        // 9. Hover Tanks
        for tank in &self.world.hover_tanks {
            if !tank.alive {
                continue;
            }
            let tint = match tank.faction {
                Faction::Vanguard => [0.70, 0.84, 0.98, 1.0],
                Faction::Dominion => [0.58, 0.44, 0.46, 1.0],
                Faction::Neutral => [0.76, 0.76, 0.76, 1.0],
            };
            let color = apply_hit_flash(tint, tank.hit_flash);
            snap.opaque.push(RenderInstance::new(
                MeshId::HoverTank,
                Mat4::from_scale_rotation_translation(
                    Vec3::ONE,
                    Quat::from_rotation_y(tank.yaw),
                    tank.position,
                ),
                color,
                [0.54, 0.38, 0.0, 2.0],
                true,
            ));
        }

        // 10. Starfighters + Engine Exhaust Glows
        for ship in &self.world.starfighters {
            if !ship.alive {
                continue;
            }
            if ship.pilot == PilotKind::Player && self.first_person && cam_override.is_none() {
                continue;
            }
            let base_tint = match ship.faction {
                Faction::Vanguard => [0.84, 0.92, 1.0, 1.0],
                Faction::Dominion => [0.66, 0.54, 0.56, 1.0],
                Faction::Neutral => [0.84, 0.84, 0.86, 1.0],
            };
            let color = apply_hit_flash(base_tint, ship.hit_flash);
            snap.opaque.push(RenderInstance::new(
                ship.mesh_id(),
                Mat4::from_scale_rotation_translation(Vec3::ONE, ship.rotation, ship.position),
                color,
                [0.60, 0.30, 0.0, 2.0],
                ship.position.y < 850.0,
            ));

            // Glowing engine exhaust trails when flying (crisp aft cones without hull blowout)
            if ship.pilot != PilotKind::Parked {
                let fwd = ship.rotation.forward();
                let right = ship.rotation.right();
                let up = ship.rotation.up();
                let boost_len = if ship.boosting { 0.82 } else { 0.36 };
                let glow_color = if ship.faction == Faction::Vanguard {
                    [0.24, 0.84, 1.0, 0.88]
                } else {
                    [1.0, 0.34, 0.16, 0.88]
                };
                for &side in &[-1.42f32, 1.42] {
                    let epos =
                        ship.position - fwd * (6.9 + boost_len * 2.8) + right * side - up * 0.12;
                    snap.additive.push(RenderInstance::new(
                        MeshId::BlasterBolt,
                        Mat4::from_scale_rotation_translation(
                            Vec3::new(0.42, 0.42, boost_len),
                            ship.rotation,
                            epos,
                        ),
                        glow_color,
                        [0.0, 1.0, if ship.boosting { 3.6 } else { 2.6 }, 3.0],
                        false,
                    ));
                }
                if ship.pilot == PilotKind::Player {
                    let lpos = ship.position - fwd * 12.0;
                    light_candidates.push((
                        lpos.distance_sq(eye),
                        PointLight::new(
                            lpos,
                            18.0,
                            [glow_color[0], glow_color[1], glow_color[2]],
                            if ship.boosting { 1.8 } else { 1.0 },
                        ),
                    ));
                }
            }
        }

        // 11. Articulated Infantry Troopers
        for t in &self.world.troopers {
            if !t.alive || t.in_ship_id.is_some() {
                continue;
            }
            if t.is_player && self.first_person && cam_override.is_none() {
                continue;
            }
            emit_trooper_instances(t, &mut snap.opaque);
        }

        // 12. Active Glowing Blaster Bolts, Turbolasers & Missiles
        for proj in &self.world.projectiles {
            let dir = proj.velocity.normalize_or_zero();
            let rot = Quat::looking_to(dir, Vec3::UP);
            let emissive = match proj.kind {
                ProjectileKind::Turbolaser => 5.0,
                ProjectileKind::FighterLaser
                | ProjectileKind::Missile
                | ProjectileKind::TankShell => 4.6,
                _ => 4.2,
            };
            snap.additive.push(RenderInstance::new(
                MeshId::BlasterBolt,
                Mat4::from_scale_rotation_translation(proj.scale, rot, proj.position),
                proj.color,
                [0.0, 1.0, emissive, 3.0],
                false,
            ));
            let radius = match proj.kind {
                ProjectileKind::Turbolaser => 85.0,
                ProjectileKind::TankShell | ProjectileKind::Missile => 32.0,
                _ => 18.0,
            };
            light_candidates.push((
                proj.position.distance_sq(eye),
                PointLight::new(
                    proj.position,
                    radius,
                    [proj.color[0], proj.color[1], proj.color[2]],
                    3.2,
                ),
            ));
        }

        // 13. Expanding HDR Explosions
        for exp in &self.world.explosions {
            let t = clamp(exp.age / exp.duration.max(0.01), 0.0, 1.0);
            let scale = exp.max_radius * (0.28 + 0.72 * t.sqrt());
            let fade = (1.0 - t) * (1.0 - t);
            snap.additive.push(RenderInstance::new(
                MeshId::ExplosionSphere,
                Mat4::from_scale_rotation_translation(
                    Vec3::splat(scale),
                    Quat::IDENTITY,
                    exp.position,
                ),
                [exp.color[0], exp.color[1], exp.color[2], fade],
                [0.0, 1.0, 4.8 * fade, 3.0],
                false,
            ));
            light_candidates.push((
                exp.position.distance_sq(eye) * 0.25, // prioritize explosions strongly!
                PointLight::new(
                    exp.position,
                    exp.max_radius * 4.5,
                    [exp.color[0], exp.color[1], exp.color[2]],
                    exp.light_intensity * fade,
                ),
            ));
        }

        // Sort and keep up to 32 highest-priority dynamic lights for Metal PBR pass
        light_candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, light) in light_candidates.into_iter().take(32) {
            snap.lights.push(light);
        }

        // 14. Build Full HudState with normalized [0..1] world-to-screen projections & heading-rotated radar
        let view = Mat4::look_at_rh(snap.camera_eye, snap.camera_target, snap.camera_up);
        let proj = Mat4::perspective_rev_z(deg_to_rad(snap.camera_fov_deg), aspect, 0.25, 45_000.0);
        let view_proj = proj * view;

        self.populate_hud(&mut snap, &view_proj, telemetry);
        snap
    }

    fn compute_active_camera(&self) -> (Vec3, Vec3, Vec3, f32, f32, f32, f32) {
        if self.game_phase == GamePhase::Title {
            let a = self.time * 0.14 - 2.25;
            let eye = Vec3::new(
                a.cos() * 340.0,
                138.0 + (self.time * 0.3).sin() * 14.0,
                a.sin() * 340.0,
            );
            let target = Vec3::new(0.0, 86.0, 0.0);
            return (eye, target, Vec3::UP, 68.0, 0.0, 0.0, 0.0);
        }

        // Piloting a starfighter
        if let Some(ship_id) = self.world.player().in_ship_id
            && let Some(ship) = self.world.fighter_by_id(ship_id)
        {
            let fwd = ship.rotation.forward();
            let up = ship.rotation.up();
            let speed_factor = clamp((ship.speed - 140.0) / 240.0, 0.0, 1.0);
            let fov = 66.0 + speed_factor * 10.0;
            if self.first_person {
                let eye = ship.position + fwd * 2.2 + up * 1.15;
                let target = eye + fwd * 200.0;
                return (
                    eye,
                    target,
                    up,
                    fov,
                    ship.reentry_intensity,
                    speed_factor,
                    self.damage_flash,
                );
            }
            let chase_dist = 21.0 + speed_factor * 5.0;
            let mut eye = ship.position - fwd * chase_dist + Vec3::UP * 5.6;
            let min_cam_y = terrain_height(eye.x, eye.z) + 3.0;
            if eye.y < min_cam_y {
                eye.y = min_cam_y;
            }
            let target = ship.position + fwd * 120.0;
            return (
                eye,
                target,
                Vec3::UP,
                fov,
                ship.reentry_intensity,
                speed_factor,
                self.damage_flash,
            );
        }

        // On foot (infantry 1st/3rd person)
        let p = self.world.player();
        let aim = p.aim_dir();
        let right = p.right_horizontal();
        let fov = if p.aiming {
            if p.class == InfantryClass::Marksman {
                32.0
            } else {
                48.0
            }
        } else {
            65.0
        };

        if self.first_person {
            let eye = p.eye_pos();
            return (
                eye,
                eye + aim * 120.0,
                Vec3::UP,
                fov,
                0.0,
                0.0,
                self.damage_flash,
            );
        }

        let shoulder_back = if p.aiming { 2.7 } else { 4.2 };
        let shoulder_right = if p.aiming { 0.85 } else { 1.15 };
        let mut eye =
            p.position + Vec3::new(0.0, 2.05, 0.0) - aim * shoulder_back + right * shoulder_right;
        if p.on_cruiser_hangar.is_none() {
            let min_y = terrain_height(eye.x, eye.z) + 0.65;
            if eye.y < min_y {
                eye.y = min_y;
            }
        }
        let target = p.eye_pos() + aim * 90.0;
        (eye, target, Vec3::UP, fov, 0.0, 0.0, self.damage_flash)
    }

    fn populate_hud(
        &self,
        snap: &mut SceneSnapshot,
        view_proj: &Mat4,
        telemetry: &TelemetrySnapshot,
    ) {
        let hud = &mut snap.hud;
        hud.vanguard_tickets = self.vanguard_tickets;
        hud.dominion_tickets = self.dominion_tickets;
        hud.max_tickets = INITIAL_TICKETS;
        hud.game_phase = self.game_phase;
        hud.first_person = self.first_person;
        hud.hit_marker = self.hit_marker;
        hud.kill_marker = self.kill_marker;
        hud.kill_feed = self.kill_feed.clone();
        hud.selected_spawn_cp = self.selected_spawn_cp;
        hud.player_kills = self.player_kills;
        hud.player_captures = self.player_captures;
        hud.player_subsystems_destroyed = self.player_subsystems_destroyed;
        hud.interact_prompt = self.interact_prompt.clone();
        hud.show_telemetry = self.show_telemetry;
        hud.telemetry_snapshot = *telemetry;

        // Command Post markers (normalized [0..1] top-left screen coords)
        hud.command_posts.clear();
        for cp in &self.world.command_posts {
            let screen_pos =
                world_to_screen(view_proj, cp.position + Vec3::new(0.0, 16.0, 0.0), 1.0, 1.0);
            hud.command_posts.push(CommandPostHud {
                id: cp.spec.id,
                name: cp.spec.name,
                world_pos: cp.position,
                screen_pos,
                owner: cp.owner,
                capture_progress: cp.capture_progress,
                contested: cp.contested,
            });
        }

        // Capital Cruiser HUD & projected subsystem markers
        if let Some(van) = self.world.capital_ships.first() {
            hud.vanguard_cruiser = build_capital_ship_hud(van, view_proj);
        }
        if let Some(dom) = self.world.capital_ships.get(1) {
            hud.dominion_cruiser = build_capital_ship_hud(dom, view_proj);
        }

        // Player / Ship HUD vitals & flight telemetry
        let player = self.world.player();
        hud.player_class = self.selected_class;
        hud.respawn_timer = player.respawn_timer;

        if let Some(ship_id) = player.in_ship_id
            && let Some(ship) = self.world.fighter_by_id(ship_id)
        {
            hud.in_ship = true;
            hud.player_health = ship.health;
            hud.player_max_health = ship.max_health;
            hud.player_shield = ship.shield;
            hud.player_max_shield = ship.max_shield;
            hud.weapon_heat = ship.weapon_heat;
            hud.weapon_overheated = ship.overheated;
            hud.ammo = if ship.missile_cooldown <= 0.0 { 1 } else { 0 };
            hud.secondary_cooldown = ship.missile_cooldown;
            hud.speed = ship.speed;
            hud.altitude = ship.position.y;
            hud.regime = AltitudeRegime::from_altitude(ship.position.y);
            hud.boost = ship.boost;
            hud.missile_lock = ship.missile_lock;
            let (t_sp, lead_sp) = compute_target_screen_pips(&self.world, ship, view_proj);
            hud.target_screen_pos = t_sp;
            hud.lead_pip_screen_pos = lead_sp;
        } else {
            hud.in_ship = false;
            hud.player_health = player.health;
            hud.player_max_health = player.max_health;
            hud.player_shield = player.shield;
            hud.player_max_shield = player.max_shield;
            hud.weapon_heat = player.weapon_heat;
            hud.weapon_overheated = player.overheated;
            hud.ammo = player.ammo;
            hud.secondary_cooldown = player.secondary_cooldown;
            hud.speed = Vec3::new(player.velocity.x, 0.0, player.velocity.z).length();
            hud.altitude = player.position.y;
            hud.regime = AltitudeRegime::from_altitude(player.position.y);
            hud.boost = player.jet_fuel;
            hud.missile_lock = 0.0;
            hud.target_screen_pos = None;
            hud.lead_pip_screen_pos = None;
        }

        // Dynamic auto-scaling Tactical Radar (`360m` on ground, `2200m` in orbit/upper-atmo)
        let ref_pos = if hud.in_ship {
            player.position
        } else if self.game_phase == GamePhase::Title {
            snap.camera_eye
        } else {
            player.position
        };
        let orbital_mode = ref_pos.y > 1800.0;
        let radar_range = if orbital_mode { 2200.0 } else { 360.0 };
        hud.radar_range = radar_range;

        let cam_fwd = (snap.camera_target - snap.camera_eye).normalize_or_zero();
        let mut fwd_xz = Vec3::new(cam_fwd.x, 0.0, cam_fwd.z).normalize_or_zero();
        if fwd_xz.length_sq() < 1e-4 {
            fwd_xz = Vec3::NEG_Z;
        }
        // Right-handed: fwd x UP = (-fwd.z, 0, fwd.x)
        let right_xz = Vec3::new(-fwd_xz.z, 0.0, fwd_xz.x);

        let push_blip =
            |blips: &mut Vec<RadarBlip>, world_pos: Vec3, faction: Faction, kind: RadarBlipKind| {
                let d = world_pos - ref_pos;
                let horiz_sq = d.x * d.x + d.z * d.z;
                if horiz_sq > (radar_range * 1.15).powi(2) {
                    return;
                }
                let rel_x = d.x * right_xz.x + d.z * right_xz.z;
                // `-Z` is forward = UP on radar!
                let rel_z = -(d.x * fwd_xz.x + d.z * fwd_xz.z);
                blips.push(RadarBlip {
                    rel_x,
                    rel_z,
                    rel_y: d.y,
                    faction,
                    kind,
                });
            };

        hud.radar_blips.clear();
        if orbital_mode {
            for ship in &self.world.capital_ships {
                push_blip(
                    &mut hud.radar_blips,
                    ship.position,
                    ship.faction,
                    RadarBlipKind::CapitalShip,
                );
                for (si, sub) in ship.subsystems.iter().enumerate() {
                    if !sub.destroyed {
                        push_blip(
                            &mut hud.radar_blips,
                            ship.subsystem_world_pos(si),
                            ship.faction,
                            RadarBlipKind::Subsystem,
                        );
                    }
                }
            }
            for f in &self.world.starfighters {
                if f.alive && f.pilot != PilotKind::Player && f.position.y > 1600.0 {
                    push_blip(
                        &mut hud.radar_blips,
                        f.position,
                        f.faction,
                        RadarBlipKind::Starfighter,
                    );
                }
            }
        } else {
            for cp in &self.world.command_posts {
                push_blip(
                    &mut hud.radar_blips,
                    cp.position,
                    cp.owner,
                    RadarBlipKind::CommandPost,
                );
            }
            for t in &self.world.troopers {
                if t.alive && !t.is_player && t.in_ship_id.is_none() {
                    push_blip(
                        &mut hud.radar_blips,
                        t.position,
                        t.faction,
                        RadarBlipKind::Infantry,
                    );
                }
            }
            for tank in &self.world.hover_tanks {
                if tank.alive {
                    push_blip(
                        &mut hud.radar_blips,
                        tank.position,
                        tank.faction,
                        RadarBlipKind::HoverTank,
                    );
                }
            }
            for f in &self.world.starfighters {
                if f.alive && f.pilot != PilotKind::Player && f.position.y < 1400.0 {
                    push_blip(
                        &mut hud.radar_blips,
                        f.position,
                        f.faction,
                        RadarBlipKind::Starfighter,
                    );
                }
            }
        }
    }

    pub fn build_capture_tour(&mut self, aspect: f32) -> Vec<CaptureShot> {
        capture::build_capture_tour(self, aspect)
    }
}

fn build_capital_ship_hud(ship: &crate::world::CapitalShip, view_proj: &Mat4) -> CapitalShipHud {
    let subsystems = ship
        .subsystems
        .iter()
        .enumerate()
        .map(|(si, sub)| {
            let world_pos = ship.subsystem_world_pos(si);
            SubsystemHud {
                kind: sub.kind,
                faction: sub.faction,
                world_pos,
                screen_pos: world_to_screen(view_proj, world_pos, 1.0, 1.0),
                health: sub.health,
                max_health: sub.max_health,
                destroyed: sub.destroyed,
            }
        })
        .collect();

    CapitalShipHud {
        name: ship.name,
        faction: ship.faction,
        hull: ship.hull,
        max_hull: ship.max_hull,
        shield: ship.shield,
        max_shield: ship.max_shield,
        subsystems,
    }
}

fn emit_trooper_instances(t: &Trooper, opaque: &mut Vec<RenderInstance>) {
    let base_color = match (t.faction, t.class) {
        (Faction::Vanguard, InfantryClass::Heavy) => [0.68, 0.84, 1.0, 1.0],
        (Faction::Vanguard, InfantryClass::Marksman) => [0.78, 0.90, 0.96, 1.0],
        (Faction::Vanguard, InfantryClass::Engineer) => [0.88, 0.86, 0.72, 1.0],
        (Faction::Vanguard, InfantryClass::Trooper) => [0.84, 0.92, 1.0, 1.0],
        (Faction::Dominion, InfantryClass::Heavy) => [0.62, 0.34, 0.36, 1.0],
        (Faction::Dominion, InfantryClass::Marksman) => [0.54, 0.44, 0.48, 1.0],
        (Faction::Dominion, InfantryClass::Engineer) => [0.64, 0.52, 0.42, 1.0],
        (Faction::Dominion, InfantryClass::Trooper) => [0.70, 0.42, 0.44, 1.0],
        (Faction::Neutral, _) => [0.82, 0.80, 0.74, 1.0],
    };
    let armor_color = apply_hit_flash(base_color, t.hit_flash);
    let limb_color = apply_hit_flash(
        [
            base_color[0] * 0.86,
            base_color[1] * 0.86,
            base_color[2] * 0.88,
            1.0,
        ],
        t.hit_flash,
    );
    let mat = [0.28, 0.48, 0.0, 0.0];

    let body_rot = Quat::from_rotation_y(t.yaw);
    let aim_rot = Quat::from_euler_yxz(t.yaw, t.pitch, 0.0);
    let scale_w = if t.class == InfantryClass::Heavy {
        1.12
    } else {
        1.0
    };

    // Torso (`TrooperBody` at hip height ~0.95m above feet)
    let body_pos = t.position + Vec3::new(0.0, 0.96, 0.0);
    opaque.push(RenderInstance::new(
        MeshId::TrooperBody,
        Mat4::from_scale_rotation_translation(Vec3::new(scale_w, 1.0, scale_w), body_rot, body_pos),
        armor_color,
        mat,
        true,
    ));

    // Helmet (`TrooperHead` at y_feet + 1.62)
    let head_pos = t.position + Vec3::new(0.0, 1.62, 0.0);
    opaque.push(RenderInstance::new(
        MeshId::TrooperHead,
        Mat4::from_scale_rotation_translation(Vec3::ONE, aim_rot, head_pos),
        armor_color,
        mat,
        true,
    ));

    // Swinging Legs (`TrooperLimb` segment runs 0..-0.45m along -Y -> scale Y ~2.05 reaches ground!)
    let horiz_speed = Vec3::new(t.velocity.x, 0.0, t.velocity.z).length();
    let stride = if horiz_speed > 0.4 {
        t.walk_phase.sin() * clamp(horiz_speed / 12.0, 0.25, 1.0) * 0.56
    } else {
        0.14
    };
    for &(side, swing) in &[(-0.17f32, stride), (0.17, -stride)] {
        let hip = t.position + body_rot.mul_vec3(Vec3::new(side, 0.92, 0.0));
        let leg_rot = body_rot * Quat::from_rotation_x(swing);
        opaque.push(RenderInstance::new(
            MeshId::TrooperLimb,
            Mat4::from_scale_rotation_translation(Vec3::new(1.0, 2.05, 1.0), leg_rot, hip),
            limb_color,
            mat,
            true,
        ));
    }

    // Arms raised forward gripping the blaster rifle
    for &(side, pitch_off) in &[
        (-0.32f32, 0.92 + t.pitch * 0.6),
        (0.32, 1.15 + t.pitch * 0.8),
    ] {
        let shoulder = t.position + body_rot.mul_vec3(Vec3::new(side, 1.42, 0.0));
        let arm_rot = body_rot * Quat::from_rotation_x(pitch_off);
        opaque.push(RenderInstance::new(
            MeshId::TrooperLimb,
            Mat4::from_scale_rotation_translation(Vec3::new(0.84, 1.42, 0.84), arm_rot, shoulder),
            limb_color,
            mat,
            true,
        ));
    }

    // Blaster Rifle held forward along aim direction
    let rifle_pos = t.position + body_rot.mul_vec3(Vec3::new(0.24, 1.24, -0.34));
    let rifle_scale = match t.class {
        InfantryClass::Marksman => Vec3::new(0.95, 0.95, 1.38),
        InfantryClass::Heavy => Vec3::new(1.22, 1.18, 1.15),
        _ => Vec3::ONE,
    };
    opaque.push(RenderInstance::new(
        MeshId::TrooperRifle,
        Mat4::from_scale_rotation_translation(rifle_scale, aim_rot, rifle_pos),
        [0.42, 0.45, 0.50, 1.0],
        [0.55, 0.36, 0.0, 2.0],
        true,
    ));
}

#[inline]
fn apply_hit_flash(base: [f32; 4], flash: f32) -> [f32; 4] {
    if flash <= 0.001 {
        return base;
    }
    let t = clamp(flash * 3.0, 0.0, 0.85);
    [
        lerp(base[0], 1.0, t),
        lerp(base[1], 0.92, t),
        lerp(base[2], 0.82, t),
        base[3],
    ]
}

fn read_class_hotkey(input: &InputState) -> Option<InfantryClass> {
    if input.just_pressed(Key::Num1) {
        Some(InfantryClass::Trooper)
    } else if input.just_pressed(Key::Num2) {
        Some(InfantryClass::Heavy)
    } else if input.just_pressed(Key::Num3) {
        Some(InfantryClass::Marksman)
    } else if input.just_pressed(Key::Num4) {
        Some(InfantryClass::Engineer)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::SoundEvent;

    #[test]
    fn world_initializes_full_space_to_ground_battlefield() {
        let sim = Simulation::new(42);
        assert_eq!(sim.world.command_posts.len(), 5);
        assert_eq!(sim.world.landing_pads.len(), 6);
        assert_eq!(sim.world.capital_ships.len(), 2);
        assert!(sim.world.clouds.len() >= 70, "expected ~75 cloud puffs");
        assert!(
            (25..=40).contains(&sim.world.asteroids.len()),
            "expected 25-35 asteroids, got {}",
            sim.world.asteroids.len()
        );
        // 1 player + 28 AI infantry = 29 troopers
        assert_eq!(sim.world.troopers.len(), 29);
        assert_eq!(sim.world.hover_tanks.len(), 2);
        // 6 ground pad ships + 2 cruiser hangar ships + 12 AI starfighters = 20 starfighters
        assert_eq!(sim.world.starfighters.len(), 20);
        // Verify fortifications grounded accurately
        assert!(sim.world.structures.len() >= 30);
    }

    #[test]
    fn boarding_flight_ascent_reentry_and_disembarking_work_continuously() {
        let mut sim = Simulation::new(7);
        sim.game_phase = GamePhase::Playing;

        // Move player right next to Vanguard Pad Alpha's parked starfighter
        let pad_ship_pos = sim
            .world
            .starfighters
            .iter()
            .find(|s| s.faction == Faction::Vanguard && s.pilot == PilotKind::Parked)
            .expect("parked Vanguard ship")
            .position;
        sim.world.player_mut().position = pad_ship_pos + Vec3::new(6.0, 0.0, 0.0);

        // Press E -> seamlessly board starfighter
        let mut input = InputState::default();
        input.set_key(Key::E, true);
        let (events, _) = sim.step(1.0 / 60.0, &input);
        assert!(sim.world.player().in_ship_id.is_some());
        assert!(events.contains(&SoundEvent::ShipBoard));

        // Pitch steeply up (+75 deg) and hold W + Shift afterburner boost -> climb from ground to Low Orbit!
        let ship_id = sim.world.player().in_ship_id.unwrap();
        sim.world.fighter_by_id_mut(ship_id).unwrap().pitch = 1.28;
        let mut climb_input = InputState::default();
        climb_input.set_key(Key::W, true);
        climb_input.set_key(Key::Shift, true);
        let mut saw_cloud_deck = false;
        for _ in 0..840 {
            // 14 seconds at 60 Hz
            sim.step(1.0 / 60.0, &climb_input);
            let y = sim.world.fighter_by_id(ship_id).unwrap().position.y;
            if AltitudeRegime::from_altitude(y) == AltitudeRegime::CloudDeck {
                saw_cloud_deck = true;
            }
        }
        let peak_y = sim.world.fighter_by_id(ship_id).unwrap().position.y;
        assert!(saw_cloud_deck, "must fly continuously through CloudDeck");
        assert!(
            peak_y > 3000.0,
            "expected continuous boost climb to reach Low Orbit (>3000m) in <=14s, got {peak_y}m"
        );

        // Dive fast straight down through Upper Atmosphere -> triggers reentry_intensity & ReentryWhoosh!
        {
            let s = sim.world.fighter_by_id_mut(ship_id).unwrap();
            s.position = Vec3::new(0.0, 2600.0, 0.0);
            s.pitch = -1.25;
            s.speed = 320.0;
            s.velocity = Vec3::new(0.0, -240.0, 0.0);
        }
        let mut max_reentry = 0.0f32;
        let mut heard_reentry = false;
        for _ in 0..90 {
            let (ev, audio) = sim.step(1.0 / 60.0, &climb_input);
            max_reentry = max_reentry.max(audio.reentry_intensity);
            if ev.contains(&SoundEvent::ReentryWhoosh) {
                heard_reentry = true;
            }
        }
        assert!(
            max_reentry > 0.4,
            "expected reentry plasma glow > 0.4, got {max_reentry}"
        );
        assert!(heard_reentry, "expected ReentryWhoosh sound event");

        // Fly into VCS RESOLUTE's open hangar bay slowly and disembark via E!
        let hangar_pos = sim.world.capital_ships[0].hangar_center_world();
        {
            let s = sim.world.fighter_by_id_mut(ship_id).unwrap();
            s.position = hangar_pos;
            s.speed = 12.0;
            s.velocity = Vec3::ZERO;
            s.throttle = 0.0;
        }
        let mut exit_input = InputState::default();
        exit_input.set_key(Key::E, true);
        let (ev, _) = sim.step(1.0 / 60.0, &exit_input);
        assert!(ev.contains(&SoundEvent::ShipBoard));
        assert!(sim.world.player().in_ship_id.is_none());
        assert_eq!(sim.world.player().on_cruiser_hangar, Some(0));
    }

    #[test]
    fn command_post_capture_flips_owner_and_bleeds_enemy_tickets() {
        let mut sim = Simulation::new(11);
        sim.game_phase = GamePhase::Playing;

        // Place player + 3 Vanguard troopers on Central Citadel (initially Neutral) and clear enemies
        let citadel = sim.world.command_posts[2].position;
        for t in &mut sim.world.troopers {
            if t.faction == Faction::Dominion {
                t.position = Vec3::new(0.0, terrain_height(0.0, 680.0), 680.0);
            }
        }
        sim.world.player_mut().position = citadel + Vec3::new(2.0, 0.0, 2.0);
        for t in sim
            .world
            .troopers
            .iter_mut()
            .filter(|t| !t.is_player && t.faction == Faction::Vanguard)
            .take(3)
        {
            t.position = citadel + Vec3::new(-4.0, 0.0, 3.0);
        }

        let start_dom_tickets = sim.dominion_tickets;
        let idle = InputState::default();
        let mut captured_event = false;
        for _ in 0..360 {
            let (ev, _) = sim.step(1.0 / 60.0, &idle);
            if ev.contains(&SoundEvent::CaptureComplete) {
                captured_event = true;
            }
        }
        assert_eq!(
            sim.world.command_posts[2].owner,
            Faction::Vanguard,
            "Central Citadel should flip to Vanguard"
        );
        assert!(captured_event, "CaptureComplete sound should trigger");
        assert!(
            sim.dominion_tickets < start_dom_tickets,
            "holding 3+ Command Posts must bleed enemy tickets"
        );
    }

    #[test]
    fn capital_ship_subsystem_destruction_drops_shields_and_penalizes_tickets() {
        let mut sim = Simulation::new(19);
        sim.game_phase = GamePhase::Playing;

        let start_dom_tickets = sim.dominion_tickets;
        let target_pos = sim.world.capital_ships[1].subsystem_world_pos(0);
        // Fire high-damage player missile directly into IDS SOVEREIGN's Shield Generator
        for _ in 0..4 {
            sim.world.spawn_projectile(Projectile {
                position: target_pos + Vec3::new(0.0, 0.0, -6.0),
                velocity: Vec3::new(0.0, 0.0, 360.0),
                faction: Faction::Vanguard,
                kind: ProjectileKind::Missile,
                owner_is_player: true,
                damage: 140.0,
                splash_radius: 10.0,
                ttl: 1.0,
                max_ttl: 1.0,
                scale: Vec3::ONE,
                color: [1.0, 0.8, 0.2, 1.0],
                homing_target: None,
            });
        }

        let idle = InputState::default();
        let mut exploded = false;
        for _ in 0..15 {
            let (ev, _) = sim.step(1.0 / 60.0, &idle);
            if ev.contains(&SoundEvent::Explosion) {
                exploded = true;
            }
        }

        assert!(exploded);
        assert!(sim.world.capital_ships[1].subsystems[0].destroyed);
        assert_eq!(sim.world.capital_ships[1].shield, 0.0);
        assert!(sim.dominion_tickets <= start_dom_tickets - 25);
        assert_eq!(sim.player_subsystems_destroyed, 1);
    }

    #[test]
    fn autonomous_ai_moves_and_fires_across_ground_and_orbit() {
        let mut sim = Simulation::new(23);
        sim.game_phase = GamePhase::Playing;
        let initial_trooper_pos: Vec<Vec3> = sim
            .world
            .troopers
            .iter()
            .skip(1)
            .map(|t| t.position)
            .collect();
        let initial_fighter_pos: Vec<Vec3> = sim
            .world
            .starfighters
            .iter()
            .filter(|s| s.pilot == PilotKind::Ai)
            .map(|s| s.position)
            .collect();

        let idle = InputState::default();
        let mut max_projectiles = 0usize;
        for _ in 0..180 {
            sim.step(1.0 / 60.0, &idle);
            max_projectiles = max_projectiles.max(sim.world.projectiles.len());
        }

        let moved_troopers = sim
            .world
            .troopers
            .iter()
            .skip(1)
            .zip(initial_trooper_pos.iter())
            .filter(|(t, p0)| t.position.distance(**p0) > 1.0)
            .count();
        let moved_fighters = sim
            .world
            .starfighters
            .iter()
            .filter(|s| s.pilot == PilotKind::Ai)
            .zip(initial_fighter_pos.iter())
            .filter(|(s, p0)| s.position.distance(**p0) > 50.0)
            .count();

        assert!(
            moved_troopers >= 20,
            "expected AI troopers moving, got {moved_troopers}"
        );
        assert!(
            moved_fighters >= 10,
            "expected AI starfighters flying, got {moved_fighters}"
        );
        assert!(
            max_projectiles >= 10,
            "expected lively AI gunfire & turbolasers, got max {max_projectiles}"
        );
    }

    #[test]
    fn capture_tour_produces_all_seven_rich_shots() {
        let mut sim = Simulation::new(42);
        let shots = sim.build_capture_tour(1280.0 / 720.0);
        assert_eq!(shots.len(), 7);

        let expected_names = [
            "01_title_overview",
            "02_ground_infantry_combat",
            "03_starfighter_takeoff",
            "04_cloud_deck_ascent",
            "05_orbital_space_battle",
            "06_reentry_dive",
            "07_telemetry_and_hud",
        ];

        for (shot, &expected) in shots.iter().zip(expected_names.iter()) {
            assert_eq!(shot.name, expected);
            assert!(
                shot.snapshot.opaque.len() >= 150,
                "{}: opaque count too low ({})",
                shot.name,
                shot.snapshot.opaque.len()
            );
            assert!(
                shot.snapshot.additive.len() >= 75,
                "{}: additive count too low ({})",
                shot.name,
                shot.snapshot.additive.len()
            );
            assert!(
                !shot.snapshot.lights.is_empty(),
                "{}: expected dynamic lights",
                shot.name
            );
            assert_eq!(shot.snapshot.hud.command_posts.len(), 5);
            assert_eq!(shot.snapshot.hud.vanguard_cruiser.subsystems.len(), 4);
            assert_eq!(shot.snapshot.hud.dominion_cruiser.subsystems.len(), 4);
        }

        // Verify distinct regimes, phases, and telemetry flags across shots
        assert_eq!(shots[0].snapshot.hud.game_phase, GamePhase::Title);
        assert_eq!(shots[1].snapshot.hud.game_phase, GamePhase::Playing);
        assert!(!shots[1].snapshot.hud.in_ship);
        assert!(shots[2].snapshot.hud.in_ship);
        assert!(shots[2].snapshot.hud.target_screen_pos.is_some());
        assert_eq!(shots[3].snapshot.hud.regime, AltitudeRegime::CloudDeck);
        assert!(shots[3].snapshot.speed_factor >= 0.7);
        assert_eq!(shots[4].snapshot.hud.regime, AltitudeRegime::LowOrbit);
        assert_eq!(
            shots[5].snapshot.hud.regime,
            AltitudeRegime::UpperAtmosphere
        );
        assert!(shots[5].snapshot.reentry_intensity >= 0.7);
        assert!(shots[6].snapshot.hud.show_telemetry);
        assert!(!shots[6].snapshot.hud.radar_blips.is_empty());
        assert!(!shots[6].snapshot.hud.kill_feed.is_empty());

        // Geometric framing verification for Shot 5 (both Capital Cruisers visible in frame!)
        let s5 = &shots[4].snapshot;
        let v5 = Mat4::look_at_rh(s5.camera_eye, s5.camera_target, s5.camera_up);
        let p5 = Mat4::perspective_rev_z(
            deg_to_rad(s5.camera_fov_deg),
            1280.0 / 720.0,
            0.25,
            45_000.0,
        );
        let vp5 = p5 * v5;
        for ship in &sim.world.capital_ships {
            let sp = world_to_screen(&vp5, ship.position, 1.0, 1.0)
                .expect("both cruisers must be in front of orbital camera");
            assert!(
                (0.05..=0.95).contains(&sp.x) && (0.05..=0.90).contains(&sp.y),
                "cruiser {} out of frame at ({:.2}, {:.2})",
                ship.name,
                sp.x,
                sp.y
            );
        }

        // Geometric framing verification for Shot 6 (Central Citadel visible near center in re-entry dive!)
        let s6 = &shots[5].snapshot;
        let citadel_sp = s6.hud.command_posts[2]
            .screen_pos
            .expect("Central Citadel must project on-screen during re-entry dive");
        assert!(
            (0.25..=0.75).contains(&citadel_sp.x) && (0.25..=0.75).contains(&citadel_sp.y),
            "Central Citadel off-center during re-entry dive: {:?}",
            citadel_sp
        );
    }

    #[test]
    fn infantry_classes_abilities_and_phase_transitions_work() {
        let mut sim = Simulation::new(99);
        assert_eq!(sim.game_phase, GamePhase::Title);

        // Enter transitions Title -> Playing
        let mut inp = InputState::default();
        inp.set_key(Key::Enter, true);
        sim.step(1.0 / 60.0, &inp);
        assert_eq!(sim.game_phase, GamePhase::Playing);

        // Switch through all 4 infantry classes and fire primary + secondary
        for (key, expected_class) in [
            (Key::Num1, InfantryClass::Trooper),
            (Key::Num2, InfantryClass::Heavy),
            (Key::Num3, InfantryClass::Marksman),
            (Key::Num4, InfantryClass::Engineer),
        ] {
            sim.world.player_mut().secondary_cooldown = 0.0;
            let mut k = InputState::default();
            k.set_key(key, true);
            k.set_mouse_left(true);
            k.set_key(Key::Q, true);
            let (ev, _) = sim.step(1.0 / 60.0, &k);
            assert_eq!(sim.world.player().class, expected_class);
            assert!(
                ev.len() >= 2,
                "expected primary + secondary sounds for {expected_class:?}, got {ev:?}"
            );
        }

        // Trigger Victory when Dominion tickets hit 0, then restart via R
        sim.dominion_tickets = 0;
        let idle = InputState::default();
        let (ev, _) = sim.step(1.0 / 60.0, &idle);
        assert_eq!(sim.game_phase, GamePhase::Victory);
        assert!(ev.contains(&SoundEvent::Victory));

        let mut restart = InputState::default();
        restart.set_key(Key::R, true);
        sim.step(1.0 / 60.0, &restart);
        assert_eq!(sim.game_phase, GamePhase::Playing);
        assert_eq!(sim.dominion_tickets, INITIAL_TICKETS);
    }

    #[test]
    fn radar_blips_rotate_into_heading_frame_and_scale_with_altitude() {
        let mut sim = Simulation::new(55);
        sim.game_phase = GamePhase::Playing;

        // Place player at origin facing straight North (-Z, yaw = 0)
        {
            let p = sim.world.player_mut();
            p.position = Vec3::new(0.0, terrain_height(0.0, 0.0), 0.0);
            p.yaw = 0.0;
            p.pitch = 0.0;
        }
        // Place one enemy trooper 100m straight ahead (-Z) and one 80m to the right (+X)
        sim.world.troopers[1].position = Vec3::new(0.0, terrain_height(0.0, -100.0), -100.0);
        sim.world.troopers[2].position = Vec3::new(80.0, terrain_height(80.0, 0.0), 0.0);

        let snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!((snap.hud.radar_range - 360.0).abs() < 1.0);
        // Entity straight ahead (-Z) must have rel_z ~ -100, rel_x ~ 0
        assert!(
            snap.hud
                .radar_blips
                .iter()
                .any(|b| b.kind == RadarBlipKind::Infantry
                    && b.rel_x.abs() < 3.0
                    && (b.rel_z + 100.0).abs() < 3.0)
        );
        // Entity to right (+X) must have rel_x ~ +80, rel_z ~ 0
        assert!(
            snap.hud
                .radar_blips
                .iter()
                .any(|b| b.kind == RadarBlipKind::Infantry
                    && (b.rel_x - 80.0).abs() < 3.0
                    && b.rel_z.abs() < 3.0)
        );

        // Move player into orbit -> radar_range scales up to 2200m and includes Capital Ships!
        sim.world.player_mut().position = Vec3::new(0.0, 3600.0, 0.0);
        let orb_snap = sim.build_snapshot(&TelemetrySnapshot::default(), 16.0 / 9.0);
        assert!((orb_snap.hud.radar_range - 2200.0).abs() < 1.0);
        assert!(
            orb_snap
                .hud
                .radar_blips
                .iter()
                .any(|b| b.kind == RadarBlipKind::CapitalShip)
        );
    }
}
