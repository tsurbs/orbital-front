use crate::math::{PI, Quat, TAU, Vec2, Vec3, clamp};
use crate::types::{AudioCue, Faction, InputState, Key, SoundEvent};
use crate::world::{PilotKind, Projectile, ProjectileKind, TankBoardingCandidate, World};

use super::flight::{AimAssistQuery, FlightControlParams, damp, evaluate_aim_assist};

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

/// Computes terrain-aligned hull `(slope_pitch, slope_roll)` at `pos` for heading `yaw`.
#[inline(never)]
pub fn compute_slope_tilt(world: &World, pos: Vec3, yaw: f32) -> (f32, f32) {
    let n = world.map.terrain_normal(pos.x, pos.z);
    let (s, c) = yaw.sin_cos();
    let pitch = clamp(-(n.x * (-s) + n.z * (-c)).asin(), -0.34, 0.34);
    let roll = clamp(-(n.x * c + n.z * (-s)).asin(), -0.32, 0.32);
    (pitch, roll)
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
    }
    sounds.push(AudioCue::ui(SoundEvent::ShipBoard));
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
        let snap_side = |sign: f32| -> Vec3 {
            let raw_x = clamp(
                tank.position.x + right_flat.x * (5.4 * sign),
                -1150.0,
                1150.0,
            );
            let raw_z = clamp(
                tank.position.z + right_flat.z * (5.4 * sign),
                -1150.0,
                1150.0,
            );
            let gy = world.ground_support_y(raw_x, raw_z);
            let mut p = world.resolve_structure_collision(Vec3::new(raw_x, gy, raw_z), 0.75, 1.85);
            p.x = clamp(p.x, -1150.0, 1150.0);
            p.z = clamp(p.z, -1150.0, 1150.0);
            p.y = world.ground_support_y(p.x, p.z);
            p
        };
        let mut exit = snap_side(1.0);
        if (exit.xz() - tank.position.xz()).length() < 3.6 {
            exit = snap_side(-1.0);
        }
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

    sounds.push(AudioCue::ui(SoundEvent::ShipBoard));
    true
}

