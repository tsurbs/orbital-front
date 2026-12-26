use crate::math::{Mat4, PI, Quat, Vec2, Vec3, clamp, lerp, world_to_screen};
use crate::terrain_math::ORBIT_CEILING_Y;
use crate::types::{Faction, InputState, Key, SoundEvent, SubsystemKind, TargetInfoHud};
use crate::world::{LockTarget, PilotKind, Projectile, ProjectileKind, Starfighter, World};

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
        player.pitch = 0.0;
        player.grounded = true;
        player.on_cruiser_hangar = hangar_cruiser;
    }

    sounds.push(SoundEvent::ShipBoard);
    true
}

/// Steps continuous space-to-ground starfighter flight physics, weapons, and missile lock.
pub fn step_player_starfighter(
    dt: f32,
    world: &mut World,
    ship_id: u32,
    input: &InputState,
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

    // Mouse steering & roll/strafe controls
    let mouse_sens = 0.0024;
    let yaw_input = -input.mouse_delta.x * mouse_sens
        + (if input.is_down(Key::Left) {
            1.6 * dt
        } else {
            0.0
        })
        - (if input.is_down(Key::Right) {
            1.6 * dt
        } else {
            0.0
        });
    let pitch_input = -input.mouse_delta.y * mouse_sens
        + (if input.is_down(Key::Up) {
            1.4 * dt
        } else {
            0.0
        })
        - (if input.is_down(Key::Down) {
            1.4 * dt
        } else {
            0.0
        });
    let strafe_input = (if input.is_down(Key::D) { 1.0 } else { 0.0 })
        - (if input.is_down(Key::A) { 1.0 } else { 0.0 });

    let mut fire_lasers = false;
    let mut fire_missile = false;
    let mut locked_target_for_missile: Option<LockTarget> = None;

    {
        let ship = &mut world.starfighters[ship_idx];
        ship.fire_cooldown = (ship.fire_cooldown - dt).max(0.0);
        ship.missile_cooldown = (ship.missile_cooldown - dt).max(0.0);
        ship.hit_flash = (ship.hit_flash - dt).max(0.0);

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

        // Yaw/pitch orientation (clamped pitch avoids gimbal lock while allowing steep climbs/dives!)
        ship.yaw += yaw_input;
        ship.pitch = clamp(ship.pitch + pitch_input, -1.36, 1.36);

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

        // Throttle & Afterburner boost (`cruise ~145 m/s`, `boost ~380 m/s`)
        if input.is_down(Key::W) {
            ship.throttle = clamp(ship.throttle + 0.95 * dt, 0.0, 1.0);
        } else if input.is_down(Key::S) {
            ship.throttle = clamp(ship.throttle - 1.15 * dt, 0.0, 1.0);
        } else if !near_surface && ship.throttle < 0.35 {
            // Gentle flight sustain in open air
            ship.throttle = lerp(ship.throttle, 0.35, clamp(dt * 0.6, 0.0, 1.0));
        }

        let wants_boost = input.is_down(Key::Shift) && ship.boost > 0.04 && ship.throttle > 0.2;
        if wants_boost {
            ship.boosting = true;
            ship.boost = (ship.boost - 0.082 * dt).max(0.0);
        } else {
            ship.boosting = false;
            ship.boost = (ship.boost + 0.22 * dt).min(1.0);
        }

        // Visual banking roll into turns and strafe + barrel-roll animation
        let turn_bank = clamp(-yaw_input * 14.0 - strafe_input * 0.62, -0.92, 0.92);
        ship.visual_bank = lerp(ship.visual_bank, turn_bank, clamp(dt * 7.0, 0.0, 1.0));

        let extra_roll = if ship.dodge_roll_timer > 0.0 {
            ship.dodge_roll_timer = (ship.dodge_roll_timer - dt).max(0.0);
            let t = 1.0 - (ship.dodge_roll_timer / 0.65);
            t * 2.0 * PI * ship.dodge_roll_dir
        } else {
            0.0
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
        let dodge_lateral = if ship.dodge_roll_timer > 0.0 {
            ship.dodge_roll_dir * 62.0
        } else {
            0.0
        };

        let desired_vel = fwd * ship.speed
            + right * (strafe_input * lateral_speed + dodge_lateral)
            + Vec3::UP * (vtol_vertical * vertical_speed);

        // Reduced aerodynamic drag in low orbit (>2600m) for crisp space feel
        let blend = if ship.position.y > 2600.0 { 4.2 } else { 6.5 };
        ship.velocity = ship.velocity.lerp(desired_vel, clamp(dt * blend, 0.0, 1.0));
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

        // Primary twin converging lasers (LMB)
        if input.mouse_left_down && !ship.overheated && ship.fire_cooldown <= 0.0 {
            fire_lasers = true;
            ship.fire_cooldown = 0.13;
            ship.weapon_heat = (ship.weapon_heat + 0.075).min(1.0);
            if ship.weapon_heat >= 0.99 {
                ship.overheated = true;
            }
        }

        // Secondary lock-on missiles (RMB)
        if input.mouse_right_pressed && ship.missile_cooldown <= 0.0 {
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

/// Builds live target telemetry (`TargetInfoHud`) for a starfighter's currently locked target.
pub fn compute_locked_target_info(world: &World, ship: &Starfighter) -> Option<TargetInfoHud> {
    let target = ship.locked_target?;
    match target {
        LockTarget::Starfighter(id) => {
            let other = world.fighter_by_id(id).filter(|s| s.alive)?;
            let delta = other.position - ship.position;
            let dist = delta.length();
            let dir = if dist > 1e-4 {
                delta / dist
            } else {
                Vec3::NEG_Z
            };
            let closing_speed = (ship.velocity - other.velocity).dot(dir);
            Some(TargetInfoHud {
                name: match other.faction {
                    Faction::Dominion => "DOMINION INTERCEPTOR",
                    Faction::Vanguard => "VANGUARD STARFIGHTER",
                    Faction::Neutral => "STARFIGHTER",
                },
                faction: other.faction,
                health_frac: clamp(other.health / other.max_health.max(1.0), 0.0, 1.0),
                shield_frac: clamp(other.shield / other.max_shield.max(1.0), 0.0, 1.0),
                distance_m: dist,
                closing_speed,
                is_subsystem: false,
            })
        }
        LockTarget::CruiserSubsystem(ci, si) => {
            let cruiser = world.capital_ships.get(ci)?;
            let sub = cruiser.subsystems.get(si).filter(|s| !s.destroyed)?;
            let spos = cruiser.subsystem_world_pos(si);
            let delta = spos - ship.position;
            let dist = delta.length();
            let dir = if dist > 1e-4 {
                delta / dist
            } else {
                Vec3::NEG_Z
            };
            let closing_speed = ship.velocity.dot(dir);
            Some(TargetInfoHud {
                name: subsystem_target_name(cruiser.faction, sub.kind),
                faction: cruiser.faction,
                health_frac: clamp(sub.health / sub.max_health.max(1.0), 0.0, 1.0),
                shield_frac: clamp(cruiser.shield / cruiser.max_shield.max(1.0), 0.0, 1.0),
                distance_m: dist,
                closing_speed,
                is_subsystem: true,
            })
        }
        LockTarget::HoverTank(id) => {
            let tank = world.hover_tanks.iter().find(|t| t.id == id && t.alive)?;
            let tpos = tank.position + Vec3::new(0.0, 1.5, 0.0);
            let delta = tpos - ship.position;
            let dist = delta.length();
            let dir = if dist > 1e-4 {
                delta / dist
            } else {
                Vec3::NEG_Z
            };
            let closing_speed = (ship.velocity - tank.velocity).dot(dir);
            Some(TargetInfoHud {
                name: match tank.faction {
                    Faction::Dominion => "DOMINION HOVER TANK",
                    Faction::Vanguard => "VANGUARD HOVER TANK",
                    Faction::Neutral => "HOVER TANK",
                },
                faction: tank.faction,
                health_frac: clamp(tank.health / tank.max_health.max(1.0), 0.0, 1.0),
                shield_frac: clamp(tank.shield / tank.max_shield.max(1.0), 0.0, 1.0),
                distance_m: dist,
                closing_speed,
                is_subsystem: false,
            })
        }
    }
}
