use crate::controls::GameAction;
use crate::math::{PI, Quat, QuatExt, TAU, Vec3, Vec3Swizzles, clamp};
use crate::platform::{HapticCue, PendingHaptics};
use crate::types::{AudioCue, DeathAttribution, Faction, InputState, Key, SoundEvent};
use crate::world::{
    LockTarget, PilotKind, Projectile, ProjectileKind, ProjectileSource, TankBoardingCandidate,
    World,
};

use super::aim_assist::{
    AimAssistRemotes, AssistDomain, VehicleAssistParams, apply_bullet_magnetism,
    step_tank_aim_assist,
};
use super::flight::{
    FlightControlParams, LockMode, TargetLockState, damp, step_manual_target_lock,
};

#[inline]
fn wrap_angle(mut a: f32) -> f32 {
    while a > PI {
        a -= TAU;
    }
    while a < -PI {
        a += TAU;
    }
    a
}

/// Computes multi-point terrain-aligned hull `(slope_pitch, slope_roll)` at `pos` for heading `yaw`.
#[inline(never)]
pub fn compute_slope_tilt(world: &World, pos: Vec3, yaw: f32) -> (f32, f32) {
    let fp = world
        .terrain
        .sample_oriented_hull(&world.map, pos.x, pos.z, yaw, 3.0, 4.5);
    (fp.slope_pitch, fp.slope_roll)
}

/// Boards a resolved Hover Tank candidate (`E`): friendly/neutral parked tank, empty enemy hijack,
/// or nearby allied AI takeover. Strictly never boards an occupied enemy AI Hover Tank.
#[inline(never)]
pub fn try_board_hover_tank(
    world: &mut World,
    candidate: TankBoardingCandidate,
    sounds: &mut Vec<AudioCue>,
) -> bool {
    let player = world.player();
    if !player.alive || player.in_vehicle() {
        return false;
    }
    let p_fac = player.faction;
    let Some(tank) = world.hover_tanks.get(candidate.tank_idx) else {
        return false;
    };
    if !tank.alive
        || tank.pilot == PilotKind::Player
        || (tank.pilot == PilotKind::Ai && tank.faction != p_fac)
    {
        return false;
    }

    let tank_id = tank.id;
    let (tank_pos, tank_vel, turret_yaw, turret_pitch) = {
        let t = &mut world.hover_tanks[candidate.tank_idx];
        let was_parked = t.pilot == PilotKind::Parked;
        t.pilot = PilotKind::Player;
        t.faction = p_fac;
        t.boosting = false;
        t.boost = t.boost.max(0.5);
        t.recoil_timer = 0.0;
        t.muzzle_flash_timer = 0.0;
        if was_parked {
            t.turret_yaw = t.yaw;
            t.turret_pitch = 0.0;
            t.velocity = Vec3::ZERO;
        }
        (t.position, t.velocity, t.turret_yaw, t.turret_pitch)
    };
    {
        let player = world.player_mut();
        player.in_tank_id = Some(tank_id);
        player.in_ship_id = None;
        player.position = tank_pos;
        player.velocity = tank_vel;
        player.yaw = turret_yaw;
        player.legs_yaw = turret_yaw;
        player.pitch = turret_pitch;
        player.on_cruiser_hangar = None;
        player.cloak_timer = 0.0;
    }
    AudioCue::push_ui(sounds, SoundEvent::ShipBoard);
    true
}

/// Disembarks the player safely beside the Hover Tank (`right_flat * 5.4 m`, structure-resolved)
/// and parks the tank cleanly preserving its `faction` and `chassis_faction`.
#[inline(never)]
pub fn disembark_hover_tank(world: &mut World, tank_id: u32, sounds: &mut Vec<AudioCue>) -> bool {
    let Some(tank_idx) = world.hover_tanks.iter().position(|t| t.id == tank_id) else {
        return false;
    };

    let (exit_pos, exit_yaw) = {
        let tank = &world.hover_tanks[tank_idx];
        let (s, c) = tank.yaw.sin_cos();
        let right_flat = Vec3::new(c, 0.0, -s);
        let fwd_flat = Vec3::new(-s, 0.0, -c);
        let exit = crate::physics::find_safe_disembark_pos(
            world,
            tank.position,
            right_flat,
            fwd_flat,
            5.4,
            None,
        );
        (exit, tank.turret_yaw)
    };

    {
        let tank = &mut world.hover_tanks[tank_idx];
        tank.pilot = PilotKind::Parked;
        tank.velocity = Vec3::ZERO;
        tank.boosting = false;
        tank.visual_bank = 0.0;
        tank.muzzle_flash_timer = 0.0;
    }

    {
        let player = world.player_mut();
        player.in_tank_id = None;
        player.position = exit_pos;
        player.velocity = Vec3::ZERO;
        player.yaw = exit_yaw;
        player.legs_yaw = exit_yaw;
        player.pitch = 0.0;
        player.grounded = true;
        player.coyote_timer = 0.12;
        player.jump_buffer = 0.0;
        player.air_time = 0.0;
        player.jet_active = false;
        player.on_cruiser_hangar = None;
    }

    AudioCue::push_ui(sounds, SoundEvent::ShipBoard);
    true
}

