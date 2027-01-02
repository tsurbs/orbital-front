//! PRD 041: Live Capital Ship Dynamics.
//!
//! Owns asymmetric `VCS RESOLUTE` vs `IDS SOVEREIGN` flagship profiles, cross-space
//! heavy turbolaser broadside duels, subsystem-driven failure states (`ShieldGenerator`,
//! `Engines`, `Bridge`, `Turrets`), hangar defense interceptor scrambles, and one-shot
//! `-45` ticket shock with multi-stage hull breakup explosions.

use crate::math::{Quat, QuatExt, Rng, Vec2, Vec3, clamp, lerp};
use crate::platform::HapticCue;
use crate::types::{AudioCue, Faction, InfantryClass, SoundEvent};
use crate::world::{
    CapitalShip, EXTERIOR_TURRET_COUNT, ExteriorTurretKind, FighterAiRole, PilotKind, Projectile,
    ProjectileKind, ProjectileSource, Starfighter, World, push_explosion,
};

use super::combat::{MatchState, spatialize_cue};
use super::scene_emit::wrap_angle_rad;
use super::shields;

pub const CRIPPLE_TICKET_SHOCK: i32 = 45;
pub const CRIPPLE_PLAYER_SCORE: i32 = 500;
pub const BROADSIDES_RANGE: f32 = 1600.0;
pub const DAMAGED_LIST_ANGLE_RAD: f32 = 0.105;
pub const LIST_ROLL_RATE_RAD_PER_SEC: f32 = 0.035;
pub const BRIDGE_OUT_SPREAD_MUL: f32 = 1.40;
pub const SCRAMBLE_TRIGGER_RADIUS: f32 = 520.0;
pub const SCRAMBLE_COOLDOWN_SEC: f32 = 28.0;
pub const SCRAMBLE_INITIAL_GRACE_SEC: f32 = 4.0;
pub const SCRAMBLE_WAVE_COUNT: usize = 2;
/// Active AI fighter cap allowing a full 2-interceptor scramble wave above `Large` (`10/side`, PRD 038).
pub const SCRAMBLE_ACTIVE_CAP: usize = 12;
pub const HULL_BREAKUP_DURATION: f32 = 6.5;
const BREAKUP_STAGE_INTERVAL: f32 = 0.42;
const ENGINE_SPARK_INTERVAL: f32 = 0.65;

const HEAVY_TURB_COLOR_VAN: [f32; 4] = [0.22, 0.88, 1.0, 1.0];
const HEAVY_TURB_COLOR_DOM: [f32; 4] = [1.0, 0.24, 0.16, 1.0];
const BREAKUP_ORANGE: [f32; 4] = [1.0, 0.48, 0.12, 1.0];
const ENGINE_SPARK_COL: [f32; 4] = [1.0, 0.42, 0.14, 1.0];

const VANGUARD_TURRET_KINDS: [ExteriorTurretKind; EXTERIOR_TURRET_COUNT] = [
    ExteriorTurretKind::HeavyTurbolaser,
    ExteriorTurretKind::HeavyTurbolaser,
    ExteriorTurretKind::HeavyTurbolaser,
    ExteriorTurretKind::HeavyTurbolaser,
    ExteriorTurretKind::PointDefense,
    ExteriorTurretKind::PointDefense,
    ExteriorTurretKind::PointDefense,
    ExteriorTurretKind::PointDefense,
    ExteriorTurretKind::PointDefense,
    ExteriorTurretKind::PointDefense,
];

const DOMINION_TURRET_KINDS: [ExteriorTurretKind; EXTERIOR_TURRET_COUNT] = [
    ExteriorTurretKind::HeavyTurbolaser,
    ExteriorTurretKind::HeavyTurbolaser,
    ExteriorTurretKind::HeavyTurbolaser,
    ExteriorTurretKind::HeavyTurbolaser,
    ExteriorTurretKind::HeavyTurbolaser,
    ExteriorTurretKind::HeavyTurbolaser,
    ExteriorTurretKind::HeavyTurbolaser,
    ExteriorTurretKind::PointDefense,
    ExteriorTurretKind::PointDefense,
    ExteriorTurretKind::PointDefense,
];

const BREAKUP_LOCAL_ANCHORS: [[f32; 3]; 6] = [
    [0.0, 12.0, -165.0],
    [-42.0, 8.0, -40.0],
    [38.0, 16.0, 20.0],
    [0.0, 48.0, 122.0],
    [-48.0, 10.0, 140.0],
    [28.0, -4.0, 188.0],
];

