use crate::math::{Mat4, PI, Quat, TAU, Vec2, Vec3, clamp, lerp, smoothstep, world_to_screen};
use crate::terrain_math::ORBIT_CEILING_Y;
use crate::types::{Faction, InputState, Key, SoundEvent, SubsystemKind, TargetInfoHud};
use crate::world::{LockTarget, PilotKind, Projectile, ProjectileKind, Starfighter, World};

/// Pre-processed trackpad/mouse/keyboard flight control inputs passed from `Simulation`.
#[derive(Debug, Clone, Copy)]
pub struct FlightControlParams {
    pub mouse_delta: Vec2,
    pub kb_axis: Vec2,
    pub look_sensitivity: f32,
    pub invert_pitch: bool,
    pub has_precise_scroll: bool,
}

/// Attempts to board a nearby friendly/neutral parked starfighter (`E`).
pub fn try_board_starfighter(world: &mut World, sounds: &mut Vec<SoundEvent>) -> bool {
    let player = world.player();
    if !player.alive || player.in_ship_id.is_some() {
        return false;
    }
    let p_pos = player.position;
    let p_fac = player.faction;

    let Some(ship_idx) = world.find_nearest_boardable_ship(p_pos, p_fac, 18.0) else {
        return false;
    };

    let ship_id = world.starfighters[ship_idx].id;
    let ship_pos = world.starfighters[ship_idx].position;
    {
        let ship = &mut world.starfighters[ship_idx];
        ship.pilot = PilotKind::Player;
        ship.faction = p_fac;
        ship.throttle = 0.0;
        ship.speed = 0.0;
        ship.velocity = Vec3::ZERO;
        ship.boost = 1.0;
        ship.reentry_intensity = 0.0;
        ship.visual_bank = 0.0;
        ship.yaw_rate = 0.0;
        ship.pitch_rate = 0.0;
        ship.muzzle_flash_timer = 0.0;
        let fwd = ship.rotation.forward();
        ship.yaw = (-fwd.x).atan2(-fwd.z);
        ship.pitch = clamp(fwd.y.asin(), -1.25, 1.25);
        ship.roll = 0.0;
    }
    {
        let player = world.player_mut();
        player.in_ship_id = Some(ship_id);
        player.position = ship_pos;
        player.velocity = Vec3::ZERO;
        player.on_cruiser_hangar = None;
    }
    sounds.push(SoundEvent::ShipBoard);
    true
}

/// Checks whether the player's piloted starfighter can currently land & disembark.
pub fn can_land_and_disembark(world: &World, ship: &Starfighter) -> (bool, Option<usize>) {
    if ship.speed > 65.0 {
        return (false, None);
    }
    if let Some(cruiser_idx) = world.cruiser_hangar_containing(ship.position) {
        return (true, Some(cruiser_idx));
    }
    let ground_y = world.ground_support_y(ship.position.x, ship.position.z);
    let agl = ship.position.y - ground_y;
    (agl <= 22.0, None)
}

/// Disembarks the player smoothly from their piloted starfighter onto ground or hangar deck.
pub fn disembark_starfighter(
    world: &mut World,
    ship_id: u32,
    hangar_cruiser: Option<usize>,
    sounds: &mut Vec<SoundEvent>,
) -> bool {
    let Some(ship_idx) = world.starfighters.iter().position(|s| s.id == ship_id) else {
        return false;
    };

    let (park_pos, exit_pos, ship_yaw) = {
        let ship = &world.starfighters[ship_idx];
        let mut pos = ship.position;
        let right = ship.rotation.right();
        let right_flat = Vec3::new(right.x, 0.0, right.z).normalize_or_zero();
        let mut exit = pos + right_flat * 6.5;

        if let Some(ci) = hangar_cruiser {
            let deck_y =
                world.capital_ships[ci].position.y + world.capital_ships[ci].hangar_deck_local_y;
            pos.y = deck_y + 2.4;
            exit.y = deck_y;
        } else {
            let gy = world.ground_support_y(pos.x, pos.z);
            pos.y = gy + 2.4;
            exit.y = world.ground_support_y(exit.x, exit.z);
        }
        (pos, exit, ship.yaw)
    };

    {
        let ship = &mut world.starfighters[ship_idx];
        ship.pilot = PilotKind::Parked;
        ship.position = park_pos;
        ship.velocity = Vec3::ZERO;
        ship.speed = 0.0;
        ship.throttle = 0.0;
        ship.boosting = false;
        ship.visual_bank = 0.0;
        ship.yaw_rate = 0.0;
        ship.pitch_rate = 0.0;
        ship.muzzle_flash_timer = 0.0;
        ship.reentry_intensity = 0.0;
        ship.pitch = 0.0;
        ship.roll = 0.0;
        ship.rotation = Quat::from_rotation_y(ship_yaw);
        if hangar_cruiser.is_some() {
            ship.repair(120.0);
        }
    }

    {
        let player = world.player_mut();
        player.in_ship_id = None;
        player.position = exit_pos;
        player.velocity = Vec3::ZERO;
        player.yaw = ship_yaw;
        player.legs_yaw = ship_yaw;
        player.pitch = 0.0;
        player.grounded = true;
        player.coyote_timer = 0.12;
        player.jump_buffer = 0.0;
        player.air_time = 0.0;
        player.jet_active = false;
        player.on_cruiser_hangar = hangar_cruiser;
    }

    sounds.push(SoundEvent::ShipBoard);
    true
}

