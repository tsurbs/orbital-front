use crate::math::{Mat4, PI, Quat, TAU, Vec2, Vec3, clamp, lerp, smoothstep, world_to_screen};
use crate::platform::gamepad::GamepadButton;
use crate::terrain_math::ORBIT_CEILING_Y;
use crate::types::{AudioCue, Faction, InputState, Key, SoundEvent, SubsystemKind, TargetInfoHud};
use crate::world::{
    BoardingCandidate, BoardingKind, LockTarget, PilotKind, Projectile, ProjectileKind,
    Starfighter, World,
};

/// Compact damped scalar interpolation (fits in 4 float regs, avoids inline clamp+lerp bloat).
#[inline(never)]
pub(crate) fn damp(cur: f32, target: f32, rate: f32, dt: f32) -> f32 {
    lerp(cur, target, clamp(dt * rate, 0.0, 1.0))
}

/// Compact damped `Vec3` interpolation.
#[inline(never)]
pub(crate) fn damp_vec3(cur: Vec3, target: Vec3, rate: f32, dt: f32) -> Vec3 {
    cur.lerp(target, clamp(dt * rate, 0.0, 1.0))
}

/// Pre-processed trackpad/mouse/keyboard flight control inputs passed from `Simulation`.
#[derive(Debug, Clone, Copy)]
pub struct FlightControlParams {
    pub mouse_delta: Vec2,
    pub kb_axis: Vec2,
    pub look_sensitivity: f32,
    pub invert_pitch: bool,
    pub has_precise_scroll: bool,
    pub engineer_pilot: bool,
}