const ENGINE_BELL_LOCALS: [[f32; 3]; 5] = [
    [0.0, 0.0, 206.0],
    [-30.0, 0.0, 205.5],
    [30.0, 0.0, 205.5],
    [-53.0, 6.0, 203.0],
    [53.0, 6.0, 203.0],
];

/// Asymmetric *Battlefront II*-style flagship loadout and durability profile.
#[derive(Debug, Clone, Copy)]
pub struct FlagshipProfile {
    pub max_shield: f32,
    pub shield_regen_rate: f32,
    pub max_hull: f32,
    /// `[ShieldGenerator, Bridge, Engines, Turrets]`.
    pub subsystem_hp: [f32; 4],
    pub broadside_cooldown: f32,
    pub broadside_volley: usize,
    pub turret_kinds: [ExteriorTurretKind; EXTERIOR_TURRET_COUNT],
}

impl FlagshipProfile {
    #[inline]
    pub const fn for_faction(faction: Faction) -> Self {
        match faction {
            // IDS SOVEREIGN: Heavy Broadside Dreadnought
            Faction::Dominion => Self {
                max_shield: 650.0,
                shield_regen_rate: 28.0,
                max_hull: 2450.0,
                subsystem_hp: [700.0, 900.0, 860.0, 650.0],
                broadside_cooldown: 3.8,
                broadside_volley: 3,
                turret_kinds: DOMINION_TURRET_KINDS,
            },
            // VCS RESOLUTE: Defensive Shield Bastion
            _ => Self {
                max_shield: 1100.0,
                shield_regen_rate: 52.0,
                max_hull: 1850.0,
                subsystem_hp: [840.0, 760.0, 720.0, 650.0],
                broadside_cooldown: 4.8,
                broadside_volley: 2,
                turret_kinds: VANGUARD_TURRET_KINDS,
            },
        }
    }
}

/// High-priority tactical alert emitted by capital ship transitions.
#[derive(Debug, Clone, Copy)]
pub struct CruiserAlert {
    pub text: &'static str,
    pub duration: f32,
    pub priority: u8,
}

#[inline]
fn push_best_alert(slot: &mut Option<CruiserAlert>, cand: CruiserAlert) {
    if slot.is_none_or(|cur| cand.priority >= cur.priority) {
        *slot = Some(cand);
    }
}

/// Fire-control spread multiplier: `1.0` with Bridge intact, `1.40` (`+40%`) when destroyed.
#[inline]
pub const fn fcs_spread_multiplier(bridge_alive: bool) -> f32 {
    if bridge_alive {
        1.0
    } else {
        BRIDGE_OUT_SPREAD_MUL
    }
}

/// Cruiser-local target dispersion box `(x, y, z)` for cross-space broadside salvos.
#[inline]
pub fn broadside_target_spread(bridge_alive: bool) -> Vec3 {
    Vec3::new(44.0, 24.0, 115.0) * fcs_spread_multiplier(bridge_alive)
}

/// Returns `(light_rgba, intensity_mul, is_red_alert)` for interior cruiser lighting.
/// Shifts into dramatic flickering red emergency lighting when `Bridge` is destroyed.
#[inline]
pub fn interior_light_state(ship: &CapitalShip, time: f32) -> ([f32; 4], f32, bool) {
    if ship.bridge_alive() {
        let fc = ship.faction.color();
        (
            [
                lerp(fc[0], 1.0, 0.45),
                lerp(fc[1], 1.0, 0.45),
                lerp(fc[2], 1.0, 0.45),
                0.90,
            ],
            1.0,
            false,
        )
    } else {
        let pulse = 0.5 + 0.5 * (time * 6.4).sin();
        let glitch = if (time * 23.0).sin() > 0.72 {
            0.35
        } else {
            1.0
        };
        let intensity = (0.55 + 1.05 * pulse) * glitch;
        ([1.0, 0.08, 0.06, 0.96], intensity, true)
    }
}

/// Returns normalized aft ion plume glow multiplier (`0.0` when `Engines` are destroyed).
#[inline]
pub fn engine_plume_intensity(ship: &CapitalShip, time: f32) -> f32 {
    if ship.engines_alive() && ship.hull > 0.0 {
        0.90 + 0.12 * (time * 14.0 + ship.id as f32).sin()
    } else {
        0.0
    }
}

#[inline]
fn subsystem_alive_mask(ship: &CapitalShip) -> u8 {
    let mut mask = 0u8;
    for (i, sub) in ship.subsystems.iter().enumerate() {
        if !sub.destroyed {
            mask |= 1 << i;
        }
    }
    mask
}