/// Steps continuous space-to-ground starfighter flight physics, weapons, and missile lock.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub fn step_player_starfighter(
    dt: f32,
    world: &mut World,
    ship_id: u32,
    input: &InputState,
    ctrl: FlightControlParams,
    sounds: &mut Vec<SoundEvent>,
    reentry_sound_cooldown: &mut f32,
    fire_bloom: &mut f32,
) -> Option<String> {
    let Some(ship_idx) = world.starfighters.iter().position(|s| s.id == ship_id) else {
        world.player_mut().in_ship_id = None;
        return None;
    };

    if !world.starfighters[ship_idx].alive {
        // Ship destroyed while player piloting -> kill player cleanly
        let player = world.player_mut();
        player.in_ship_id = None;
        player.alive = false;
        player.health = 0.0;
        player.shield = 0.0;
        player.respawn_timer = 3.5;
        return None;
    }

    // Check disembark/landing availability
    let (can_land, hangar_opt) = can_land_and_disembark(world, &world.starfighters[ship_idx]);
    let prompt = if can_land {
        if hangar_opt.is_some() {
            Some("[E] LAND & DISEMBARK (HANGAR)".to_string())
        } else {
            Some("[E] LAND & DISEMBARK".to_string())
        }
    } else {
        None
    };

    if can_land && input.just_pressed(Key::E) {
        disembark_starfighter(world, ship_id, hangar_opt, sounds);
        return None;
    }

    // Repair slowly while hovering/flying inside a friendly Capital Cruiser hangar!
    if let Some(ci) = hangar_opt
        && world.capital_ships[ci].faction == world.starfighters[ship_idx].faction
    {
        world.starfighters[ship_idx].repair(42.0 * dt);
    }

    let ground_y = world.ground_support_y(
        world.starfighters[ship_idx].position.x,
        world.starfighters[ship_idx].position.z,
    );
    let agl = (world.starfighters[ship_idx].position.y - ground_y).max(0.0);
    let near_surface = agl < 35.0 || hangar_opt.is_some();

    // Skill-respecting starfighter aim-assist (friction + gentle magnetism + soft convergence)
    let ship_ref = &world.starfighters[ship_idx];
    let (friction, assist_yaw_rate, assist_pitch_rate, soft_converge_pos) = {
        let pos = ship_ref.position;
        let fwd = ship_ref.rotation.forward();
        let best = locked_target_pos(world, ship_ref.locked_target)
            .and_then(|tp| {
                let d = tp - pos;
                let dist = d.length();
                let a = (d / dist.max(1e-4)).dot(fwd);
                ((20.0..=1100.0).contains(&dist) && a > 0.9936).then_some((tp, a))
            })
            .or_else(|| {
                find_best_aim_target(
                    world,
                    pos,
                    fwd,
                    ship_ref.faction,
                    (20.0, 1100.0),
                    0.9936,
                    false,
                    true,
                    Some(ship_idx),
                )
            });
        if let Some((tpos, align)) = best {
            let soft = (align > 0.9969 && pos.distance(tpos) <= 950.0).then_some(tpos);
            let boost = if ctrl.has_precise_scroll { 1.15 } else { 1.0 };
            let (fr, py, pp) = compute_aim_pull(
                pos,
                tpos,
                ship_ref.yaw,
                ship_ref.pitch,
                align,
                0.9936,
                0.24,
                0.28 * boost,
                ctrl.mouse_delta,
                ctrl.kb_axis,
                input.primary_fire_down(),
                ctrl.invert_pitch,
            );
            (fr, py, pp, soft)
        } else {
            (1.0, 0.0, 0.0, None)
        }
    };

    // Critically damped mouse/trackpad + keyboard steering rates (`Arrows` / `I/J/K/L`)
    let mdx = if ctrl.has_precise_scroll && ctrl.mouse_delta.x.abs() < 0.15 {
        0.0
    } else {
        ctrl.mouse_delta.x
    };
    let mdy = if ctrl.has_precise_scroll && ctrl.mouse_delta.y.abs() < 0.15 {
        0.0
    } else {
        ctrl.mouse_delta.y
    };
    let sens = ctrl.look_sensitivity;
    let pitch_sign = if ctrl.invert_pitch { -1.0 } else { 1.0 };
    let desired_yaw_rate = clamp(
        (-mdx * 0.0024 * sens * friction) / dt - ctrl.kb_axis.x * 1.75 * sens,
        -4.8,
        4.8,
    );
    let desired_pitch_rate = clamp(
        ((-mdy * 0.0024 * sens * friction) / dt + ctrl.kb_axis.y * 1.55 * sens) * pitch_sign,
        -4.2,
        4.2,
    );

    let key_strafe = (if input.is_down(Key::D) { 1.0 } else { 0.0 })
        - (if input.is_down(Key::A) { 1.0 } else { 0.0 });
    let scroll_strafe = clamp(input.scroll_delta_x * 0.35, -1.0, 1.0);
    let strafe_input = clamp(key_strafe + scroll_strafe, -1.0, 1.0);

    let mut fire_lasers = false;
    let mut fire_missile = false;
    let mut locked_target_for_missile: Option<LockTarget> = None;

    {
        let ship = &mut world.starfighters[ship_idx];
        ship.fire_cooldown = (ship.fire_cooldown - dt).max(0.0);
        ship.missile_cooldown = (ship.missile_cooldown - dt).max(0.0);
        ship.hit_flash = (ship.hit_flash - dt).max(0.0);
        ship.muzzle_flash_timer = (ship.muzzle_flash_timer - dt).max(0.0);

        if ship.shield_regen_delay > 0.0 {
            ship.shield_regen_delay -= dt;
        } else if ship.shield < ship.max_shield {
            ship.shield = (ship.shield + 22.0 * dt).min(ship.max_shield);
        }

        // Smooth weapon heat cooling
        let cool_rate = if ship.overheated { 0.36 } else { 0.44 };
        ship.weapon_heat = (ship.weapon_heat - cool_rate * dt).max(0.0);
        if ship.overheated && ship.weapon_heat <= 0.15 {
            ship.overheated = false;
        }

        // Critically damped angular velocity smoothing
        let yaw_resp = if desired_yaw_rate.abs() > 0.02 {
            18.0
        } else {
            12.0
        };
        let pitch_resp = if desired_pitch_rate.abs() > 0.02 {
            18.0
        } else {
            12.0
        };
        ship.yaw_rate = lerp(
            ship.yaw_rate,
            desired_yaw_rate,
            clamp(dt * yaw_resp, 0.0, 1.0),
        );
        ship.pitch_rate = lerp(
            ship.pitch_rate,
            desired_pitch_rate,
            clamp(dt * pitch_resp, 0.0, 1.0),
        );

        // Apply angular rates + subtle aim-assist (clamped pitch prevents gimbal lock)
        ship.yaw += (ship.yaw_rate + assist_yaw_rate) * dt;
        ship.pitch = clamp(
            ship.pitch + (ship.pitch_rate + assist_pitch_rate) * dt,
            -1.36,
            1.36,
        );

        // Low-altitude hover auto-level assist for effortless landing pads & hangar approaches
        let low_hover = (agl < 30.0 || hangar_opt.is_some()) && ship.speed < 48.0;
        if low_hover && desired_pitch_rate.abs() < 0.15 {
            ship.pitch = lerp(ship.pitch, 0.0, clamp(dt * 3.8, 0.0, 1.0));
            ship.pitch_rate = lerp(ship.pitch_rate, 0.0, clamp(dt * 6.0, 0.0, 1.0));
        }

        // Barrel-roll dodge on Space at cruising speed, or vertical VTOL lift near ground/hangar
        let vtol_vertical = if near_surface && ship.speed < 55.0 {
            let up = if input.is_down(Key::Space) { 1.0 } else { 0.0 };
            let down = if input.is_down(Key::Ctrl) || input.is_down(Key::C) {
                1.0
            } else {
                0.0
            };
            up - down
        } else {
            if input.just_pressed(Key::Space) && ship.dodge_roll_timer <= 0.0 && ship.speed >= 55.0
            {
                ship.dodge_roll_timer = 0.65;
                ship.dodge_roll_dir = if strafe_input < -0.1 { -1.0 } else { 1.0 };
            }
            let up = if input.is_down(Key::Space) && ship.position.y > 2600.0 {
                0.65
            } else {
                0.0
            };
            let down = if input.is_down(Key::Ctrl) || input.is_down(Key::C) {
                0.65
            } else {
                0.0
            };
            up - down
        };

        // Throttle (`W`/`S` + precision two-finger trackpad scroll!) & Boost auto-spool (`Shift`)
        if input.scroll_delta.abs() > 1e-4 {
            ship.throttle = clamp(ship.throttle + input.scroll_delta * 0.08, 0.0, 1.0);
        }
        if input.is_down(Key::W) {
            ship.throttle = clamp(ship.throttle + 0.95 * dt, 0.0, 1.0);
        } else if input.is_down(Key::S) {
            ship.throttle = clamp(ship.throttle - 1.15 * dt, 0.0, 1.0);
        } else if !near_surface && ship.throttle < 0.35 && input.scroll_delta.abs() <= 1e-4 {
            // Gentle flight sustain in open air
            ship.throttle = lerp(ship.throttle, 0.35, clamp(dt * 0.6, 0.0, 1.0));
        }

        let wants_boost = input.is_down(Key::Shift) && ship.boost > 0.04;
        if wants_boost {
            // Auto-spool throttle immediately even from hover/parked!
            ship.throttle = clamp(ship.throttle.max(0.75) + 0.85 * dt, 0.75, 1.0);
            ship.boosting = true;
            ship.boost = (ship.boost - 0.082 * dt).max(0.0);
        } else {
            ship.boosting = false;
            ship.boost = (ship.boost + 0.22 * dt).min(1.0);
        }

        // Visual banking roll into turns and strafe + smoothstep-eased 360 deg barrel roll
        let turn_bank = if low_hover && strafe_input.abs() < 0.05 && desired_yaw_rate.abs() < 0.15 {
            0.0
        } else {
            clamp(-ship.yaw_rate * 0.34 - strafe_input * 0.62, -0.92, 0.92)
        };
        let bank_rate = if low_hover { 5.5 } else { 7.0 };
        ship.visual_bank = lerp(ship.visual_bank, turn_bank, clamp(dt * bank_rate, 0.0, 1.0));

        let (extra_roll, dodge_lateral) = if ship.dodge_roll_timer > 0.0 {
            ship.dodge_roll_timer = (ship.dodge_roll_timer - dt).max(0.0);
            let t = clamp(1.0 - (ship.dodge_roll_timer / 0.65), 0.0, 1.0);
            let eased = smoothstep(0.0, 1.0, t);
            (
                eased * TAU * ship.dodge_roll_dir,
                ship.dodge_roll_dir * 72.0 * (t * PI).sin(),
            )
        } else {
            (0.0, 0.0)
        };

        ship.roll = ship.visual_bank + extra_roll;
        ship.rotation = Quat::from_euler_yxz(ship.yaw, ship.pitch, ship.roll);

        let fwd = ship.rotation.forward();
        let right = ship.rotation.right();

        let max_cruise = if ship.position.y > 2600.0 {
            165.0
        } else {
            145.0
        };
        let target_speed = if ship.boosting {
            380.0
        } else {
            ship.throttle * max_cruise
        };

        let accel = if ship.boosting { 5.2 } else { 3.2 };
        ship.speed = lerp(ship.speed, target_speed, clamp(dt * accel, 0.0, 1.0));

        // Combine forward thrust + crisp lateral strafe/bank-slip + VTOL/6DOF vertical lift
        let lateral_speed = if ship.position.y > 2600.0 {
            72.0
        } else if near_surface {
            34.0
        } else {
            46.0
        };
        let vertical_speed = if near_surface { 28.0 } else { 48.0 };

        let desired_vel = fwd * ship.speed
            + right * (strafe_input * lateral_speed + dodge_lateral)
            + Vec3::UP * (vtol_vertical * vertical_speed);

        // Reduced aerodynamic drag in low orbit (>2600m) for crisp space feel
        let blend = if ship.position.y > 2600.0 { 4.2 } else { 6.5 };
        ship.velocity = ship.velocity.lerp(desired_vel, clamp(dt * blend, 0.0, 1.0));
        if low_hover && vtol_vertical.abs() < 0.05 && ship.pitch.abs() < 0.12 {
            ship.velocity.y = lerp(ship.velocity.y, 0.0, clamp(dt * 6.5, 0.0, 1.0));
        }
        ship.position += ship.velocity * dt;

        // World boundary & smooth ground/hangar floor clamping
        ship.position.x = clamp(ship.position.x, -2600.0, 2600.0);
        ship.position.z = clamp(ship.position.z, -2600.0, 2600.0);
        ship.position.y = clamp(ship.position.y, -200.0, ORBIT_CEILING_Y);

        let floor_y = ground_y + 2.4;
        if ship.position.y < floor_y {
            ship.position.y = floor_y;
            if ship.velocity.y < 0.0 {
                ship.velocity.y = 0.0;
            }
            if ship.pitch < 0.0 {
                ship.pitch = lerp(ship.pitch, 0.05, clamp(dt * 8.0, 0.0, 1.0));
            }
        }

        // Atmospheric Re-entry intensity when diving fast (`vy < -85 m/s`) between 1400m..3000m
        let in_reentry_band = ship.position.y >= 1400.0 && ship.position.y <= 3000.0;
        let dive_factor = if in_reentry_band && ship.velocity.y < -85.0 {
            clamp((-ship.velocity.y - 85.0) / 140.0, 0.0, 1.0)
        } else {
            0.0
        };
        ship.reentry_intensity = lerp(
            ship.reentry_intensity,
            dive_factor,
            clamp(dt * 4.5, 0.0, 1.0),
        );

        if ship.reentry_intensity > 0.25 && *reentry_sound_cooldown <= 0.0 {
            sounds.push(SoundEvent::ReentryWhoosh);
            *reentry_sound_cooldown = 1.6;
        }

        // Primary twin converging lasers (LMB or clickless F)
        if input.primary_fire_down() && !ship.overheated && ship.fire_cooldown <= 0.0 {
            fire_lasers = true;
            ship.fire_cooldown = 0.13;
            ship.muzzle_flash_timer = 0.055;
            ship.weapon_heat = (ship.weapon_heat + 0.075).min(1.0);
            if ship.weapon_heat >= 0.99 {
                ship.overheated = true;
            }
        }

        // Secondary lock-on missiles (RMB or clickless Q/G)
        if input.secondary_missile_pressed() && ship.missile_cooldown <= 0.0 {
            fire_missile = true;
            ship.missile_cooldown = 2.4;
            locked_target_for_missile = ship.locked_target;
        }
    }

    // Keep player's position synced to piloted starfighter
    let ship_pos = world.starfighters[ship_idx].position;
    let ship_rot = world.starfighters[ship_idx].rotation;
    let ship_fac = world.starfighters[ship_idx].faction;
    let ship_fwd = ship_rot.forward();
    let ship_right = ship_rot.right();

    world.player_mut().position = ship_pos;
    world.player_mut().velocity = world.starfighters[ship_idx].velocity;

    // Update closest forward enemy target lock
    update_target_lock(dt, world, ship_idx);

    if fire_lasers {
        let convergence_point =
            locked_target_pos(world, world.starfighters[ship_idx].locked_target)
                .or(soft_converge_pos)
                .unwrap_or(ship_pos + ship_fwd * 420.0);
        let color = if ship_fac == Faction::Vanguard {
            [0.24, 0.90, 1.0, 1.0]
        } else {
            [1.0, 0.28, 0.22, 1.0]
        };
        for &wing in &[-3.8f32, 3.8] {
            let muzzle = ship_pos + ship_right * wing + ship_fwd * 5.2;
            let aim_dir = (convergence_point - muzzle).normalize_or_zero();
            world.spawn_projectile(Projectile {
                position: muzzle,
                velocity: aim_dir * 640.0,
                faction: ship_fac,
                kind: ProjectileKind::FighterLaser,
                owner_is_player: true,
                damage: 34.0,
                splash_radius: 2.5,
                ttl: 1.9,
                max_ttl: 1.9,
                scale: Vec3::new(1.0, 1.0, 2.2),
                color,
                homing_target: None,
            });
        }
        *fire_bloom = (*fire_bloom + 0.18).min(1.0);
        sounds.push(SoundEvent::HeavyFire);
    }

    if fire_missile {
        let lock = locked_target_for_missile.or(world.starfighters[ship_idx].locked_target);
        let muzzle = ship_pos + ship_fwd * 5.5 - ship_rot.up() * 1.1;
        world.spawn_projectile(Projectile {
            position: muzzle,
            velocity: ship_fwd * 290.0 + world.starfighters[ship_idx].velocity * 0.35,
            faction: ship_fac,
            kind: ProjectileKind::Missile,
            owner_is_player: true,
            damage: 135.0,
            splash_radius: 16.0,
            ttl: 4.5,
            max_ttl: 4.5,
            scale: Vec3::new(1.35, 1.35, 2.6),
            color: [1.0, 0.76, 0.22, 1.0],
            homing_target: lock,
        });
        sounds.push(SoundEvent::MissileLaunch);
    }

    prompt
}

