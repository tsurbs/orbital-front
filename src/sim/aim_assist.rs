//! Standard 4-pillar console & mobile aim assist for Controller and Touch players (PRD 060).
//!
//! Strictly disabled for Mouse & Keyboard (`!input.aim_assist_eligible()`) and when
//! `controls.aim_assist == AimAssistLevel::Off`. Zero per-frame heap allocations.

use crate::controls::AimAssistLevel;
use crate::math::{PI, TAU, Vec3, clamp, lerp, smoothstep};
use crate::net::protocol::{
    STATE_ALIVE, STATE_CLOAKED, VEHICLE_FOOT, VEHICLE_HOVER_TANK, VEHICLE_STARFIGHTER,
};
use crate::sim::multiplayer::RemotePlayerInterp;
use crate::types::Faction;
use crate::world::{CLOAK_DETECT_DIST, World};

/// Chest / upper center-of-mass height above trooper feet (never auto-headshot).
pub const INFANTRY_CHEST_Y: f32 = 1.12;
const ADS_SNAP_DURATION: f32 = 0.16;
const ADS_SNAP_COOLDOWN: f32 = 0.45;
const ADS_SNAP_BASE_COVERAGE: f32 = 0.55;

/// Zero-allocation view of live multiplayer remote players passed into aim-assist queries.
#[derive(Clone, Copy)]
pub struct AimAssistRemotes<'a> {
    pub remotes: &'a [RemotePlayerInterp],
    pub mp_time: f32,
}

impl AimAssistRemotes<'static> {
    pub const EMPTY: Self = Self {
        remotes: &[],
        mp_time: 0.0,
    };
}

/// Persistent per-player aim-assist state (ADS edge, snap interpolation, cooldown).
#[derive(Debug, Clone, Copy, Default)]
pub struct AimAssistState {
    pub prev_aiming: bool,
    pub ads_snap_cooldown: f32,
    pub snap_timer: f32,
    pub snap_duration: f32,
    pub snap_rem_yaw: f32,
    pub snap_rem_pitch: f32,
}

impl AimAssistState {
    #[inline]
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    #[inline]
    pub fn clear_snap(&mut self) {
        self.snap_timer = 0.0;
        self.snap_duration = 0.0;
        self.snap_rem_yaw = 0.0;
        self.snap_rem_pitch = 0.0;
    }
}

/// Resolved hostile aim-assist target inside a visibility cone.
#[derive(Debug, Clone, Copy)]
pub struct AssistTarget {
    pub pos: Vec3,
    pub dist: f32,
    pub angle_rad: f32,
}

/// Active player domain controlling candidate types and interior LOS rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssistDomain {
    Infantry { cruiser_idx: Option<usize> },
    HoverTank { self_tank_id: u32 },
    Starfighter { self_ship_id: u32 },
}

/// Per-tick look assist result (slowdown multiplier + gentle rotational/snap deltas).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AssistLookOutput {
    pub slowdown: f32,
    pub yaw_delta: f32,
    pub pitch_delta: f32,
}

impl AssistLookOutput {
    pub const NONE: Self = Self {
        slowdown: 1.0,
        yaw_delta: 0.0,
        pitch_delta: 0.0,
    };
}

/// Per-tick infantry aim-assist parameters.
#[derive(Debug, Clone, Copy)]
pub struct InfantryAssistParams {
    pub dt: f32,
    pub eligible: bool,
    pub level: AimAssistLevel,
    pub origin: Vec3,
    pub aim_dir: Vec3,
    pub cur_yaw: f32,
    pub cur_pitch: f32,
    pub faction: Faction,
    pub cruiser_idx: Option<usize>,
    pub is_marksman: bool,
    pub ads_factor: f32,
    pub wants_aim: bool,
    pub is_firing: bool,
    pub move_mag: f32,
    pub look_mag: f32,
    pub user_yaw_delta: f32,
    pub user_pitch_delta: f32,
}

/// Per-tick vehicle (Hover Tank / Starfighter) aim-assist parameters.
#[derive(Debug, Clone, Copy)]
pub struct VehicleAssistParams {
    pub dt: f32,
    pub eligible: bool,
    pub level: AimAssistLevel,
    pub origin: Vec3,
    pub aim_dir: Vec3,
    pub cur_yaw: f32,
    pub cur_pitch: f32,
    pub faction: Faction,
    pub is_firing: bool,
    pub move_mag: f32,
    pub look_mag: f32,
}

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

#[inline]
fn aim_angles_to(origin: Vec3, target: Vec3, cur_yaw: f32, cur_pitch: f32) -> (f32, f32) {
    let dir = (target - origin).normalize_or_zero();
    if dir.length_squared() < 1e-6 {
        return (0.0, 0.0);
    }
    let target_yaw = (-dir.x).atan2(-dir.z);
    let target_pitch = clamp(dir.y.asin(), -1.28, 1.28);
    (wrap_angle(target_yaw - cur_yaw), target_pitch - cur_pitch)
}

#[inline]
fn is_hostile(target_fac: Faction, self_fac: Faction) -> bool {
    target_fac != self_fac && target_fac != Faction::Neutral
}

#[inline(never)]
fn target_has_los(
    world: &World,
    origin: Vec3,
    tpos: Vec3,
    internal_cruiser: Option<usize>,
) -> bool {
    if let Some(ci) = internal_cruiser
        && let Some(ship) = world.capital_ships.get(ci)
    {
        let delta = tpos - origin;
        let dist = delta.length();
        if dist < 1e-3 {
            return true;
        }
        let dir = delta / dist;
        return crate::physics::raycast_cruiser_interior(
            ship,
            origin,
            dir,
            (dist - 0.15).max(0.0),
            0.0,
            false,
        )
        .is_none();
    }
    world.has_line_of_sight(origin, tpos)
}