/// Steps all live Capital Cruiser dynamics with zero heap allocations:
/// subsystem transition VFX/alerts, one-shot `-45` ticket shock & breakup chain explosions,
/// smooth `~6 deg` damaged list tilt, shield regen, broadside duels, and hangar scrambles.
#[inline(never)]
pub fn step_capital_ship_dynamics(
    dt: f32,
    time: f32,
    apply_match_shock: bool,
    world: &mut World,
    rng: &mut Rng,
    state: &mut MatchState<'_>,
) -> Option<CruiserAlert> {
    let ship_count = world.capital_ships.len();
    if ship_count == 0 {
        return None;
    }

    let listener_near_orbit = state.listener_pos.y > 1600.0
        || world
            .capital_ships
            .iter()
            .any(|c| c.is_in_interior(state.listener_pos));

    // Snapshot airborne fighters and boarded troopers on the stack (zero heap allocation).
    #[derive(Clone, Copy)]
    struct FighterSnap {
        pos: Vec3,
        faction: Faction,
        is_player: bool,
    }
    let mut fighters = [FighterSnap {
        pos: Vec3::ZERO,
        faction: Faction::Neutral,
        is_player: false,
    }; 48];
    let mut fighter_n = 0usize;
    let mut active_ai_by_fac = [0usize; 2];
    for f in &world.starfighters {
        if !f.alive || f.pilot == PilotKind::Parked {
            continue;
        }
        if f.pilot == PilotKind::Ai {
            match f.faction {
                Faction::Vanguard => active_ai_by_fac[0] += 1,
                Faction::Dominion => active_ai_by_fac[1] += 1,
                Faction::Neutral => {}
            }
        }
        if fighter_n < fighters.len() {
            fighters[fighter_n] = FighterSnap {
                pos: f.position,
                faction: f.faction,
                is_player: f.pilot == PilotKind::Player,
            };
            fighter_n += 1;
        }
    }

    // Track enemy boarder presence per cruiser (up to 2 cruisers).
    let mut boarder_present = [false; 2];
    let mut player_boarder = [false; 2];
    for t in &world.troopers {
        if !t.alive || t.in_vehicle() {
            continue;
        }
        if let Some(ci) = t.on_cruiser_hangar
            && let Some(ship) = world.capital_ships.get(ci)
            && t.faction != ship.faction
            && ci < 2
        {
            boarder_present[ci] = true;
            if t.is_player {
                player_boarder[ci] = true;
            }
        }
    }

    // Fixed stack queues for deferred FX, projectiles, and scrambles so borrows stay disjoint.
    let mut pending_exps: [(Vec3, f32, [f32; 4], f32); 16] = [(Vec3::ZERO, 0.0, [0.0; 4], 0.0); 16];
    let mut exp_n = 0usize;
    let mut push_fx = |pos: Vec3, r: f32, col: [f32; 4], dur: f32| {
        if exp_n < pending_exps.len() {
            pending_exps[exp_n] = (pos, r, col, dur);
            exp_n += 1;
        }
    };

    let mut pending_projs: [Option<Projectile>; 12] = [const { None }; 12];
    let mut proj_n = 0usize;

    #[derive(Clone, Copy)]
    struct ScrambleReq {
        faction: Faction,
        positions: [Vec3; SCRAMBLE_WAVE_COUNT],
        exit_dir: Vec3,
        count: usize,
    }
    let mut scrambles: [Option<ScrambleReq>; 2] = [None, None];
    let mut scramble_n = 0usize;

    let mut alert: Option<CruiserAlert> = None;

    for ci in 0..ship_count {
        let enemy_info = if ship_count >= 2 {
            let ei = 1 - ci;
            let e = &world.capital_ships[ei];
            Some((e.position, e.rotation, e.hull > 0.0))
        } else {
            None
        };

        let ship = &mut world.capital_ships[ci];
        let profile = FlagshipProfile::for_faction(ship.faction);
        let fc = ship.faction.color();
        let ship_name = ship.name;
        let ship_fac = ship.faction;
        let ship_pos = ship.position;

        ship.shield_flash = (ship.shield_flash - dt).max(0.0);
        for sub in &mut ship.subsystems {
            sub.hit_flash = (sub.hit_flash - dt).max(0.0);
            if sub.destroyed {
                sub.smoke_timer -= dt;
            }
        }

        // 1. Subsystem alive -> destroyed transition effects & alerts
        let cur_mask = subsystem_alive_mask(ship);
        let lost_mask = ship.prev_sub_alive_mask & !cur_mask;
        ship.prev_sub_alive_mask = cur_mask;

        if (lost_mask & (1 << 0)) != 0 {
            ship.shield = 0.0;
            ship.shield_flash = 0.65;
            push_fx(ship_pos, 96.0, fc, 1.35);
            push_fx(
                ship.subsystem_world_pos(0),
                42.0,
                [fc[0], fc[1], fc[2], 1.0],
                1.05,
            );
            state.push_spatial_sound(SoundEvent::ShieldHit, ship_pos, 300.0, 1800.0);
            push_best_alert(
                &mut alert,
                CruiserAlert {
                    text: if ci == 0 {
                        "VCS RESOLUTE SHIELDS COLLAPSED"
                    } else {
                        "IDS SOVEREIGN SHIELDS COLLAPSED"
                    },
                    duration: 4.0,
                    priority: 2,
                },
            );
        }
        if (lost_mask & (1 << 1)) != 0 {
            push_best_alert(
                &mut alert,
                CruiserAlert {
                    text: if ci == 0 {
                        "VCS RESOLUTE BRIDGE DESTROYED // FCS DEGRADED"
                    } else {
                        "IDS SOVEREIGN BRIDGE DESTROYED // FCS DEGRADED"
                    },
                    duration: 4.5,
                    priority: 3,
                },
            );
        }
        if (lost_mask & (1 << 2)) != 0 {
            for &bell in &ENGINE_BELL_LOCALS[..3] {
                push_fx(
                    ship.local_to_world(Vec3::from_array(bell)),
                    22.0,
                    ENGINE_SPARK_COL,
                    1.0,
                );
            }
            push_best_alert(
                &mut alert,
                CruiserAlert {
                    text: if ci == 0 {
                        "VCS RESOLUTE ENGINES DESTROYED"
                    } else {
                        "IDS SOVEREIGN ENGINES DESTROYED"
                    },
                    duration: 4.0,
                    priority: 2,
                },
            );
        }
        if (lost_mask & (1 << 3)) != 0 {
            push_best_alert(
                &mut alert,
                CruiserAlert {
                    text: if ci == 0 {
                        "VCS RESOLUTE TURRETS OFFLINE"
                    } else {
                        "IDS SOVEREIGN TURRETS OFFLINE"
                    },
                    duration: 4.0,
                    priority: 2,
                },
            );
        }

        // 2. One-shot -45 Ticket Shock on Cruiser Cripple (hull -> 0.0)
        if apply_match_shock && ship.hull <= 0.0 && !ship.destroyed_notified {
            ship.destroyed_notified = true;
            ship.hull = 0.0;
            ship.shield = 0.0;
            ship.hull_breakup_timer = HULL_BREAKUP_DURATION;
            ship.breakup_stage_accum = 0.0;
            state.penalize_faction(ship_fac, CRIPPLE_TICKET_SHOCK);
            if ship.player_contributed {
                *state.kill_marker = (*state.kill_marker).max(0.85);
                state.push_score("CRUISER CRIPPLED", CRIPPLE_PLAYER_SCORE, ship_fac.enemy());
                state
                    .push_dual_override_haptic(HapticCue::KillConfirm, HapticCue::SubsystemDestroy);
            }
            state.push_feed_parts(&[ship_name, " CRIPPLED (-45 TICKETS)"], ship_fac.enemy());
            push_fx(ship_pos, 88.0, BREAKUP_ORANGE, 2.4);
            if let Some(mut cue) = spatialize_cue(
                SoundEvent::Explosion,
                ship_pos,
                state.listener_pos,
                state.listener_right,
                450.0,
                2400.0,
            ) {
                cue.pitch_mul = 0.58;
                state.sounds.push(cue);
            }
            push_best_alert(
                &mut alert,
                CruiserAlert {
                    text: if ci == 0 {
                        "VCS RESOLUTE CRIPPLED // -45 TICKETS"
                    } else {
                        "IDS SOVEREIGN CRIPPLED // -45 TICKETS"
                    },
                    duration: 5.5,
                    priority: 4,
                },
            );
        }

        // 3. Multi-stage bow/mid/stern breakup chain explosions
        if ship.hull_breakup_timer > 0.0 {
            ship.hull_breakup_timer = (ship.hull_breakup_timer - dt).max(0.0);
            ship.breakup_stage_accum += dt;
            if ship.breakup_stage_accum >= BREAKUP_STAGE_INTERVAL {
                ship.breakup_stage_accum -= BREAKUP_STAGE_INTERVAL;
                let stage = ((HULL_BREAKUP_DURATION - ship.hull_breakup_timer)
                    / BREAKUP_STAGE_INTERVAL) as usize;
                let anchor = BREAKUP_LOCAL_ANCHORS[stage % BREAKUP_LOCAL_ANCHORS.len()];
                let blast_pos = ship.local_to_world(Vec3::from_array(anchor));
                let radius = 36.0 + ((stage % 3) as f32) * 13.0;
                push_fx(blast_pos, radius, BREAKUP_ORANGE, 1.35);
                if let Some(mut cue) = spatialize_cue(
                    SoundEvent::Explosion,
                    blast_pos,
                    state.listener_pos,
                    state.listener_right,
                    260.0,
                    1800.0,
                ) {
                    cue.pitch_mul = 0.66;
                    state.sounds.push(cue);
                }
            }
        }

        // 4. Smooth longitudinal damaged list tilt (~6 deg / 0.105 rad) when Engines destroyed
        let target_list = if !ship.engines_alive() || ship.destroyed_notified {
            DAMAGED_LIST_ANGLE_RAD
        } else {
            0.0
        };
        if (ship.list_angle - target_list).abs() > 1e-4 {
            let max_step = LIST_ROLL_RATE_RAD_PER_SEC * dt;
            let delta = clamp(target_list - ship.list_angle, -max_step, max_step);
            ship.list_angle += delta;
            ship.rotation =
                (ship.base_rotation * Quat::from_rotation_z(ship.list_angle)).normalize();
        }

        // 5. Periodic sparking stern smoke/fireballs when Engines are destroyed
        if !ship.engines_alive() {
            ship.engine_smoke_timer -= dt;
            if ship.engine_smoke_timer <= 0.0 {
                ship.engine_smoke_timer = ENGINE_SPARK_INTERVAL;
                let bi = ((time * 3.0) as usize + ci) % ENGINE_BELL_LOCALS.len();
                let bp = ship.local_to_world(Vec3::from_array(ENGINE_BELL_LOCALS[bi]));
                push_fx(bp, 14.0, ENGINE_SPARK_COL, 0.85);
            }
        }

        // 6. Asymmetric shield regeneration (zeroed permanently when ShieldGen down or crippled)
        if ship.hull > 0.0 && ship.shield_generator_alive() {
            if ship.shield_regen_delay > 0.0 {
                ship.shield_regen_delay -= dt;
            } else if ship.shield < ship.max_shield {
                ship.shield = (ship.shield + ship.shield_regen_rate * dt).min(ship.max_shield);
            }
        } else {
            ship.shield = 0.0;
        }

        // All active combat systems cease permanently once crippled
        if ship.hull <= 0.0 || ship.destroyed_notified {
            continue;
        }

        let turrets_alive = ship.turrets_alive();
        let bridge_alive = ship.bridge_alive();
        let cd_mul = if turrets_alive { 1.0 } else { 4.0 };

        // Maintain flak_cooldown cadence (anti-fighter fire is driven by exterior auto-turrets)
        ship.flak_cooldown -= dt;
        if ship.flak_cooldown <= 0.0
            && fighters[..fighter_n]
                .iter()
                .any(|f| f.faction != ship_fac && f.pos.distance(ship_pos) < 680.0)
        {
            ship.flak_cooldown = rng.range_f32(0.75, 1.35) * cd_mul;
        }

        // 7. Cross-space Heavy Turbolaser Broadside Duel salvos
        ship.broadside_cooldown -= dt;
        if ship.broadside_cooldown <= 0.0
            && let Some((enemy_pos, enemy_rot, enemy_alive)) = enemy_info
            && enemy_alive
            && ship_pos.distance(enemy_pos) <= BROADSIDES_RANGE
        {
            ship.broadside_cooldown = profile.broadside_cooldown * cd_mul;
            let volley = if turrets_alive {
                profile.broadside_volley
            } else {
                1
            };
            let color = if ship_fac == Faction::Vanguard {
                HEAVY_TURB_COLOR_VAN
            } else {
                HEAVY_TURB_COLOR_DOM
            };
            let spread = broadside_target_spread(bridge_alive);
            let mut fired_any = false;
            let mut first_origin = ship_pos;

            for b in 0..volley {
                if proj_n >= pending_projs.len() {
                    break;
                }
                let side = if (b + ci).is_multiple_of(2) {
                    -1.0
                } else {
                    1.0
                };
                let local_origin = Vec3::new(
                    side * rng.range_f32(48.0, 66.0),
                    rng.range_f32(20.0, 27.0),
                    rng.range_f32(-60.0, 102.0),
                );
                let origin = ship.local_to_world(local_origin);
                if !fired_any {
                    first_origin = origin;
                    fired_any = true;
                }
                let target_local = Vec3::new(
                    rng.range_f32(-spread.x, spread.x),
                    rng.range_f32(-spread.y, spread.y),
                    rng.range_f32(-spread.z, spread.z),
                );
                let target_world = enemy_pos + enemy_rot.mul_vec3(target_local);
                let dir = (target_world - origin).normalize_or_zero();
                pending_projs[proj_n] = Some(Projectile {
                    position: origin,
                    origin,
                    velocity: dir * 520.0,
                    faction: ship_fac,
                    kind: ProjectileKind::Turbolaser,
                    owner_is_player: false,
                    source: ProjectileSource::CruiserBroadside,
                    damage: 22.0,
                    splash_radius: 12.0,
                    ttl: 3.2,
                    max_ttl: 3.2,
                    scale: Vec3::new(7.5, 7.5, 22.0),
                    color,
                    homing_target: None,
                });
                proj_n += 1;
                push_fx(origin, 12.0, color, 0.28);
            }

            if fired_any
                && listener_near_orbit
                && let Some(mut cue) = spatialize_cue(
                    SoundEvent::HeavyFire,
                    first_origin,
                    state.listener_pos,
                    state.listener_right,
                    320.0,
                    1800.0,
                )
            {
                cue.pitch_mul = 0.52;
                state.sounds.push(cue);
            }
        }

        // 8. Dynamic Hangar Defense Interceptor Scrambles
        ship.scramble_cooldown = (ship.scramble_cooldown - dt).max(0.0);
        if ship.scramble_cooldown <= 0.0 {
            let mut threat = ci < 2 && boarder_present[ci];
            let mut player_triggered = ci < 2 && player_boarder[ci];
            let r2 = SCRAMBLE_TRIGGER_RADIUS * SCRAMBLE_TRIGGER_RADIUS;
            for f in &fighters[..fighter_n] {
                if f.faction == ship_fac || f.faction == Faction::Neutral {
                    continue;
                }
                if f.pos.distance_squared(ship_pos) <= r2 {
                    threat = true;
                    if f.is_player {
                        player_triggered = true;
                    }
                }
            }
            if threat {
                let fac_idx = usize::from(ship_fac != Faction::Vanguard);
                let active_def = active_ai_by_fac[fac_idx];
                if active_def < SCRAMBLE_ACTIVE_CAP && scramble_n < scrambles.len() {
                    let count = (SCRAMBLE_ACTIVE_CAP - active_def).min(SCRAMBLE_WAVE_COUNT);
                    let exit_dir = ship.rotation.right().normalize_or_zero();
                    let positions = [
                        ship.local_to_world(Vec3::new(36.0, -4.0, 14.0)),
                        ship.local_to_world(Vec3::new(36.0, -4.0, 30.0)),
                    ];
                    scrambles[scramble_n] = Some(ScrambleReq {
                        faction: ship_fac,
                        positions,
                        exit_dir,
                        count,
                    });
                    scramble_n += 1;
                    active_ai_by_fac[fac_idx] += count;
                    ship.scramble_cooldown = SCRAMBLE_COOLDOWN_SEC;
                    if player_triggered {
                        push_best_alert(
                            &mut alert,
                            CruiserAlert {
                                text: "ENEMY INTERCEPTORS SCRAMBLED",
                                duration: 3.8,
                                priority: 1,
                            },
                        );
                        AudioCue::push_ui_pitched(state.sounds, SoundEvent::MissileLaunch, 0.88);
                    }
                }
            }
        }
    }

    for &(pos, r, col, dur) in &pending_exps[..exp_n] {
        push_explosion(&mut world.explosions, &pos, r, &col, dur);
    }
    for slot in &mut pending_projs[..proj_n] {
        if let Some(p) = slot.take() {
            world.spawn_projectile(p);
        }
    }
    for req in scrambles[..scramble_n].iter().flatten() {
        spawn_scrambled_wing(
            world,
            req.faction,
            &req.positions[..req.count],
            req.exit_dir,
        );
    }

    alert
}

