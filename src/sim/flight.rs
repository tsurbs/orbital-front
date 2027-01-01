use super::aim_assist::{AimAssistRemotes, VehicleAssistParams, step_starfighter_aim_assist};
use crate::controls::{ControlBindings, GameAction, KeyOrMouse};
use crate::math::{
    Mat4, PI, Quat, QuatExt, TAU, Vec2, Vec3, clamp, lerp, smoothstep, world_to_screen,
};
use crate::platform::gamepad::GamepadButton;
use crate::platform::{HapticCue, PendingHaptics};
use crate::terrain_math::ORBIT_CEILING_Y;
use crate::types::{
    AudioCue, DeathAttribution, Faction, InputState, Key, SoundEvent, SubsystemKind, TargetInfoHud,
};
use crate::world::{
    BoardingCandidate, BoardingKind, LockTarget, PilotKind, Projectile, ProjectileKind,
    ProjectileSource, Starfighter, World,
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
    pub controls: ControlBindings,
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
        ship.locked_target = None;
        ship.missile_lock = 0.0;
        ship.lock_lost_timer = 0.0;
        ship.lock_tone_played = false;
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
        ship.locked_target = None;
        ship.missile_lock = 0.0;
        ship.lock_lost_timer = 0.0;
        ship.lock_tone_played = false;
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

/// If the player's currently piloted Starfighter has been destroyed, returns it cleanly to its
/// respawn pool and kills the player into Respawn (preserving existing killer attribution or
/// defaulting to `FLIGHT HAZARD / TERRAIN IMPACT`). Returns `true` if handled.
#[inline(never)]
pub fn handle_destroyed_player_starfighter(
    world: &mut World,
    death_info: &mut DeathAttribution,
) -> bool {
    let Some(ship_id) = world.player().in_ship_id else {
        return false;
    };
    let ship_idx = world.starfighters.iter().position(|s| s.id == ship_id);
    let alive = ship_idx.is_some_and(|i| world.starfighters[i].alive);
    if alive {
        return false;
    }
    if let Some(i) = ship_idx {
        let s = &mut world.starfighters[i];
        s.pilot = if s.home_pad.is_some() || s.home_cruiser.is_some() || s.home_indoor_bay.is_some()
        {
            PilotKind::Parked
        } else {
            PilotKind::Ai
        };
    }
    if !death_info.active {
        *death_info = DeathAttribution::new(
            "FLIGHT HAZARD",
            "TERRAIN IMPACT",
            Faction::Neutral,
            false,
            false,
        );
    }
    let player = world.player_mut();
    player.in_ship_id = None;
    player.alive = false;
    player.health = 0.0;
    player.shield = 0.0;
    player.respawn_timer = 3.5;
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
    remotes: AimAssistRemotes<'_>,
    sounds: &mut Vec<AudioCue>,
    reentry_sound_cooldown: &mut f32,
    fire_bloom: &mut f32,
    pending_haptic: &mut PendingHaptics,
    death_info: &mut DeathAttribution,
) -> Option<String> {
    if handle_destroyed_player_starfighter(world, death_info) {
        return None;
    }
    let Some(ship_idx) = world.starfighters.iter().position(|s| s.id == ship_id) else {
        world.player_mut().in_ship_id = None;
        return None;
    };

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

    if can_land && ctrl.controls.action_pressed(GameAction::Interact, input) {
        if disembark_starfighter(world, ship_id, hangar_opt, sounds) {
            pending_haptic.push(HapticCue::VehicleBoard);
        }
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

    let agl = (world.starfighters[ship_idx].position.y - ground_y).max(0.0);
    let near_surface = agl < 35.0 || hangar_opt.is_some();

    // Crisp flight steering with gentle controller/touch aim assist (zeroed on Mouse & KB, PRD 060).
    let gp_move = ctrl.controls.move_stick(input);
    let gp_look = ctrl.controls.look_stick(input);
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

    let key_strafe = (if input.is_down(Key::D) { 1.0 } else { 0.0 })
        - (if input.is_down(Key::A) { 1.0 } else { 0.0 });
    let scroll_strafe = clamp(input.scroll_delta_x * 0.35, -1.0, 1.0);
    let strafe_input = clamp(key_strafe + scroll_strafe + gp_move.x, -1.0, 1.0);
    let wants_fire = ctrl.controls.action_down(GameAction::Fire, input);

    let assist = {
        let ship = &world.starfighters[ship_idx];
        let aim_dir = Quat::from_euler_yxz(ship.yaw, ship.pitch, 0.0).forward();
        let move_mag = Vec2::new(strafe_input, gp_move.y).length();
        let look_mag = gp_look.length().max(Vec2::new(mdx, mdy).length() / 12.0);
        step_starfighter_aim_assist(
            world,
            remotes,
            ship_id,
            VehicleAssistParams {
                dt,
                eligible: input.aim_assist_eligible(),
                level: ctrl.controls.aim_assist,
                origin: ship.position,
                aim_dir,
                cur_yaw: ship.yaw,
                cur_pitch: ship.pitch,
                faction: ship.faction,
                is_firing: wants_fire,
                move_mag,
                look_mag,
            },
        )
    };

    let sens = ctrl.look_sensitivity;
    let pitch_sign = if ctrl.invert_pitch { -1.0 } else { 1.0 };
    let desired_yaw_rate = clamp(
        (-mdx * 0.0024 * sens * assist.slowdown) / dt
            - ctrl.kb_axis.x * 1.75 * sens
            - gp_look.x * 2.15 * sens * assist.slowdown
            + assist.yaw_delta / dt.max(1e-4),
        -4.8,
        4.8,
    );
    let desired_pitch_rate = clamp(
        ((-mdy * 0.0024 * sens * assist.slowdown) / dt
            + ctrl.kb_axis.y * 1.55 * sens
            + gp_look.y * 1.85 * sens * assist.slowdown)
            * pitch_sign
            + assist.pitch_delta / dt.max(1e-4),
        -4.2,
        4.2,
    );

    let mut fire_lasers = false;
    let mut fire_missile = false;
    let mut did_barrel_roll = false;
    let mut is_boosting = false;
    let stats = super::vehicle_specs::effective_fighter_stats(
        world.starfighters[ship_idx].class,
        world.starfighters[ship_idx].chassis_faction,
    );
    let desired_yaw_rate = clamp(desired_yaw_rate * stats.turn_mul, -5.8, 5.8);
    let desired_pitch_rate = clamp(desired_pitch_rate * stats.turn_mul, -5.2, 5.2);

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
            ship.shield = (ship.shield + stats.shield_regen_rate * dt).min(ship.max_shield);
        }

        // Smooth weapon heat cooling
        let cool_rate = if ship.overheated { 0.36 } else { 0.44 };
        ship.weapon_heat = (ship.weapon_heat - cool_rate * dt).max(0.0);
        if ship.overheated && ship.weapon_heat <= 0.15 {
            ship.overheated = false;
        }

        // Critically damped angular velocity smoothing scaled by class & faction turn doctrine
        let yaw_resp = if desired_yaw_rate.abs() > 0.02 {
            18.0
        } else {
            12.0
        } * stats.turn_mul;
        let pitch_resp = if desired_pitch_rate.abs() > 0.02 {
            18.0
        } else {
            12.0
        } * stats.turn_mul;
        ship.yaw_rate = damp(ship.yaw_rate, desired_yaw_rate, yaw_resp, dt);
        ship.pitch_rate = damp(ship.pitch_rate, desired_pitch_rate, pitch_resp, dt);

        // Apply angular rates cleanly (clamped pitch prevents gimbal lock)
        ship.yaw += ship.yaw_rate * dt;
        ship.pitch = clamp(ship.pitch + ship.pitch_rate * dt, -1.36, 1.36);

        // Low-altitude hover auto-level assist for effortless landing pads & hangar approaches
        let low_hover = (agl < 30.0 || hangar_opt.is_some()) && ship.speed < 48.0;
        if low_hover && desired_pitch_rate.abs() < 0.15 {
            ship.pitch = damp(ship.pitch, 0.0, 3.8, dt);
            ship.pitch_rate = damp(ship.pitch_rate, 0.0, 6.0, dt);
        }

        // Barrel-roll dodge on JumpJet/DodgeRoll/LB at cruising speed, or vertical VTOL lift near ground/hangar
        let vtol_up_down = ctrl.controls.action_down(GameAction::JumpJet, input);
        let ctrl_vtol_down =
            !ctrl.controls.kbm_uses(KeyOrMouse::Key(Key::Ctrl)) && input.is_down(Key::Ctrl);
        let vtol_dn_down =
            ctrl.controls.action_down(GameAction::DodgeRoll, input) || ctrl_vtol_down;
        let gp_roll_l = !ctrl.controls.gamepad_uses(GamepadButton::Lb)
            && input.gamepad.pressed(GamepadButton::Lb);
        let roll_trigger = ctrl.controls.action_pressed(GameAction::JumpJet, input)
            || ctrl.controls.action_pressed(GameAction::DodgeRoll, input)
            || gp_roll_l;
        let vtol_vertical = if near_surface && ship.speed < 55.0 {
            let up = if vtol_up_down { 1.0 } else { 0.0 };
            let down = if vtol_dn_down { 1.0 } else { 0.0 };
            up - down
        } else {
            if roll_trigger && ship.dodge_roll_timer <= 0.0 && ship.speed >= 55.0 {
                ship.dodge_roll_timer = 0.65;
                did_barrel_roll = true;
                ship.dodge_roll_dir = if gp_roll_l {
                    -1.0
                } else if ctrl.controls.gamepad_pressed(GameAction::DodgeRoll, input) {
                    1.0
                } else if strafe_input < -0.1 {
                    -1.0
                } else {
                    1.0
                };
            }
            let up = if vtol_up_down && ship.position.y > 2600.0 {
                0.65
            } else {
                0.0
            };
            let down = if vtol_dn_down { 0.65 } else { 0.0 };
            up - down
        };

        // Throttle (`W`/`S` + two-finger trackpad scroll + Xbox Left Stick Y) & Boost (`Sprint`/`ZoomAds` LT)
        if input.scroll_delta.abs() > 1e-4 {
            ship.throttle = clamp(ship.throttle + input.scroll_delta * 0.08, 0.0, 1.0);
        }
        let gp_ly = gp_move.y;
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

        let wants_boost = (ctrl.controls.action_down(GameAction::Sprint, input)
            || ctrl.controls.gamepad_down(GameAction::ZoomAds, input))
            && ship.boost > 0.04;
        if wants_boost {
            // Auto-spool throttle immediately even from hover/parked!
            ship.throttle = clamp(ship.throttle.max(0.75) + 0.85 * dt, 0.75, 1.0);
            ship.boosting = true;
            is_boosting = true;
            ship.boost = (ship.boost - 0.082 * stats.boost_drain_mul * dt).max(0.0);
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
        } * stats.speed_mul;
        let target_speed = if ship.boosting {
            380.0 * stats.speed_mul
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
            + Vec3::Y * (vtol_vertical * vertical_speed);

        // Reduced aerodynamic drag in low orbit (>2600m) for crisp space feel
        let blend = if ship.position.y > 2600.0 { 4.2 } else { 6.5 };
        ship.velocity = damp_vec3(ship.velocity, desired_vel, blend, dt);
        if low_hover && vtol_vertical.abs() < 0.05 && ship.pitch.abs() < 0.12 {
            ship.velocity.y = damp(ship.velocity.y, 0.0, 6.5, dt);
        }

        // Primary twin converging lasers (mapped Fire + trackpad F fallback) scaled by class & faction doctrine
        if ctrl.controls.action_down(GameAction::Fire, input)
            && !ship.overheated
            && ship.fire_cooldown <= 0.0
        {
            fire_lasers = true;
            ship.fire_cooldown = stats.laser_cd;
            ship.muzzle_flash_timer = 0.055;
            ship.weapon_heat = (ship.weapon_heat + stats.laser_heat).min(1.0);
            if ship.weapon_heat >= 0.99 {
                ship.overheated = true;
                pending_haptic.push(HapticCue::WeaponOverheat);
            }
        }

        // Secondary ordnance (mapped Secondary or default RMB): Concussion Missile or Twin Proton Torpedo Salvo!
        let rmb_missile = ctrl.controls.kbm_binding(GameAction::ZoomAds) == KeyOrMouse::MouseRight
            && input.mouse_right_pressed;
        if (ctrl.controls.action_pressed(GameAction::Secondary, input) || rmb_missile)
            && ship.missile_cooldown <= 0.0
        {
            fire_missile = true;
            ship.missile_cooldown = stats.ordnance_cd;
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

    let mut crash_pos: Option<Vec3> = None;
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
                let prev_shield = ship.shield;
                let (shield_hit, killed) = ship.take_damage(dmg);
                ship.scrape_cooldown = 0.35;
                if prev_shield > 0.0 && ship.shield <= 0.0 {
                    pending_haptic.push(HapticCue::ShieldBreak);
                } else if dmg >= 24.0 {
                    pending_haptic.push(HapticCue::HeavyDamage);
                } else {
                    pending_haptic.push_rumble_only(HapticCue::LightDamage);
                }
                AudioCue::push_ui(
                    sounds,
                    if shield_hit && !killed {
                        SoundEvent::ShieldHit
                    } else {
                        SoundEvent::Explosion
                    },
                );
                if killed {
                    crash_pos = Some(ship.position);
                }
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

        if ship.reentry_intensity > 0.25 {
            pending_haptic.push_rumble_only(HapticCue::AfterburnerPulse);
            if *reentry_sound_cooldown <= 0.0 {
                AudioCue::push_ui(sounds, SoundEvent::ReentryWhoosh);
                *reentry_sound_cooldown = 1.6;
            }
        }
    }
    if did_barrel_roll {
        pending_haptic.push_rumble_only(HapticCue::DashBurst);
    } else if is_boosting {
        pending_haptic.push_rumble_only(HapticCue::AfterburnerPulse);
    }

    if let Some(cpos) = crash_pos {
        const CRASH_ORANGE: [f32; 4] = [1.0, 0.52, 0.14, 1.0];
        world.spawn_explosion(cpos, 18.0, CRASH_ORANGE, 0.95);
        *death_info = DeathAttribution::new(
            "FLIGHT HAZARD",
            "TERRAIN IMPACT",
            Faction::Neutral,
            false,
            false,
        );
        handle_destroyed_player_starfighter(world, death_info);
        return None;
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

    // Update explicit manual [X] / Xbox [Y] target lock & calibrated lock-on progression (PRD 032 + PRD 034)
    let mut lock_state = {
        let s = &world.starfighters[ship_idx];
        TargetLockState {
            target: s.locked_target,
            progress: s.missile_lock,
            lost_timer: s.lock_lost_timer,
            lock_tone_played: s.lock_tone_played,
        }
    };
    if step_manual_target_lock(
        dt,
        world,
        ship_pos,
        ship_fwd,
        ship_fac,
        LockMode::Starfighter { ship_idx },
        ctrl.controls.action_pressed(GameAction::TargetLock, input),
        &mut lock_state,
        sounds,
    ) {
        pending_haptic.push(HapticCue::TargetLock);
    }
    {
        let s = &mut world.starfighters[ship_idx];
        s.locked_target = lock_state.target;
        s.missile_lock = lock_state.progress;
        s.lock_lost_timer = lock_state.lost_timer;
        s.lock_tone_played = lock_state.lock_tone_played;
    }

    if fire_lasers {
        // Wing lasers converge strictly along the player's actual boresight ray (zero off-axis snap!).
        let converge_dist = locked_target_pos(world, lock_state.target)
            .map_or(420.0, |tp| clamp(ship_pos.distance(tp), 60.0, 1400.0));
        let convergence_point = ship_pos + ship_fwd * converge_dist;
        let color = if ship_fac == Faction::Vanguard {
            [0.24, 0.90, 1.0, 1.0]
        } else {
            [1.0, 0.28, 0.22, 1.0]
        };
        let wing_x = 3.8 * stats.hull_scale[0];
        for &wing in &[-wing_x, wing_x] {
            let muzzle = ship_pos + ship_right * wing + ship_fwd * 5.2;
            let aim_dir = (convergence_point - muzzle).normalize_or_zero();
            spawn_ship_proj(
                world,
                muzzle,
                aim_dir * stats.laser_speed,
                ship_fac,
                ProjectileKind::FighterLaser,
                stats.laser_dmg,
                2.5,
                1.9,
                Vec3::new(1.0, 1.0, 2.2),
                &color,
                None,
            );
        }
        *fire_bloom = (*fire_bloom + 0.18).min(1.0);
        AudioCue::push_ui(sounds, SoundEvent::HeavyFire);
        pending_haptic.push_rumble_only(HapticCue::VehicleFire);
    }

    if fire_missile {
        // Strictly require full lock (`lock_progress >= 1.0`) for homing; otherwise fire dumb-fire!
        let lock = if lock_state.is_locked() {
            lock_state.target
        } else {
            None
        };
        if stats.ordnance_is_torpedo {
            // Bomber Twin Proton Torpedo Salvo (2.0x anti-armor vs cruiser subsystems, turrets & tanks!)
            let pod_x = 3.55 * stats.hull_scale[0];
            for &side in &[-pod_x, pod_x] {
                let muzzle = ship_pos + ship_right * side + ship_fwd * 3.8 - ship_rot.up() * 0.95;
                let dir = if let Some(tp) = locked_target_pos(world, lock) {
                    (tp - muzzle).normalize_or_zero()
                } else {
                    ship_fwd
                };
                spawn_ship_proj(
                    world,
                    muzzle,
                    dir * stats.ordnance_speed + ship_vel * 0.30,
                    ship_fac,
                    ProjectileKind::ProtonTorpedo,
                    stats.ordnance_dmg,
                    stats.ordnance_splash,
                    6.0,
                    Vec3::new(1.25, 1.25, 2.80),
                    &[1.0, 0.58, 0.14, 1.0],
                    lock,
                );
            }
        } else {
            let muzzle = ship_pos + ship_fwd * 5.5 - ship_rot.up() * 1.1;
            spawn_ship_proj(
                world,
                muzzle,
                ship_fwd * stats.ordnance_speed + ship_vel * 0.35,
                ship_fac,
                ProjectileKind::Missile,
                stats.ordnance_dmg,
                stats.ordnance_splash,
                4.5,
                Vec3::new(1.35, 1.35, 2.6),
                &[1.0, 0.76, 0.22, 1.0],
                lock,
            );
        }
        AudioCue::push_ui(sounds, SoundEvent::MissileLaunch);
        pending_haptic.push_dual(HapticCue::HeavyShot, HapticCue::OrdnanceLaunch);
    }

    prompt
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn spawn_ship_proj(
    world: &mut World,
    position: Vec3,
    velocity: Vec3,
    faction: Faction,
    kind: ProjectileKind,
    damage: f32,
    splash_radius: f32,
    ttl: f32,
    scale: Vec3,
    color: &[f32; 4],
    homing_target: Option<LockTarget>,
) {
    world.spawn_projectile(Projectile {
        position,
        origin: position,
        velocity,
        faction,
        kind,
        owner_is_player: true,
        source: ProjectileSource::SelfPlayer,
        damage,
        splash_radius,
        ttl,
        max_ttl: ttl,
        scale,
        color: *color,
        homing_target,
    });
}

/// Explicit manual `[X]` target lock state shared across Starfighters, Hover Tanks, and Infantry.
#[derive(Debug, Clone, Copy, Default)]
pub struct TargetLockState {
    pub target: Option<LockTarget>,
    pub progress: f32,
    pub lost_timer: f32,
    pub lock_tone_played: bool,
}

impl TargetLockState {
    #[inline]
    pub fn clear(&mut self) {
        self.target = None;
        self.progress = 0.0;
        self.lost_timer = 0.0;
        self.lock_tone_played = false;
    }

    #[inline]
    pub fn is_locked(&self) -> bool {
        self.target.is_some() && self.progress >= 1.0
    }
}

/// Active unit targeting profile for `[X]` manual designation, acquisition cone, range, and LOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockMode {
    Starfighter { ship_idx: usize },
    HoverTank { tank_idx: usize },
    Infantry { cruiser_idx: Option<usize> },
}

impl LockMode {
    /// Returns `(designate_cos, acquire_cos, drop_cos, max_range, check_los)`.
    #[inline]
    const fn params(self) -> (f32, f32, f32, f32, bool) {
        match self {
            // Starfighter: 20 deg designate, 18 deg acquire, 48 deg drop, 1600 m range
            Self::Starfighter { .. } => (0.9397, 0.9511, 0.6691, 1600.0, false),
            // Hover Tank: 16 deg designate, 15 deg acquire, 55 deg drop, 520 m range, LOS
            Self::HoverTank { .. } => (0.9613, 0.9659, 0.5736, 520.0, true),
            // Infantry: 14 deg designate, 15 deg acquire, 55 deg drop, 360 m range, LOS
            Self::Infantry { .. } => (0.9703, 0.9659, 0.5736, 360.0, true),
        }
    }
}

#[inline(never)]
fn lock_target_los(world: &World, origin: Vec3, t_pos: Vec3, target: LockTarget) -> bool {
    if let LockTarget::CruiserInternalSubsystem(ci, _) = target {
        let Some(ship) = world.capital_ships.get(ci) else {
            return false;
        };
        let delta = t_pos - origin;
        let dist = delta.length();
        if dist < 1e-3 {
            return true;
        }
        let dir = delta / dist;
        return crate::physics::raycast_cruiser_interior(
            ship,
            origin,
            dir,
            (dist - 0.1).max(0.0),
            0.0,
            false,
        )
        .is_none();
    }
    world.has_line_of_sight(origin, t_pos)
}

#[inline(never)]
fn resolve_lock_target(
    world: &World,
    target: LockTarget,
    hostile: Option<(Faction, Vec3)>,
) -> Option<(Vec3, Vec3)> {
    let ok_fac = |f: Faction| hostile.is_none_or(|(pf, _)| f != pf && f != Faction::Neutral);
    match target {
        LockTarget::Starfighter(id) => world
            .fighter_by_id(id)
            .filter(|s| s.alive && ok_fac(s.faction))
            .map(|s| (s.position, s.velocity)),
        LockTarget::HoverTank(id) => world
            .hover_tanks
            .iter()
            .find(|t| t.id == id && t.alive && ok_fac(t.faction))
            .map(|t| (t.position + Vec3::new(0.0, 1.5, 0.0), t.velocity)),
        LockTarget::Trooper(id) => world
            .troopers
            .iter()
            .find(|t| {
                t.id == id
                    && t.alive
                    && !t.is_player
                    && !t.in_vehicle()
                    && ok_fac(t.faction)
                    && hostile.is_none_or(|(_, o)| !t.is_hidden_from_at(t.position.distance(o)))
            })
            .map(|t| (t.position + Vec3::new(0.0, 1.15, 0.0), t.velocity)),
        LockTarget::CruiserSubsystem(ci, si) => world.capital_ships.get(ci).and_then(|c| {
            (hostile.is_none_or(|(pf, _)| c.faction != pf)
                && c.subsystems.get(si).is_some_and(|s| !s.destroyed))
            .then(|| (c.subsystem_world_pos(si), Vec3::ZERO))
        }),
        LockTarget::CruiserInternalSubsystem(ci, si) => world.capital_ships.get(ci).and_then(|c| {
            (hostile.is_none_or(|(pf, _)| c.faction != pf)
                && c.subsystems.get(si).is_some_and(|s| !s.destroyed))
            .then(|| (c.internal_subsystem_world_pos_idx(si), Vec3::ZERO))
        }),
        LockTarget::CruiserTurret(ci, ti) => world.capital_ships.get(ci).and_then(|c| {
            (hostile.is_none_or(|(pf, _)| c.faction != pf)
                && c.turrets.get(ti).is_some_and(|t| !t.destroyed))
            .then(|| {
                (
                    c.turret_world_pos(ti) + c.turret_world_normal(ti) * 1.6,
                    Vec3::ZERO,
                )
            })
        }),
        LockTarget::CruiserHull(ci) => world
            .capital_ships
            .get(ci)
            .filter(|c| c.hull > 0.0 && hostile.is_none_or(|(pf, _)| c.faction != pf))
            .map(|c| (c.position, Vec3::ZERO)),
    }
}

#[inline(never)]
fn handle_manual_lock_press(
    world: &World,
    origin: Vec3,
    aim: Vec3,
    fac: Faction,
    mode: LockMode,
    state: &mut TargetLockState,
    sounds: &mut Vec<AudioCue>,
) -> bool {
    let (designate_cos, _, _, max_range, check_los) = mode.params();
    let mut cands = [(0.0f32, 0.0f32, LockTarget::CruiserHull(0)); 48];
    let mut count = 0usize;

    let mut push_cand = |tpos: Vec3, min_d: f32, target: LockTarget| {
        let delta = tpos - origin;
        let dist = delta.length();
        if dist < min_d || dist > max_range {
            return;
        }
        let align = (delta / dist).dot(aim);
        if align < designate_cos {
            return;
        }
        if check_los && !lock_target_los(world, origin, tpos, target) {
            return;
        }
        if count < cands.len() {
            cands[count] = (align, dist, target);
            count += 1;
        } else {
            // Evict weakest-aligned entry if full
            let mut worst = 0usize;
            for i in 1..cands.len() {
                if cands[i].0 < cands[worst].0 {
                    worst = i;
                }
            }
            if align > cands[worst].0 {
                cands[worst] = (align, dist, target);
            }
        }
    };

    let (is_fighter, skip_ship, skip_tank, cruiser_idx, sf_min, tk_min, tr_min) = match mode {
        LockMode::Starfighter { ship_idx } => (true, Some(ship_idx), None, None, 15.0, 15.0, 0.0),
        LockMode::HoverTank { tank_idx } => (false, None, Some(tank_idx), None, 8.0, 4.0, 2.0),
        LockMode::Infantry { cruiser_idx } => (false, None, None, cruiser_idx, 6.0, 2.5, 1.5),
    };

    for (i, other) in world.starfighters.iter().enumerate() {
        if skip_ship != Some(i)
            && other.alive
            && other.faction != fac
            && other.faction != Faction::Neutral
            && (is_fighter || other.position.y <= 520.0)
        {
            push_cand(other.position, sf_min, LockTarget::Starfighter(other.id));
        }
    }
    for (i, tank) in world.hover_tanks.iter().enumerate() {
        if skip_tank != Some(i)
            && tank.alive
            && tank.faction != fac
            && tank.faction != Faction::Neutral
        {
            push_cand(
                tank.position + Vec3::new(0.0, 1.5, 0.0),
                tk_min,
                LockTarget::HoverTank(tank.id),
            );
        }
    }
    if !is_fighter {
        for t in &world.troopers {
            if t.alive
                && !t.is_player
                && !t.in_vehicle()
                && t.faction != fac
                && t.faction != Faction::Neutral
                && !t.is_hidden_from_at(t.position.distance(origin))
            {
                push_cand(
                    t.position + Vec3::new(0.0, 1.15, 0.0),
                    tr_min,
                    LockTarget::Trooper(t.id),
                );
            }
        }
    }
    if is_fighter || matches!(mode, LockMode::Infantry { .. }) {
        for (ci, ship) in world.capital_ships.iter().enumerate() {
            if ship.faction == fac {
                continue;
            }
            let internal = !is_fighter && cruiser_idx == Some(ci);
            for (si, sub) in ship.subsystems.iter().enumerate() {
                if sub.destroyed {
                    continue;
                }
                if internal {
                    push_cand(
                        ship.internal_subsystem_world_pos_idx(si),
                        2.0,
                        LockTarget::CruiserInternalSubsystem(ci, si),
                    );
                } else {
                    push_cand(
                        ship.subsystem_world_pos(si),
                        if is_fighter { 25.0 } else { 10.0 },
                        LockTarget::CruiserSubsystem(ci, si),
                    );
                }
            }
            if is_fighter {
                for (ti, turret) in ship.turrets.iter().enumerate() {
                    if !turret.destroyed {
                        push_cand(
                            ship.turret_world_pos(ti) + ship.turret_world_normal(ti) * 1.6,
                            15.0,
                            LockTarget::CruiserTurret(ci, ti),
                        );
                    }
                }
                if ship.hull > 0.0 {
                    push_cand(ship.position, 35.0, LockTarget::CruiserHull(ci));
                }
            }
        }
    }

    // In-place insertion sort: highest alignment (closest to crosshair) first; ties broken by distance
    for i in 1..count {
        let key = cands[i];
        let mut j = i;
        while j > 0
            && (cands[j - 1].0 < key.0
                || ((cands[j - 1].0 - key.0).abs() < 1e-5 && cands[j - 1].1 > key.1))
        {
            cands[j] = cands[j - 1];
            j -= 1;
        }
        cands[j] = key;
    }

    if count == 0 {
        if state.target.is_some() {
            state.clear();
            AudioCue::push_ui_pitched(sounds, SoundEvent::CaptureTick, 0.72);
        }
        return false;
    }

    let next_target = match state.target {
        None => Some(cands[0].2),
        Some(cur) => {
            if let Some(pos) = cands[..count].iter().position(|c| c.2 == cur) {
                if count == 1 {
                    None
                } else {
                    Some(cands[(pos + 1) % count].2)
                }
            } else {
                Some(cands[0].2)
            }
        }
    };

    if let Some(tgt) = next_target {
        state.target = Some(tgt);
        state.progress = 0.0;
        state.lost_timer = 0.0;
        state.lock_tone_played = false;
        AudioCue::push_ui_pitched(sounds, SoundEvent::CaptureTick, 1.18);
        true
    } else {
        state.clear();
        AudioCue::push_ui_pitched(sounds, SoundEvent::CaptureTick, 0.72);
        false
    }
}

/// Steps explicit manual `[X]` target lock designation, cycling, auto-drop, and calibrated progression.
/// Returns `true` when a hostile target was newly designated via `[X]` or reached full lock-on.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub fn step_manual_target_lock(
    dt: f32,
    world: &World,
    origin: Vec3,
    aim: Vec3,
    fac: Faction,
    mode: LockMode,
    press_x: bool,
    state: &mut TargetLockState,
    sounds: &mut Vec<AudioCue>,
) -> bool {
    let mut lock_event = false;
    if press_x {
        lock_event = handle_manual_lock_press(world, origin, aim, fac, mode, state, sounds);
    }

    let Some(target) = state.target else {
        state.progress = 0.0;
        state.lost_timer = 0.0;
        state.lock_tone_played = false;
        return lock_event;
    };

    let Some((t_pos, _)) = resolve_lock_target(world, target, Some((fac, origin))) else {
        state.clear();
        return lock_event;
    };

    let (_, acquire_cos, drop_cos, max_range, check_los) = mode.params();
    let delta = t_pos - origin;
    let dist = delta.length();
    if dist > max_range {
        state.clear();
        return lock_event;
    }

    let align = if dist > 1e-4 {
        (delta / dist).dot(aim)
    } else {
        1.0
    };
    let has_los = !check_los || lock_target_los(world, origin, t_pos, target);

    if align < drop_cos || !has_los {
        state.lost_timer += dt;
        if state.lost_timer > 1.8 {
            state.clear();
            return lock_event;
        }
    } else {
        state.lost_timer = 0.0;
    }

    if align >= acquire_cos && has_los {
        let prev = state.progress;
        state.progress = (state.progress + 1.35 * dt).min(1.0);
        if prev < 1.0 && state.progress >= 1.0 && !state.lock_tone_played {
            state.lock_tone_played = true;
            AudioCue::push_ui_pitched(sounds, SoundEvent::CaptureTick, 1.62);
            lock_event = true;
        }
    } else {
        state.progress = (state.progress - 0.90 * dt).max(0.0);
    }
    lock_event
}

pub fn locked_target_pos(world: &World, target: Option<LockTarget>) -> Option<Vec3> {
    locked_target_pos_vel(world, target).map(|(p, _)| p)
}

pub fn locked_target_pos_vel(world: &World, target: Option<LockTarget>) -> Option<(Vec3, Vec3)> {
    resolve_lock_target(world, target?, None)
}

/// Computes normalized `[0..1]` target bracket and predictive lead pip screen positions.
pub fn compute_target_screen_pips_for(
    world: &World,
    origin_pos: Vec3,
    origin_vel: Vec3,
    target: Option<LockTarget>,
    proj_speed: f32,
    view_proj: &Mat4,
) -> (Option<Vec2>, Option<Vec2>) {
    let Some(tgt) = target else {
        return (None, None);
    };
    let Some((t_pos, t_vel)) = locked_target_pos_vel(world, Some(tgt)) else {
        return (None, None);
    };
    let t_screen = world_to_screen(view_proj, t_pos, 1.0, 1.0).map(|v| Vec2::new(v.x, v.y));
    let show_lead = matches!(tgt, LockTarget::Starfighter(_) | LockTarget::HoverTank(_))
        && (t_vel.length_squared() > 1.0 || origin_vel.length_squared() > 100.0);
    let lead_screen = if show_lead {
        let dist = origin_pos.distance(t_pos);
        let flight_t = clamp(dist / proj_speed.max(120.0), 0.02, 1.6);
        let lead_pos = t_pos + (t_vel - origin_vel * 0.25) * flight_t;
        world_to_screen(view_proj, lead_pos, 1.0, 1.0).map(|v| Vec2::new(v.x, v.y))
    } else {
        None
    };
    (t_screen, lead_screen)
}

/// Computes normalized `[0..1]` target box and predictive lead pip screen positions for a starfighter.
pub fn compute_target_screen_pips(
    world: &World,
    ship: &Starfighter,
    view_proj: &Mat4,
) -> (Option<Vec2>, Option<Vec2>) {
    compute_target_screen_pips_for(
        world,
        ship.position,
        ship.velocity,
        ship.locked_target,
        640.0,
        view_proj,
    )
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
    if is_ship {
        super::vehicle_specs::fighter_display_name(crate::world::FighterClass::Striker, faction)
    } else {
        super::vehicle_specs::tank_display_name(faction)
    }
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

/// Builds live target telemetry (`TargetInfoHud`) for any manually locked target.
#[inline(never)]
pub fn compute_locked_target_info_for(
    world: &World,
    origin_pos: Vec3,
    origin_vel: Vec3,
    target: Option<LockTarget>,
) -> Option<TargetInfoHud> {
    let target = target?;
    match target {
        LockTarget::Starfighter(id) => {
            let other = world.fighter_by_id(id).filter(|s| s.alive)?;
            Some(build_target_info(
                &origin_pos,
                &origin_vel,
                &other.position,
                &other.velocity,
                super::vehicle_specs::fighter_display_name(other.class, other.chassis_faction),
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
                &origin_pos,
                &origin_vel,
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
        LockTarget::CruiserInternalSubsystem(ci, si) => {
            let cruiser = world.capital_ships.get(ci)?;
            let sub = cruiser.subsystems.get(si).filter(|s| !s.destroyed)?;
            let spos = cruiser.internal_subsystem_world_pos_idx(si);
            Some(build_target_info(
                &origin_pos,
                &origin_vel,
                &spos,
                &Vec3::ZERO,
                sub.kind.core_label(),
                cruiser.faction,
                &[sub.health, sub.max_health, 0.0, 0.0],
                true,
            ))
        }
        LockTarget::CruiserTurret(ci, ti) => {
            let cruiser = world.capital_ships.get(ci)?;
            let turret = cruiser.turrets.get(ti).filter(|t| !t.destroyed)?;
            let tpos = cruiser.turret_world_pos(ti) + cruiser.turret_world_normal(ti) * 1.6;
            Some(build_target_info(
                &origin_pos,
                &origin_vel,
                &tpos,
                &Vec3::ZERO,
                "AUTO-TURRET",
                cruiser.faction,
                &[turret.health, turret.max_health, 0.0, 0.0],
                true,
            ))
        }
        LockTarget::CruiserHull(ci) => {
            let cruiser = world.capital_ships.get(ci).filter(|c| c.hull > 0.0)?;
            Some(build_target_info(
                &origin_pos,
                &origin_vel,
                &cruiser.position,
                &Vec3::ZERO,
                cruiser.name,
                cruiser.faction,
                &[
                    cruiser.hull,
                    cruiser.max_hull,
                    cruiser.shield,
                    cruiser.max_shield,
                ],
                false,
            ))
        }
        LockTarget::HoverTank(id) => {
            let tank = world.hover_tanks.iter().find(|t| t.id == id && t.alive)?;
            let tpos = tank.position + Vec3::new(0.0, 1.5, 0.0);
            Some(build_target_info(
                &origin_pos,
                &origin_vel,
                &tpos,
                &tank.velocity,
                super::vehicle_specs::tank_display_name(tank.chassis_faction),
                tank.faction,
                &[tank.health, tank.max_health, tank.shield, tank.max_shield],
                false,
            ))
        }
        LockTarget::Trooper(id) => {
            let t = world
                .troopers
                .iter()
                .find(|t| t.id == id && t.alive && !t.is_player && !t.in_vehicle())?;
            let tpos = t.position + Vec3::new(0.0, 1.15, 0.0);
            Some(build_target_info(
                &origin_pos,
                &origin_vel,
                &tpos,
                &t.velocity,
                super::trooper_target_name(t.faction, t.class),
                t.faction,
                &[t.health, t.max_health, t.shield, t.max_shield],
                false,
            ))
        }
    }
}

/// Builds live target telemetry (`TargetInfoHud`) for a starfighter's currently locked target.
pub fn compute_locked_target_info(world: &World, ship: &Starfighter) -> Option<TargetInfoHud> {
    compute_locked_target_info_for(world, ship.position, ship.velocity, ship.locked_target)
}