/// Finds the closest-aligned visible hostile target inside `(max_angle_rad, max_range)`.
/// Enforces solid LOS raycast, 8 m Infiltrator cloak cutoff, and chest center aiming.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub fn find_best_target(
    world: &World,
    remotes: AimAssistRemotes<'_>,
    origin: Vec3,
    aim_dir: Vec3,
    fac: Faction,
    domain: AssistDomain,
    max_angle_rad: f32,
    max_range: f32,
) -> Option<AssistTarget> {
    if max_angle_rad <= 1e-5 || max_range <= 1.0 {
        return None;
    }
    let min_cos = max_angle_rad.cos();
    let mut best: Option<AssistTarget> = None;

    let mut consider = |tpos: Vec3, min_dist: f32, internal_cruiser: Option<usize>| {
        let delta = tpos - origin;
        let dist_sq = delta.length_squared();
        if dist_sq < min_dist * min_dist || dist_sq > max_range * max_range {
            return;
        }
        let dist = dist_sq.sqrt();
        let dot = clamp((delta / dist).dot(aim_dir), -1.0, 1.0);
        if dot < min_cos {
            return;
        }
        let angle_rad = dot.acos();
        if angle_rad > max_angle_rad {
            return;
        }
        if let Some(prev) = best
            && angle_rad >= prev.angle_rad
        {
            return;
        }
        if !target_has_los(world, origin, tpos, internal_cruiser) {
            return;
        }
        best = Some(AssistTarget {
            pos: tpos,
            dist,
            angle_rad,
        });
    };

    let (is_fighter, skip_ship_id, skip_tank_id, cruiser_idx) = match domain {
        AssistDomain::Infantry { cruiser_idx } => (false, None, None, cruiser_idx),
        AssistDomain::HoverTank { self_tank_id } => (false, None, Some(self_tank_id), None),
        AssistDomain::Starfighter { self_ship_id } => (true, Some(self_ship_id), None, None),
    };

    // 1. Hostile AI troopers (infantry & hover tank domains; chest center, cloak > 8 m ignored)
    if !is_fighter {
        for t in &world.troopers {
            if !t.alive || t.is_player || t.in_vehicle() || !is_hostile(t.faction, fac) {
                continue;
            }
            let chest = t.position + Vec3::new(0.0, INFANTRY_CHEST_Y, 0.0);
            let dist = chest.distance(origin);
            if t.is_hidden_from_at(dist) {
                continue;
            }
            consider(chest, 1.5, None);
        }
    }

    // 2. Hostile online remote players (foot chest center, tank, or starfighter)
    for r in remotes.remotes {
        if !r.alive || !is_hostile(r.faction, fac) {
            continue;
        }
        let pose = r.sample_pose(remotes.mp_time);
        if (pose.state_flags & STATE_ALIVE) == 0 {
            continue;
        }
        match pose.vehicle_kind {
            VEHICLE_FOOT => {
                if is_fighter {
                    continue;
                }
                let chest = pose.pos + Vec3::new(0.0, INFANTRY_CHEST_Y, 0.0);
                let dist = chest.distance(origin);
                if (pose.state_flags & STATE_CLOAKED) != 0 && dist > CLOAK_DETECT_DIST {
                    continue;
                }
                consider(chest, 1.5, None);
            }
            VEHICLE_HOVER_TANK => {
                consider(pose.pos + Vec3::new(0.0, 1.5, 0.0), 3.0, None);
            }
            VEHICLE_STARFIGHTER => {
                consider(pose.pos, if is_fighter { 12.0 } else { 6.0 }, None);
            }
            _ => {}
        }
    }

    // 3. Hostile Hover Tanks
    for tank in &world.hover_tanks {
        if !tank.alive || skip_tank_id == Some(tank.id) || !is_hostile(tank.faction, fac) {
            continue;
        }
        consider(
            tank.position + Vec3::new(0.0, 1.5, 0.0),
            if is_fighter { 12.0 } else { 3.0 },
            None,
        );
    }

    // 4. Hostile Starfighters
    for ship in &world.starfighters {
        if !ship.alive || skip_ship_id == Some(ship.id) || !is_hostile(ship.faction, fac) {
            continue;
        }
        consider(ship.position, if is_fighter { 12.0 } else { 6.0 }, None);
    }

    // 5. Hostile Capital Cruiser turrets & subsystems (exterior in flight/ground, internal cores when boarded)
    for (ci, cruiser) in world.capital_ships.iter().enumerate() {
        if !is_hostile(cruiser.faction, fac) {
            continue;
        }
        if cruiser_idx == Some(ci) {
            for (si, sub) in cruiser.subsystems.iter().enumerate() {
                if !sub.destroyed {
                    consider(cruiser.internal_subsystem_world_pos_idx(si), 2.0, Some(ci));
                }
            }
        } else {
            for (si, sub) in cruiser.subsystems.iter().enumerate() {
                if !sub.destroyed {
                    consider(cruiser.subsystem_world_pos(si), 10.0, None);
                }
            }
            for (ti, turret) in cruiser.turrets.iter().enumerate() {
                if !turret.destroyed {
                    let tpos = cruiser.turret_world_pos(ti) + cruiser.turret_world_normal(ti) * 1.6;
                    consider(tpos, 10.0, None);
                }
            }
        }
    }

    best
}

/// Evaluates Pillars 1 (Target Slowdown), 2 (Rotational Tracking), and 3 (ADS Snap) for infantry.
#[inline(never)]
pub fn step_infantry_aim_assist(
    world: &World,
    remotes: AimAssistRemotes<'_>,
    state: &mut AimAssistState,
    p: InfantryAssistParams,
) -> AssistLookOutput {
    state.ads_snap_cooldown = (state.ads_snap_cooldown - p.dt).max(0.0);
    let ads_just_pressed = p.wants_aim && !state.prev_aiming;
    state.prev_aiming = p.wants_aim;

    if !p.eligible || p.level == AimAssistLevel::Off {
        state.clear_snap();
        return AssistLookOutput::NONE;
    }

    let max_range = if p.is_marksman { 180.0 } else { 95.0 };
    let outer_rad = if p.is_marksman {
        lerp(11.0f32.to_radians(), 4.5f32.to_radians(), p.ads_factor)
    } else {
        lerp(11.0f32.to_radians(), 8.0f32.to_radians(), p.ads_factor)
    };
    let inner_rad = if p.is_marksman {
        lerp(6.5f32.to_radians(), 3.0f32.to_radians(), p.ads_factor)
    } else {
        lerp(6.5f32.to_radians(), 4.8f32.to_radians(), p.ads_factor)
    };
    let snap_rad = if p.is_marksman {
        4.5f32.to_radians()
    } else {
        7.5f32.to_radians()
    };

    let best = find_best_target(
        world,
        remotes,
        p.origin,
        p.aim_dir,
        p.faction,
        AssistDomain::Infantry {
            cruiser_idx: p.cruiser_idx,
        },
        outer_rad,
        max_range,
    );

    // Pillar 1 — Smooth Target Slowdown (Crosshair Friction)
    let (slowdown, dist_falloff) = if let Some(t) = best {
        let df = 1.0 - smoothstep(max_range * 0.70, max_range, t.dist);
        let radial = 1.0 - smoothstep(0.0, outer_rad, t.angle_rad);
        (lerp(1.0, p.level.min_slowdown(), radial * df), df)
    } else {
        (1.0, 0.0)
    };

    // Pillar 3 — ADS Initial Snap-To-Target (0.45 s cooldown, smooth 0.16 s ease, chest center)
    if ads_just_pressed
        && state.ads_snap_cooldown <= 0.0
        && let Some(t) = best
        && t.angle_rad <= snap_rad
    {
        let (err_yaw, err_pitch) = aim_angles_to(p.origin, t.pos, p.cur_yaw, p.cur_pitch);
        let coverage = clamp(ADS_SNAP_BASE_COVERAGE * p.level.snap_scale(), 0.0, 0.72);
        state.snap_duration = ADS_SNAP_DURATION;
        state.snap_timer = ADS_SNAP_DURATION;
        state.snap_rem_yaw = err_yaw * coverage;
        state.snap_rem_pitch = err_pitch * coverage;
        state.ads_snap_cooldown = ADS_SNAP_COOLDOWN;
    }

    let mut snap_yaw = 0.0f32;
    let mut snap_pitch = 0.0f32;
    let mut snap_active = false;
    if state.snap_timer > 0.0 && state.snap_duration > 1e-4 {
        let flick_cancel = !p.wants_aim
            || p.look_mag > 0.55
            || (p.user_yaw_delta * state.snap_rem_yaw < -0.006)
            || (p.user_pitch_delta * state.snap_rem_pitch < -0.006);
        if flick_cancel {
            state.clear_snap();
        } else {
            let u0 = clamp(1.0 - state.snap_timer / state.snap_duration, 0.0, 1.0);
            let next_t = (state.snap_timer - p.dt).max(0.0);
            let u1 = clamp(1.0 - next_t / state.snap_duration, 0.0, 1.0);
            let ease0 = 1.0 - (1.0 - u0) * (1.0 - u0);
            let ease1 = 1.0 - (1.0 - u1) * (1.0 - u1);
            let rem_ease = (1.0 - ease0).max(1e-4);
            let frac = if next_t <= 0.0 {
                1.0
            } else {
                clamp((ease1 - ease0) / rem_ease, 0.0, 1.0)
            };
            snap_yaw = state.snap_rem_yaw * frac;
            snap_pitch = state.snap_rem_pitch * frac;
            state.snap_rem_yaw -= snap_yaw;
            state.snap_rem_pitch -= snap_pitch;
            state.snap_timer = next_t;
            snap_active = true;
            if next_t <= 0.0 {
                state.clear_snap();
            }
        }
    }

    // Pillar 2 — Rotational Tracking Assist (strictly zero pull when idle/AFK)
    let mut rot_yaw = 0.0f32;
    let mut rot_pitch = 0.0f32;
    let engaged = p.move_mag > 0.12 || p.look_mag > 0.04 || p.is_firing || p.wants_aim;
    if !snap_active
        && engaged
        && let Some(t) = best
        && t.angle_rad <= inner_rad
    {
        let engagement = if p.is_firing || p.wants_aim {
            1.0
        } else {
            smoothstep(0.12, 0.35, p.move_mag).max(smoothstep(0.04, 0.18, p.look_mag))
        };
        let radial = 1.0 - smoothstep(0.0, inner_rad, t.angle_rad);
        let scoped_mul = if p.is_marksman && p.ads_factor > 0.5 {
            0.55
        } else {
            1.0
        };
        let strength = p.level.strength();
        let w = radial * dist_falloff * engagement * strength * scoped_mul;
        if w > 1e-4 {
            let (err_yaw, err_pitch) = aim_angles_to(p.origin, t.pos, p.cur_yaw, p.cur_pitch);
            let max_y = 0.75 * strength * scoped_mul * p.dt;
            let max_p = 0.45 * strength * scoped_mul * p.dt;
            if err_yaw.abs() > 0.0025 {
                let step_y = clamp(err_yaw * 4.5 * w * p.dt, -max_y, max_y);
                rot_yaw = clamp(step_y, -err_yaw.abs(), err_yaw.abs());
            }
            if err_pitch.abs() > 0.0025 {
                let step_p = clamp(err_pitch * 4.5 * w * p.dt, -max_p, max_p);
                rot_pitch = clamp(step_p, -err_pitch.abs(), err_pitch.abs());
            }
        }
    }

    AssistLookOutput {
        slowdown,
        yaw_delta: snap_yaw + rot_yaw,
        pitch_delta: snap_pitch + rot_pitch,
    }
}

