use crate::math::{PI, Quat, Vec2, Vec3, clamp, deg_to_rad};
use crate::terrain_math::terrain_height;
use crate::types::{
    AltitudeRegime, CaptureShot, Faction, GamePhase, InfantryClass, InputState, KillFeedEntry,
    ScorePopup, TelemetrySnapshot,
};
use crate::world::{LockTarget, PilotKind, Projectile, ProjectileKind};

use super::{CameraOverride, DamageSource, Simulation};

/// Deterministic 7-shot cinematic visual verification tour covering ground, flight, clouds, orbit,
/// re-entry, and live F3 telemetry HUD.
pub fn build_capture_tour(sim: &mut Simulation, aspect: f32) -> Vec<CaptureShot> {
    // 1. Advance the live simulation deterministically (~3.5 seconds = 210 fixed 60 Hz ticks)
    //    so infantry, hover tanks, AI starfighters, and orbital cruisers are actively exchanging fire!
    let idle_input = InputState::default();
    sim.game_phase = GamePhase::Playing;
    for _ in 0..210 {
        sim.step(1.0 / 60.0, &idle_input);
    }

    // Seed rich kill feed entries for authentic Battlefront tactical HUD readability
    sim.kill_feed = vec![
        KillFeedEntry {
            text: "VANGUARD CAPTURED CENTRAL CITADEL".to_string(),
            faction: Faction::Vanguard,
            age_sec: 3.1,
        },
        KillFeedEntry {
            text: "PLAYER ELIMINATED DOMINION HEAVY".to_string(),
            faction: Faction::Vanguard,
            age_sec: 1.9,
        },
        KillFeedEntry {
            text: "IDS SOVEREIGN TURRETS DAMAGED".to_string(),
            faction: Faction::Vanguard,
            age_sec: 0.9,
        },
        KillFeedEntry {
            text: "DOMINION FIGHTER ENGAGED OVER CITADEL".to_string(),
            faction: Faction::Dominion,
            age_sec: 0.3,
        },
    ];
    sim.vanguard_tickets = 138;
    sim.dominion_tickets = 124;
    sim.player_kills = 7;
    sim.player_captures = 2;
    sim.player_subsystems_destroyed = 1;

    // Seed vivid active ground & orbital combat FX so every camera viewpoint pops visually!
    inject_cinematic_combat_fx(sim);

    let mut shots = Vec::with_capacity(7);

    // -------------------------------------------------------------------------
    // Shot 1: 01_title_overview
    // Sweeping elevated battlefield vista over Central Citadel showing Command Post skybeams,
    // bunkers, infantry/tank firefight, sunlit cloud deck, and GamePhase::Title HUD.
    // -------------------------------------------------------------------------
    {
        sim.game_phase = GamePhase::Title;
        sim.show_telemetry = false;
        let eye = Vec3::new(-205.0, 128.0, -315.0);
        let target = Vec3::new(18.0, 96.0, 35.0);
        let cam = CameraOverride {
            eye,
            target,
            up: Vec3::UP,
            fov_deg: 68.0,
            reentry_intensity: 0.0,
            speed_factor: 0.0,
            damage_flash: 0.0,
        };
        let telemetry = make_sample_telemetry(eye, 520);
        let snap = sim.build_snapshot_with_override(&telemetry, aspect, Some(cam));
        shots.push(CaptureShot {
            name: "01_title_overview".to_string(),
            description: "Elevated battlefield vista over Central Citadel with skybeams, firefight, cloud deck, and Title HUD".to_string(),
            snapshot: snap,
        });
    }

    // -------------------------------------------------------------------------
    // Shot 2: 02_ground_infantry_combat
    // Crisp 3rd-person over-the-shoulder Vanguard Trooper in active Central Citadel firefight,
    // showcasing active CP capture progress, directional flank damage arc, +100 ELIMINATION popup,
    // nearest starfighter pad cue, and THERMAL FRAG ordnance.
    // -------------------------------------------------------------------------
    {
        sim.game_phase = GamePhase::Playing;
        sim.show_telemetry = false;
        sim.first_person = false;
        sim.cursor_locked = true;
        sim.selected_class = InfantryClass::Trooper;
        sim.hit_marker = 0.65;
        sim.kill_marker = 0.0;
        sim.stamina = 0.78;
        sim.ads_factor = 0.0;
        sim.fire_bloom = 0.34;

        // Keep Central Citadel contested Neutral at 64% Vanguard capture for the live capture widget
        sim.world.command_posts[0].owner = Faction::Vanguard;
        sim.world.command_posts[0].capture_progress = 1.0;
        sim.world.command_posts[0].contested = false;
        sim.world.command_posts[1].owner = Faction::Vanguard;
        sim.world.command_posts[1].capture_progress = 1.0;
        sim.world.command_posts[1].contested = false;
        sim.world.command_posts[2].owner = Faction::Neutral;
        sim.world.command_posts[2].capture_progress = 0.64;
        sim.world.command_posts[2].contested = true;
        sim.world.command_posts[3].owner = Faction::Dominion;
        sim.world.command_posts[3].capture_progress = -1.0;
        sim.world.command_posts[3].contested = false;
        sim.world.command_posts[4].owner = Faction::Dominion;
        sim.world.command_posts[4].capture_progress = -1.0;
        sim.world.command_posts[4].contested = false;

        // Place player trooper inside Central Citadel's 28m capture zone aiming across open plaza
        // so the beacon frames left-center while Dominion enemies stay unobstructed!
        let px = -17.5;
        let pz = -19.5;
        let py = sim.world.ground_support_y(px, pz);
        let aim_point = Vec3::new(16.0, py + 1.4, 2.0);
        let look_dir = (aim_point - Vec3::new(px, py + 1.5, pz)).normalize_or_zero();
        let yaw = (-look_dir.x).atan2(-look_dir.z);
        {
            let p = sim.world.player_mut();
            p.alive = true;
            p.in_ship_id = None;
            p.apply_class(InfantryClass::Trooper);
            p.position = Vec3::new(px, py, pz);
            p.velocity = look_dir * 6.5;
            p.yaw = yaw;
            p.pitch = 0.02;
            p.health = 86.0;
            p.shield = 28.0;
            p.weapon_heat = 0.42;
            p.ammo = 3;
            p.secondary_cooldown = 0.0;
            p.walk_phase = 0.85;
        }

        // Stage 2 Vanguard allies inside the capture zone alongside the player
        let ally_spots = [(-12.0, -8.0), (-21.0, -6.0)];
        let mut ally_placed = 0usize;
        for t in &mut sim.world.troopers {
            if !t.is_player && t.faction == Faction::Vanguard && ally_placed < ally_spots.len() {
                let (ax, az) = ally_spots[ally_placed];
                let ay = terrain_height(ax, az);
                t.alive = true;
                t.in_ship_id = None;
                t.position = Vec3::new(ax, ay, az);
                t.yaw = yaw;
                t.pitch = 0.0;
                ally_placed += 1;
            }
        }

        // Stage 4 active Dominion enemies cleanly across the right/center plaza in unobstructed view
        let dom_spots = [(10.0, -4.0), (19.0, 3.0), (14.0, 14.0), (26.0, -10.0)];
        let mut dom_placed = 0usize;
        for t in &mut sim.world.troopers {
            if !t.is_player && t.faction == Faction::Dominion && dom_placed < dom_spots.len() {
                let (dx, dz) = dom_spots[dom_placed];
                let dy = terrain_height(dx, dz);
                t.alive = true;
                t.in_ship_id = None;
                t.position = Vec3::new(dx, dy, dz);
                let to_p = (Vec3::new(px, py, pz) - t.position).normalize_or_zero();
                t.velocity = Vec3::new(-to_p.z, 0.0, to_p.x) * 4.5;
                t.yaw = (-to_p.x).atan2(-to_p.z);
                t.pitch = 0.0;
                t.walk_phase = (dom_placed as f32) * 1.4 + 0.6;
                dom_placed += 1;
            }
        }

        // Live directional damage indicator from enemy right flank + recent elimination score popup!
        let fwd_xz = Vec2::new(look_dir.x, look_dir.z).normalize_or_zero();
        let right_xz = Vec2::new(-fwd_xz.y, fwd_xz.x);
        let flank_world_dir = (right_xz * 0.88 + fwd_xz * 0.47).normalize_or_zero();
        sim.damage_sources = vec![DamageSource {
            world_dir_xz: flank_world_dir,
            remaining_sec: 1.05,
        }];
        sim.score_popups = vec![ScorePopup {
            text: "ELIMINATION",
            points: 100,
            age_sec: 0.45,
            faction: Faction::Vanguard,
        }];

        // Inject crisp mid-flight cyan & crimson blaster bolts across Central Citadel plaza!
        let player_muzzle = Vec3::new(px, py + 1.4, pz) + look_dir * 6.5;
        for step in 0..3 {
            let f = 0.22 + (step as f32) * 0.26;
            sim.world.spawn_projectile(Projectile {
                position: player_muzzle.lerp(aim_point, f),
                velocity: look_dir * 235.0,
                faction: Faction::Vanguard,
                kind: ProjectileKind::InfantryBlaster,
                owner_is_player: true,
                damage: 18.0,
                splash_radius: 0.0,
                ttl: 1.0,
                max_ttl: 1.0,
                scale: Vec3::new(0.55, 0.55, 1.35),
                color: [0.22, 0.90, 1.0, 1.0],
                homing_target: None,
            });
        }
        let enemy_muzzle = Vec3::new(19.0, py + 1.45, 3.0);
        let ret_dir = (Vec3::new(px - 2.0, py + 1.7, pz + 4.5) - enemy_muzzle).normalize_or_zero();
        for step in 0..3 {
            let f = 0.18 + (step as f32) * 0.26;
            sim.world.spawn_projectile(Projectile {
                position: enemy_muzzle + ret_dir * (f * 36.0),
                velocity: ret_dir * 210.0,
                faction: Faction::Dominion,
                kind: ProjectileKind::InfantryBlaster,
                owner_is_player: false,
                damage: 16.0,
                splash_radius: 0.0,
                ttl: 1.0,
                max_ttl: 1.0,
                scale: Vec3::new(0.55, 0.55, 1.35),
                color: [1.0, 0.26, 0.22, 1.0],
                homing_target: None,
            });
        }
        sim.world.spawn_explosion(
            Vec3::new(22.0, py + 2.2, 12.0),
            6.5,
            [1.0, 0.56, 0.16, 1.0],
            0.7,
        );

        let telemetry = make_sample_telemetry(Vec3::new(px, py, pz), 520);
        let snap = sim.build_snapshot(&telemetry, aspect);
        shots.push(CaptureShot {
            name: "02_ground_infantry_combat".to_string(),
            description: "3rd-person Vanguard Trooper over-the-shoulder firefight at Central Citadel with active blaster tracers and full infantry HUD".to_string(),
            snapshot: snap,
        });
    }

    // Grab the first Vanguard parked starfighter and put player into flight for shots 3–6
    let player_ship_idx = sim
        .world
        .starfighters
        .iter()
        .position(|s| s.faction == Faction::Vanguard && s.pilot == PilotKind::Parked)
        .unwrap_or(0);
    let player_ship_id = sim.world.starfighters[player_ship_idx].id;
    sim.world.starfighters[player_ship_idx].pilot = PilotKind::Player;
    sim.world.starfighters[player_ship_idx].alive = true;
    sim.world.player_mut().in_ship_id = Some(player_ship_id);

    // Find an enemy Dominion AI fighter to serve as live HUD lock-on target in Shot 3
    let target_enemy_idx = sim
        .world
        .starfighters
        .iter()
        .position(|s| s.faction == Faction::Dominion && s.pilot == PilotKind::Ai)
        .unwrap_or(1);
    let target_enemy_id = sim.world.starfighters[target_enemy_idx].id;

    // -------------------------------------------------------------------------
    // Shot 3: 03_starfighter_takeoff
    // Sleek Vanguard Starfighter banking (~16 deg) & climbing (~10 deg, +58 m/s) in LOW ATMO
    // with prograde vector, locked DOMINION INTERCEPTOR telemetry, and active ticket bleed!
    // -------------------------------------------------------------------------
    {
        sim.game_phase = GamePhase::Playing;
        sim.show_telemetry = false;
        sim.first_person = false;
        sim.cursor_locked = true;
        sim.hit_marker = 0.0;
        sim.fire_bloom = 0.16;
        sim.damage_sources.clear();
        sim.score_popups.clear();

        // Vanguard holds 3-2 majority for flight shots -> showcases live ticket-bleed indicator
        sim.world.command_posts[2].owner = Faction::Vanguard;
        sim.world.command_posts[2].capture_progress = 1.0;
        sim.world.command_posts[2].contested = false;

        let ship_pos = Vec3::new(-215.0, 260.0, -370.0);
        let enemy_pos = Vec3::new(-45.0, 295.0, -110.0);
        let to_enemy = (enemy_pos - ship_pos).normalize_or_zero();
        let yaw = (-to_enemy.x).atan2(-to_enemy.z);
        let pitch = deg_to_rad(10.2);
        let bank = deg_to_rad(-16.0);
        let rot = Quat::from_euler_yxz(yaw, pitch, bank);

        {
            let enemy = &mut sim.world.starfighters[target_enemy_idx];
            enemy.alive = true;
            enemy.position = enemy_pos;
            enemy.health = 154.0;
            enemy.shield = 44.0;
            enemy.velocity = Vec3::new(90.0, 12.0, -70.0);
            enemy.rotation = Quat::looking_to(enemy.velocity.normalize_or_zero(), Vec3::UP);
        }
        {
            let s = &mut sim.world.starfighters[player_ship_idx];
            s.position = ship_pos;
            s.rotation = rot;
            s.yaw = yaw;
            s.pitch = pitch;
            s.roll = bank;
            s.visual_bank = bank;
            s.speed = 188.0;
            s.throttle = 0.88;
            s.boosting = false;
            s.boost = 0.86;
            // Climb velocity (+58 m/s vertical) with realistic angle-of-attack offset for prograde pip
            s.velocity = rot.forward() * s.speed + Vec3::UP * 25.0;
            s.reentry_intensity = 0.0;
            s.locked_target = Some(LockTarget::Starfighter(target_enemy_id));
            s.missile_lock = 0.78;
            s.health = 210.0;
            s.shield = 115.0;
            s.weapon_heat = 0.28;
        }
        sim.world.player_mut().position = ship_pos;

        // Twin cyan laser bolts streaking toward enemy Dominion fighter!
        let fwd = rot.forward();
        let right = rot.right();
        for &wing in &[-3.8f32, 3.8] {
            for &dist in &[24.0f32, 68.0] {
                sim.world.spawn_projectile(Projectile {
                    position: ship_pos + right * wing * (1.0 - dist * 0.004) + fwd * dist,
                    velocity: fwd * 620.0,
                    faction: Faction::Vanguard,
                    kind: ProjectileKind::FighterLaser,
                    owner_is_player: true,
                    damage: 34.0,
                    splash_radius: 2.0,
                    ttl: 1.5,
                    max_ttl: 1.5,
                    scale: Vec3::new(1.1, 1.1, 2.5),
                    color: [0.24, 0.92, 1.0, 1.0],
                    homing_target: None,
                });
            }
        }

        let eye = ship_pos - fwd * 22.0 + Vec3::UP * 6.5 - right * 3.0;
        let target = ship_pos + fwd * 120.0 - Vec3::UP * 14.0;
        let cam = CameraOverride {
            eye,
            target,
            up: Vec3::UP,
            fov_deg: 68.0,
            reentry_intensity: 0.0,
            speed_factor: 0.25,
            damage_flash: 0.0,
        };
        let telemetry = make_sample_telemetry(ship_pos, 530);
        let snap = sim.build_snapshot_with_override(&telemetry, aspect, Some(cam));
        shots.push(CaptureShot {
            name: "03_starfighter_takeoff".to_string(),
            description: "Vanguard Starfighter banking dynamically after takeoff over canyon battlefield with Command Post beacons below and target lock HUD".to_string(),
            snapshot: snap,
        });
    }

    // -------------------------------------------------------------------------
    // Shot 4: 04_cloud_deck_ascent
    // Steep ~34 deg afterburner climb (+225 m/s) punching through sunlit CloudPuff deck (y ~ 1320m)!
    // -------------------------------------------------------------------------
    {
        sim.game_phase = GamePhase::Playing;
        sim.show_telemetry = false;
        sim.cursor_locked = true;
        sim.fire_bloom = 0.0;

        let ship_pos = Vec3::new(-185.0, 1320.0, -205.0);
        let yaw = -2.38; // climbing NE toward orbital cruisers
        let pitch = deg_to_rad(34.5); // steep exhilarating ~34 deg climb!
        let bank = deg_to_rad(14.0);
        let rot = Quat::from_euler_yxz(yaw, pitch, bank);
        let fwd = rot.forward();
        let right = rot.right();

        // Save cloud layout before temporarily staging Shot 4 ascent framing banks
        let saved_clouds = sim.world.clouds.clone();

        // Clear any cloud puff directly intersecting the camera lens so foreground clouds frame cleanly!
        let eye = ship_pos - fwd * 21.0 + Vec3::UP * 5.2;
        for cloud in &mut sim.world.clouds {
            if cloud.position.distance(eye) < 135.0 {
                let away = (cloud.position - eye).normalize_or_zero();
                cloud.position = eye + away * 185.0;
            }
        }
        // Place lush sunlit framing cloud banks just off port/starboard & slightly below the ascent path
        let cloud_spots = [
            ship_pos + right * 155.0 + fwd * 125.0 - Vec3::UP * 35.0,
            ship_pos - right * 165.0 + fwd * 145.0 + Vec3::UP * 20.0,
            ship_pos + right * 105.0 + fwd * 270.0 + Vec3::UP * 55.0,
            ship_pos - right * 125.0 + fwd * 65.0 - Vec3::UP * 80.0,
        ];
        for (i, &cpos) in cloud_spots.iter().enumerate() {
            if let Some(cloud) = sim.world.clouds.get_mut(i) {
                cloud.position = cpos;
                cloud.scale = Vec3::new(185.0, 58.0, 185.0);
                cloud.color = [1.0, 0.99, 0.96, 0.80];
            }
        }

        {
            let s = &mut sim.world.starfighters[player_ship_idx];
            s.position = ship_pos;
            s.rotation = rot;
            s.yaw = yaw;
            s.pitch = pitch;
            s.roll = bank;
            s.visual_bank = bank;
            s.speed = 378.0;
            s.throttle = 1.0;
            s.boosting = true;
            s.boost = 0.62;
            s.velocity = fwd * s.speed + Vec3::UP * 11.0;
            s.reentry_intensity = 0.0;
            s.locked_target = Some(LockTarget::CruiserSubsystem(1, 0));
            s.missile_lock = 0.35;
        }
        sim.world.player_mut().position = ship_pos;

        let target = ship_pos + fwd * 180.0;
        let cam = CameraOverride {
            eye,
            target,
            up: Vec3::UP,
            fov_deg: 74.0,
            reentry_intensity: 0.0,
            speed_factor: 0.75,
            damage_flash: 0.0,
        };
        let telemetry = make_sample_telemetry(ship_pos, 530);
        let snap = sim.build_snapshot_with_override(&telemetry, aspect, Some(cam));
        shots.push(CaptureShot {
            name: "04_cloud_deck_ascent".to_string(),
            description: "Afterburner climb punching upward through sunlit volumetric CloudPuff deck toward deepening orbital sky".to_string(),
            snapshot: snap,
        });

        // Restore original natural cloud deck so orbital & re-entry shots keep a crisp open eye
        sim.world.clouds = saved_clouds;
    }

    // -------------------------------------------------------------------------
    // Shot 5: 05_orbital_space_battle
    // Low-orbit space battle (y ~ 3620..3940m) framing BOTH opposing Capital Cruisers exchanging
    // glowing turbolasers, glowing subsystems, dogfighting fighters, asteroids, stars, AND the huge
    // illuminated curved PlanetSphere + clouds gleaming below!
    // -------------------------------------------------------------------------
    {
        sim.game_phase = GamePhase::Playing;
        sim.show_telemetry = false;
        sim.cursor_locked = true;

        // Show battle-worn IDS SOVEREIGN shields & Shield Generator for TargetInfoHud telemetry
        sim.world.capital_ships[1].shield = 440.0;
        sim.world.capital_ships[1].subsystems[0].destroyed = false;
        sim.world.capital_ships[1].subsystems[0].health = 250.0;

        let ship_pos = Vec3::new(715.0, 3915.0, -645.0);
        let battle_focus = Vec3::new(0.0, 3430.0, 0.0);
        let to_focus = (battle_focus - ship_pos).normalize_or_zero();
        let yaw = (-to_focus.x).atan2(-to_focus.z);
        let pitch = to_focus.y.asin();
        let bank = -0.18;
        let rot = Quat::from_euler_yxz(yaw, pitch, bank);
        let fwd = rot.forward();
        let right = rot.right();

        {
            let s = &mut sim.world.starfighters[player_ship_idx];
            s.position = ship_pos;
            s.rotation = rot;
            s.yaw = yaw;
            s.pitch = pitch;
            s.roll = bank;
            s.visual_bank = bank;
            s.speed = 195.0;
            s.throttle = 0.92;
            s.boosting = false;
            s.boost = 0.85;
            s.velocity = fwd * s.speed;
            s.reentry_intensity = 0.0;
            s.locked_target = Some(LockTarget::CruiserSubsystem(1, 0));
            s.missile_lock = 0.92;
        }
        sim.world.player_mut().position = ship_pos;

        // Add bold crisscrossing cyan & crimson capital-ship turbolaser salvos and hull bursts!
        let res_pos = sim.world.capital_ships[0].position;
        let sov_pos = sim.world.capital_ships[1].position;
        let res_to_sov = (sov_pos - res_pos).normalize_or_zero();
        let lateral = res_to_sov.cross(Vec3::UP).normalize_or_zero();
        for k in 0..12 {
            let t = 0.16 + ((k as f32) / 11.0) * 0.68;
            let is_van = k % 2 == 0;
            let off_y = ((k % 4) as f32 - 1.5) * 28.0 + if is_van { 18.0 } else { -12.0 };
            let off_lat = ((k % 3) as f32 - 1.0) * 52.0;
            let bolt_pos = res_pos.lerp(sov_pos, t) + Vec3::UP * off_y + lateral * off_lat;
            let aim_dir = if is_van {
                (res_to_sov + Vec3::new(0.0, 0.03, 0.0)).normalize_or_zero()
            } else {
                (-res_to_sov + Vec3::new(0.0, -0.04, 0.0)).normalize_or_zero()
            };
            sim.world.spawn_projectile(Projectile {
                position: bolt_pos,
                velocity: aim_dir * 540.0,
                faction: if is_van {
                    Faction::Vanguard
                } else {
                    Faction::Dominion
                },
                kind: ProjectileKind::Turbolaser,
                owner_is_player: false,
                damage: 18.0,
                splash_radius: 12.0,
                ttl: 2.0,
                max_ttl: 2.0,
                scale: Vec3::new(10.5, 10.5, 22.0),
                color: if is_van {
                    [0.06, 0.72, 1.0, 1.0]
                } else {
                    [1.0, 0.12, 0.08, 1.0]
                },
                homing_target: None,
            });
        }
        // Fiery hull/shield impact blooms already mid-expansion on both opposing Capital Cruisers
        sim.world.explosions.push(crate::world::Explosion {
            position: sim.world.capital_ships[1].subsystem_world_pos(3)
                + Vec3::new(-22.0, 14.0, -16.0),
            age: 0.38,
            duration: 1.4,
            max_radius: 62.0,
            color: [1.0, 0.46, 0.10, 1.0],
            light_intensity: 24.0,
        });
        sim.world.explosions.push(crate::world::Explosion {
            position: sim.world.capital_ships[0].subsystem_world_pos(3)
                + Vec3::new(20.0, 18.0, 24.0),
            age: 0.34,
            duration: 1.3,
            max_radius: 54.0,
            color: [1.0, 0.42, 0.10, 1.0],
            light_intensity: 22.0,
        });
        sim.world.explosions.push(crate::world::Explosion {
            position: res_pos.lerp(sov_pos, 0.76) + Vec3::new(12.0, 28.0, -14.0),
            age: 0.30,
            duration: 1.1,
            max_radius: 42.0,
            color: [0.16, 0.80, 1.0, 1.0],
            light_intensity: 18.0,
        });

        // Stage 4 AI starfighters dogfighting in the mid-corridor + 1 flanking off-screen Dominion
        // interceptor so orbital HUD authentically renders an off-screen hostile fighter chevron!
        let orbital_dogs = [
            (Vec3::new(165.0, 3685.0, -145.0), Vec3::new(-0.7, -0.1, 0.7)),
            (Vec3::new(60.0, 3625.0, -40.0), Vec3::new(-0.8, 0.15, 0.55)),
            (
                Vec3::new(-95.0, 3665.0, 110.0),
                Vec3::new(0.75, -0.12, -0.65),
            ),
            (
                Vec3::new(235.0, 3725.0, -240.0),
                Vec3::new(-0.55, -0.2, 0.8),
            ),
        ];
        let mut staged = 0usize;
        let mut staged_flanker = false;
        for f in &mut sim.world.starfighters {
            if f.pilot != PilotKind::Ai {
                continue;
            }
            if staged < orbital_dogs.len() {
                let (dpos, ddir) = orbital_dogs[staged];
                f.alive = true;
                f.position = dpos;
                let dir = ddir.normalize_or_zero();
                f.rotation = Quat::looking_to(dir, Vec3::UP);
                f.velocity = dir * 165.0;
                f.speed = 165.0;
                staged += 1;
            } else if !staged_flanker && f.faction == Faction::Dominion {
                f.alive = true;
                f.position = ship_pos + right * 360.0 - fwd * 140.0 + Vec3::UP * 45.0;
                let dir = (ship_pos - f.position).normalize_or_zero();
                f.rotation = Quat::looking_to(dir, Vec3::UP);
                f.velocity = dir * 180.0;
                f.speed = 180.0;
                staged_flanker = true;
            }
        }

        let eye = ship_pos - fwd * 25.0 + Vec3::UP * 7.5 + right * 4.0;
        let cam = CameraOverride {
            eye,
            target: battle_focus,
            up: Vec3::UP,
            fov_deg: 68.0,
            reentry_intensity: 0.0,
            speed_factor: 0.2,
            damage_flash: 0.0,
        };
        let telemetry = make_sample_telemetry(ship_pos, 540);
        let snap = sim.build_snapshot_with_override(&telemetry, aspect, Some(cam));
        shots.push(CaptureShot {
            name: "05_orbital_space_battle".to_string(),
            description: "Low-orbit space battle framing VCS Resolute and IDS Sovereign exchanging turbolasers above the curved planet horizon".to_string(),
            snapshot: snap,
        });
    }

    // -------------------------------------------------------------------------
    // Shot 6: 06_reentry_dive
    // Steep ~-48 deg nose-down dive (-265 m/s) from RE-ENTRY toward CLOUDS pointing straight at
    // Central Citadel & the 5 Command Post beams with fiery plasma glow & RE-ENTRY alert!
    // -------------------------------------------------------------------------
    {
        sim.game_phase = GamePhase::Playing;
        sim.show_telemetry = false;
        sim.cursor_locked = true;

        let ship_pos = Vec3::new(340.0, 2020.0, -1680.0);
        let dive_target = Vec3::new(0.0, 58.0, 0.0);
        let dive_dir = (dive_target - ship_pos).normalize_or_zero();
        let yaw = (-dive_dir.x).atan2(-dive_dir.z);
        let pitch = clamp(dive_dir.y.asin(), -1.35, 1.35);
        let bank = deg_to_rad(8.5);
        let rot = Quat::from_euler_yxz(yaw, pitch, bank);
        let fwd = rot.forward();

        // Clear a crisp scenic cloud corridor along the dive sightline & over Central Citadel
        // so the canyon battlefield and glowing Command Post beacons shine cleanly through clouds!
        let saved_clouds_reentry = sim.world.clouds.clone();
        let dive_vec = dive_target - ship_pos;
        let dive_len_sq = dive_vec.length_sq().max(1.0);
        for cloud in &mut sim.world.clouds {
            let t = clamp(
                (cloud.position - ship_pos).dot(dive_vec) / dive_len_sq,
                0.0,
                1.0,
            );
            let closest = ship_pos + dive_vec * t;
            let offset = cloud.position - closest;
            let offset_xz = Vec3::new(offset.x, 0.0, offset.z);
            let dist_ray = offset_xz.length();
            if dist_ray < 380.0 {
                let push_dir = if dist_ray > 1.0 {
                    offset_xz / dist_ray
                } else {
                    Vec3::X
                };
                cloud.position.x = closest.x + push_dir.x * (410.0 + dist_ray * 0.35);
                cloud.position.z = closest.z + push_dir.z * (410.0 + dist_ray * 0.35);
            }
        }

        {
            let s = &mut sim.world.starfighters[player_ship_idx];
            s.position = ship_pos;
            s.rotation = rot;
            s.yaw = yaw;
            s.pitch = pitch;
            s.roll = bank;
            s.visual_bank = bank;
            s.speed = 352.0;
            s.throttle = 1.0;
            s.boosting = true;
            s.boost = 0.54;
            s.velocity = fwd * s.speed;
            s.reentry_intensity = 0.78;
            s.locked_target = None;
            s.missile_lock = 0.0;
        }
        sim.world.player_mut().position = ship_pos;

        let eye = ship_pos - fwd * 22.0 + rot.up() * 6.0;
        let cam = CameraOverride {
            eye,
            target: dive_target,
            up: Vec3::UP,
            fov_deg: 74.0,
            reentry_intensity: 0.75,
            speed_factor: 0.68,
            damage_flash: 0.0,
        };
        let telemetry = make_sample_telemetry(ship_pos, 535);
        let snap = sim.build_snapshot_with_override(&telemetry, aspect, Some(cam));
        shots.push(CaptureShot {
            name: "06_reentry_dive".to_string(),
            description: "High-speed atmospheric re-entry dive pointing straight down toward Central Citadel and Command Post beacons with plasma glow".to_string(),
            snapshot: snap,
        });
        sim.world.clouds = saved_clouds_reentry;
    }

    // -------------------------------------------------------------------------
    // Shot 7: 07_telemetry_and_hud
    // Mid-action low-altitude strafing pass over Central Citadel with F3 telemetry overlay active!
    // -------------------------------------------------------------------------
    {
        sim.game_phase = GamePhase::Playing;
        sim.show_telemetry = true;
        sim.cursor_locked = true;
        sim.hit_marker = 0.45;
        sim.score_popups = vec![ScorePopup {
            text: "SUBSYSTEM DESTROYED",
            points: 250,
            age_sec: 0.65,
            faction: Faction::Vanguard,
        }];

        let ship_pos = Vec3::new(-110.0, 155.0, -185.0);
        let strafe_target = Vec3::new(0.0, 62.0, 0.0);
        let to_t = (strafe_target - ship_pos).normalize_or_zero();
        let yaw = (-to_t.x).atan2(-to_t.z);
        let pitch = to_t.y.asin();
        let bank = -0.28;
        let rot = Quat::from_euler_yxz(yaw, pitch, bank);
        let fwd = rot.forward();

        {
            let s = &mut sim.world.starfighters[player_ship_idx];
            s.position = ship_pos;
            s.rotation = rot;
            s.yaw = yaw;
            s.pitch = pitch;
            s.roll = bank;
            s.visual_bank = bank;
            s.speed = 148.0;
            s.throttle = 0.78;
            s.boosting = false;
            s.boost = 0.76;
            s.velocity = fwd * s.speed;
            s.reentry_intensity = 0.0;
            s.locked_target = Some(LockTarget::HoverTank(sim.world.hover_tanks[1].id));
            s.missile_lock = 0.64;
        }
        sim.world.player_mut().position = ship_pos;

        let eye = ship_pos - fwd * 21.0 + Vec3::UP * 5.8;
        let cam = CameraOverride {
            eye,
            target: strafe_target,
            up: Vec3::UP,
            fov_deg: 66.0,
            reentry_intensity: 0.0,
            speed_factor: 0.18,
            damage_flash: 0.0,
        };
        let telemetry = make_sample_telemetry(ship_pos, 530);
        let snap = sim.build_snapshot_with_override(&telemetry, aspect, Some(cam));
        shots.push(CaptureShot {
            name: "07_telemetry_and_hud".to_string(),
            description: "Mid-action low-altitude strafing pass over Central Citadel with F3 telemetry overlay, radar blips, and kill feed".to_string(),
            snapshot: snap,
        });
    }

    // Restore clean post-tour transient HUD state
    sim.show_telemetry = false;
    sim.damage_sources.clear();
    sim.score_popups.clear();
    shots
}

