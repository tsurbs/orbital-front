use crate::math::{PI, Quat, QuatExt, Vec2, Vec3, clamp, deg_to_rad};
use crate::types::{
    AltitudeRegime, CaptureShot, Faction, GamePhase, InfantryClass, InputState, KillFeedEntry,
    ScorePopup, TelemetrySnapshot,
};
use crate::world::{LockTarget, PilotKind, Projectile, ProjectileKind};

use super::{CameraOverride, DamageSource, Simulation};

/// Deterministic cinematic visual verification tour covering ground, flight, clouds, orbit,
/// re-entry, and live F3 telemetry HUD (or a dedicated 5-shot Indoor Base tour in `IndoorBase` mode).
pub fn build_capture_tour(sim: &mut Simulation, aspect: f32) -> Vec<CaptureShot> {
    if sim.world.arch.is_indoor_base {
        return build_indoor_capture_tour(sim, aspect);
    }
    // 1. Advance the live simulation deterministically (~3.5 seconds = 210 fixed 60 Hz ticks)
    //    so infantry, hover tanks, AI starfighters, and orbital cruisers are actively exchanging fire!
    let idle_input = InputState::default();
    sim.game_phase = GamePhase::Playing;
    for _ in 0..210 {
        sim.step(1.0 / 60.0, &idle_input);
    }

    // Seed rich kill feed entries for authentic Battlefront tactical HUD readability
    const SEED_FEED: [(&str, Faction, f32); 4] = [
        ("VANGUARD CAPTURED CENTRAL CITADEL", Faction::Vanguard, 3.1),
        ("PLAYER ELIMINATED DOMINION HEAVY", Faction::Vanguard, 1.9),
        ("IDS SOVEREIGN TURRETS DAMAGED", Faction::Vanguard, 0.9),
        (
            "DOMINION FIGHTER ENGAGED OVER CITADEL",
            Faction::Dominion,
            0.3,
        ),
    ];
    sim.kill_feed.clear();
    for &(text, faction, age_sec) in &SEED_FEED {
        sim.kill_feed.push(KillFeedEntry {
            text: text.to_string(),
            faction,
            age_sec,
        });
    }
    sim.vanguard_tickets = 138;
    sim.dominion_tickets = 124;
    sim.player_kills = 7;
    sim.player_captures = 2;
    sim.player_subsystems_destroyed = 1;

    // Seed vivid active ground & orbital combat FX so every camera viewpoint pops visually!
    inject_cinematic_combat_fx(sim);

    let mut shots = Vec::with_capacity(7);
    let center_id = sim.world.map.center_cp_idx();
    let cp2 = sim.world.command_posts[center_id].position;
    let cp2_off = |map: &crate::terrain_math::MapSpec, u: f32, v: f32| -> Vec2 {
        let off = map.local_to_world_xz(u, v);
        Vec2::new(cp2.x + off.x, cp2.z + off.y)
    };

    // -------------------------------------------------------------------------
    // Shot 1: 01_title_overview
    // Sweeping elevated battlefield vista over Central Objective showing Command Post skybeams,
    // bunkers, infantry/tank firefight, sunlit cloud deck, and GamePhase::Title HUD.
    // -------------------------------------------------------------------------
    {
        sim.game_phase = GamePhase::Title;
        sim.show_telemetry = false;
        let eye_xz = cp2_off(&sim.world.map, -125.0, -210.0);
        let mid_xz = eye_xz.lerp(Vec2::new(cp2.x, cp2.z), 0.5);
        let clear_y = sim
            .world
            .map
            .terrain_height(eye_xz.x, eye_xz.y)
            .max(sim.world.map.terrain_height(mid_xz.x, mid_xz.y));
        let eye_y = (cp2.y + 102.0).max(clear_y + 62.0);
        let eye = Vec3::new(eye_xz.x, eye_y, eye_xz.y);
        let tgt_xz = cp2_off(&sim.world.map, 15.0, 40.0);
        push_shot(
            &mut shots,
            sim,
            "01_title_overview",
            eye,
            520,
            aspect,
            Some(&CameraOverride {
                eye,
                target: Vec3::new(tgt_xz.x, cp2.y + 20.0, tgt_xz.y),
                up: Vec3::Y,
                fov_deg: 68.0,
                reentry_intensity: 0.0,
                speed_factor: 0.0,
                damage_flash: 0.0,
            }),
        );
    }

    // -------------------------------------------------------------------------
    // Shot 2: 02_ground_infantry_combat
    // Crisp 3rd-person over-the-shoulder Vanguard Trooper in active Central CP firefight,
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

        // Keep focal CP contested Neutral at 64% Vanguard capture; give Vanguard `majority - 1`
        // other CPs so flipping `center_id` in Shot 3 immediately triggers majority ticket bleed!
        let n_cps = sim.world.command_posts.len();
        let van_target = n_cps / 2;
        let mut van_given = 0usize;
        for (i, cp) in sim.world.command_posts.iter_mut().enumerate() {
            let (owner, prog, contested) = if i == center_id {
                (Faction::Neutral, 0.64, true)
            } else if van_given < van_target {
                van_given += 1;
                (Faction::Vanguard, 1.0, false)
            } else {
                (Faction::Dominion, -1.0, false)
            };
            cp.owner = owner;
            cp.capture_progress = prog;
            cp.contested = contested;
        }

        // Place player trooper inside Central CP's 28m capture zone aiming across open plaza
        let p_xz = cp2_off(&sim.world.map, -14.5, -16.5);
        let (px, pz) = (p_xz.x, p_xz.y);
        let py = sim.world.ground_support_y(px, pz);
        let mut ppos = sim
            .world
            .resolve_structure_collision(Vec3::new(px, py, pz), 1.0, 1.85);
        ppos.y = sim.world.ground_support_y(ppos.x, ppos.z);
        let (px, py, pz) = (ppos.x, ppos.y, ppos.z);
        let aim_xz = cp2_off(&sim.world.map, 16.0, 2.0);
        let aim_point = Vec3::new(aim_xz.x, py + 1.4, aim_xz.y);
        let look_dir = (aim_point - Vec3::new(px, py + 1.5, pz)).normalize_or_zero();
        let yaw = (-look_dir.x).atan2(-look_dir.z);
        {
            let p = sim.world.player_mut();
            p.alive = true;
            p.in_ship_id = None;
            p.apply_class(InfantryClass::Trooper);
            p.position = ppos;
            p.velocity = look_dir * 6.5;
            p.yaw = yaw;
            p.legs_yaw = yaw - 0.18;
            p.pitch = 0.02;
            p.health = 86.0;
            p.shield = 28.0;
            p.weapon_heat = 0.42;
            p.ammo = 3;
            p.secondary_cooldown = 0.0;
            p.walk_phase = 0.85;
            p.recoil_timer = 0.06;
            p.muzzle_flash_timer = 0.045;
        }

        let ally_spots = [
            cp2_off(&sim.world.map, -12.0, -8.0),
            cp2_off(&sim.world.map, -21.0, -6.0),
        ];
        let dom_spots = [
            cp2_off(&sim.world.map, 10.0, -4.0),
            cp2_off(&sim.world.map, 19.0, 3.0),
            cp2_off(&sim.world.map, 14.0, 14.0),
            cp2_off(&sim.world.map, 26.0, -10.0),
        ];
        let ally_pairs = [
            (ally_spots[0].x, ally_spots[0].y),
            (ally_spots[1].x, ally_spots[1].y),
        ];
        let dom_pairs = [
            (dom_spots[0].x, dom_spots[0].y),
            (dom_spots[1].x, dom_spots[1].y),
            (dom_spots[2].x, dom_spots[2].y),
            (dom_spots[3].x, dom_spots[3].y),
        ];
        stage_troopers(sim, Faction::Vanguard, &ally_pairs, None, yaw);
        stage_troopers(sim, Faction::Dominion, &dom_pairs, Some(ppos), yaw);

        // Live directional damage indicator from enemy right flank + recent elimination score popup!
        let fwd_xz = Vec2::new(look_dir.x, look_dir.z).normalize_or_zero();
        let right_xz = Vec2::new(-fwd_xz.y, fwd_xz.x);
        sim.damage_sources = vec![DamageSource {
            world_dir_xz: (right_xz * 0.88 + fwd_xz * 0.47).normalize_or_zero(),
            remaining_sec: 1.05,
        }];
        sim.score_popups = vec![ScorePopup {
            text: "ELIMINATION",
            points: 100,
            age_sec: 0.45,
            faction: Faction::Vanguard,
        }];

        // Inject crisp mid-flight cyan & crimson blaster bolts across Central CP plaza!
        let player_muzzle = Vec3::new(px, py + 1.4, pz) + look_dir * 6.5;
        let enemy_muzzle = Vec3::new(dom_spots[1].x, py + 1.45, dom_spots[1].y);
        let ret_dir = (Vec3::new(px - 2.0, py + 1.7, pz + 4.5) - enemy_muzzle).normalize_or_zero();
        for step in 0..3 {
            let s = step as f32;
            spawn_fx_bolt(
                sim,
                player_muzzle.lerp(aim_point, 0.22 + s * 0.26),
                look_dir * 235.0,
                true,
                0,
            );
            spawn_fx_bolt(
                sim,
                enemy_muzzle + ret_dir * ((0.18 + s * 0.26) * 36.0),
                ret_dir * 210.0,
                false,
                0,
            );
        }
        let exp_xz = cp2_off(&sim.world.map, 22.0, 12.0);
        sim.world.spawn_explosion(
            Vec3::new(exp_xz.x, py + 2.2, exp_xz.y),
            6.5,
            [1.0, 0.56, 0.16, 1.0],
            0.7,
        );

        push_shot(
            &mut shots,
            sim,
            "02_ground_infantry_combat",
            ppos,
            520,
            aspect,
            None,
        );
    }

    // Grab the first Vanguard parked starfighter and put player into flight for shots 3–7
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

    let target_enemy_idx = sim
        .world
        .starfighters
        .iter()
        .position(|s| s.faction == Faction::Dominion && s.pilot == PilotKind::Ai)
        .unwrap_or(1);
    let target_enemy_id = sim.world.starfighters[target_enemy_idx].id;

    // Save natural cloud deck once for reuse across Shot 4 (ascent) and Shot 6 (re-entry)
    let orig_clouds = sim.world.clouds.clone();

    // -------------------------------------------------------------------------
    // Shot 3: 03_starfighter_takeoff
    // -------------------------------------------------------------------------
    {
        sim.hit_marker = 0.0;
        sim.fire_bloom = 0.16;
        sim.damage_sources.clear();
        sim.score_popups.clear();

        sim.world.command_posts[center_id].owner = Faction::Vanguard;
        sim.world.command_posts[center_id].capture_progress = 1.0;
        sim.world.command_posts[center_id].contested = false;

        let s_xz = cp2_off(&sim.world.map, -215.0, -370.0);
        let e_xz = cp2_off(&sim.world.map, -45.0, -110.0);
        let ship_y = 260.0f32.max(sim.world.map.terrain_height(s_xz.x, s_xz.y) + 165.0);
        let ship_pos = Vec3::new(s_xz.x, ship_y, s_xz.y);
        let enemy_pos = Vec3::new(e_xz.x, ship_y + 35.0, e_xz.y);
        let [yaw, _] = aim_yp(ship_pos, enemy_pos);
        let pitch = deg_to_rad(10.2);
        let bank = deg_to_rad(-16.0);
        let rot = Quat::from_euler_yxz(yaw, pitch, bank);
        let fwd = rot.forward();
        let right = rot.right();

        {
            let enemy = &mut sim.world.starfighters[target_enemy_idx];
            enemy.alive = true;
            enemy.position = enemy_pos;
            enemy.health = 154.0;
            enemy.shield = 44.0;
            enemy.velocity =
                (right * 90.0 + fwd * 45.0 + Vec3::Y * 12.0).normalize_or_zero() * 115.0;
            enemy.rotation = Quat::looking_to(enemy.velocity.normalize_or_zero(), Vec3::Y);
        }
        {
            let s = &mut sim.world.starfighters[player_ship_idx];
            s.health = 210.0;
            s.shield = 115.0;
            s.weapon_heat = 0.28;
        }
        for &wing in &[-3.8f32, 3.8] {
            for &dist in &[24.0f32, 68.0] {
                spawn_fx_bolt(
                    sim,
                    ship_pos + right * wing * (1.0 - dist * 0.004) + fwd * dist,
                    fwd * 620.0,
                    true,
                    1,
                );
            }
        }
        stage_flight_shot(
            &mut shots,
            sim,
            player_ship_idx,
            aspect,
            &FlightShot {
                name: "03_starfighter_takeoff",
                ship: ShipStage {
                    pos: ship_pos,
                    ypb: [yaw, pitch, bank],
                    speed: 188.0,
                    throttle: 0.88,
                    boost: 0.86,
                    boosting: false,
                    vel: fwd * 188.0 + Vec3::Y * 25.0,
                    reentry: 0.0,
                    lock: Some(LockTarget::Starfighter(target_enemy_id)),
                    lock_prog: 0.78,
                    flash: 0.04,
                },
                eye: ship_pos - fwd * 22.0 + Vec3::Y * 6.5 - right * 3.0,
                target: ship_pos + fwd * 120.0 - Vec3::Y * 14.0,
                fov: 68.0,
                reentry_cam: 0.0,
                speed_fac: 0.25,
                instances: 530,
                telemetry_hud: false,
            },
        );
    }

    // -------------------------------------------------------------------------
    // Shot 4: 04_cloud_deck_ascent
    // -------------------------------------------------------------------------
    {
        sim.fire_bloom = 0.0;
        let cloud_mid_y = clamp(
            0.5 * (sim.world.map.orbital.cloud_min_y + sim.world.map.orbital.cloud_max_y),
            1060.0,
            1540.0,
        );
        let c_xz = cp2_off(&sim.world.map, -185.0, -205.0);
        let ship_pos = Vec3::new(c_xz.x, cloud_mid_y, c_xz.y);
        let ypb = [
            -2.38 + sim.world.map.axis_yaw,
            deg_to_rad(34.5),
            deg_to_rad(14.0),
        ];
        let rot = Quat::from_euler_yxz(ypb[0], ypb[1], ypb[2]);
        let fwd = rot.forward();
        let right = rot.right();
        let eye = ship_pos - fwd * 21.0 + Vec3::Y * 5.2;

        for cloud in &mut sim.world.clouds {
            if cloud.position.distance(eye) < 135.0 {
                cloud.position = eye + (cloud.position - eye).normalize_or_zero() * 185.0;
            }
        }
        let cc = sim.world.map.biome.def().cloud_color;
        let cloud_spots = [
            ship_pos + right * 155.0 + fwd * 125.0 - Vec3::Y * 35.0,
            ship_pos - right * 165.0 + fwd * 145.0 + Vec3::Y * 20.0,
            ship_pos + right * 105.0 + fwd * 270.0 + Vec3::Y * 55.0,
            ship_pos - right * 125.0 + fwd * 65.0 - Vec3::Y * 80.0,
        ];
        for (cloud, &cpos) in sim.world.clouds.iter_mut().zip(cloud_spots.iter()) {
            cloud.position = cpos;
            cloud.scale = Vec3::new(185.0, 58.0, 185.0);
            cloud.color = [cc[0], cc[1], cc[2], 0.80];
        }

        stage_flight_shot(
            &mut shots,
            sim,
            player_ship_idx,
            aspect,
            &FlightShot {
                name: "04_cloud_deck_ascent",
                ship: ShipStage {
                    pos: ship_pos,
                    ypb,
                    speed: 378.0,
                    throttle: 1.0,
                    boost: 0.62,
                    boosting: true,
                    vel: fwd * 378.0 + Vec3::Y * 11.0,
                    reentry: 0.0,
                    lock: Some(LockTarget::CruiserSubsystem(1, 0)),
                    lock_prog: 0.35,
                    flash: 0.0,
                },
                eye,
                target: ship_pos + fwd * 180.0,
                fov: 74.0,
                reentry_cam: 0.0,
                speed_fac: 0.75,
                instances: 530,
                telemetry_hud: false,
            },
        );
        sim.world.clouds.clone_from(&orig_clouds);
    }

    // -------------------------------------------------------------------------
    // Shot 5: 05_orbital_space_battle
    // -------------------------------------------------------------------------
    {
        sim.world.capital_ships[1].shield = 440.0;
        sim.world.capital_ships[1].subsystems[0].destroyed = false;
        sim.world.capital_ships[1].subsystems[0].health = 250.0;

        let res_pos = sim.world.capital_ships[0].position;
        let sov_pos = sim.world.capital_ships[1].position;
        let orb_mid = (res_pos + sov_pos) * 0.5;
        let res_to_sov = (sov_pos - res_pos).normalize_or_zero();
        let lateral = res_to_sov.cross(Vec3::Y).normalize_or_zero();
        let half_span = res_pos.distance(sov_pos) * 0.5;
        let vantage_dist = (half_span * 1.55).max(780.0);

        let ship_pos = orb_mid - lateral * vantage_dist + Vec3::Y * 315.0;
        let battle_focus = orb_mid - Vec3::Y * 165.0;
        let [yaw, pitch] = aim_yp(ship_pos, battle_focus);
        let bank = -0.18;
        let rot = Quat::from_euler_yxz(yaw, pitch, bank);
        let fwd = rot.forward();
        let right = rot.right();

        // Keep foreground orbital asteroids clear of the Shot 5 camera sightline to the cruiser duel
        let view_vec = battle_focus - ship_pos;
        let view_len_sq = view_vec.length_squared().max(1.0);
        for rock in &mut sim.world.asteroids {
            let t = clamp(
                (rock.position - ship_pos).dot(view_vec) / view_len_sq,
                0.0,
                1.0,
            );
            let closest = ship_pos + view_vec * t;
            let delta = rock.position - closest;
            if delta.length() < 260.0 {
                let push = if delta.length_squared() > 1.0 {
                    delta.normalize_or_zero()
                } else {
                    right
                };
                rock.position = closest + push * 310.0;
            }
        }

        for k in 0..12 {
            let t = 0.16 + ((k as f32) / 11.0) * 0.68;
            let is_van = k % 2 == 0;
            let off_y = ((k % 4) as f32 - 1.5) * 28.0 + if is_van { 18.0 } else { -12.0 };
            let off_lat = ((k % 3) as f32 - 1.0) * 52.0;
            let bolt_pos = res_pos.lerp(sov_pos, t) + Vec3::Y * off_y + lateral * off_lat;
            let dir = if is_van {
                res_to_sov + Vec3::new(0.0, 0.03, 0.0)
            } else {
                -res_to_sov + Vec3::new(0.0, -0.04, 0.0)
            };
            spawn_fx_bolt(sim, bolt_pos, dir.normalize_or_zero() * 540.0, is_van, 2);
        }
        let exps = [
            (
                sim.world.capital_ships[1].subsystem_world_pos(3) + Vec3::new(-22.0, 14.0, -16.0),
                0.38,
                1.4,
                62.0,
                [1.0, 0.46, 0.10, 1.0],
                24.0,
            ),
            (
                sim.world.capital_ships[0].subsystem_world_pos(3) + Vec3::new(20.0, 18.0, 24.0),
                0.34,
                1.3,
                54.0,
                [1.0, 0.42, 0.10, 1.0],
                22.0,
            ),
            (
                res_pos.lerp(sov_pos, 0.76) + Vec3::new(12.0, 28.0, -14.0),
                0.30,
                1.1,
                42.0,
                [0.16, 0.80, 1.0, 1.0],
                18.0,
            ),
        ];
        for (position, age, duration, max_radius, color, light_intensity) in exps {
            sim.world.explosions.push(crate::world::Explosion {
                position,
                age,
                duration,
                max_radius,
                color,
                light_intensity,
            });
        }

        let orbital_dogs: [(Vec3, Vec3); 4] = [
            (
                orb_mid - lateral * 210.0 + res_to_sov * 45.0 + Vec3::Y * 85.0,
                res_to_sov + lateral * 0.4,
            ),
            (
                orb_mid - lateral * 95.0 - res_to_sov * 30.0 + Vec3::Y * 25.0,
                res_to_sov - Vec3::Y * 0.15,
            ),
            (
                orb_mid + lateral * 120.0 + res_to_sov * 90.0 + Vec3::Y * 65.0,
                -res_to_sov - lateral * 0.3,
            ),
            (
                orb_mid - lateral * 310.0 - res_to_sov * 110.0 + Vec3::Y * 125.0,
                res_to_sov + lateral * 0.5,
            ),
        ];
        let mut staged = 0usize;
        let mut staged_flanker = false;
        for f in &mut sim.world.starfighters {
            if f.pilot != PilotKind::Ai {
                continue;
            }
            let (dpos, dir, spd) = if staged < orbital_dogs.len() {
                let (p, d) = orbital_dogs[staged];
                staged += 1;
                (p, d, 165.0)
            } else if !staged_flanker && f.faction == Faction::Dominion {
                staged_flanker = true;
                let fp = ship_pos + right * 360.0 - fwd * 140.0 + Vec3::Y * 45.0;
                (fp, ship_pos - fp, 180.0)
            } else {
                continue;
            };
            let dir = dir.normalize_or_zero();
            f.alive = true;
            f.position = dpos;
            f.rotation = Quat::looking_to(dir, Vec3::Y);
            f.velocity = dir * spd;
            f.speed = spd;
        }

        stage_flight_shot(
            &mut shots,
            sim,
            player_ship_idx,
            aspect,
            &FlightShot {
                name: "05_orbital_space_battle",
                ship: ShipStage {
                    pos: ship_pos,
                    ypb: [yaw, pitch, bank],
                    speed: 195.0,
                    throttle: 0.92,
                    boost: 0.85,
                    boosting: false,
                    vel: fwd * 195.0,
                    reentry: 0.0,
                    lock: Some(LockTarget::CruiserSubsystem(1, 0)),
                    lock_prog: 0.92,
                    flash: 0.0,
                },
                eye: ship_pos - fwd * 25.0 + Vec3::Y * 7.5 + right * 4.0,
                target: battle_focus,
                fov: 68.0,
                reentry_cam: 0.0,
                speed_fac: 0.2,
                instances: 540,
                telemetry_hud: false,
            },
        );
    }

    // -------------------------------------------------------------------------
    // Shot 6: 06_reentry_dive
    // -------------------------------------------------------------------------
    {
        let dive_xz = cp2_off(&sim.world.map, 340.0, -1680.0);
        let ship_pos = Vec3::new(dive_xz.x, 2020.0, dive_xz.y);
        let dive_target = cp2;
        let [yaw, raw_pitch] = aim_yp(ship_pos, dive_target);
        let pitch = clamp(raw_pitch, -1.35, 1.35);
        let bank = deg_to_rad(8.5);
        let rot = Quat::from_euler_yxz(yaw, pitch, bank);
        let fwd = rot.forward();

        let dive_vec = dive_target - ship_pos;
        let dive_len_sq = dive_vec.length_squared().max(1.0);
        for cloud in &mut sim.world.clouds {
            let t = clamp(
                (cloud.position - ship_pos).dot(dive_vec) / dive_len_sq,
                0.0,
                1.0,
            );
            let closest = ship_pos + dive_vec * t;
            let offset_xz = Vec3::new(
                cloud.position.x - closest.x,
                0.0,
                cloud.position.z - closest.z,
            );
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

        stage_flight_shot(
            &mut shots,
            sim,
            player_ship_idx,
            aspect,
            &FlightShot {
                name: "06_reentry_dive",
                ship: ShipStage {
                    pos: ship_pos,
                    ypb: [yaw, pitch, bank],
                    speed: 352.0,
                    throttle: 1.0,
                    boost: 0.54,
                    boosting: true,
                    vel: fwd * 352.0,
                    reentry: 0.78,
                    lock: None,
                    lock_prog: 0.0,
                    flash: 0.0,
                },
                eye: ship_pos - fwd * 22.0 + rot.up() * 6.0,
                target: dive_target,
                fov: 74.0,
                reentry_cam: 0.75,
                speed_fac: 0.68,
                instances: 535,
                telemetry_hud: false,
            },
        );
        sim.world.clouds = orig_clouds;
    }

    // -------------------------------------------------------------------------
    // Shot 7: 07_telemetry_and_hud
    // -------------------------------------------------------------------------
    {
        sim.hit_marker = 0.45;
        sim.score_popups = vec![ScorePopup {
            text: "SUBSYSTEM DESTROYED",
            points: 250,
            age_sec: 0.65,
            faction: Faction::Vanguard,
        }];

        let st_xz = cp2_off(&sim.world.map, -110.0, -185.0);
        let st_y = 155.0f32.max(sim.world.map.terrain_height(st_xz.x, st_xz.y) + 92.0);
        let ship_pos = Vec3::new(st_xz.x, st_y, st_xz.y);
        let strafe_target = cp2 + Vec3::Y * 4.0;
        let [yaw, pitch] = aim_yp(ship_pos, strafe_target);
        let bank = -0.28;
        let fwd = Quat::from_euler_yxz(yaw, pitch, bank).forward();
        let tank_id = sim
            .world
            .hover_tanks
            .iter()
            .find(|t| t.faction == Faction::Dominion && t.alive)
            .map(|t| t.id)
            .unwrap_or(sim.world.hover_tanks[0].id);

        stage_flight_shot(
            &mut shots,
            sim,
            player_ship_idx,
            aspect,
            &FlightShot {
                name: "07_telemetry_and_hud",
                ship: ShipStage {
                    pos: ship_pos,
                    ypb: [yaw, pitch, bank],
                    speed: 148.0,
                    throttle: 0.78,
                    boost: 0.76,
                    boosting: false,
                    vel: fwd * 148.0,
                    reentry: 0.0,
                    lock: Some(LockTarget::HoverTank(tank_id)),
                    lock_prog: 0.64,
                    flash: 0.0,
                },
                eye: ship_pos - fwd * 21.0 + Vec3::Y * 5.8,
                target: strafe_target,
                fov: 66.0,
                reentry_cam: 0.0,
                speed_fac: 0.18,
                instances: 530,
                telemetry_hud: true,
            },
        );
    }

    // Restore clean post-tour transient HUD state
    sim.show_telemetry = false;
    sim.damage_sources.clear();
    sim.score_popups.clear();
    shots
}