/// Shared enemy-cone target finder used by infantry aim-assist, bolt magnetism, and starfighter assist.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(crate) fn find_best_aim_target(
    world: &World,
    origin: Vec3,
    aim: Vec3,
    faction: Faction,
    dist_range: (f32, f32),
    min_align: f32,
    include_infantry: bool,
    include_subsystems: bool,
    skip_ship_idx: Option<usize>,
) -> Option<(Vec3, f32)> {
    let mut best: Option<(Vec3, f32)> = None;
    let mut consider = |tpos: Vec3| {
        let delta = tpos - origin;
        let dist = delta.length();
        if dist < dist_range.0 || dist > dist_range.1 {
            return;
        }
        let align = (delta / dist).dot(aim);
        if align > min_align && best.is_none_or(|(_, ba)| align > ba) {
            best = Some((tpos, align));
        }
    };

    if include_infantry {
        for t in &world.troopers {
            if t.alive && !t.is_player && t.in_ship_id.is_none() && t.faction != faction {
                consider(t.position + Vec3::new(0.0, 1.14, 0.0));
            }
        }
    }
    for tank in &world.hover_tanks {
        if tank.alive && tank.faction != faction {
            consider(tank.position + Vec3::new(0.0, 1.45, 0.0));
        }
    }
    for (i, ship) in world.starfighters.iter().enumerate() {
        if Some(i) == skip_ship_idx
            || !ship.alive
            || ship.faction == faction
            || ship.faction == Faction::Neutral
        {
            continue;
        }
        if include_infantry && ship.position.y >= 320.0 {
            continue;
        }
        consider(ship.position);
    }
    if include_subsystems {
        for cruiser in &world.capital_ships {
            if cruiser.faction == faction {
                continue;
            }
            for (si, sub) in cruiser.subsystems.iter().enumerate() {
                if !sub.destroyed {
                    consider(cruiser.subsystem_world_pos(si));
                }
            }
        }
    }
    best
}