/// Evaluates Pillar 4 (Subtle Bullet Magnetism) for direct-fire primary weapons & Hover Tank cannon.
/// Returns `aim` unchanged when ineligible, `Off`, or no visible enemy is inside the tight cone.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub fn apply_bullet_magnetism(
    world: &World,
    remotes: AimAssistRemotes<'_>,
    eligible: bool,
    level: AimAssistLevel,
    origin: Vec3,
    muzzle: Vec3,
    aim: Vec3,
    faction: Faction,
    domain: AssistDomain,
    is_marksman: bool,
    ads_factor: f32,
) -> Vec3 {
    if !eligible || level == AimAssistLevel::Off {
        return aim;
    }
    let (base_cone, max_range) = match domain {
        AssistDomain::Infantry { .. } => {
            let range = if is_marksman { 180.0 } else { 95.0 };
            let cone = if is_marksman {
                lerp(2.2f32.to_radians(), 0.8f32.to_radians(), ads_factor)
            } else {
                lerp(2.2f32.to_radians(), 1.4f32.to_radians(), ads_factor)
            };
            (cone, range)
        }
        AssistDomain::HoverTank { .. } => (1.8f32.to_radians(), 180.0),
        AssistDomain::Starfighter { .. } => return aim,
    };
    let cone_rad = base_cone * level.magnetism_scale();
    let Some(t) = find_best_target(
        world, remotes, origin, aim, faction, domain, cone_rad, max_range,
    ) else {
        return aim;
    };
    let to_target = (t.pos - muzzle).normalize_or_zero();
    if to_target.length_squared() < 1e-6 || to_target.dot(aim) < 0.90 {
        return aim;
    }
    let dist_falloff = 1.0 - smoothstep(max_range * 0.72, max_range, t.dist);
    let radial = 1.0 - smoothstep(0.0, cone_rad, t.angle_rad);
    let blend = clamp(
        radial * dist_falloff * 0.85 * level.strength().min(1.15),
        0.0,
        0.85,
    );
    aim.lerp(to_target, blend).normalize_or_zero()
}

/// Evaluates Hover Tank turret slowdown & soft rotational tracking (controller/touch only).
#[inline(never)]
pub fn step_tank_aim_assist(
    world: &World,
    remotes: AimAssistRemotes<'_>,
    self_tank_id: u32,
    p: VehicleAssistParams,
) -> AssistLookOutput {
    if !p.eligible || p.level == AimAssistLevel::Off {
        return AssistLookOutput::NONE;
    }
    let outer_rad = 10.0f32.to_radians();
    let inner_rad = 6.0f32.to_radians();
    let max_range = 160.0;
    let Some(t) = find_best_target(
        world,
        remotes,
        p.origin,
        p.aim_dir,
        p.faction,
        AssistDomain::HoverTank { self_tank_id },
        outer_rad,
        max_range,
    ) else {
        return AssistLookOutput::NONE;
    };

    let df = 1.0 - smoothstep(max_range * 0.70, max_range, t.dist);
    let radial_outer = 1.0 - smoothstep(0.0, outer_rad, t.angle_rad);
    let min_slow = lerp(1.0, p.level.min_slowdown(), 0.80);
    let slowdown = lerp(1.0, min_slow, radial_outer * df);

    let mut rot_yaw = 0.0f32;
    let mut rot_pitch = 0.0f32;
    let engaged = p.move_mag > 0.12 || p.look_mag > 0.04 || p.is_firing;
    if engaged && t.angle_rad <= inner_rad {
        let engagement = if p.is_firing {
            1.0
        } else {
            smoothstep(0.12, 0.35, p.move_mag).max(smoothstep(0.04, 0.18, p.look_mag))
        };
        let radial = 1.0 - smoothstep(0.0, inner_rad, t.angle_rad);
        let strength = p.level.strength();
        let w = radial * df * engagement * strength;
        if w > 1e-4 {
            let (err_yaw, err_pitch) = aim_angles_to(p.origin, t.pos, p.cur_yaw, p.cur_pitch);
            let max_y = 0.55 * strength * p.dt;
            let max_p = 0.32 * strength * p.dt;
            if err_yaw.abs() > 0.0025 {
                let step_y = clamp(err_yaw * 4.0 * w * p.dt, -max_y, max_y);
                rot_yaw = clamp(step_y, -err_yaw.abs(), err_yaw.abs());
            }
            if err_pitch.abs() > 0.0025 {
                let step_p = clamp(err_pitch * 4.0 * w * p.dt, -max_p, max_p);
                rot_pitch = clamp(step_p, -err_pitch.abs(), err_pitch.abs());
            }
        }
    }

    AssistLookOutput {
        slowdown,
        yaw_delta: rot_yaw,
        pitch_delta: rot_pitch,
    }
}