/// If the player's currently driven Hover Tank has been destroyed, releases it back to its
/// respawn pool (`Parked` for home-base tanks, `Ai` for former-AI lane tanks) and kills the
/// player cleanly into Respawn. Returns `true` if handled.
#[inline(never)]
pub fn handle_destroyed_player_tank(world: &mut World, death_info: &mut DeathAttribution) -> bool {
    let Some(tank_id) = world.player().in_tank_id else {
        return false;
    };
    let tank_idx = world.hover_tanks.iter().position(|t| t.id == tank_id);
    let alive = tank_idx.is_some_and(|i| world.hover_tanks[i].alive);
    if alive {
        return false;
    }
    if let Some(i) = tank_idx {
        let t = &mut world.hover_tanks[i];
        t.pilot = if t.home_cp.is_some() {
            PilotKind::Parked
        } else {
            PilotKind::Ai
        };
        t.velocity = Vec3::ZERO;
        t.boosting = false;
    }
    if !death_info.active {
        *death_info = DeathAttribution::new(
            "HAZARD",
            "VEHICLE DESTROYED",
            Faction::Neutral,
            false,
            false,
        );
    }
    let player = world.player_mut();
    player.in_tank_id = None;
    player.alive = false;
    player.health = 0.0;
    player.shield = 0.0;
    player.respawn_timer = 3.5;
    true
}