/// Shared two-layer aim-assist response: pointer friction slowdown + bounded angular magnetism
/// that yields immediately when the player flicks away.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(crate) fn compute_aim_pull(
    origin: Vec3,
    target_pos: Vec3,
    cur_yaw: f32,
    cur_pitch: f32,
    align: f32,
    min_align: f32,
    max_friction: f32,
    max_rate: f32,
    mouse_delta: Vec2,
    kb_axis: Vec2,
    firing: bool,
    invert_pitch: bool,
) -> (f32, f32, f32) {
    let strength = clamp((align - min_align) / (1.0 - min_align), 0.0, 1.0);
    let friction = 1.0 - max_friction * strength;
    if !(mouse_delta.length_sq() > 0.01 || kb_axis.length_sq() > 0.01 || firing) {
        return (friction, 0.0, 0.0);
    }

    let to_dir = (target_pos - origin).normalize_or_zero();
    let target_yaw = (-to_dir.x).atan2(-to_dir.z);
    let target_pitch = clamp(to_dir.y.asin(), -1.30, 1.30);
    let mut dyaw = target_yaw - cur_yaw;
    while dyaw > PI {
        dyaw -= TAU;
    }
    while dyaw < -PI {
        dyaw += TAU;
    }
    let dpitch = target_pitch - cur_pitch;

    let user_yaw = -mouse_delta.x - kb_axis.x * 12.0;
    let pitch_sign = if invert_pitch { -1.0 } else { 1.0 };
    let user_pitch = (-mouse_delta.y + kb_axis.y * 12.0) * pitch_sign;
    let pull_yaw = if user_yaw * dyaw < -1.5 {
        0.0
    } else {
        clamp(dyaw * 2.9, -max_rate, max_rate) * strength
    };
    let pull_pitch = if user_pitch * dpitch < -1.5 {
        0.0
    } else {
        clamp(dpitch * 2.9, -max_rate, max_rate) * strength
    };
    (friction, pull_yaw, pull_pitch)
}