#[inline(never)]
fn spawn_scrambled_wing(world: &mut World, faction: Faction, positions: &[Vec3], exit_dir: Vec3) {
    let rot = Quat::looking_to(exit_dir, Vec3::Y);
    let yaw = (-exit_dir.x).atan2(-exit_dir.z);
    let pitch = clamp(exit_dir.y, -0.99, 0.99).asin();

    for &pos in positions {
        // Reuse dead AI slot of the same faction first to keep starfighter storage bounded.
        if let Some(slot) = world
            .starfighters
            .iter_mut()
            .find(|f| !f.alive && f.pilot == PilotKind::Ai && f.faction == faction)
        {
            slot.alive = true;
            slot.chassis_faction = faction;
            slot.health = slot.max_health;
            slot.shield = slot.max_shield;
            slot.position = pos;
            slot.rotation = rot;
            slot.yaw = yaw;
            slot.pitch = pitch;
            slot.roll = 0.0;
            slot.visual_bank = 0.0;
            slot.speed = 165.0;
            slot.velocity = exit_dir * 165.0;
            slot.throttle = 0.92;
            slot.fire_cooldown = 0.8;
            slot.decision_timer = 18.0;
            slot.ai_role = FighterAiRole::OrbitalDogfight;
            slot.respawn_timer = 0.0;
            continue;
        }

        let id = world.next_entity_id;
        world.next_entity_id += 1;
        let mut f = Starfighter::new_ai(id, faction, pos, FighterAiRole::OrbitalDogfight, 0.0, 2);
        f.rotation = rot;
        f.yaw = yaw;
        f.pitch = pitch;
        f.speed = 165.0;
        f.velocity = exit_dir * 165.0;
        f.throttle = 0.92;
        f.fire_cooldown = 0.8;
        f.decision_timer = 18.0;
        world.starfighters.push(f);
    }
}