/// Steps repulsor hover-drive physics, independent turret aiming, Engineer auto-repair,
/// and dual weapons (Heavy Plasma Cannon + Twin Coaxial Blasters) for a player-driven Hover Tank.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub fn step_player_hover_tank(
    dt: f32,
    world: &mut World,
    tank_id: u32,
    input: &InputState,
    ctrl: FlightControlParams,
    remotes: AimAssistRemotes<'_>,
    ground_lock: &mut TargetLockState,
    sounds: &mut Vec<AudioCue>,
    fire_bloom: &mut f32,
    recoil_pitch: &mut f32,
    pending_haptic: &mut PendingHaptics,
    death_info: &mut DeathAttribution,
) {
    if handle_destroyed_player_tank(world, death_info) {
        ground_lock.clear();
        return;
    }
    let Some(tank_idx) = world.hover_tanks.iter().position(|t| t.id == tank_id) else {
        world.player_mut().in_tank_id = None;
        ground_lock.clear();
        return;
    };

    if ctrl.controls.action_pressed(GameAction::Interact, input) {
        ground_lock.clear();
        if disembark_hover_tank(world, tank_id, sounds) {
            pending_haptic.push(HapticCue::VehicleBoard);
        }
        return;
    }

    // Engineer passive perk: +12 HP/s automatic hull repair while driving a Hover Tank
    if ctrl.engineer_pilot {
        let t = &mut world.hover_tanks[tank_idx];
        t.health = (t.health + 12.0 * dt).min(t.max_health);
    }

    let tank_fac = world.hover_tanks[tank_idx].faction;
    let chassis_fac = world.hover_tanks[tank_idx].chassis_faction;
    let spec = super::vehicle_specs::tank_spec(chassis_fac);
    let wants_cannon = ctrl.controls.action_down(GameAction::Fire, input);
    let wants_coax = ctrl.controls.action_down(GameAction::Secondary, input)
        || ctrl.controls.action_down(GameAction::ZoomAds, input);
    let wants_missile_edge = ctrl.controls.action_pressed(GameAction::Secondary, input)
        || ctrl.controls.action_pressed(GameAction::ZoomAds, input);

    // Turret aiming with standard controller/touch aim assist (zeroed on Mouse & KB, PRD 060)
    let gp_move = ctrl.controls.move_stick(input);
    let gp_look = ctrl.controls.look_stick(input);
    let mdx = if ctrl.has_precise_scroll && ctrl.mouse_delta.x.abs() < 0.12 {
        0.0
    } else {
        ctrl.mouse_delta.x
    };
    let mdy = if ctrl.has_precise_scroll && ctrl.mouse_delta.y.abs() < 0.12 {
        0.0
    } else {
        ctrl.mouse_delta.y
    };

    let fwd_in: f32 = clamp(
        (if input.is_down(Key::W) { 1.0 } else { 0.0 })
            - (if input.is_down(Key::S) { 1.0 } else { 0.0 })
            + gp_move.y,
        -1.0,
        1.0,
    );
    let right_in: f32 = clamp(
        (if input.is_down(Key::D) { 1.0 } else { 0.0 })
            - (if input.is_down(Key::A) { 1.0 } else { 0.0 })
            + gp_move.x,
        -1.0,
        1.0,
    );

    let assist = {
        let t = &world.hover_tanks[tank_idx];
        let aim_dir = Quat::from_euler_yxz(t.turret_yaw, t.turret_pitch, 0.0).forward();
        let origin = t.position + Vec3::new(0.0, 2.52, 0.0);
        let move_mag = crate::math::Vec2::new(right_in, fwd_in).length();
        let look_mag = gp_look
            .length()
            .max(crate::math::Vec2::new(mdx, mdy).length() / 12.0);
        step_tank_aim_assist(
            world,
            remotes,
            tank_id,
            VehicleAssistParams {
                dt,
                eligible: input.aim_assist_eligible(),
                level: ctrl.controls.aim_assist,
                origin,
                aim_dir,
                cur_yaw: t.turret_yaw,
                cur_pitch: t.turret_pitch,
                faction: tank_fac,
                is_firing: wants_cannon || wants_coax,
                move_mag,
                look_mag,
            },
        )
    };

    let sens = ctrl.look_sensitivity * spec.turret_slew_mul;
    let pitch_sign = if ctrl.invert_pitch { -1.0 } else { 1.0 };
    let yaw_delta = -mdx * 0.0024 * sens * assist.slowdown
        - ctrl.kb_axis.x * 1.85 * sens * dt
        - gp_look.x * 2.15 * sens * assist.slowdown * dt
        + assist.yaw_delta;
    let pitch_delta = (-mdy * 0.0022 * sens * assist.slowdown
        + ctrl.kb_axis.y * 1.35 * sens * dt
        + gp_look.y * 1.45 * sens * assist.slowdown * dt)
        * pitch_sign
        + assist.pitch_delta;

    let mut fire_cannon = false;
    let mut fire_coax = false;
    let mut fire_guided_missile = false;

    let (start_pos, vel, pre_yaw, next_tyaw, next_tpitch) = {
        let t = &mut world.hover_tanks[tank_idx];
        t.fire_cooldown = (t.fire_cooldown - dt).max(0.0);
        t.coax_cooldown = (t.coax_cooldown - dt).max(0.0);
        t.missile_cooldown = (t.missile_cooldown - dt).max(0.0);
        t.hit_flash = (t.hit_flash - dt).max(0.0);
        t.recoil_timer = (t.recoil_timer - dt).max(0.0);
        t.muzzle_flash_timer = (t.muzzle_flash_timer - dt).max(0.0);

        if t.shield_regen_delay > 0.0 {
            t.shield_regen_delay -= dt;
        } else if t.shield < t.max_shield {
            t.shield = (t.shield + spec.shield_regen_rate * dt).min(t.max_shield);
        }

        let cool_rate = if t.overheated { 0.34 } else { 0.44 };
        t.weapon_heat = (t.weapon_heat - cool_rate * dt).max(0.0);
        if t.overheated && t.weapon_heat <= 0.14 {
            t.overheated = false;
        }

        t.turret_yaw = wrap_angle(t.turret_yaw + yaw_delta);
        t.turret_pitch = clamp(t.turret_pitch + pitch_delta, -0.22, 0.48);

        let wants_boost = ctrl.controls.action_down(GameAction::Sprint, input) && t.boost > 0.04;
        if wants_boost {
            t.boosting = true;
            t.boost = (t.boost - 0.28 * dt).max(0.0);
        } else {
            t.boosting = false;
            t.boost = (t.boost + 0.24 * dt).min(1.0);
        }

        let (ts, tc) = t.turret_yaw.sin_cos();
        let tfwd = Vec3::new(-ts, 0.0, -tc);
        let tright = Vec3::new(tc, 0.0, -ts);

        let max_spd = if t.boosting { 42.0 } else { 28.0 } * spec.speed_mul;
        let fwd_spd = if t.boosting {
            42.0
        } else if fwd_in >= 0.0 {
            28.0
        } else {
            21.0
        } * spec.speed_mul;
        let strafe_spd = if t.boosting { 26.0 } else { 19.0 } * spec.speed_mul;

        let mut desired = if t.boosting && fwd_in.abs() < 0.05 && right_in.abs() < 0.05 {
            tfwd * max_spd
        } else {
            tfwd * (fwd_in * fwd_spd) + tright * (right_in * strafe_spd)
        };
        let dlen = desired.length();
        if dlen > max_spd {
            desired *= max_spd / dlen;
        }

        let moving = dlen > 0.1;
        let accel = if moving {
            if t.boosting { 6.5 } else { 5.2 }
        } else {
            4.2
        };
        t.velocity.x = damp(t.velocity.x, desired.x, accel, dt);
        t.velocity.z = damp(t.velocity.z, desired.z, accel, dt);
        t.velocity.y = 0.0;

        // Hull yaw gently tracks movement / aim direction while letting turret swivel independently
        let horiz_spd = t.velocity.xz().length();
        if horiz_spd > 1.2 {
            let strafe_lead = right_in * 0.24 * if fwd_in < -0.1 { -1.0 } else { 1.0 };
            let desired_hull = wrap_angle(t.turret_yaw - strafe_lead);
            let dy = wrap_angle(desired_hull - t.yaw);
            t.yaw = wrap_angle(t.yaw + dy * clamp(dt * 3.8 * spec.turn_rate_mul, 0.0, 1.0));
        } else {
            let dy = wrap_angle(t.turret_yaw - t.yaw);
            if dy.abs() > 0.72 {
                t.yaw = wrap_angle(t.yaw + dy * clamp(dt * 2.2 * spec.turn_rate_mul, 0.0, 1.0));
            }
        }

        // Primary Cannon (F / LMB) — Vanguard Precision vs Dominion Heavy Siege
        if wants_cannon && t.fire_cooldown <= 0.0 {
            fire_cannon = true;
            t.fire_cooldown = spec.cannon_cooldown;
            t.recoil_timer = 0.24;
            t.muzzle_flash_timer = 0.095;
        }

        // Secondary: Guided Missile on full [X] lock (`progress >= 1.0`), else Twin Rapid Coax Blasters (dumb-fire!)
        if wants_missile_edge && ground_lock.is_locked() && t.missile_cooldown <= 0.0 {
            fire_guided_missile = true;
            t.missile_cooldown = 3.2;
        } else if wants_coax && !t.overheated && t.coax_cooldown <= 0.0 {
            fire_coax = true;
            t.coax_cooldown = spec.coax_cooldown;
            t.weapon_heat = (t.weapon_heat + spec.coax_heat).min(1.0);
            if t.weapon_heat >= 0.99 {
                t.overheated = true;
                pending_haptic.push(HapticCue::WeaponOverheat);
            }
        }

        (t.position, t.velocity, t.yaw, t.turret_yaw, t.turret_pitch)
    };

    // Unified CCD + multi-point hover suspension + steep-slope & dynamic vehicle collision solver
    let mv =
        crate::physics::move_and_slide_tank(world, tank_idx, start_pos, vel, pre_yaw, dt, 1120.0);
    if mv.hit_wall && mv.max_impact_speed >= 12.0 {
        pending_haptic.push_rumble_only(HapticCue::HardLanding);
    }
    let final_pos = mv.position;
    let vel = mv.velocity;

    {
        let t = &mut world.hover_tanks[tank_idx];
        t.position = final_pos;
        t.velocity = vel;
        t.slope_pitch = damp(t.slope_pitch, mv.slope_pitch, 7.5, dt);
        t.slope_roll = damp(t.slope_roll, mv.slope_roll, 7.5, dt);
        let (hs, hc) = t.yaw.sin_cos();
        let hull_right = Vec3::new(hc, 0.0, -hs);
        let strafe_vel = vel.dot(hull_right);
        let yaw_rate = wrap_angle(t.yaw - t.prev_yaw) / dt;
        let bank_target = clamp(-strafe_vel * 0.004 - yaw_rate * 0.14, -0.14, 0.14);
        t.visual_bank = damp(t.visual_bank, bank_target, 6.5, dt);
        t.prev_yaw = t.yaw;
    }

    // Keep player synced to tank position & turret heading
    {
        let p = world.player_mut();
        p.position = final_pos;
        p.velocity = vel;
        p.yaw = next_tyaw;
        p.legs_yaw = next_tyaw;
        p.pitch = next_tpitch;
    }

    let cannon_rot = Quat::from_euler_yxz(next_tyaw, next_tpitch, 0.0);
    let cannon_dir = cannon_rot.forward();
    let cannon_right = cannon_rot.right();
    let pivot = final_pos + Vec3::new(0.0, 2.52, 0.0);

    // Explicit manual [X] target lock & calibrated progression for Hover Tank (PRD 032)
    if step_manual_target_lock(
        dt,
        world,
        pivot,
        cannon_dir,
        tank_fac,
        LockMode::HoverTank { tank_idx },
        ctrl.controls.action_pressed(GameAction::TargetLock, input),
        ground_lock,
        sounds,
    ) {
        pending_haptic.push(HapticCue::TargetLock);
    }

    let converge_pt = pivot + cannon_dir * 140.0;

    let bolt_color = if tank_fac == Faction::Vanguard {
        [0.28, 0.90, 1.0, 1.0]
    } else {
        [1.0, 0.30, 0.22, 1.0]
    };

    if fire_cannon {
        let muzzle = pivot + cannon_dir * 5.85;
        let base_dir = (converge_pt - muzzle).normalize_or_zero();
        let dir = apply_bullet_magnetism(
            world,
            remotes,
            input.aim_assist_eligible(),
            ctrl.controls.aim_assist,
            pivot,
            muzzle,
            base_dir,
            tank_fac,
            AssistDomain::HoverTank {
                self_tank_id: tank_id,
            },
            false,
            0.0,
        );
        spawn_tank_proj(
            world,
            muzzle,
            dir * spec.cannon_speed,
            tank_fac,
            chassis_fac,
            0,
            &bolt_color,
            None,
        );
        *fire_bloom = (*fire_bloom + 0.42).min(1.0);
        *recoil_pitch = (*recoil_pitch + 0.032).min(0.085);
        AudioCue::push_ui(sounds, SoundEvent::HeavyFire);
        pending_haptic.push_dual(HapticCue::HeavyShot, HapticCue::VehicleFire);
    }

    if fire_guided_missile {
        let homing = if ground_lock.is_locked() {
            ground_lock.target
        } else {
            None
        };
        let muzzle = pivot + cannon_dir * 4.4 + Vec3::new(0.0, 0.45, 0.0);
        spawn_tank_proj(
            world,
            muzzle,
            cannon_dir * 215.0 + vel * 0.25,
            tank_fac,
            chassis_fac,
            2,
            &[1.0, 0.72, 0.20, 1.0],
            homing,
        );
        *fire_bloom = (*fire_bloom + 0.28).min(1.0);
        AudioCue::push_ui(sounds, SoundEvent::MissileLaunch);
        pending_haptic.push_dual(HapticCue::HeavyShot, HapticCue::OrdnanceLaunch);
    }

    if fire_coax {
        for &side in &[-1.55f32, 1.55] {
            let muzzle = pivot + cannon_right * side + cannon_dir * 2.25;
            let dir = (converge_pt - muzzle).normalize_or_zero();
            spawn_tank_proj(
                world,
                muzzle,
                dir * 270.0,
                tank_fac,
                chassis_fac,
                1,
                &bolt_color,
                None,
            );
        }
        *fire_bloom = (*fire_bloom + 0.14).min(1.0);
        AudioCue::push_ui(sounds, SoundEvent::BlasterFire);
        pending_haptic.push_rumble_only(HapticCue::VehicleFire);
    }
}

/// `mode`: `0` = Primary Cannon shell, `1` = Twin Coax Blaster bolt, `2` = Guided Anti-Armor Missile.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn spawn_tank_proj(
    world: &mut World,
    position: Vec3,
    velocity: Vec3,
    faction: Faction,
    chassis_faction: Faction,
    mode: u8,
    color: &[f32; 4],
    homing_target: Option<LockTarget>,
) {
    let spec = super::vehicle_specs::tank_spec(chassis_faction);
    let (kind, damage, splash_radius, ttl, scale) = match mode {
        0 => (
            ProjectileKind::TankShell,
            spec.cannon_damage,
            spec.cannon_splash,
            2.8,
            Vec3::new(1.35, 1.35, 2.45),
        ),
        2 => (
            ProjectileKind::Missile,
            135.0,
            10.0,
            3.6,
            Vec3::new(1.15, 1.15, 2.25),
        ),
        _ => (
            ProjectileKind::InfantryBlaster,
            spec.coax_damage,
            0.0,
            1.6,
            Vec3::from_array(spec.coax_scale),
        ),
    };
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