fn update_target_lock(dt: f32, world: &mut World, ship_idx: usize) {
    let pos = world.starfighters[ship_idx].position;
    let fwd = world.starfighters[ship_idx].rotation.forward();
    let fac = world.starfighters[ship_idx].faction;

    let mut best: Option<(LockTarget, f32)> = None;

    // 1. Enemy airborne starfighters
    for (i, other) in world.starfighters.iter().enumerate() {
        if i == ship_idx
            || !other.alive
            || other.faction == fac
            || other.faction == Faction::Neutral
        {
            continue;
        }
        let to = other.position - pos;
        let dist = to.length();
        if !(20.0..=1600.0).contains(&dist) {
            continue;
        }
        let align = fwd.dot(to / dist);
        if align > 0.78 {
            let score = align * 2.0 - dist * 0.0006;
            if best.is_none_or(|(_, bs)| score > bs) {
                best = Some((LockTarget::Starfighter(other.id), score));
            }
        }
    }

    // 2. Enemy Capital Ship living subsystems
    for (ci, ship) in world.capital_ships.iter().enumerate() {
        if ship.faction == fac {
            continue;
        }
        for (si, sub) in ship.subsystems.iter().enumerate() {
            if sub.destroyed {
                continue;
            }
            let spos = ship.subsystem_world_pos(si);
            let to = spos - pos;
            let dist = to.length();
            if !(35.0..=1900.0).contains(&dist) {
                continue;
            }
            let align = fwd.dot(to / dist);
            if align > 0.80 {
                let score = align * 2.1 - dist * 0.0005;
                if best.is_none_or(|(_, bs)| score > bs) {
                    best = Some((LockTarget::CruiserSubsystem(ci, si), score));
                }
            }
        }
    }

    // 3. Enemy Hover Tanks
    for tank in &world.hover_tanks {
        if !tank.alive || tank.faction == fac {
            continue;
        }
        let to = tank.position - pos;
        let dist = to.length();
        if !(25.0..=1200.0).contains(&dist) {
            continue;
        }
        let align = fwd.dot(to / dist);
        if align > 0.82 {
            let score = align * 1.9 - dist * 0.0007;
            if best.is_none_or(|(_, bs)| score > bs) {
                best = Some((LockTarget::HoverTank(tank.id), score));
            }
        }
    }

    let ship = &mut world.starfighters[ship_idx];
    if let Some((target, _)) = best {
        if ship.locked_target == Some(target) {
            ship.missile_lock = (ship.missile_lock + dt * 1.25).min(1.0);
        } else {
            ship.locked_target = Some(target);
            ship.missile_lock = 0.22;
        }
    } else {
        ship.locked_target = None;
        ship.missile_lock = (ship.missile_lock - dt * 1.8).max(0.0);
    }
}