fn make_sample_telemetry(pos: Vec3, instances: u32) -> TelemetrySnapshot {
    TelemetrySnapshot {
        fps: 118.4,
        frame_ms: 8.44,
        p50_ms: 8.12,
        p95_ms: 9.48,
        p99_ms: 10.65,
        sim_ms: 0.46,
        render_ms: 6.18,
        draw_calls: 22,
        instances,
        altitude_m: pos.y,
        regime: AltitudeRegime::from_altitude(pos.y),
        player_pos: pos,
    }
}

fn inject_cinematic_combat_fx(sim: &mut Simulation) {
    // Ensure Central Citadel has dynamic active blaster trails & explosions
    let cy = terrain_height(0.0, 0.0);
    for k in 0..6 {
        let a = (k as f32) * (PI / 3.0) + 0.25;
        let origin = Vec3::new(a.cos() * 26.0, cy + 2.2, a.sin() * 26.0);
        let dir = Vec3::new(-a.cos(), 0.04, -a.sin()).normalize_or_zero();
        let is_van = k % 2 == 0;
        sim.world.spawn_projectile(Projectile {
            position: origin,
            velocity: dir * 220.0,
            faction: if is_van {
                Faction::Vanguard
            } else {
                Faction::Dominion
            },
            kind: ProjectileKind::InfantryBlaster,
            owner_is_player: false,
            damage: 16.0,
            splash_radius: 0.0,
            ttl: 1.2,
            max_ttl: 1.2,
            scale: Vec3::new(0.8, 0.8, 1.7),
            color: if is_van {
                [0.24, 0.88, 1.0, 1.0]
            } else {
                [1.0, 0.26, 0.22, 1.0]
            },
            homing_target: None,
        });
    }
    sim.world.spawn_explosion(
        Vec3::new(-24.0, cy + 3.2, 14.0),
        7.5,
        [1.0, 0.56, 0.16, 1.0],
        0.85,
    );
}