/// If the player's currently driven Hover Tank has been destroyed, releases it back to its
/// respawn pool (`Parked` for home-base tanks, `Ai` for former-AI lane tanks) and kills the
/// player cleanly into Respawn. Returns `true` if handled.
#[inline(never)]
pub fn handle_destroyed_player_tank(world: &mut World) -> bool {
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
    sounds: &mut Vec<AudioCue>,
    fire_bloom: &mut f32,
    recoil_pitch: &mut f32,
) {
    if handle_destroyed_player_tank(world) {
        return;
    }
    let Some(tank_idx) = world.hover_tanks.iter().position(|t| t.id == tank_id) else {
        world.player_mut().in_tank_id = None;
        return;
    };

    if input.just_pressed(Key::E) {
        disembark_hover_tank(world, tank_id, sounds);
        return;
    }

    // Engineer passive perk: +12 HP/s automatic hull repair while driving a Hover Tank
    if ctrl.engineer_pilot {
        let t = &mut world.hover_tanks[tank_idx];
        t.health = (t.health + 12.0 * dt).min(t.max_health);
    }

    let (turret_origin, pre_aim, pre_tyaw, pre_tpitch, tank_fac) = {
        let t = &world.hover_tanks[tank_idx];
        let aim = Quat::from_euler_yxz(t.turret_yaw, t.turret_pitch, 0.0).forward();
        (
            t.position + Vec3::new(0.0, 2.52, 0.0),
            aim,
            t.turret_yaw,
            t.turret_pitch,
            t.faction,
        )
    };

    let wants_cannon = input.primary_fire_down();
    let wants_coax = input.mouse_right_down || input.is_down(Key::Q) || input.is_down(Key::G);

    let boost_k = if ctrl.has_precise_scroll { 1.15 } else { 1.0 };
    let (friction, assist_yaw, assist_pitch, assist_target) = evaluate_aim_assist(
        world,
        &AimAssistQuery {
            origin: turret_origin,
            aim: pre_aim,
            cur_yp: Vec2::new(pre_tyaw, pre_tpitch),
            faction: tank_fac,
            ship_idx: None,
            preferred: None,
            mouse_delta: ctrl.mouse_delta,
            kb_axis: ctrl.kb_axis,
            firing: wants_cannon || wants_coax,
            invert_pitch: false,
            boost_k,
        },
    );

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
    let sens = ctrl.look_sensitivity;
    let yaw_delta =
        -mdx * 0.0024 * sens * friction - ctrl.kb_axis.x * 1.85 * sens * dt + assist_yaw * dt;
    let pitch_delta =
        -mdy * 0.0022 * sens * friction + ctrl.kb_axis.y * 1.35 * sens * dt + assist_pitch * dt;

    let fwd_in: f32 = (if input.is_down(Key::W) { 1.0 } else { 0.0 })
        - (if input.is_down(Key::S) { 1.0 } else { 0.0 });
    let right_in: f32 = (if input.is_down(Key::D) { 1.0 } else { 0.0 })
        - (if input.is_down(Key::A) { 1.0 } else { 0.0 });

    let mut fire_cannon = false;
    let mut fire_coax = false;

    let (raw_next_pos, mut vel, pre_yaw, next_tyaw, next_tpitch) = {
        let t = &mut world.hover_tanks[tank_idx];
        t.fire_cooldown = (t.fire_cooldown - dt).max(0.0);
        t.coax_cooldown = (t.coax_cooldown - dt).max(0.0);
        t.hit_flash = (t.hit_flash - dt).max(0.0);
        t.recoil_timer = (t.recoil_timer - dt).max(0.0);
        t.muzzle_flash_timer = (t.muzzle_flash_timer - dt).max(0.0);

        if t.shield_regen_delay > 0.0 {
            t.shield_regen_delay -= dt;
        } else if t.shield < t.max_shield {
            t.shield = (t.shield + 18.0 * dt).min(t.max_shield);
        }

        let cool_rate = if t.overheated { 0.34 } else { 0.44 };
        t.weapon_heat = (t.weapon_heat - cool_rate * dt).max(0.0);
        if t.overheated && t.weapon_heat <= 0.14 {
            t.overheated = false;
        }

        t.turret_yaw = wrap_angle(t.turret_yaw + yaw_delta);
        t.turret_pitch = clamp(t.turret_pitch + pitch_delta, -0.22, 0.48);

        let wants_boost = input.is_down(Key::Shift) && t.boost > 0.04;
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

        let max_spd = if t.boosting { 42.0 } else { 28.0 };
        let fwd_spd = if t.boosting {
            42.0
        } else if fwd_in >= 0.0 {
            28.0
        } else {
            21.0
        };
        let strafe_spd = if t.boosting { 26.0 } else { 19.0 };

        let mut desired = if t.boosting && fwd_in.abs() < 0.05 && right_in.abs() < 0.05 {
            tfwd * 42.0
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

        let next_x = clamp(t.position.x + t.velocity.x * dt, -1120.0, 1120.0);
        let next_z = clamp(t.position.z + t.velocity.z * dt, -1120.0, 1120.0);

        // Hull yaw gently tracks movement / aim direction while letting turret swivel independently
        let horiz_spd = t.velocity.xz().length();
        if horiz_spd > 1.2 {
            let strafe_lead = right_in * 0.24 * if fwd_in < -0.1 { -1.0 } else { 1.0 };
            let desired_hull = wrap_angle(t.turret_yaw - strafe_lead);
            let dy = wrap_angle(desired_hull - t.yaw);
            t.yaw = wrap_angle(t.yaw + dy * clamp(dt * 3.8, 0.0, 1.0));
        } else {
            let dy = wrap_angle(t.turret_yaw - t.yaw);
            if dy.abs() > 0.72 {
                t.yaw = wrap_angle(t.yaw + dy * clamp(dt * 2.2, 0.0, 1.0));
            }
        }

        // Primary Heavy Plasma Cannon (F / LMB)
        if wants_cannon && t.fire_cooldown <= 0.0 {
            fire_cannon = true;
            t.fire_cooldown = 1.15;
            t.recoil_timer = 0.24;
            t.muzzle_flash_timer = 0.095;
        }

        // Secondary Twin Rapid Coaxial Blasters (Q / G / RMB)
        if wants_coax && !t.overheated && t.coax_cooldown <= 0.0 {
            fire_coax = true;
            t.coax_cooldown = 0.15;
            t.weapon_heat = (t.weapon_heat + 0.068).min(1.0);
            if t.weapon_heat >= 0.99 {
                t.overheated = true;
            }
        }

        (
            Vec3::new(next_x, t.position.y, next_z),
            t.velocity,
            t.yaw,
            t.turret_yaw,
            t.turret_pitch,
        )
    };

    // Resolve structure sliding using ground-footed height so barricades & bunkers both block cleanly
    let raw_gy = world.ground_support_y(raw_next_pos.x, raw_next_pos.z);
    let resolved_ground = world.resolve_structure_collision(
        Vec3::new(raw_next_pos.x, raw_gy, raw_next_pos.z),
        3.8,
        3.2,
    );
    let rx = clamp(resolved_ground.x, -1120.0, 1120.0);
    let rz = clamp(resolved_ground.z, -1120.0, 1120.0);
    let push = Vec3::new(rx - raw_next_pos.x, 0.0, rz - raw_next_pos.z);
    if push.length_sq() > 1e-6 {
        let n = push.normalize_or_zero();
        let vn = vel.dot(n);
        if vn < 0.0 {
            vel -= n * vn;
        }
    }
    let target_y = world.ground_support_y(rx, rz) + 1.45;
    let final_y = clamp(
        damp(world.hover_tanks[tank_idx].position.y, target_y, 14.0, dt),
        target_y - 0.15,
        target_y + 0.65,
    );
    let final_pos = Vec3::new(rx, final_y, rz);
    let (target_sp, target_sr) = compute_slope_tilt(world, final_pos, pre_yaw);

    {
        let t = &mut world.hover_tanks[tank_idx];
        t.position = final_pos;
        t.velocity = vel;
        t.slope_pitch = damp(t.slope_pitch, target_sp, 7.5, dt);
        t.slope_roll = damp(t.slope_roll, target_sr, 7.5, dt);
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
    let converge_pt = assist_target
        .filter(|&(tp, align)| align > 0.998 && pivot.distance(tp) <= 220.0)
        .map(|(tp, _)| tp)
        .unwrap_or(pivot + cannon_dir * 140.0);

    let bolt_color = if tank_fac == Faction::Vanguard {
        [0.28, 0.90, 1.0, 1.0]
    } else {
        [1.0, 0.30, 0.22, 1.0]
    };

    if fire_cannon {
        let muzzle = pivot + cannon_dir * 5.85;
        let dir = (converge_pt - muzzle).normalize_or_zero();
        spawn_tank_proj(world, muzzle, dir * 285.0, tank_fac, true, &bolt_color);
        *fire_bloom = (*fire_bloom + 0.42).min(1.0);
        *recoil_pitch = (*recoil_pitch + 0.032).min(0.085);
        sounds.push(AudioCue::ui(SoundEvent::HeavyFire));
    }

    if fire_coax {
        for &side in &[-1.55f32, 1.55] {
            let muzzle = pivot + cannon_right * side + cannon_dir * 2.25;
            let dir = (converge_pt - muzzle).normalize_or_zero();
            spawn_tank_proj(world, muzzle, dir * 270.0, tank_fac, false, &bolt_color);
        }
        *fire_bloom = (*fire_bloom + 0.14).min(1.0);
        sounds.push(AudioCue::ui(SoundEvent::BlasterFire));
    }
}

#[inline(never)]
fn spawn_tank_proj(
    world: &mut World,
    position: Vec3,
    velocity: Vec3,
    faction: Faction,
    is_cannon: bool,
    color: &[f32; 4],
) {
    let (kind, damage, splash_radius, ttl, scale) = if is_cannon {
        (
            ProjectileKind::TankShell,
            95.0,
            7.5,
            2.8,
            Vec3::new(1.35, 1.35, 2.45),
        )
    } else {
        (
            ProjectileKind::InfantryBlaster,
            18.0,
            0.0,
            1.6,
            Vec3::new(0.75, 0.75, 1.65),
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
        homing_target: None,
    });
}