pub fn locked_target_pos(world: &World, target: Option<LockTarget>) -> Option<Vec3> {
    let target = target?;
    match target {
        LockTarget::Starfighter(id) => world
            .fighter_by_id(id)
            .filter(|s| s.alive)
            .map(|s| s.position),
        LockTarget::CruiserSubsystem(ci, si) => world.capital_ships.get(ci).and_then(|c| {
            c.subsystems
                .get(si)
                .filter(|s| !s.destroyed)
                .map(|_| c.subsystem_world_pos(si))
        }),
        LockTarget::HoverTank(id) => world
            .hover_tanks
            .iter()
            .find(|t| t.id == id && t.alive)
            .map(|t| t.position + Vec3::new(0.0, 1.5, 0.0)),
    }
}

pub fn locked_target_pos_vel(world: &World, target: Option<LockTarget>) -> Option<(Vec3, Vec3)> {
    let target = target?;
    match target {
        LockTarget::Starfighter(id) => world
            .fighter_by_id(id)
            .filter(|s| s.alive)
            .map(|s| (s.position, s.velocity)),
        LockTarget::CruiserSubsystem(ci, si) => world.capital_ships.get(ci).and_then(|c| {
            c.subsystems
                .get(si)
                .filter(|s| !s.destroyed)
                .map(|_| (c.subsystem_world_pos(si), Vec3::ZERO))
        }),
        LockTarget::HoverTank(id) => world
            .hover_tanks
            .iter()
            .find(|t| t.id == id && t.alive)
            .map(|t| (t.position + Vec3::new(0.0, 1.5, 0.0), t.velocity)),
    }
}