struct ShipStage {
    pos: Vec3,
    ypb: [f32; 3],
    speed: f32,
    throttle: f32,
    boost: f32,
    boosting: bool,
    vel: Vec3,
    reentry: f32,
    lock: Option<LockTarget>,
    lock_prog: f32,
    flash: f32,
}

struct FlightShot<'a> {
    name: &'a str,
    ship: ShipStage,
    eye: Vec3,
    target: Vec3,
    fov: f32,
    reentry_cam: f32,
    speed_fac: f32,
    instances: u32,
    telemetry_hud: bool,
}

#[inline(never)]
fn aim_yp(from: Vec3, to: Vec3) -> [f32; 2] {
    let d = (to - from).normalize_or_zero();
    [(-d.x).atan2(-d.z), d.y.asin()]
}

#[inline(never)]
fn stage_troopers(
    sim: &mut Simulation,
    faction: Faction,
    spots: &[(f32, f32)],
    face_pos: Option<Vec3>,
    default_yaw: f32,
) {
    let mut resolved = [Vec3::ZERO; 4];
    for (dst, &(x, z)) in resolved.iter_mut().zip(spots.iter()) {
        let gy = sim.world.map.terrain_height(x, z);
        let mut pos = sim
            .world
            .resolve_structure_collision(Vec3::new(x, gy, z), 0.9, 1.85);
        pos.y = sim.world.ground_support_y(pos.x, pos.z);
        *dst = pos;
    }
    let mut placed = 0usize;
    let limit = spots.len().min(resolved.len());
    for t in &mut sim.world.troopers {
        if t.is_player || t.faction != faction {
            continue;
        }
        let Some(&pos) = resolved.get(placed) else {
            break;
        };
        if placed >= limit {
            break;
        }
        t.alive = true;
        t.in_ship_id = None;
        t.position = pos;
        t.pitch = 0.0;
        if let Some(fp) = face_pos {
            let to_p = (fp - t.position).normalize_or_zero();
            t.velocity = Vec3::new(-to_p.z, 0.0, to_p.x) * 4.5;
            t.yaw = (-to_p.x).atan2(-to_p.z);
            t.legs_yaw = t.yaw + 0.32;
            t.walk_phase = (placed as f32) * 1.4 + 0.6;
            if placed < 2 {
                t.recoil_timer = 0.05;
                t.muzzle_flash_timer = 0.045;
            }
        } else {
            t.yaw = default_yaw;
            t.legs_yaw = default_yaw + 0.14;
        }
        placed += 1;
    }
}