/// Steps shipboard Cruiser Marine Defenders inside `VCS RESOLUTE` and `IDS SOVEREIGN` (PRD 024).
/// Marines patrol hangar doorways and Fore/Aft corridors, engage boarding intruders with interior
/// wall LOS checks (respecting Infiltrator Optical Camo > 8m), and respawn while cruiser lives.
#[inline(never)]
pub(super) fn step_cruiser_marines(
    dt: f32,
    time: f32,
    world: &mut World,
    listener_pos: Vec3,
    listener_right: Vec3,
    sounds: &mut Vec<AudioCue>,
) {
    let patrol_pairs = &crate::world::MARINE_PATROL_PAIRS;
    let count = world.troopers.len();
    for idx in 1..count {
        let Some(ci) = world.troopers[idx].cruiser_home else {
            continue;
        };
        let slot = world.troopers[idx].target_cp % patrol_pairs.len();
        let ship_alive = world.capital_ships.get(ci).is_some_and(|c| c.hull > 0.0);

        if !world.troopers[idx].alive {
            world.troopers[idx].respawn_timer -= dt;
            if world.troopers[idx].respawn_timer <= 0.0 && ship_alive {
                let spawn_pos =
                    world.capital_ships[ci].local_to_world(Vec3::from_array(patrol_pairs[slot].0));
                let cls = world.troopers[idx].class;
                let t = &mut world.troopers[idx];
                t.apply_class(cls);
                t.alive = true;
                t.position = spawn_pos;
                t.velocity = Vec3::ZERO;
                t.grounded = true;
                t.on_cruiser_hangar = Some(ci);
                t.spawn_invuln_timer = 1.0;
            }
            continue;
        }

        let (faction, class, pos, cur_yaw, fire_cd, strafe_sign) = {
            let t = &mut world.troopers[idx];
            t.fire_cooldown = (t.fire_cooldown - dt).max(0.0);
            t.hit_flash = (t.hit_flash - dt).max(0.0);
            t.spawn_invuln_timer = (t.spawn_invuln_timer - dt).max(0.0);
            let m_regen =
                crate::world::FactionProfile::for_faction(t.faction).shield_regen_rate * 0.65;
            shields::tick_riot_shield(t, dt);
            if t.shield_regen_delay > 0.0 {
                t.shield_regen_delay -= dt;
            } else if t.shield < t.max_shield {
                t.shield = (t.shield + m_regen * dt).min(t.max_shield);
            }
            (
                t.faction,
                t.class,
                t.position,
                t.yaw,
                t.fire_cooldown,
                t.strafe_sign,
            )
        };
        let eye = pos + Vec3::new(0.0, 1.58, 0.0);

        // Scan for visible enemy boarders inside the same cruiser (respects Optical Camo > 8m!)
        let mut target: Option<(Vec3, f32, bool)> = None;
        for (oi, other) in world.troopers.iter().enumerate() {
            if oi == idx
                || !other.alive
                || other.in_vehicle()
                || other.faction == faction
                || other.on_cruiser_hangar != Some(ci)
            {
                continue;
            }
            let d = pos.distance(other.position);
            if d > 110.0 || other.is_hidden_from_at(d) {
                continue;
            }
            let enemy_eye = other.position + Vec3::new(0.0, 1.35, 0.0);
            let los = world.has_line_of_sight(eye, enemy_eye);
            if target.is_none_or(|(_, bd, blos)| (los && !blos) || (los == blos && d < bd)) {
                target = Some((enemy_eye, d, los));
            }
        }

        let (p_a, p_b) = patrol_pairs[slot];
        let phase = 0.5 + 0.5 * (time * 0.42 + (idx as f32) * 1.7).sin();
        let patrol_local = Vec3::from_array(p_a).lerp(Vec3::from_array(p_b), phase);
        let patrol_world = world.capital_ships[ci].local_to_world(patrol_local);

        let (move_dir, look_dir, want_fire) = if let Some((tgt_pos, dist, los)) = target {
            let to_t = (tgt_pos - eye).normalize_or_zero();
            let flat = Vec3::new(to_t.x, 0.0, to_t.z).normalize_or_zero();
            let right = Vec3::new(-flat.z, 0.0, flat.x);
            let md = if !los || dist > 26.0 {
                flat
            } else if dist < 10.0 {
                (-flat * 0.5 + right * strafe_sign).normalize_or_zero()
            } else {
                right * strafe_sign
            };
            (md, to_t, los && dist <= 85.0)
        } else {
            let to_p = patrol_world - pos;
            let flat = Vec3::new(to_p.x, 0.0, to_p.z);
            if flat.length_squared() > 2.25 {
                let d = flat.normalize_or_zero();
                (d, d, false)
            } else {
                (Vec3::ZERO, Vec3::ZERO, false)
            }
        };

        let speed = if target.is_some() { 7.5 } else { 5.2 };
        let desired_vel = Vec3::new(
            move_dir.x * speed,
            world.troopers[idx].velocity.y - 24.0 * dt,
            move_dir.z * speed,
        );
        let mv = crate::physics::move_and_slide_infantry(
            world,
            pos,
            desired_vel,
            dt,
            0.62,
            1.85,
            true,
            1150.0,
        );
        let next_yaw = if look_dir.length_squared() > 0.01 {
            let ty = (-look_dir.x).atan2(-look_dir.z);
            wrap_angle_rad(cur_yaw + wrap_angle_rad(ty - cur_yaw) * clamp(dt * 9.0, 0.0, 1.0))
        } else {
            cur_yaw
        };
        let next_pitch = if look_dir.length_squared() > 0.01 {
            clamp(look_dir.y, -0.65, 0.65).asin()
        } else {
            0.0
        };

        {
            let t = &mut world.troopers[idx];
            t.position = mv.position;
            t.velocity = mv.velocity;
            t.grounded = mv.grounded;
            t.on_cruiser_hangar = mv.on_cruiser_hangar.or(Some(ci));
            t.ai_state = if target.is_some() {
                crate::world::InfantryAiState::EngageTarget
            } else {
                crate::world::InfantryAiState::CapturePost
            };
            t.yaw = next_yaw;
            t.pitch = next_pitch;
            t.walk_phase += Vec2::new(mv.velocity.x, mv.velocity.z).length() * dt * 1.15;
        }

        if want_fire && fire_cd <= 0.0 {
            let m_prof = crate::world::FactionProfile::for_faction(faction);
            let (base_cd, base_dmg, kind, col) = if class == InfantryClass::Heavy {
                (
                    0.22,
                    11.0,
                    ProjectileKind::HeavyBolt,
                    if faction == Faction::Vanguard {
                        [0.24, 0.86, 1.0, 1.0]
                    } else {
                        [1.0, 0.30, 0.22, 1.0]
                    },
                )
            } else {
                (
                    0.34,
                    14.0,
                    ProjectileKind::InfantryBlaster,
                    if faction == Faction::Vanguard {
                        [0.26, 0.90, 1.0, 1.0]
                    } else {
                        [1.0, 0.34, 0.24, 1.0]
                    },
                )
            };
            let cd = base_cd * m_prof.rof_cd_mul;
            let dmg = base_dmg * m_prof.damage_mul;
            world.troopers[idx].fire_cooldown = cd;
            let muzzle = mv.position + Vec3::new(0.0, 1.52, 0.0) + look_dir * 0.75;
            world.spawn_projectile(Projectile {
                position: muzzle,
                origin: muzzle,
                velocity: look_dir * 220.0,
                faction,
                kind,
                owner_is_player: false,
                source: ProjectileSource::CruiserMarine,
                damage: dmg,
                splash_radius: 0.0,
                ttl: 1.2,
                max_ttl: 1.2,
                scale: Vec3::new(0.68, 0.68, 1.45),
                color: col,
                homing_target: None,
            });
            if let Some(cue) = spatialize_cue(
                SoundEvent::BlasterFire,
                muzzle,
                listener_pos,
                listener_right,
                16.0,
                130.0,
            ) {
                sounds.push(cue);
            }
        }
    }
}