/// Computes normalized `[0..1]` target box and predictive lead pip screen positions.
pub fn compute_target_screen_pips(
    world: &World,
    ship: &Starfighter,
    view_proj: &Mat4,
) -> (Option<Vec2>, Option<Vec2>) {
    let Some((t_pos, t_vel)) = locked_target_pos_vel(world, ship.locked_target) else {
        return (None, None);
    };
    let t_screen = world_to_screen(view_proj, t_pos, 1.0, 1.0).map(|v| Vec2::new(v.x, v.y));
    let dist = ship.position.distance(t_pos);
    let flight_t = clamp(dist / 640.0, 0.02, 1.6);
    let lead_pos = t_pos + (t_vel - ship.velocity * 0.25) * flight_t;
    let lead_screen = world_to_screen(view_proj, lead_pos, 1.0, 1.0).map(|v| Vec2::new(v.x, v.y));
    (t_screen, lead_screen)
}

pub const fn subsystem_target_name(faction: Faction, kind: SubsystemKind) -> &'static str {
    match (faction, kind) {
        (Faction::Dominion, SubsystemKind::ShieldGenerator) => "IDS SOVEREIGN SHIELD GEN",
        (Faction::Dominion, SubsystemKind::Bridge) => "IDS SOVEREIGN BRIDGE",
        (Faction::Dominion, SubsystemKind::Engines) => "IDS SOVEREIGN ENGINES",
        (Faction::Dominion, SubsystemKind::Turrets) => "IDS SOVEREIGN TURRETS",
        (Faction::Vanguard, SubsystemKind::ShieldGenerator) => "VCS RESOLUTE SHIELD GEN",
        (Faction::Vanguard, SubsystemKind::Bridge) => "VCS RESOLUTE BRIDGE",
        (Faction::Vanguard, SubsystemKind::Engines) => "VCS RESOLUTE ENGINES",
        (Faction::Vanguard, SubsystemKind::Turrets) => "VCS RESOLUTE TURRETS",
        (Faction::Neutral, _) => kind.label(),
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub fn build_target_info(
    origin_pos: Vec3,
    origin_vel: Vec3,
    target_pos: Vec3,
    target_vel: Vec3,
    name: &'static str,
    faction: Faction,
    health: f32,
    max_health: f32,
    shield: f32,
    max_shield: f32,
    is_subsystem: bool,
) -> TargetInfoHud {
    let delta = target_pos - origin_pos;
    let dist = delta.length();
    let dir = if dist > 1e-4 {
        delta / dist
    } else {
        Vec3::NEG_Z
    };
    TargetInfoHud {
        name,
        faction,
        health_frac: clamp(health / max_health.max(1.0), 0.0, 1.0),
        shield_frac: clamp(shield / max_shield.max(1.0), 0.0, 1.0),
        distance_m: dist,
        closing_speed: (origin_vel - target_vel).dot(dir),
        is_subsystem,
    }
}

/// Builds live target telemetry (`TargetInfoHud`) for a starfighter's currently locked target.
pub fn compute_locked_target_info(world: &World, ship: &Starfighter) -> Option<TargetInfoHud> {
    let target = ship.locked_target?;
    match target {
        LockTarget::Starfighter(id) => {
            let other = world.fighter_by_id(id).filter(|s| s.alive)?;
            let name = match other.faction {
                Faction::Dominion => "DOMINION INTERCEPTOR",
                Faction::Vanguard => "VANGUARD STARFIGHTER",
                Faction::Neutral => "STARFIGHTER",
            };
            Some(build_target_info(
                ship.position,
                ship.velocity,
                other.position,
                other.velocity,
                name,
                other.faction,
                other.health,
                other.max_health,
                other.shield,
                other.max_shield,
                false,
            ))
        }
        LockTarget::CruiserSubsystem(ci, si) => {
            let cruiser = world.capital_ships.get(ci)?;
            let sub = cruiser.subsystems.get(si).filter(|s| !s.destroyed)?;
            Some(build_target_info(
                ship.position,
                ship.velocity,
                cruiser.subsystem_world_pos(si),
                Vec3::ZERO,
                subsystem_target_name(cruiser.faction, sub.kind),
                cruiser.faction,
                sub.health,
                sub.max_health,
                cruiser.shield,
                cruiser.max_shield,
                true,
            ))
        }
        LockTarget::HoverTank(id) => {
            let tank = world.hover_tanks.iter().find(|t| t.id == id && t.alive)?;
            let name = match tank.faction {
                Faction::Dominion => "DOMINION HOVER TANK",
                Faction::Vanguard => "VANGUARD HOVER TANK",
                Faction::Neutral => "HOVER TANK",
            };
            Some(build_target_info(
                ship.position,
                ship.velocity,
                tank.position + Vec3::new(0.0, 1.5, 0.0),
                tank.velocity,
                name,
                tank.faction,
                tank.health,
                tank.max_health,
                tank.shield,
                tank.max_shield,
                false,
            ))
        }
    }
}