#[inline(never)]
fn stage_flight_shot(
    shots: &mut Vec<CaptureShot>,
    sim: &mut Simulation,
    ship_idx: usize,
    aspect: f32,
    cfg: &FlightShot<'_>,
) {
    sim.game_phase = GamePhase::Playing;
    sim.show_telemetry = cfg.telemetry_hud;
    sim.first_person = false;
    sim.cursor_locked = true;
    let st = &cfg.ship;
    let s = &mut sim.world.starfighters[ship_idx];
    s.position = st.pos;
    s.rotation = Quat::from_euler_yxz(st.ypb[0], st.ypb[1], st.ypb[2]);
    s.yaw = st.ypb[0];
    s.pitch = st.ypb[1];
    s.roll = st.ypb[2];
    s.visual_bank = st.ypb[2];
    s.speed = st.speed;
    s.throttle = st.throttle;
    s.boosting = st.boosting;
    s.boost = st.boost;
    s.velocity = st.vel;
    s.reentry_intensity = st.reentry;
    s.locked_target = st.lock;
    s.missile_lock = st.lock_prog;
    s.muzzle_flash_timer = st.flash;
    sim.world.player_mut().position = st.pos;
    let ov = CameraOverride {
        eye: cfg.eye,
        target: cfg.target,
        up: Vec3::Y,
        fov_deg: cfg.fov,
        reentry_intensity: cfg.reentry_cam,
        speed_factor: cfg.speed_fac,
        damage_flash: 0.0,
    };
    push_shot(
        shots,
        sim,
        cfg.name,
        st.pos,
        cfg.instances,
        aspect,
        Some(&ov),
    );
}