/// Boards a resolved starfighter candidate (`E`): parked friendly/neutral, empty enemy hijack,
/// nearby allied AI takeover, or empty friendly pad/hangar remote transfer.
#[inline(never)]
pub fn try_board_starfighter(
    world: &mut World,
    candidate: BoardingCandidate,
    sounds: &mut Vec<AudioCue>,
) -> bool {
    let player = world.player();
    if !player.alive || player.in_vehicle() {
        return false;
    }
    let p_fac = player.faction;
    let Some(ship) = world.starfighters.get(candidate.ship_idx) else {
        return false;
    };
    // Hard invariant: never board a dead ship or an occupied enemy AI ship!
    if !ship.alive || (ship.pilot == PilotKind::Ai && ship.faction != p_fac) {
        return false;
    }

    let ship_id = ship.id;
    let ship_pos = ship.position;
    let preserve_flight = matches!(
        candidate.kind,
        BoardingKind::CommandAlliedAi | BoardingKind::TransferAlliedAi
    );
    let sync_vel = {
        let ship = &mut world.starfighters[candidate.ship_idx];
        ship.pilot = PilotKind::Player;
        ship.faction = p_fac;
        ship.yaw_rate = 0.0;
        ship.pitch_rate = 0.0;
        ship.dodge_roll_timer = 0.0;
        ship.muzzle_flash_timer = 0.0;
        let fwd = ship.rotation.forward();
        ship.yaw = (-fwd.x).atan2(-fwd.z);
        ship.pitch = clamp(fwd.y.asin(), -1.25, 1.25);
        if preserve_flight {
            ship.throttle = clamp(ship.speed / 145.0, 0.25, 1.0);
            ship.roll = ship.visual_bank;
            ship.boost = ship.boost.max(0.5);
            ship.velocity
        } else {
            ship.throttle = 0.0;
            ship.speed = 0.0;
            ship.velocity = Vec3::ZERO;
            ship.boost = 1.0;
            ship.reentry_intensity = 0.0;
            ship.visual_bank = 0.0;
            ship.roll = 0.0;
            Vec3::ZERO
        }
    };
    {
        let player = world.player_mut();
        player.in_ship_id = Some(ship_id);
        player.position = ship_pos;
        player.velocity = sync_vel;
        player.on_cruiser_hangar = None;
        player.cloak_timer = 0.0;
    }
    AudioCue::push_ui(sounds, SoundEvent::ShipBoard);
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
    sounds: &mut Vec<AudioCue>,
) -> bool {
    let Some(ship_idx) = world.starfighters.iter().position(|s| s.id == ship_id) else {
        return false;
    };

    let (park_pos, ship_yaw, right_flat, fwd_flat) = {
        let ship = &world.starfighters[ship_idx];
        let mut pos = ship.position;
        let right = ship.rotation.right();
        let fwd = ship.rotation.forward();
        let right_flat = Vec3::new(right.x, 0.0, right.z).normalize_or_zero();
        let fwd_flat = Vec3::new(fwd.x, 0.0, fwd.z).normalize_or_zero();

        if let Some(ci) = hangar_cruiser {
            let cruiser = &world.capital_ships[ci];
            let mut local = cruiser.world_to_local(pos);
            local.x = clamp(local.x, -34.0, 34.0);
            local.z = clamp(local.z, -14.0, 56.0);
            local.y = cruiser.hangar_deck_local_y + 2.4;
            pos = cruiser.local_to_world(local);
        } else {
            let gy = world.ground_support_y(pos.x, pos.z);
            pos.y = gy + 2.4;
        }
        (pos, ship.yaw, right_flat, fwd_flat)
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

    // Find a guaranteed non-penetrating exit spot outside the parked hull, walls, and cliffs
    let exit_pos = crate::physics::find_safe_disembark_pos(
        world,
        park_pos,
        right_flat,
        fwd_flat,
        6.8,
        hangar_cruiser,
    );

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

    AudioCue::push_ui(sounds, SoundEvent::ShipBoard);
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
    sounds: &mut Vec<AudioCue>,
    reentry_sound_cooldown: &mut f32,
    fire_bloom: &mut f32,
) -> Option<String> {
    let Some(ship_idx) = world.starfighters.iter().position(|s| s.id == ship_id) else {
        world.player_mut().in_ship_id = None;
        return None;
    };

    if !world.starfighters[ship_idx].alive {
        // Ship destroyed while player piloting -> kill player cleanly & return ship to its respawn pool
        let s = &mut world.starfighters[ship_idx];
        s.pilot = if s.home_pad.is_some() || s.home_cruiser.is_some() || s.home_indoor_bay.is_some()
        {
            PilotKind::Parked
        } else {
            PilotKind::Ai
        };
        let player = world.player_mut();
        player.in_ship_id = None;
        player.alive = false;
        player.health = 0.0;
        player.shield = 0.0;
        player.respawn_timer = 3.5;
        return None;
    }

    // Check disembark/landing availability
    let (can_land, hangar_opt, indoor_bay_opt, ground_y) = {
        let ship = &world.starfighters[ship_idx];
        let (land, hangar) = can_land_and_disembark(world, ship);
        let ibay = world.arch.indoor_hangar_containing(ship.position);
        let gy = world.ground_support_y(ship.position.x, ship.position.z);
        (land, hangar, ibay, gy)
    };
    let prompt = can_land.then(|| {
        if hangar_opt.is_some() || indoor_bay_opt.is_some() {
            "[E] LAND & DISEMBARK (HANGAR)".to_string()
        } else {
            "[E] LAND & DISEMBARK".to_string()
        }
    });

    if can_land && input.interact_pressed() {
        disembark_starfighter(world, ship_id, hangar_opt, sounds);
        return None;
    }

    // Repair slowly while hovering/flying inside a friendly Capital Cruiser or Indoor Base hangar!
    let in_friendly_indoor = indoor_bay_opt
        .and_then(|bi| world.arch.hangar_bays[bi])
        .is_some_and(|b| b.faction == world.starfighters[ship_idx].faction);
    if in_friendly_indoor
        || (hangar_opt.is_some_and(|ci| {
            world.capital_ships[ci].faction == world.starfighters[ship_idx].faction
        }))
    {
        world.starfighters[ship_idx].repair(42.0 * dt);
    }
    // Classic Battlefront II Engineer Pilot perk: passive starfighter auto-repair (+10 HP/s hull)
    if ctrl.engineer_pilot {
        let s = &mut world.starfighters[ship_idx];
        s.health = (s.health + 10.0 * dt).min(s.max_health);
        s.shield = (s.shield + 6.0 * dt).min(s.max_shield);
    }

    let (agl, ship_pos_pre, ship_fwd_pre, ship_yaw_pre, ship_pitch_pre, ship_fac, ship_lock_pre) = {
        let s = &world.starfighters[ship_idx];
        (
            (s.position.y - ground_y).max(0.0),
            s.position,
            s.rotation.forward(),
            s.yaw,
            s.pitch,
            s.faction,
            s.locked_target,
        )
    };
    let near_surface = agl < 35.0 || hangar_opt.is_some();

    // Skill-respecting starfighter aim-assist (friction + gentle magnetism + soft convergence)
    let gp_look = input.gamepad.look_stick;
    let boost_k = if ctrl.has_precise_scroll || input.using_gamepad {
        1.15
    } else {
        1.0
    };
    let pref = locked_target_pos(world, ship_lock_pre);
    let (friction, assist_yaw_rate, assist_pitch_rate, best_target) = evaluate_aim_assist(
        world,
        &AimAssistQuery {
            origin: ship_pos_pre,
            aim: ship_fwd_pre,
            cur_yp: Vec2::new(ship_yaw_pre, ship_pitch_pre),
            faction: ship_fac,
            ship_idx: Some(ship_idx),
            preferred: pref,
            mouse_delta: ctrl.mouse_delta,
            kb_axis: ctrl.kb_axis + gp_look,
            firing: input.primary_fire_down(),
            invert_pitch: ctrl.invert_pitch,
            boost_k,
        },
    );
    let soft_converge_pos = best_target
        .filter(|&(tp, align)| align > 0.9969 && ship_pos_pre.distance(tp) <= 950.0)
        .map(|(tp, _)| tp);

    // Critically damped mouse/trackpad + keyboard + Xbox right-stick steering rates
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
        (-mdx * 0.0024 * sens * friction) / dt
            - ctrl.kb_axis.x * 1.75 * sens
            - gp_look.x * 2.15 * sens * friction,
        -4.8,
        4.8,
    );
    let desired_pitch_rate = clamp(
        ((-mdy * 0.0024 * sens * friction) / dt
            + ctrl.kb_axis.y * 1.55 * sens
            + gp_look.y * 1.85 * sens * friction)
            * pitch_sign,
        -4.2,
        4.2,
    );

    let key_strafe = (if input.is_down(Key::D) { 1.0 } else { 0.0 })
        - (if input.is_down(Key::A) { 1.0 } else { 0.0 });
    let scroll_strafe = clamp(input.scroll_delta_x * 0.35, -1.0, 1.0);
    let strafe_input = clamp(
        key_strafe + scroll_strafe + input.gamepad.move_stick.x,
        -1.0,
        1.0,
    );

    let mut fire_lasers = false;
    let mut fire_missile = false;
    let mut locked_target_for_missile: Option<LockTarget> = None;

    let (pre_pos, post_vel, post_rot) = {
        let ship = &mut world.starfighters[ship_idx];
        ship.fire_cooldown = (ship.fire_cooldown - dt).max(0.0);
        ship.missile_cooldown = (ship.missile_cooldown - dt).max(0.0);
        ship.hit_flash = (ship.hit_flash - dt).max(0.0);
        ship.scrape_cooldown = (ship.scrape_cooldown - dt).max(0.0);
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
        ship.yaw_rate = damp(ship.yaw_rate, desired_yaw_rate, yaw_resp, dt);
        ship.pitch_rate = damp(ship.pitch_rate, desired_pitch_rate, pitch_resp, dt);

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
            ship.pitch = damp(ship.pitch, 0.0, 3.8, dt);
            ship.pitch_rate = damp(ship.pitch_rate, 0.0, 6.0, dt);
        }

        // Barrel-roll dodge on Space/LB/B at cruising speed, or vertical VTOL lift near ground/hangar
        let gp_vtol_up = input.gamepad.down(GamepadButton::A);
        let gp_vtol_down = input.gamepad.down(GamepadButton::B);
        let gp_roll_l = input.gamepad.pressed(GamepadButton::Lb);
        let gp_roll_r = input.gamepad.pressed(GamepadButton::B);
        let vtol_vertical = if near_surface && ship.speed < 55.0 {
            let up = if input.is_down(Key::Space) || gp_vtol_up {
                1.0
            } else {
                0.0
            };
            let down = if input.is_down(Key::Ctrl) || input.is_down(Key::C) || gp_vtol_down {
                1.0
            } else {
                0.0
            };
            up - down
        } else {
            if (input.just_pressed(Key::Space) || gp_roll_l || gp_roll_r)
                && ship.dodge_roll_timer <= 0.0
                && ship.speed >= 55.0
            {
                ship.dodge_roll_timer = 0.65;
                ship.dodge_roll_dir = if gp_roll_l {
                    -1.0
                } else if gp_roll_r {
                    1.0
                } else if strafe_input < -0.1 {
                    -1.0
                } else {
                    1.0
                };
            }
            let up = if (input.is_down(Key::Space) || gp_vtol_up) && ship.position.y > 2600.0 {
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

        // Throttle (`W`/`S` + two-finger trackpad scroll + Xbox Left Stick Y) & Boost (`Shift`/`LT`/`L3`)
        if input.scroll_delta.abs() > 1e-4 {
            ship.throttle = clamp(ship.throttle + input.scroll_delta * 0.08, 0.0, 1.0);
        }
        let gp_ly = input.gamepad.move_stick.y;
        if input.is_down(Key::W) {
            ship.throttle = clamp(ship.throttle + 0.95 * dt, 0.0, 1.0);
        } else if input.is_down(Key::S) {
            ship.throttle = clamp(ship.throttle - 1.15 * dt, 0.0, 1.0);
        } else if gp_ly > 0.01 {
            ship.throttle = clamp(ship.throttle + gp_ly * 0.95 * dt, 0.0, 1.0);
        } else if gp_ly < -0.01 {
            ship.throttle = clamp(ship.throttle + gp_ly * 1.15 * dt, 0.0, 1.0);
        } else if !near_surface && ship.throttle < 0.35 && input.scroll_delta.abs() <= 1e-4 {
            // Gentle flight sustain in open air
            ship.throttle = damp(ship.throttle, 0.35, 0.6, dt);
        }

        let wants_boost = (input.is_down(Key::Shift)
            || input.gamepad.down(GamepadButton::Lt)
            || input.gamepad.down(GamepadButton::L3))
            && ship.boost > 0.04;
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
        ship.visual_bank = damp(ship.visual_bank, turn_bank, bank_rate, dt);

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
        ship.speed = damp(ship.speed, target_speed, accel, dt);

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
        ship.velocity = damp_vec3(ship.velocity, desired_vel, blend, dt);
        if low_hover && vtol_vertical.abs() < 0.05 && ship.pitch.abs() < 0.12 {
            ship.velocity.y = damp(ship.velocity.y, 0.0, 6.5, dt);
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
            ship.missile_cooldown = 3.0;
            locked_target_for_missile = ship.locked_target;
        }
        (ship.position, ship.velocity, ship.rotation)
    };

    // Unified CCD + swept-sphere collision against terrain, buildings, structures, cruisers,
    // asteroids, tanks, and other starfighters (keeping the Cruiser Hangar bay cleanly flyable!)
    let mv = crate::physics::move_and_slide_starfighter(
        world,
        ship_idx,
        pre_pos,
        post_vel,
        post_rot,
        dt,
        2600.0,
        ORBIT_CEILING_Y,
    );

    {
        let ship = &mut world.starfighters[ship_idx];
        ship.position = mv.position;
        ship.velocity = mv.velocity;
        if mv.hit_wall {
            ship.speed = mv.velocity.length().min(ship.speed);
            if mv.impact_normal.y > 0.45 && ship.pitch < 0.0 {
                ship.pitch = damp(ship.pitch, 0.05, 8.0, dt);
            }
            let dmg = crate::physics::starfighter_impact_damage(mv.max_impact_speed);
            if dmg > 0.0 && ship.scrape_cooldown <= 0.0 {
                let (shield_hit, _) = ship.take_damage(dmg);
                ship.scrape_cooldown = 0.35;
                AudioCue::push_ui(
                    sounds,
                    if shield_hit {
                        SoundEvent::ShieldHit
                    } else {
                        SoundEvent::Explosion
                    },
                );
            }
        }

        // Atmospheric Re-entry intensity when diving fast (`vy < -85 m/s`) between 1400m..3000m
        let in_reentry_band = ship.position.y >= 1400.0 && ship.position.y <= 3000.0;
        let dive_factor = if in_reentry_band && ship.velocity.y < -85.0 {
            clamp((-ship.velocity.y - 85.0) / 140.0, 0.0, 1.0)
        } else {
            0.0
        };
        ship.reentry_intensity = damp(ship.reentry_intensity, dive_factor, 4.5, dt);

        if ship.reentry_intensity > 0.25 && *reentry_sound_cooldown <= 0.0 {
            AudioCue::push_ui(sounds, SoundEvent::ReentryWhoosh);
            *reentry_sound_cooldown = 1.6;
        }
    }

    // Keep player's position synced to piloted starfighter
    let (ship_pos, ship_vel, ship_rot, ship_fac) = {
        let s = &world.starfighters[ship_idx];
        (s.position, s.velocity, s.rotation, s.faction)
    };
    let ship_fwd = ship_rot.forward();
    let ship_right = ship_rot.right();

    {
        let p = world.player_mut();
        p.position = ship_pos;
        p.velocity = ship_vel;
    }

    // Update closest forward enemy target lock (or cycle/snap lock on Xbox `Y` button!)
    update_target_lock(dt, world, ship_idx, input.target_lock_pressed());

    let updated_lock = world.starfighters[ship_idx].locked_target;
    if fire_lasers {
        let convergence_point = locked_target_pos(world, updated_lock)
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
            spawn_ship_proj(
                world,
                muzzle,
                aim_dir * 640.0,
                ship_fac,
                false,
                &color,
                None,
            );
        }
        *fire_bloom = (*fire_bloom + 0.18).min(1.0);
        AudioCue::push_ui(sounds, SoundEvent::HeavyFire);
    }

    if fire_missile {
        let lock = locked_target_for_missile.or(updated_lock);
        let muzzle = ship_pos + ship_fwd * 5.5 - ship_rot.up() * 1.1;
        spawn_ship_proj(
            world,
            muzzle,
            ship_fwd * 290.0 + ship_vel * 0.35,
            ship_fac,
            true,
            &[1.0, 0.76, 0.22, 1.0],
            lock,
        );
        AudioCue::push_ui(sounds, SoundEvent::MissileLaunch);
    }

    prompt
}