/// Evaluates Starfighter gentle nose slowdown & soft rotational tracking (controller/touch only).
#[inline(never)]
pub fn step_starfighter_aim_assist(
    world: &World,
    remotes: AimAssistRemotes<'_>,
    self_ship_id: u32,
    p: VehicleAssistParams,
) -> AssistLookOutput {
    if !p.eligible || p.level == AimAssistLevel::Off {
        return AssistLookOutput::NONE;
    }
    let cone_rad = 9.0f32.to_radians();
    let max_range = 480.0;
    let Some(t) = find_best_target(
        world,
        remotes,
        p.origin,
        p.aim_dir,
        p.faction,
        AssistDomain::Starfighter { self_ship_id },
        cone_rad,
        max_range,
    ) else {
        return AssistLookOutput::NONE;
    };

    let df = 1.0 - smoothstep(max_range * 0.72, max_range, t.dist);
    let radial = 1.0 - smoothstep(0.0, cone_rad, t.angle_rad);
    let min_slow = lerp(1.0, p.level.min_slowdown(), 0.65);
    let slowdown = lerp(1.0, min_slow, radial * df);

    let mut rot_yaw = 0.0f32;
    let mut rot_pitch = 0.0f32;
    let engaged = p.move_mag > 0.12 || p.look_mag > 0.04 || p.is_firing;
    if engaged {
        let engagement = if p.is_firing {
            1.0
        } else {
            smoothstep(0.12, 0.35, p.move_mag).max(smoothstep(0.04, 0.18, p.look_mag))
        };
        let strength = p.level.strength();
        let w = radial * df * engagement * strength;
        if w > 1e-4 {
            let (err_yaw, err_pitch) = aim_angles_to(p.origin, t.pos, p.cur_yaw, p.cur_pitch);
            let max_y = 0.48 * strength * p.dt;
            let max_p = 0.36 * strength * p.dt;
            if err_yaw.abs() > 0.0025 {
                let step_y = clamp(err_yaw * 3.5 * w * p.dt, -max_y, max_y);
                rot_yaw = clamp(step_y, -err_yaw.abs(), err_yaw.abs());
            }
            if err_pitch.abs() > 0.0025 {
                let step_p = clamp(err_pitch * 3.5 * w * p.dt, -max_p, max_p);
                rot_pitch = clamp(step_p, -err_pitch.abs(), err_pitch.abs());
            }
        }
    }

    AssistLookOutput {
        slowdown,
        yaw_delta: rot_yaw,
        pitch_delta: rot_pitch,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{Aabb, Quat, QuatExt};
    use crate::net::protocol::{FACTION_DOMINION, FACTION_VANGUARD, RemotePlayerSnap, STATE_ALIVE};
    use crate::terrain_math::{MapOverrides, MapSize, MapSpec};
    use crate::types::{InfantryClass, InputState, Key};
    use crate::world::{FighterAiRole, StructureProp, Trooper, World};

    /// Creates a clean flat open test world with player at `(0, gy, 0)` facing `-Z` (`yaw=0, pitch=0`),
    /// clearing other AI units so each test isolates exact target geometry cleanly.
    fn clean_open_world() -> (World, Vec3) {
        let mut world = World::from_map(MapSpec::generate(
            42,
            MapOverrides {
                map_size: Some(MapSize::Small),
                ..MapOverrides::default()
            },
        ));
        world.structures.clear();
        world.natural_obstacles.clear();
        world.dressing.colliders.clear();
        world.foliage_bushes.clear();
        world.arch.buildings.clear();
        world.arch.boxes.clear();
        world.arch.blast_doors.clear();
        world.troopers.retain(|t| t.is_player);
        world.hover_tanks.clear();
        world.starfighters.clear();

        let gy = world.ground_support_y(0.0, 0.0);
        let p = world.player_mut();
        p.alive = true;
        p.faction = Faction::Vanguard;
        p.class = InfantryClass::Trooper;
        p.position = Vec3::new(0.0, gy, 0.0);
        p.yaw = 0.0;
        p.pitch = 0.0;
        p.in_ship_id = None;
        p.in_tank_id = None;
        p.on_cruiser_hangar = None;
        (world, Vec3::new(0.0, gy, 0.0))
    }

    fn spawn_enemy_trooper(world: &mut World, id: u32, pos: Vec3, faction: Faction) {
        let mut t = Trooper::new(id, false, faction, InfantryClass::Trooper, pos);
        t.alive = true;
        world.troopers.push(t);
    }

    /// Places an enemy trooper at exact horizontal distance `dist` and yaw angle offset `deg`
    /// from `-Z` (so positive `deg` shifts right `+X`, negative `deg` shifts left `-X`) at player eye level.
    fn enemy_pos_at_angle(origin: Vec3, dist: f32, yaw_deg: f32) -> Vec3 {
        let r = yaw_deg.to_radians();
        let dir = Vec3::new(r.sin(), 0.0, -r.cos());
        let chest = origin + dir * dist;
        Vec3::new(chest.x, chest.y - INFANTRY_CHEST_Y, chest.z)
    }

    #[test]
    fn mkb_and_off_level_have_strictly_zero_aim_assist() {
        let (mut world, _) = clean_open_world();
        let origin = world.player().eye_pos();
        let aim = world.player().aim_dir();
        spawn_enemy_trooper(
            &mut world,
            100,
            enemy_pos_at_angle(origin, 25.0, 1.5),
            Faction::Dominion,
        );

        // 1. Mouse & Keyboard (`eligible = false`) with AimAssistLevel::Strong -> ZERO assist!
        let mut st_mkb = AimAssistState::default();
        let out_mkb = step_infantry_aim_assist(
            &world,
            AimAssistRemotes::EMPTY,
            &mut st_mkb,
            InfantryAssistParams {
                dt: 1.0 / 60.0,
                eligible: false,
                level: AimAssistLevel::Strong,
                origin,
                aim_dir: aim,
                cur_yaw: 0.0,
                cur_pitch: 0.0,
                faction: Faction::Vanguard,
                cruiser_idx: None,
                is_marksman: false,
                ads_factor: 0.0,
                wants_aim: true,
                is_firing: true,
                move_mag: 1.0,
                look_mag: 0.3,
                user_yaw_delta: 0.0,
                user_pitch_delta: 0.0,
            },
        );
        assert_eq!(out_mkb, AssistLookOutput::NONE);
        let mag_mkb = apply_bullet_magnetism(
            &world,
            AimAssistRemotes::EMPTY,
            false,
            AimAssistLevel::Strong,
            origin,
            origin + aim * 0.7,
            aim,
            Faction::Vanguard,
            AssistDomain::Infantry { cruiser_idx: None },
            false,
            0.0,
        );
        assert!((mag_mkb - aim).length() < 1e-6);

        // 2. Controller/Touch eligible, but AimAssistLevel::Off -> ZERO assist!
        let mut st_off = AimAssistState::default();
        let out_off = step_infantry_aim_assist(
            &world,
            AimAssistRemotes::EMPTY,
            &mut st_off,
            InfantryAssistParams {
                dt: 1.0 / 60.0,
                eligible: true,
                level: AimAssistLevel::Off,
                origin,
                aim_dir: aim,
                cur_yaw: 0.0,
                cur_pitch: 0.0,
                faction: Faction::Vanguard,
                cruiser_idx: None,
                is_marksman: false,
                ads_factor: 0.0,
                wants_aim: true,
                is_firing: true,
                move_mag: 1.0,
                look_mag: 0.3,
                user_yaw_delta: 0.0,
                user_pitch_delta: 0.0,
            },
        );
        assert_eq!(out_off, AssistLookOutput::NONE);
        let mag_off = apply_bullet_magnetism(
            &world,
            AimAssistRemotes::EMPTY,
            true,
            AimAssistLevel::Off,
            origin,
            origin + aim * 0.7,
            aim,
            Faction::Vanguard,
            AssistDomain::Infantry { cruiser_idx: None },
            false,
            0.0,
        );
        assert!((mag_off - aim).length() < 1e-6);
    }

    #[test]
    fn pillar1_slowdown_scales_across_levels_and_radial_falloff() {
        let (mut world, _) = clean_open_world();
        let origin = world.player().eye_pos();
        let aim = world.player().aim_dir();
        spawn_enemy_trooper(
            &mut world,
            101,
            enemy_pos_at_angle(origin, 25.0, 0.2),
            Faction::Dominion,
        );

        let eval = |level: AimAssistLevel| {
            let mut st = AimAssistState::default();
            step_infantry_aim_assist(
                &world,
                AimAssistRemotes::EMPTY,
                &mut st,
                InfantryAssistParams {
                    dt: 1.0 / 60.0,
                    eligible: true,
                    level,
                    origin,
                    aim_dir: aim,
                    cur_yaw: 0.0,
                    cur_pitch: 0.0,
                    faction: Faction::Vanguard,
                    cruiser_idx: None,
                    is_marksman: false,
                    ads_factor: 0.0,
                    wants_aim: false,
                    is_firing: false,
                    move_mag: 0.0,
                    look_mag: 0.0,
                    user_yaw_delta: 0.0,
                    user_pitch_delta: 0.0,
                },
            )
            .slowdown
        };

        let s_off = eval(AimAssistLevel::Off);
        let s_light = eval(AimAssistLevel::Light);
        let s_std = eval(AimAssistLevel::Standard);
        let s_strong = eval(AimAssistLevel::Strong);

        assert!((s_off - 1.0).abs() < 1e-5);
        assert!(
            s_light > s_std && s_std > s_strong,
            "slowdown must get stronger across Light ({s_light}) > Standard ({s_std}) > Strong ({s_strong})"
        );
        assert!(
            (s_std - 0.52).abs() < 0.03,
            "Standard on-target slowdown ~0.52, got {s_std}"
        );
        assert!(
            (s_light - 0.72).abs() < 0.03,
            "Light on-target slowdown ~0.72, got {s_light}"
        );
        assert!(
            (s_strong - 0.42).abs() < 0.03,
            "Strong on-target slowdown ~0.42, got {s_strong}"
        );
    }

    #[test]
    fn pillar2_rotational_tracking_zero_when_idle_and_tracks_when_strafing() {
        let (mut world, _) = clean_open_world();
        let origin = world.player().eye_pos();
        let aim = world.player().aim_dir();
        // Place enemy 3.5 deg to the right (+X -> negative yaw needed since fwd_x = -sin(yaw))
        spawn_enemy_trooper(
            &mut world,
            102,
            enemy_pos_at_angle(origin, 25.0, 3.5),
            Faction::Dominion,
        );

        let mut st = AimAssistState::default();
        // Idle / AFK -> ZERO rotational pull even though slowdown is active
        let idle = step_infantry_aim_assist(
            &world,
            AimAssistRemotes::EMPTY,
            &mut st,
            InfantryAssistParams {
                dt: 1.0 / 60.0,
                eligible: true,
                level: AimAssistLevel::Standard,
                origin,
                aim_dir: aim,
                cur_yaw: 0.0,
                cur_pitch: 0.0,
                faction: Faction::Vanguard,
                cruiser_idx: None,
                is_marksman: false,
                ads_factor: 0.0,
                wants_aim: false,
                is_firing: false,
                move_mag: 0.0,
                look_mag: 0.0,
                user_yaw_delta: 0.0,
                user_pitch_delta: 0.0,
            },
        );
        assert!(idle.slowdown < 0.9);
        assert_eq!(
            idle.yaw_delta, 0.0,
            "idle must produce zero rotational yaw pull"
        );
        assert_eq!(
            idle.pitch_delta, 0.0,
            "idle must produce zero rotational pitch pull"
        );

        // Actively strafing (`move_mag = 0.8`) -> gently tracks right (yaw_delta < 0)
        let active = step_infantry_aim_assist(
            &world,
            AimAssistRemotes::EMPTY,
            &mut st,
            InfantryAssistParams {
                dt: 1.0 / 60.0,
                eligible: true,
                level: AimAssistLevel::Standard,
                origin,
                aim_dir: aim,
                cur_yaw: 0.0,
                cur_pitch: 0.0,
                faction: Faction::Vanguard,
                cruiser_idx: None,
                is_marksman: false,
                ads_factor: 0.0,
                wants_aim: false,
                is_firing: false,
                move_mag: 0.8,
                look_mag: 0.0,
                user_yaw_delta: 0.0,
                user_pitch_delta: 0.0,
            },
        );
        assert!(
            active.yaw_delta < -1e-4,
            "strafing must track enemy to the right (negative yaw delta), got {}",
            active.yaw_delta
        );
        assert!(
            active.yaw_delta.abs() <= 0.75 * (1.0 / 60.0) + 1e-5,
            "rotational tracking must respect capped angular velocity"
        );
    }

    #[test]
    fn pillar3_ads_snap_eases_to_chest_enforces_cooldown_and_cancels_on_flick() {
        let (mut world, _) = clean_open_world();
        let origin = world.player().eye_pos();
        // Place enemy 5 deg right and slightly below eye level so chest is clearly below head
        let epos = enemy_pos_at_angle(origin, 25.0, 5.0);
        spawn_enemy_trooper(&mut world, 103, epos, Faction::Dominion);

        let dt = 1.0 / 60.0;
        let mut st = AimAssistState::default();
        let mut yaw = 0.0f32;
        let mut pitch = 0.0f32;
        let mut total_snap_yaw = 0.0f32;

        // Hold ADS for 0.18 s (~11 frames) -> snap should smoothly cover ~55% of the 5 deg gap
        for _ in 0..12 {
            let aim = Quat::from_euler_yxz(yaw, pitch, 0.0).forward();
            let out = step_infantry_aim_assist(
                &world,
                AimAssistRemotes::EMPTY,
                &mut st,
                InfantryAssistParams {
                    dt,
                    eligible: true,
                    level: AimAssistLevel::Standard,
                    origin,
                    aim_dir: aim,
                    cur_yaw: yaw,
                    cur_pitch: pitch,
                    faction: Faction::Vanguard,
                    cruiser_idx: None,
                    is_marksman: false,
                    ads_factor: 1.0,
                    wants_aim: true,
                    is_firing: false,
                    move_mag: 0.0,
                    look_mag: 0.0,
                    user_yaw_delta: 0.0,
                    user_pitch_delta: 0.0,
                },
            );
            yaw += out.yaw_delta;
            pitch += out.pitch_delta;
            total_snap_yaw += out.yaw_delta;
        }
        let target_yaw = -5.0f32.to_radians();
        assert!(
            total_snap_yaw < target_yaw * 0.45 && total_snap_yaw > target_yaw * 0.90,
            "ADS snap should smoothly cover ~55% (plus gentle follow), got {} rad vs target {} rad",
            total_snap_yaw,
            target_yaw
        );

        // Verify never auto-headshots: pitch aims near chest (0.0 rad), NOT head (+atan(0.56/25) ~ +0.022 rad)
        let head_pitch = ((epos.y + 1.68) - origin.y).atan2(25.0);
        assert!(
            pitch < head_pitch * 0.5,
            "ADS snap must aim at chest (pitch={pitch}), never auto-headshot (head_pitch={head_pitch})"
        );

        // Release ADS and immediately re-press ADS inside 0.45 s cooldown -> MUST NOT re-snap!
        let _ = step_infantry_aim_assist(
            &world,
            AimAssistRemotes::EMPTY,
            &mut st,
            InfantryAssistParams {
                dt,
                eligible: true,
                level: AimAssistLevel::Standard,
                origin,
                aim_dir: Vec3::NEG_Z,
                cur_yaw: 0.0,
                cur_pitch: 0.0,
                faction: Faction::Vanguard,
                cruiser_idx: None,
                is_marksman: false,
                ads_factor: 0.0,
                wants_aim: false,
                is_firing: false,
                move_mag: 0.0,
                look_mag: 0.0,
                user_yaw_delta: 0.0,
                user_pitch_delta: 0.0,
            },
        );
        assert!(st.ads_snap_cooldown > 0.15);
        let _ = step_infantry_aim_assist(
            &world,
            AimAssistRemotes::EMPTY,
            &mut st,
            InfantryAssistParams {
                dt,
                eligible: true,
                level: AimAssistLevel::Standard,
                origin,
                aim_dir: Vec3::NEG_Z,
                cur_yaw: 0.0,
                cur_pitch: 0.0,
                faction: Faction::Vanguard,
                cruiser_idx: None,
                is_marksman: false,
                ads_factor: 0.0,
                wants_aim: true,
                is_firing: false,
                move_mag: 0.0,
                look_mag: 0.0,
                user_yaw_delta: 0.0,
                user_pitch_delta: 0.0,
            },
        );
        assert_eq!(
            st.snap_timer, 0.0,
            "ADS spam inside cooldown must NOT re-trigger snap"
        );

        // Strong flick away cancels an active snap immediately!
        st.reset();
        let _ = step_infantry_aim_assist(
            &world,
            AimAssistRemotes::EMPTY,
            &mut st,
            InfantryAssistParams {
                dt,
                eligible: true,
                level: AimAssistLevel::Standard,
                origin,
                aim_dir: Vec3::NEG_Z,
                cur_yaw: 0.0,
                cur_pitch: 0.0,
                faction: Faction::Vanguard,
                cruiser_idx: None,
                is_marksman: false,
                ads_factor: 0.0,
                wants_aim: true,
                is_firing: false,
                move_mag: 0.0,
                look_mag: 0.0,
                user_yaw_delta: 0.0,
                user_pitch_delta: 0.0,
            },
        );
        assert!(st.snap_timer > 0.0);
        let _ = step_infantry_aim_assist(
            &world,
            AimAssistRemotes::EMPTY,
            &mut st,
            InfantryAssistParams {
                dt,
                eligible: true,
                level: AimAssistLevel::Standard,
                origin,
                aim_dir: Vec3::NEG_Z,
                cur_yaw: 0.0,
                cur_pitch: 0.0,
                faction: Faction::Vanguard,
                cruiser_idx: None,
                is_marksman: false,
                ads_factor: 0.2,
                wants_aim: true,
                is_firing: false,
                move_mag: 0.0,
                look_mag: 0.85,
                user_yaw_delta: 0.04,
                user_pitch_delta: 0.0,
            },
        );
        assert_eq!(
            st.snap_timer, 0.0,
            "strong flick away must cancel ADS snap immediately"
        );
    }

    #[test]
    fn pillar4_bullet_magnetism_bends_primary_toward_chest_never_head_or_friendlies() {
        let (mut world, _) = clean_open_world();
        let origin = world.player().eye_pos();
        let aim = Vec3::NEG_Z;
        let muzzle = origin + aim * 0.7;

        // Friendly trooper right inside cone -> zero magnetism
        spawn_enemy_trooper(
            &mut world,
            104,
            enemy_pos_at_angle(origin, 25.0, 1.0),
            Faction::Vanguard,
        );
        let friendly_dir = apply_bullet_magnetism(
            &world,
            AimAssistRemotes::EMPTY,
            true,
            AimAssistLevel::Standard,
            origin,
            muzzle,
            aim,
            Faction::Vanguard,
            AssistDomain::Infantry { cruiser_idx: None },
            false,
            0.0,
        );
        assert!(
            (friendly_dir - aim).length() < 1e-6,
            "friendlies must never trigger magnetism"
        );

        // Enemy trooper 1.2 deg right -> gently steers projectile toward chest (+X)
        let epos = enemy_pos_at_angle(origin, 25.0, 1.2);
        spawn_enemy_trooper(&mut world, 105, epos, Faction::Dominion);
        let enemy_dir = apply_bullet_magnetism(
            &world,
            AimAssistRemotes::EMPTY,
            true,
            AimAssistLevel::Standard,
            origin,
            muzzle,
            aim,
            Faction::Vanguard,
            AssistDomain::Infantry { cruiser_idx: None },
            false,
            0.0,
        );
        assert!(
            enemy_dir.x > 0.005,
            "primary projectile must steer subtly toward enemy chest"
        );
        assert!(
            enemy_dir.y.abs() < 0.004,
            "bullet magnetism must target chest height, never bend up toward head (y={})",
            enemy_dir.y
        );
    }

    #[test]
    fn los_wall_blocking_and_infiltrator_cloak_rules_are_strictly_enforced() {
        let (mut world, base) = clean_open_world();
        let origin = world.player().eye_pos();
        let aim = Vec3::NEG_Z;
        let epos = enemy_pos_at_angle(origin, 20.0, 1.0);
        spawn_enemy_trooper(&mut world, 106, epos, Faction::Dominion);

        // Place solid wall directly between player (z=0) and enemy (z=-20) at z=-10
        world.structures.push(StructureProp {
            mesh: crate::types::MeshId::Cube,
            position: Vec3::new(0.0, base.y + 2.0, -10.0),
            rotation: Quat::IDENTITY,
            scale: Vec3::new(8.0, 6.0, 2.0),
            color: [0.5, 0.5, 0.5, 1.0],
            material: [0.1, 0.8, 0.0, 0.0],
            aabb: Aabb::new(
                Vec3::new(-4.0, base.y - 1.0, -11.0),
                Vec3::new(4.0, base.y + 5.0, -9.0),
            ),
            blocks_movement: true,
        });
        assert!(!world.has_line_of_sight(origin, epos + Vec3::new(0.0, INFANTRY_CHEST_Y, 0.0)));

        let mut st = AimAssistState::default();
        let behind_wall = step_infantry_aim_assist(
            &world,
            AimAssistRemotes::EMPTY,
            &mut st,
            InfantryAssistParams {
                dt: 1.0 / 60.0,
                eligible: true,
                level: AimAssistLevel::Strong,
                origin,
                aim_dir: aim,
                cur_yaw: 0.0,
                cur_pitch: 0.0,
                faction: Faction::Vanguard,
                cruiser_idx: None,
                is_marksman: false,
                ads_factor: 0.0,
                wants_aim: true,
                is_firing: true,
                move_mag: 1.0,
                look_mag: 0.2,
                user_yaw_delta: 0.0,
                user_pitch_delta: 0.0,
            },
        );
        assert_eq!(
            behind_wall,
            AssistLookOutput::NONE,
            "solid wall must completely block aim assist"
        );
        let mag_wall = apply_bullet_magnetism(
            &world,
            AimAssistRemotes::EMPTY,
            true,
            AimAssistLevel::Strong,
            origin,
            origin + aim * 0.7,
            aim,
            Faction::Vanguard,
            AssistDomain::Infantry { cruiser_idx: None },
            false,
            0.0,
        );
        assert!(
            (mag_wall - aim).length() < 1e-6,
            "solid wall must block bullet magnetism"
        );

        // Remove wall and test Infiltrator Cloak: > 8 m ignored, <= 8 m assisted!
        world.structures.clear();
        world.troopers.retain(|t| t.is_player);
        let far_cloak_pos = enemy_pos_at_angle(origin, 14.0, 1.0);
        let mut far_inf = Trooper::new(
            107,
            false,
            Faction::Dominion,
            InfantryClass::Infiltrator,
            far_cloak_pos,
        );
        far_inf.cloak_timer = 5.0;
        world.troopers.push(far_inf);
        assert!(
            find_best_target(
                &world,
                AimAssistRemotes::EMPTY,
                origin,
                aim,
                Faction::Vanguard,
                AssistDomain::Infantry { cruiser_idx: None },
                11.0f32.to_radians(),
                95.0,
            )
            .is_none(),
            "cloaked enemy beyond 8 m must be completely ignored"
        );

        // Move cloaked enemy inside 6 m (<= 8 m reveal distance) -> allowed!
        let near_cloak_pos = enemy_pos_at_angle(origin, 6.0, 1.0);
        world.troopers.last_mut().unwrap().position = near_cloak_pos;
        assert!(
            find_best_target(
                &world,
                AimAssistRemotes::EMPTY,
                origin,
                aim,
                Faction::Vanguard,
                AssistDomain::Infantry { cruiser_idx: None },
                11.0f32.to_radians(),
                95.0,
            )
            .is_some(),
            "cloaked enemy within 8 m must be detected just like AI"
        );

        // Online enemy RemotePlayerInterp: normal visible remote assisted, cloaked > 8 m ignored, friendly ignored
        world.troopers.retain(|t| t.is_player);
        let r_pos = enemy_pos_at_angle(origin, 22.0, 1.5);
        let make_remote = |id: u16, fac: u8, flags: u16| {
            RemotePlayerInterp::from_snap(
                &RemotePlayerSnap {
                    player_id: id,
                    callsign: [b'A'; 16],
                    faction: fac,
                    class_id: 5,
                    vehicle_kind: VEHICLE_FOOT,
                    state_flags: flags,
                    pos: r_pos.to_array(),
                    vel: [0.0; 3],
                    yaw: 0.0,
                    pitch: 0.0,
                    hp: 100,
                    max_hp: 100,
                    shield: 40,
                    max_shield: 40,
                    kills: 0,
                    deaths: 0,
                    score: 0,
                    ping_ms: 25,
                    anim_phase: 0,
                },
                1.0,
            )
        };
        let ally_remote = [make_remote(1, FACTION_VANGUARD, STATE_ALIVE)];
        let cloaked_enemy = [make_remote(
            2,
            FACTION_DOMINION,
            STATE_ALIVE | STATE_CLOAKED,
        )];
        let visible_enemy = [make_remote(3, FACTION_DOMINION, STATE_ALIVE)];
        assert!(
            find_best_target(
                &world,
                AimAssistRemotes {
                    remotes: &ally_remote,
                    mp_time: 1.0
                },
                origin,
                aim,
                Faction::Vanguard,
                AssistDomain::Infantry { cruiser_idx: None },
                11.0f32.to_radians(),
                95.0,
            )
            .is_none()
        );
        assert!(
            find_best_target(
                &world,
                AimAssistRemotes {
                    remotes: &cloaked_enemy,
                    mp_time: 1.0
                },
                origin,
                aim,
                Faction::Vanguard,
                AssistDomain::Infantry { cruiser_idx: None },
                11.0f32.to_radians(),
                95.0,
            )
            .is_none()
        );
        assert!(
            find_best_target(
                &world,
                AimAssistRemotes {
                    remotes: &visible_enemy,
                    mp_time: 1.0
                },
                origin,
                aim,
                Faction::Vanguard,
                AssistDomain::Infantry { cruiser_idx: None },
                11.0f32.to_radians(),
                95.0,
            )
            .is_some()
        );
    }

    #[test]
    fn marksman_narrower_scope_cones_and_extended_range() {
        let (mut world, _) = clean_open_world();
        let origin = world.player().eye_pos();
        let aim = Vec3::NEG_Z;
        // Target at 6.0 deg off-axis: inside Trooper ADS (8 deg), outside Marksman 3x scope (4.5 deg)!
        spawn_enemy_trooper(
            &mut world,
            108,
            enemy_pos_at_angle(origin, 30.0, 6.0),
            Faction::Dominion,
        );

        let mut st_tr = AimAssistState::default();
        let out_tr = step_infantry_aim_assist(
            &world,
            AimAssistRemotes::EMPTY,
            &mut st_tr,
            InfantryAssistParams {
                dt: 1.0 / 60.0,
                eligible: true,
                level: AimAssistLevel::Standard,
                origin,
                aim_dir: aim,
                cur_yaw: 0.0,
                cur_pitch: 0.0,
                faction: Faction::Vanguard,
                cruiser_idx: None,
                is_marksman: false,
                ads_factor: 1.0,
                wants_aim: true,
                is_firing: false,
                move_mag: 0.0,
                look_mag: 0.0,
                user_yaw_delta: 0.0,
                user_pitch_delta: 0.0,
            },
        );
        let mut st_mk = AimAssistState::default();
        let out_mk = step_infantry_aim_assist(
            &world,
            AimAssistRemotes::EMPTY,
            &mut st_mk,
            InfantryAssistParams {
                dt: 1.0 / 60.0,
                eligible: true,
                level: AimAssistLevel::Standard,
                origin,
                aim_dir: aim,
                cur_yaw: 0.0,
                cur_pitch: 0.0,
                faction: Faction::Vanguard,
                cruiser_idx: None,
                is_marksman: true,
                ads_factor: 1.0,
                wants_aim: true,
                is_firing: false,
                move_mag: 0.0,
                look_mag: 0.0,
                user_yaw_delta: 0.0,
                user_pitch_delta: 0.0,
            },
        );
        assert!(
            out_tr.slowdown < 0.95,
            "Trooper ADS 8 deg cone must slow at 6 deg"
        );
        assert_eq!(
            out_mk,
            AssistLookOutput::NONE,
            "Marksman 4.5 deg scope cone must ignore 6 deg"
        );

        // Target at 130 m, 0.5 deg off-axis (elevated for clear air LOS): outside Trooper 95 m max range, inside Marksman 180 m!
        world.troopers.retain(|t| t.is_player);
        let ridge_origin = Vec3::new(0.0, origin.y + 80.0, 0.0);
        spawn_enemy_trooper(
            &mut world,
            109,
            enemy_pos_at_angle(ridge_origin, 130.0, 0.5),
            Faction::Dominion,
        );
        let mag_tr = apply_bullet_magnetism(
            &world,
            AimAssistRemotes::EMPTY,
            true,
            AimAssistLevel::Standard,
            ridge_origin,
            ridge_origin + aim * 0.7,
            aim,
            Faction::Vanguard,
            AssistDomain::Infantry { cruiser_idx: None },
            false,
            1.0,
        );
        let mag_mk = apply_bullet_magnetism(
            &world,
            AimAssistRemotes::EMPTY,
            true,
            AimAssistLevel::Standard,
            ridge_origin,
            ridge_origin + aim * 0.7,
            aim,
            Faction::Vanguard,
            AssistDomain::Infantry { cruiser_idx: None },
            true,
            1.0,
        );
        assert!(
            (mag_tr - aim).length() < 1e-6,
            "Trooper > 95 m gets zero magnetism"
        );
        assert!(
            mag_mk.x > 0.001,
            "Marksman at 130 m inside 0.8 deg scope cone gets subtle magnetism"
        );
    }

    #[test]
    fn hover_tank_and_starfighter_aim_assist_and_end_to_end_secondary_zero_magnetism() {
        let (mut world, base) = clean_open_world();

        // 1. Hover Tank slowdown, rotational tracking & cannon magnetism
        let tank_origin = Vec3::new(0.0, base.y + 2.52, 0.0);
        let enemy_tank_pos = Vec3::new(3.5, base.y, -55.0);
        world.hover_tanks.push(crate::world::HoverTank::new_ai(
            201,
            Faction::Dominion,
            enemy_tank_pos,
            0.0,
        ));
        let tank_out = step_tank_aim_assist(
            &world,
            AimAssistRemotes::EMPTY,
            200,
            VehicleAssistParams {
                dt: 1.0 / 60.0,
                eligible: true,
                level: AimAssistLevel::Standard,
                origin: tank_origin,
                aim_dir: Vec3::NEG_Z,
                cur_yaw: 0.0,
                cur_pitch: 0.0,
                faction: Faction::Vanguard,
                is_firing: true,
                move_mag: 0.5,
                look_mag: 0.1,
            },
        );
        assert!(
            tank_out.slowdown < 0.90,
            "Hover Tank should slow over enemy tank"
        );
        assert!(
            tank_out.yaw_delta < -1e-4,
            "Hover Tank should gently track enemy tank"
        );
        // M+KB in Hover Tank gets zero assist
        let tank_mkb = step_tank_aim_assist(
            &world,
            AimAssistRemotes::EMPTY,
            200,
            VehicleAssistParams {
                dt: 1.0 / 60.0,
                eligible: false,
                level: AimAssistLevel::Strong,
                origin: tank_origin,
                aim_dir: Vec3::NEG_Z,
                cur_yaw: 0.0,
                cur_pitch: 0.0,
                faction: Faction::Vanguard,
                is_firing: true,
                move_mag: 0.5,
                look_mag: 0.1,
            },
        );
        assert_eq!(tank_mkb, AssistLookOutput::NONE);

        // Tank cannon magnetism on target 1.0 deg off-axis
        world.hover_tanks[0].position = Vec3::new(0.95, base.y + 1.0, -55.0);
        let cannon_dir = apply_bullet_magnetism(
            &world,
            AimAssistRemotes::EMPTY,
            true,
            AimAssistLevel::Standard,
            tank_origin,
            tank_origin + Vec3::NEG_Z * 5.85,
            Vec3::NEG_Z,
            Faction::Vanguard,
            AssistDomain::HoverTank { self_tank_id: 200 },
            false,
            0.0,
        );
        assert!(
            cannon_dir.x > 0.002,
            "Hover Tank cannon should receive subtle magnetism"
        );

        // 2. Starfighter nose slowdown & gentle rotational tracking toward enemy fighter
        let sf_origin = Vec3::new(0.0, 900.0, 0.0);
        let enemy_sf_pos = Vec3::new(14.0, 900.0, -220.0); // ~3.6 deg right
        world.starfighters.push(crate::world::Starfighter::new_ai(
            301,
            Faction::Dominion,
            enemy_sf_pos,
            FighterAiRole::OrbitalDogfight,
            0.0,
            0,
        ));
        let sf_out = step_starfighter_aim_assist(
            &world,
            AimAssistRemotes::EMPTY,
            300,
            VehicleAssistParams {
                dt: 1.0 / 60.0,
                eligible: true,
                level: AimAssistLevel::Standard,
                origin: sf_origin,
                aim_dir: Vec3::NEG_Z,
                cur_yaw: 0.0,
                cur_pitch: 0.0,
                faction: Faction::Vanguard,
                is_firing: true,
                move_mag: 0.0,
                look_mag: 0.2,
            },
        );
        assert!(
            sf_out.slowdown < 0.90,
            "Starfighter should gently slow over enemy fighter"
        );
        assert!(
            sf_out.yaw_delta < -1e-4,
            "Starfighter should gently track enemy fighter"
        );

        // 3. End-to-end Simulation test: Touch mode enables primary magnetism, NEVER explosive secondary (Thermal Frag / AV Rocket), and M+KB stays 100% pure!
        let mut sim = crate::sim::Simulation::new_with_overrides(
            42,
            MapOverrides {
                map_size: Some(MapSize::Small),
                ..MapOverrides::default()
            },
        );
        sim.world.structures.clear();
        sim.world.natural_obstacles.clear();
        sim.world.dressing.colliders.clear();
        sim.world.foliage_bushes.clear();
        sim.world.arch.buildings.clear();
        sim.world.arch.boxes.clear();
        sim.world.troopers.retain(|t| t.is_player);
        sim.game_phase = crate::types::GamePhase::Playing;
        let pgy = sim.world.ground_support_y(0.0, 0.0);
        {
            let p = sim.world.player_mut();
            p.position = Vec3::new(0.0, pgy, 0.0);
            p.yaw = 0.0;
            p.pitch = 0.0;
            p.class = InfantryClass::Heavy; // Secondary = AV ROCKET!
            p.ammo = 4;
            p.secondary_cooldown = 0.0;
        }
        let p_eye = sim.world.player().eye_pos();
        spawn_enemy_trooper(
            &mut sim.world,
            401,
            enemy_pos_at_angle(p_eye, 24.0, 1.4),
            Faction::Dominion,
        );

        let mut touch_inp = InputState::default();
        touch_inp.set_touch_mode(true);
        assert!(touch_inp.aim_assist_eligible());
        touch_inp.set_key(Key::Q, true); // Fire AV ROCKET secondary
        let p0 = sim.world.projectiles.len();
        sim.step(1.0 / 60.0, &touch_inp);
        assert!(sim.world.projectiles.len() > p0);
        let rocket_dir = sim.world.projectiles[p0].velocity.normalize_or_zero();
        assert!(
            rocket_dir.x.abs() < 1e-4,
            "explosive secondary AV Rocket must NEVER receive bullet magnetism (vel_dir={rocket_dir:?})"
        );
    }

    #[test]
    fn end_to_end_input_mode_switching_gamepad_touch_and_mkb_purity() {
        use crate::platform::gamepad::GamepadSnapshot;

        // 1. InputState transitions across M+KB, Touch, and Gamepad
        let mut inp = InputState::default();
        assert!(!inp.using_touch && !inp.using_gamepad && !inp.aim_assist_eligible());

        inp.set_touch_move(true, 0.4, 0.6);
        assert!(inp.using_touch && !inp.using_gamepad && inp.aim_assist_eligible());

        // Touch buttons forwarded through set_key/set_mouse_left preserve using_touch
        inp.set_mouse_left(true);
        inp.set_key(Key::Space, true);
        assert!(inp.using_touch && !inp.using_gamepad && inp.aim_assist_eligible());

        // Active gamepad flips to using_gamepad and clears using_touch
        inp.apply_gamepad_snapshot(&GamepadSnapshot {
            connected: true,
            rx: 0.6,
            ..GamepadSnapshot::default()
        });
        assert!(inp.using_gamepad && !inp.using_touch && inp.aim_assist_eligible());

        // Touch mode flips back cleanly
        inp.set_touch_mode(true);
        assert!(inp.using_touch && !inp.using_gamepad && inp.aim_assist_eligible());

        // Explicit desktop clear returns to pure M+KB
        inp.set_touch_mode(false);
        assert!(!inp.using_touch && !inp.using_gamepad && !inp.aim_assist_eligible());

        // 2. End-to-end Simulation::step primary fire: M+KB = 0 bend, Touch & Gamepad = subtle bend
        let make_sim = || {
            let mut sim = crate::sim::Simulation::new_with_overrides(
                42,
                MapOverrides {
                    map_size: Some(MapSize::Small),
                    ..MapOverrides::default()
                },
            );
            sim.world.structures.clear();
            sim.world.natural_obstacles.clear();
            sim.world.dressing.colliders.clear();
            sim.world.foliage_bushes.clear();
            sim.world.arch.buildings.clear();
            sim.world.arch.boxes.clear();
            sim.world.troopers.retain(|t| t.is_player);
            sim.game_phase = crate::types::GamePhase::Playing;
            let gy = sim.world.ground_support_y(0.0, 0.0);
            {
                let p = sim.world.player_mut();
                p.position = Vec3::new(0.0, gy, 0.0);
                p.yaw = 0.0;
                p.pitch = 0.0;
                p.class = InfantryClass::Marksman; // zero spread when scoped -> deterministic!
                p.fire_cooldown = 0.0;
            }
            sim.ads_factor = 1.0;
            let eye = sim.world.player().eye_pos();
            spawn_enemy_trooper(
                &mut sim.world,
                501,
                enemy_pos_at_angle(eye, 30.0, 0.5),
                Faction::Dominion,
            );
            sim
        };

        // Pure M+KB shot
        let mut sim_mkb = make_sim();
        let mut inp_mkb = InputState::default();
        inp_mkb.set_mouse_right(true);
        inp_mkb.set_mouse_left(true);
        let p0 = sim_mkb.world.projectiles.len();
        sim_mkb.step(1.0 / 60.0, &inp_mkb);
        let dir_mkb = sim_mkb.world.projectiles[p0].velocity.normalize_or_zero();

        // Mobile Touch shot
        let mut sim_touch = make_sim();
        let mut inp_touch = InputState::default();
        inp_touch.set_touch_mode(true);
        inp_touch.set_mouse_right(true);
        inp_touch.set_mouse_left(true);
        let p1 = sim_touch.world.projectiles.len();
        sim_touch.step(1.0 / 60.0, &inp_touch);
        let dir_touch = sim_touch.world.projectiles[p1].velocity.normalize_or_zero();

        // Controller Gamepad shot
        let mut sim_gp = make_sim();
        let mut inp_gp = InputState::default();
        inp_gp.apply_gamepad_snapshot(&GamepadSnapshot {
            connected: true,
            lt: 0.9,
            rt: 0.9,
            ..GamepadSnapshot::default()
        });
        let p2 = sim_gp.world.projectiles.len();
        sim_gp.step(1.0 / 60.0, &inp_gp);
        let dir_gp = sim_gp.world.projectiles[p2].velocity.normalize_or_zero();

        assert!(
            dir_touch.x > dir_mkb.x + 0.002,
            "Touch primary shot ({:?}) must bend subtly toward enemy vs pure M+KB ({:?})",
            dir_touch,
            dir_mkb
        );
        assert!(
            dir_gp.x > dir_mkb.x + 0.002,
            "Gamepad primary shot ({:?}) must bend subtly toward enemy vs pure M+KB ({:?})",
            dir_gp,
            dir_mkb
        );
    }
}