#[inline(never)]
fn push_shot(
    shots: &mut Vec<CaptureShot>,
    sim: &Simulation,
    name: &str,
    tel_pos: Vec3,
    instances: u32,
    aspect: f32,
    cam: Option<&CameraOverride>,
) {
    let telemetry = TelemetrySnapshot {
        fps: 118.4,
        frame_ms: 8.44,
        p50_ms: 8.12,
        p95_ms: 9.48,
        p99_ms: 10.65,
        sim_ms: 0.46,
        render_ms: 6.18,
        draw_calls: 22,
        instances,
        altitude_m: tel_pos.y,
        regime: AltitudeRegime::from_altitude(tel_pos.y),
        player_pos: tel_pos,
    };
    let snapshot = sim.build_snapshot_with_override(&telemetry, aspect, cam);
    shots.push(CaptureShot {
        name: name.to_string(),
        description: String::new(),
        snapshot,
    });
}

#[inline(never)]
fn spawn_fx_bolt(sim: &mut Simulation, position: Vec3, velocity: Vec3, is_van: bool, style: u8) {
    const STYLES: [(ProjectileKind, [f32; 3], [[f32; 4]; 2]); 4] = [
        (
            ProjectileKind::InfantryBlaster,
            [0.55, 0.55, 1.35],
            [[0.22, 0.90, 1.0, 1.0], [1.0, 0.26, 0.22, 1.0]],
        ),
        (
            ProjectileKind::FighterLaser,
            [1.1, 1.1, 2.5],
            [[0.24, 0.92, 1.0, 1.0], [1.0, 0.26, 0.22, 1.0]],
        ),
        (
            ProjectileKind::Turbolaser,
            [10.5, 10.5, 22.0],
            [[0.06, 0.72, 1.0, 1.0], [1.0, 0.12, 0.08, 1.0]],
        ),
        (
            ProjectileKind::InfantryBlaster,
            [0.8, 0.8, 1.7],
            [[0.24, 0.88, 1.0, 1.0], [1.0, 0.26, 0.22, 1.0]],
        ),
    ];
    let (kind, scale, cols) = STYLES[style as usize];
    sim.world.spawn_projectile(Projectile {
        position,
        origin: position,
        velocity,
        faction: if is_van {
            Faction::Vanguard
        } else {
            Faction::Dominion
        },
        kind,
        owner_is_player: false,
        source: crate::world::ProjectileSource::Inferred,
        damage: 18.0,
        splash_radius: 0.0,
        ttl: 1.5,
        max_ttl: 1.5,
        scale: Vec3::from_array(scale),
        color: cols[usize::from(!is_van)],
        homing_target: None,
    });
}