#[inline(never)]
fn spawn_ship_proj(
    world: &mut World,
    position: Vec3,
    velocity: Vec3,
    faction: Faction,
    is_missile: bool,
    color: &[f32; 4],
    homing_target: Option<LockTarget>,
) {
    let (kind, damage, splash_radius, ttl, scale) = if is_missile {
        (
            ProjectileKind::Missile,
            180.0,
            16.0,
            4.5,
            Vec3::new(1.35, 1.35, 2.6),
        )
    } else {
        (
            ProjectileKind::FighterLaser,
            34.0,
            2.5,
            1.9,
            Vec3::new(1.0, 1.0, 2.2),
        )
    };
    world.spawn_projectile(Projectile {
        position,
        origin: position,
        velocity,
        faction,
        kind,
        owner_is_player: true,
        damage,
        splash_radius,
        ttl,
        max_ttl: ttl,
        scale,
        color: *color,
        homing_target,
    });
}

/// Shared enemy target scanner used by starfighter missile lock, starfighter aim-assist,
/// and infantry aim-assist/bolt magnetism — zero duplicated entity loops.
#[inline(never)]
fn scan_hostile_target(
    world: &World,
    origin: Vec3,
    aim: Vec3,
    fac: Faction,
    ship_idx: Option<usize>,
    min_align: f32,
    for_lock: bool,
) -> Option<(Vec3, f32, Option<LockTarget>)> {
    let is_ship = ship_idx.is_some();
    let mut best: Option<(Vec3, f32, f32, Option<LockTarget>)> = None;
    let mut consider = |tpos: Vec3, min_d: f32, max_d: f32, w: f32, lock: Option<LockTarget>| {
        let to = tpos - origin;
        let dist = to.length();
        if dist < min_d || dist > max_d {
            return;
        }
        let align = aim.dot(to / dist);
        if align <= min_align {
            return;
        }
        let score = if for_lock {
            align * w - dist * 0.0006
        } else {
            align
        };
        if best.is_none_or(|(_, _, bs, _)| score > bs) {
            best = Some((tpos, align, score, lock));
        }
    };

    if !is_ship {
        for t in &world.troopers {
            if t.alive
                && !t.is_player
                && !t.in_vehicle()
                && t.faction != fac
                && !t.is_hidden_from_at(t.position.distance(origin))
            {
                consider(
                    t.position + Vec3::new(0.0, 1.14, 0.0),
                    2.0,
                    160.0,
                    2.0,
                    None,
                );
            }
        }
    }
    for (i, other) in world.starfighters.iter().enumerate() {
        if Some(i) == ship_idx
            || !other.alive
            || other.faction == fac
            || other.faction == Faction::Neutral
            || (!is_ship && other.position.y >= 320.0)
        {
            continue;
        }
        let max_d = if for_lock {
            1600.0
        } else if is_ship {
            1100.0
        } else {
            160.0
        };
        consider(
            other.position,
            if is_ship { 20.0 } else { 2.0 },
            max_d,
            2.0,
            Some(LockTarget::Starfighter(other.id)),
        );
    }
    if is_ship {
        for (ci, ship) in world.capital_ships.iter().enumerate() {
            if ship.faction == fac {
                continue;
            }
            for (si, sub) in ship.subsystems.iter().enumerate() {
                if !sub.destroyed {
                    consider(
                        ship.subsystem_world_pos(si),
                        35.0,
                        if for_lock { 1900.0 } else { 1100.0 },
                        2.1,
                        Some(LockTarget::CruiserSubsystem(ci, si)),
                    );
                }
            }
        }
    }
    for tank in &world.hover_tanks {
        if tank.alive && tank.faction != fac {
            consider(
                tank.position + Vec3::new(0.0, 1.5, 0.0),
                if is_ship { 25.0 } else { 2.0 },
                if for_lock {
                    1200.0
                } else if is_ship {
                    1100.0
                } else {
                    160.0
                },
                1.9,
                Some(LockTarget::HoverTank(tank.id)),
            );
        }
    }
    best.map(|(p, a, _, l)| (p, a, l))
}