fn inject_cinematic_combat_fx(sim: &mut Simulation) {
    // Ensure focal CP has dynamic active blaster trails & explosions
    let center_id = sim.world.map.center_cp_idx();
    let cp2 = sim.world.command_posts[center_id].position;
    for k in 0..6 {
        let a = (k as f32) * (PI / 3.0) + 0.25;
        let origin = Vec3::new(cp2.x + a.cos() * 26.0, cp2.y + 2.2, cp2.z + a.sin() * 26.0);
        let dir = Vec3::new(-a.cos(), 0.04, -a.sin()).normalize_or_zero();
        spawn_fx_bolt(sim, origin, dir * 220.0, k % 2 == 0, 3);
    }
    sim.world.spawn_explosion(
        Vec3::new(cp2.x - 24.0, cp2.y + 3.2, cp2.z + 14.0),
        7.5,
        [1.0, 0.56, 0.16, 1.0],
        0.85,
    );
}

/// Dedicated 5-shot Indoor Base visual verification tour.
#[inline(never)]
fn build_indoor_capture_tour(sim: &mut Simulation, aspect: f32) -> Vec<CaptureShot> {
    let idle = InputState::default();
    sim.game_phase = GamePhase::Playing;
    for _ in 0..180 {
        sim.step(1.0 / 60.0, &idle);
    }
    sim.vanguard_tickets = 142;
    sim.dominion_tickets = 134;
    sim.player_kills = 5;
    sim.player_score = 450;
    sim.unlocked_jet = true;

    let hero = sim.world.map.hero_focus_xz;
    let hero_y = sim
        .world
        .arch
        .ground_floor_y(hero.x, hero.y)
        .unwrap_or(crate::world::floorplan::BASE_FLOOR_Y);
    let hero_pos = Vec3::new(hero.x, hero_y, hero.y);
    let mut shots = Vec::with_capacity(5);
    let mut cam = CameraOverride {
        eye: hero_pos + Vec3::new(-7.5, 5.4, -7.2),
        target: hero_pos + Vec3::new(2.0, 2.2, 2.0),
        up: Vec3::Y,
        fov_deg: 72.0,
        reentry_intensity: 0.0,
        speed_factor: 0.0,
        damage_flash: 0.0,
    };

    // Shot 1: Title Screen inside Hero Chamber (never in a solid central void!)
    sim.game_phase = GamePhase::Title;
    sim.show_telemetry = false;
    push_shot(
        &mut shots,
        sim,
        "01_indoor_title_atrium",
        cam.eye,
        900,
        aspect,
        Some(&cam),
    );

    // Shot 2: 3rd-person infantry firefight inside Hero Chamber
    sim.game_phase = GamePhase::Playing;
    sim.first_person = false;
    sim.cursor_locked = true;
    sim.interact_prompt = None;
    sim.hit_marker = 0.55;
    let p_pos =
        sim.world
            .resolve_structure_collision(hero_pos + Vec3::new(-5.5, 0.0, -5.0), 0.9, 1.85);
    let aim_pt = hero_pos + Vec3::new(6.0, 1.4, 5.0);
    let look = (aim_pt - (p_pos + Vec3::new(0.0, 1.5, 0.0))).normalize_or_zero();
    let yaw = (-look.x).atan2(-look.z);
    {
        let p = sim.world.player_mut();
        p.alive = true;
        p.in_ship_id = None;
        p.position = p_pos;
        p.yaw = yaw;
        p.legs_yaw = yaw;
        p.pitch = 0.02;
        p.muzzle_flash_timer = 0.04;
    }
    spawn_fx_bolt(
        sim,
        p_pos + Vec3::new(0.0, 1.4, 0.0) + look * 5.0,
        look * 220.0,
        true,
        0,
    );
    spawn_fx_bolt(sim, aim_pt - look * 4.0, -look * 210.0, false, 0);
    push_shot(
        &mut shots,
        sim,
        "02_indoor_atrium_combat",
        p_pos,
        920,
        aspect,
        None,
    );

    // Shot 3: Corridor & Timed Motorized Blast Door showcase
    if let Some(door) = sim.world.arch.blast_doors.first_mut() {
        door.open_frac = 0.45;
        door.state = crate::world::BlastDoorState::Opening;
        let off = if door.axis_x {
            Vec3::new(0.0, 2.4, -7.8)
        } else {
            Vec3::new(-7.8, 2.4, 0.0)
        };
        cam.eye = door.center + off;
        cam.target = door.center + Vec3::new(0.0, 2.2, 0.0);
        cam.fov_deg = 68.0;
        push_shot(
            &mut shots,
            sim,
            "03_indoor_corridor_blast_door",
            cam.eye,
            920,
            aspect,
            Some(&cam),
        );
    }

    // Shot 4: Vanguard Launch Hangar Bay
    if let Some(bay) = sim.world.arch.hangar_bays[0] {
        cam.eye = bay.ship_spawn + Vec3::new(-9.5, 3.2, 11.0);
        cam.target = bay.mouth_center - Vec3::new(0.0, 1.2, 0.0);
        cam.fov_deg = 70.0;
        push_shot(
            &mut shots,
            sim,
            "04_indoor_hangar_bay",
            cam.eye,
            920,
            aspect,
            Some(&cam),
        );
    }

    // Shot 5: Tactical Procedural Floorplan Respawn Overlay
    sim.game_phase = GamePhase::Respawn;
    sim.selected_spawn_cp = 0;
    push_shot(
        &mut shots,
        sim,
        "05_indoor_respawn_floorplan",
        hero_pos,
        920,
        aspect,
        None,
    );
    shots
}