pub(crate) struct AimAssistQuery {
    pub origin: Vec3,
    pub aim: Vec3,
    pub cur_yp: Vec2,
    pub faction: Faction,
    pub ship_idx: Option<usize>,
    pub preferred: Option<Vec3>,
    pub mouse_delta: Vec2,
    pub kb_axis: Vec2,
    pub firing: bool,
    pub invert_pitch: bool,
    pub boost_k: f32,
}

/// Shared two-layer aim-assist (friction + bounded rotational pull) backed by `scan_hostile_target`.
#[inline(never)]
pub(crate) fn evaluate_aim_assist(
    world: &World,
    q: &AimAssistQuery,
) -> (f32, f32, f32, Option<(Vec3, f32)>) {
    let (min_align, max_fr, max_rate) = if q.ship_idx.is_some() {
        (0.9936, 0.24, 0.28 * q.boost_k)
    } else {
        (0.9954, 0.28, 0.35 * q.boost_k)
    };
    let best = q
        .preferred
        .and_then(|tp| {
            let d = tp - q.origin;
            let dist = d.length();
            let a = (d / dist.max(1e-4)).dot(q.aim);
            ((20.0..=1100.0).contains(&dist) && a > min_align).then_some((tp, a))
        })
        .or_else(|| {
            scan_hostile_target(
                world, q.origin, q.aim, q.faction, q.ship_idx, min_align, false,
            )
            .map(|(p, a, _)| (p, a))
        });

    let Some((tpos, align)) = best else {
        return (1.0, 0.0, 0.0, None);
    };

    let strength = clamp((align - min_align) / (1.0 - min_align), 0.0, 1.0);
    let friction = 1.0 - max_fr * strength;
    if !(q.mouse_delta.length_sq() > 0.01 || q.kb_axis.length_sq() > 0.01 || q.firing) {
        return (friction, 0.0, 0.0, best);
    }

    let to_dir = (tpos - q.origin).normalize_or_zero();
    let mut dyaw = (-to_dir.x).atan2(-to_dir.z) - q.cur_yp.x;
    while dyaw > PI {
        dyaw -= TAU;
    }
    while dyaw < -PI {
        dyaw += TAU;
    }
    let dpitch = clamp(to_dir.y.asin(), -1.30, 1.30) - q.cur_yp.y;

    let user_yaw = -q.mouse_delta.x - q.kb_axis.x * 12.0;
    let user_pitch =
        (-q.mouse_delta.y + q.kb_axis.y * 12.0) * if q.invert_pitch { -1.0 } else { 1.0 };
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
    (friction, pull_yaw, pull_pitch, best)
}

fn update_target_lock(dt: f32, world: &mut World, ship_idx: usize, snap_lock: bool) {
    let (pos, fwd, fac) = {
        let s = &world.starfighters[ship_idx];
        (s.position, s.rotation.forward(), s.faction)
    };
    let min_align = if snap_lock { 0.55 } else { 0.78 };
    let found = scan_hostile_target(world, pos, fwd, fac, Some(ship_idx), min_align, true)
        .and_then(|(_, _, l)| l);
    let ship = &mut world.starfighters[ship_idx];
    if let Some(target) = found {
        let lock_duration = match target {
            LockTarget::CruiserSubsystem(_, _) => 0.65,
            _ => 0.85,
        };
        if ship.locked_target == Some(target) {
            ship.missile_lock = (ship.missile_lock + dt / lock_duration).min(1.0);
        } else {
            ship.locked_target = Some(target);
            ship.missile_lock = if snap_lock {
                0.55
            } else {
                (dt / lock_duration).min(1.0)
            };
        }
    } else if !snap_lock {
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

pub const fn vehicle_target_name(is_ship: bool, faction: Faction) -> &'static str {
    const NAMES: [[&str; 3]; 2] = [
        ["VANGUARD HOVER TANK", "DOMINION HOVER TANK", "HOVER TANK"],
        [
            "VANGUARD STARFIGHTER",
            "DOMINION INTERCEPTOR",
            "STARFIGHTER",
        ],
    ];
    NAMES[is_ship as usize][faction as usize]
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub fn build_target_info(
    origin_pos: &Vec3,
    origin_vel: &Vec3,
    target_pos: &Vec3,
    target_vel: &Vec3,
    name: &'static str,
    faction: Faction,
    hp_sh: &[f32; 4],
    is_subsystem: bool,
) -> TargetInfoHud {
    let delta = *target_pos - *origin_pos;
    let dist = delta.length();
    let dir = if dist > 1e-4 {
        delta / dist
    } else {
        Vec3::NEG_Z
    };
    TargetInfoHud {
        name,
        faction,
        health_frac: clamp(hp_sh[0] / hp_sh[1].max(1.0), 0.0, 1.0),
        shield_frac: clamp(hp_sh[2] / hp_sh[3].max(1.0), 0.0, 1.0),
        distance_m: dist,
        closing_speed: (*origin_vel - *target_vel).dot(dir),
        is_subsystem,
    }
}

/// Builds live target telemetry (`TargetInfoHud`) for a starfighter's currently locked target.
pub fn compute_locked_target_info(world: &World, ship: &Starfighter) -> Option<TargetInfoHud> {
    let target = ship.locked_target?;
    match target {
        LockTarget::Starfighter(id) => {
            let other = world.fighter_by_id(id).filter(|s| s.alive)?;
            Some(build_target_info(
                &ship.position,
                &ship.velocity,
                &other.position,
                &other.velocity,
                vehicle_target_name(true, other.faction),
                other.faction,
                &[
                    other.health,
                    other.max_health,
                    other.shield,
                    other.max_shield,
                ],
                false,
            ))
        }
        LockTarget::CruiserSubsystem(ci, si) => {
            let cruiser = world.capital_ships.get(ci)?;
            let sub = cruiser.subsystems.get(si).filter(|s| !s.destroyed)?;
            let spos = cruiser.subsystem_world_pos(si);
            Some(build_target_info(
                &ship.position,
                &ship.velocity,
                &spos,
                &Vec3::ZERO,
                subsystem_target_name(cruiser.faction, sub.kind),
                cruiser.faction,
                &[
                    sub.health,
                    sub.max_health,
                    cruiser.shield,
                    cruiser.max_shield,
                ],
                true,
            ))
        }
        LockTarget::HoverTank(id) => {
            let tank = world.hover_tanks.iter().find(|t| t.id == id && t.alive)?;
            let tpos = tank.position + Vec3::new(0.0, 1.5, 0.0);
            Some(build_target_info(
                &ship.position,
                &ship.velocity,
                &tpos,
                &tank.velocity,
                vehicle_target_name(false, tank.faction),
                tank.faction,
                &[tank.health, tank.max_health, tank.shield, tank.max_shield],
                false,
            ))
        }
    }
}
